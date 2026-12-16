use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_avf_audio::{
    AVAudioBuffer, AVAudioCommonFormat, AVAudioEngine, AVAudioFormat, AVAudioInputNode,
    AVAudioOutputNode, AVAudioPCMBuffer, AVAudioPlayerNode, AVAudioTime, AVSpeechSynthesizer,
    AVSpeechUtterance,
};
use objc2_foundation::{NSDate, NSRunLoop};
use piplo_audio::{Drain, RING_FRAMES, channel};
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PLAYBACK_RATE: u32 = 24_000;
const MAX_REPLY_FRAMES: usize = PLAYBACK_RATE as usize * 30;

#[derive(Default)]
struct ReplyAudio {
    ready: Vec<f32>,
    total: usize,
    rate: u32,
    phase: u32,
    failed: bool,
    finished: bool,
}

pub(super) struct VoiceIo {
    engine: Retained<AVAudioEngine>,
    mic: Retained<AVAudioInputNode>,
    output: Retained<AVAudioOutputNode>,
    player: Retained<AVAudioPlayerNode>,
    format: Retained<AVAudioFormat>,
    input_failed: Arc<AtomicBool>,
    reply: Option<Arc<Mutex<ReplyAudio>>>,
    started: bool,
    voice_processing: bool,
}

impl VoiceIo {
    pub(super) fn start() -> Result<(Self, Drain), String> {
        Self::open(true)
    }

    pub(super) fn open(voice_processing: bool) -> Result<(Self, Drain), String> {
        let input_failed = Arc::new(AtomicBool::new(false));
        let (input, drain) = channel(RING_FRAMES);
        // SAFETY: The graph is owned by one AppKit controller and configured while stopped.
        unsafe {
            let engine = AVAudioEngine::new();
            let mic = engine.inputNode();
            if voice_processing {
                mic.setVoiceProcessingEnabled_error(true)
                    .map_err(|error| format!("enable input voice processing: {error}"))?;
                mic.setVoiceProcessingBypassed(false);
                mic.setVoiceProcessingInputMuted(false);
            }
            let output = engine.outputNode();
            let capture = mic.outputFormatForBus(0);
            let rate = capture.sampleRate() as u32;
            if !(8_000..=384_000).contains(&rate)
                || capture.channelCount() == 0
                || capture.commonFormat() != AVAudioCommonFormat::PCMFormatFloat32
                || capture.isInterleaved()
            {
                return Err("Unsupported microphone format.".into());
            }
            let format = AVAudioFormat::initStandardFormatWithSampleRate_channels(
                AVAudioFormat::alloc(),
                f64::from(PLAYBACK_RATE),
                1,
            )
            .ok_or("Could not create the speech playback format.")?;
            let player = AVAudioPlayerNode::new();
            let mixer = engine.mainMixerNode();
            engine.attachNode(&player);
            if voice_processing {
                engine.connect_to_format(&mixer, &output, Some(&capture));
            }
            engine.connect_to_format(&player, &mixer, Some(&format));

            let failed = Arc::clone(&input_failed);
            let state = Mutex::new((input, None::<(i64, Instant)>));
            let tap = RcBlock::new(
                move |buffer: NonNull<AVAudioPCMBuffer>, time: NonNull<AVAudioTime>| {
                    let (buffer, time) = (buffer.as_ref(), time.as_ref());
                    let frames = buffer.frameLength() as usize;
                    if frames == 0 {
                        return;
                    }
                    let samples = buffer.floatChannelData();
                    let Ok(mut state) = state.try_lock() else {
                        failed.store(true, Ordering::Release);
                        return;
                    };
                    if samples.is_null() || buffer.stride() != 1 || !time.isSampleTimeValid() {
                        failed.store(true, Ordering::Release);
                        return;
                    }
                    let (input, anchor) = &mut *state;
                    let sample_time = time.sampleTime();
                    let now = Instant::now();
                    let (base, first) = *anchor.get_or_insert_with(|| {
                        let latency = Duration::from_secs_f64(frames as f64 / f64::from(rate));
                        (sample_time, now.checked_sub(latency).unwrap_or(now))
                    });
                    let Some(offset) = sample_time.checked_sub(base).filter(|&offset| offset >= 0)
                    else {
                        failed.store(true, Ordering::Release);
                        return;
                    };
                    let at = first + Duration::from_secs_f64(offset as f64 / f64::from(rate));
                    input.write(
                        std::slice::from_raw_parts((*samples).as_ptr(), frames),
                        1,
                        rate,
                        at,
                        |value| value,
                    );
                },
            );
            mic.installTapOnBus_bufferSize_format_block(
                0,
                512,
                Some(&capture),
                RcBlock::as_ptr(&tap),
            );
            let io = Self {
                engine,
                mic,
                output,
                player,
                format,
                input_failed,
                reply: None,
                started: false,
                voice_processing,
            };
            io.engine
                .startAndReturnError()
                .map_err(|error| format!("start audio engine ({rate} Hz): {error}"))?;
            if voice_processing && !io.voice_processing_active() {
                return Err(
                    "The active audio graph did not retain input and output voice processing."
                        .into(),
                );
            }
            Ok((io, drain))
        }
    }

    pub(super) fn healthy(&self) -> bool {
        !self.capture_failed() && self.running()
    }

    pub(super) fn capture_failed(&self) -> bool {
        self.input_failed.load(Ordering::Acquire)
    }

    pub(super) fn running(&self) -> bool {
        // SAFETY: The caller owns the graph on this thread.
        unsafe { self.engine.isRunning() }
    }

    pub(super) fn voice_processing_active(&self) -> bool {
        // SAFETY: Both I/O nodes belong to this running engine, queried on its owner thread.
        self.voice_processing
            && unsafe {
                self.engine.isRunning()
                    && self.mic.isVoiceProcessingEnabled()
                    && !self.mic.isVoiceProcessingBypassed()
                    && !self.mic.isVoiceProcessingInputMuted()
                    && self.output.isVoiceProcessingEnabled()
            }
    }

    pub(super) fn speak(&mut self, speech: &AVSpeechSynthesizer, utterance: &AVSpeechUtterance) {
        self.reply = Some(speech_buffer(speech, utterance));
    }

    pub(super) fn pump(&mut self) -> Result<(), &'static str> {
        let Some(reply) = &self.reply else {
            return Ok(());
        };
        let samples = {
            let mut reply = reply.lock().map_err(|_| "Speech buffer unavailable.")?;
            if reply.failed {
                return Err("Unsupported or oversized speech playback buffer.");
            }
            std::mem::take(&mut reply.ready)
        };
        self.play(&samples)
    }

    pub(super) fn play(&mut self, samples: &[f32]) -> Result<(), &'static str> {
        if samples.is_empty() {
            return Ok(());
        }
        // SAFETY: The player and buffer are used on the graph owner thread, with matching formats.
        unsafe {
            let frames = samples.len() as u32;
            let buffer = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(
                AVAudioPCMBuffer::alloc(),
                &self.format,
                frames,
            )
            .ok_or("Could not allocate a speech playback buffer.")?;
            buffer.setFrameLength(frames);
            std::ptr::copy_nonoverlapping(
                samples.as_ptr(),
                (*buffer.floatChannelData()).as_ptr(),
                samples.len(),
            );
            self.player
                .scheduleBuffer_completionHandler(&buffer, null_mut());
            if !self.started {
                self.player.play();
                self.started = true;
            }
        }
        Ok(())
    }

    pub(super) fn silence(&mut self) {
        self.reply = None;
        if self.started {
            // SAFETY: Stopping the player on its owning thread also unschedules pending buffers.
            unsafe { self.player.stop() };
            self.started = false;
        }
    }
}

fn speech_buffer(
    speech: &AVSpeechSynthesizer,
    utterance: &AVSpeechUtterance,
) -> Arc<Mutex<ReplyAudio>> {
    let reply = Arc::new(Mutex::new(ReplyAudio::default()));
    let output = Arc::clone(&reply);
    let callback = RcBlock::new(move |buffer: NonNull<AVAudioBuffer>| {
        // SAFETY: The callback copies samples while AVFoundation owns the buffer.
        if let Ok(mut output) = output.lock()
            && !output.failed
        {
            output.failed = !unsafe { output.copy(buffer.as_ref()) };
        }
    });
    // SAFETY: AVFoundation copies the block; it only retains thread-safe sample storage.
    unsafe { speech.writeUtterance_toBufferCallback(utterance, RcBlock::as_ptr(&callback)) };
    reply
}

pub(super) fn synthesize_pcm(utterance: &AVSpeechUtterance) -> Result<Vec<i16>, &'static str> {
    // SAFETY: This synthesizer is used on the calling thread and does not open an audio graph.
    let speech = unsafe { AVSpeechSynthesizer::new() };
    let reply = speech_buffer(&speech, utterance);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        {
            let state = reply.lock().map_err(|_| "Speech buffer unavailable.")?;
            if state.failed {
                return Err("Could not convert synthesized speech to PCM.");
            }
            if state.finished {
                if state.ready.is_empty() {
                    return Err("The macOS speech synthesizer produced no audio.");
                }
                return Ok(state
                    .ready
                    .iter()
                    .map(|sample| (sample * 32768.).round() as i16)
                    .collect());
            }
        }
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    }
    Err("Timed out waiting for the macOS speech synthesizer.")
}

impl Drop for VoiceIo {
    fn drop(&mut self) {
        self.silence();
        // SAFETY: The graph is owned here and the tap was installed by start.
        unsafe {
            self.engine.stop();
            self.mic.removeTapOnBus(0);
        }
    }
}

impl ReplyAudio {
    unsafe fn copy(&mut self, buffer: &AVAudioBuffer) -> bool {
        let Some(buffer) = buffer.downcast_ref::<AVAudioPCMBuffer>() else {
            return false;
        };
        // SAFETY: The callback owns access to the PCM storage during the copy.
        unsafe {
            let frames = buffer.frameLength() as usize;
            if frames == 0 {
                self.finished = true;
                return true;
            }
            let rate = buffer.format().sampleRate() as u32;
            if !(8_000..=384_000).contains(&rate)
                || (self.rate != 0 && self.rate != rate)
                || frames > MAX_REPLY_FRAMES
            {
                return false;
            }
            self.rate = rate;
            let stride = buffer.stride();
            let float = buffer.floatChannelData();
            let int = buffer.int16ChannelData();
            if stride == 0 || (float.is_null() && int.is_null()) {
                return false;
            }
            for frame in 0..frames {
                self.phase += PLAYBACK_RATE;
                if self.phase >= rate {
                    let index = frame * stride;
                    let value = if float.is_null() {
                        f32::from(*(*int).as_ptr().add(index)) / 32768.
                    } else {
                        *(*float).as_ptr().add(index)
                    };
                    while self.phase >= rate {
                        if self.total == MAX_REPLY_FRAMES {
                            return false;
                        }
                        self.ready.push(value);
                        self.total += 1;
                        self.phase -= rate;
                    }
                }
            }
        }
        true
    }
}
