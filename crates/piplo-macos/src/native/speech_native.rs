use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{AnyThread, msg_send};
use objc2_avf_audio::{AVAudioFormat, AVAudioPCMBuffer};
use objc2_foundation::{NSError, NSOperationQueue, NSString};
use piplo_audio::SPEECH_RATE;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

#[link(name = "Speech", kind = "framework")]
unsafe extern "C" {}

pub(super) struct AppleSpeech {
    recognizer: Retained<AnyObject>,
    format: Retained<AVAudioFormat>,
}

impl AppleSpeech {
    pub fn new(locale: Option<&str>) -> Result<Self, String> {
        let class = speech_class()?;
        // SAFETY: These are public Speech and Foundation selectors. The recognizer remains on
        // its owning decode thread; the operation queue is retained by the recognizer.
        unsafe {
            let recognizer: Option<Retained<AnyObject>> = if let Some(locale) = locale {
                let ns_locale =
                    AnyClass::get(c"NSLocale").ok_or("macOS locale support unavailable.")?;
                let identifier = NSString::from_str(locale);
                let locale: Retained<AnyObject> =
                    msg_send![ns_locale, localeWithLocaleIdentifier: &*identifier];
                let allocated: objc2::rc::Allocated<AnyObject> = msg_send![class, alloc];
                msg_send![allocated, initWithLocale: &*locale]
            } else {
                msg_send![class, new]
            };
            let recognizer =
                recognizer.ok_or("Apple Speech does not support the selected locale.")?;
            let on_device: Bool = msg_send![&*recognizer, supportsOnDeviceRecognition];
            if !on_device.as_bool() {
                return Err("Apple on-device dictation is unavailable for this locale. Select another locale or configure Moonshine.".into());
            }
            let queue = NSOperationQueue::new();
            let _: () = msg_send![&*recognizer, setQueue: &*queue];
            let format = AVAudioFormat::initStandardFormatWithSampleRate_channels(
                AVAudioFormat::alloc(),
                f64::from(SPEECH_RATE),
                1,
            )
            .ok_or("Could not create the local speech audio format.")?;
            Ok(Self { recognizer, format })
        }
    }

    pub fn decode(&self, samples: &[f32], valid: impl Fn() -> bool) -> Result<String, String> {
        autoreleasepool(|_| self.recognize(samples, &valid))
    }

    fn recognize(&self, samples: &[f32], valid: &impl Fn() -> bool) -> Result<String, String> {
        if samples.is_empty() || !valid() {
            return Ok(String::new());
        }
        authorize(valid)?;
        let request_class = AnyClass::get(c"SFSpeechAudioBufferRecognitionRequest")
            .ok_or("Apple audio-buffer recognition unavailable.")?;
        // SAFETY: Pass a live, mono Float32 PCM buffer matching the declared sample rate.
        // The task callback receives borrowed objects during the invocation and only sends text.
        unsafe {
            let request: Retained<AnyObject> = msg_send![request_class, new];
            let _: () = msg_send![&*request, setRequiresOnDeviceRecognition: Bool::YES];
            let _: () = msg_send![&*request, setShouldReportPartialResults: Bool::NO];
            let frames = u32::try_from(samples.len()).map_err(|_| "Speech buffer too large.")?;
            let buffer = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(
                AVAudioPCMBuffer::alloc(),
                &self.format,
                frames,
            )
            .ok_or("Could not allocate local speech buffer.")?;
            buffer.setFrameLength(frames);
            std::ptr::copy_nonoverlapping(
                samples.as_ptr(),
                (*buffer.floatChannelData()).as_ptr(),
                samples.len(),
            );
            let (sender, reply) = mpsc::sync_channel(1);
            let callback = RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
                if let Some(result) = result.as_ref() {
                    let final_result: Bool = msg_send![result, isFinal];
                    if final_result.as_bool() {
                        let best: Retained<AnyObject> = msg_send![result, bestTranscription];
                        let text: Retained<NSString> = msg_send![&*best, formattedString];
                        let _ = sender.try_send(Ok(text.to_string()));
                    }
                } else if let Some(error) = error.as_ref() {
                    let error_code = error.code();
                    let outcome = if error_code == 1110 {
                        Ok(String::new())
                    } else {
                        Err(format!(
                            "Apple on-device recognition failed (code {error_code})."
                        ))
                    };
                    let _ = sender.try_send(outcome);
                }
            });
            let task: Retained<AnyObject> = msg_send![&*self.recognizer,
                recognitionTaskWithRequest: &*request, resultHandler: &*callback];
            let _: () = msg_send![&*request, appendAudioPCMBuffer: &*buffer];
            let _: () = msg_send![&*request, endAudio];
            match receive(&reply, valid, Duration::from_secs(5)) {
                Some(result) => result,
                None => {
                    let _: () = msg_send![&*task, cancel];
                    if valid() {
                        Err("Apple on-device recognition timed out.".into())
                    } else {
                        Ok(String::new())
                    }
                }
            }
        }
    }
}

fn speech_class() -> Result<&'static AnyClass, &'static str> {
    AnyClass::get(c"SFSpeechRecognizer").ok_or("Apple Speech framework unavailable.")
}

fn authorize(valid: &impl Fn() -> bool) -> Result<(), &'static str> {
    let class = speech_class()?;
    // SAFETY: SFSpeechRecognizerAuthorizationStatus is an NSInteger-backed enumeration.
    let mut status: isize = unsafe { msg_send![class, authorizationStatus] };
    if status == 0 {
        let (sender, reply) = mpsc::sync_channel(1);
        let callback = RcBlock::new(move |status: isize| {
            let _ = sender.try_send(status);
        });
        // SAFETY: The block captures only a thread-safe sender and the framework copies it.
        unsafe {
            let _: () = msg_send![class, requestAuthorization: &*callback];
        }
        status = receive(&reply, valid, Duration::from_secs(30))
            .ok_or("Allow Speech Recognition in macOS privacy settings, then try again.")?;
    }
    if status == 3 {
        Ok(())
    } else {
        Err(
            "Allow Piplo in Privacy & Security → Speech Recognition, or configure Moonshine for local dictation.",
        )
    }
}

fn receive<T>(channel: &Receiver<T>, valid: &impl Fn() -> bool, timeout: Duration) -> Option<T> {
    let end = Instant::now() + timeout;
    while valid() && Instant::now() < end {
        match channel.recv_timeout(Duration::from_millis(20)) {
            Ok(value) => return Some(value),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}
