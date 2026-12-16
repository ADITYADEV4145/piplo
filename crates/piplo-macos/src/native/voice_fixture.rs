use super::cloud_planner::CloudPlanner;
use super::desktop_call::{self, Dispatched, Resolved};
use super::local_planner::LocalPlanner;
use super::speech_native::AppleSpeech;
use super::voice_io::VoiceIo;
use crate::desktop_intent;
use block2::RcBlock;
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSButton, NSControl, NSEvent,
    NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSTextField,
    NSVariableStatusItemLength, NSView, NSWindow, NSWindowDidResignKeyNotification,
    NSWindowStyleMask, NSWorkspace, NSWorkspaceWillSleepNotification,
};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{AVSpeechBoundary, AVSpeechSynthesizer, AVSpeechUtterance};
use objc2_foundation::{
    NSNotification, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSString, NSTimer,
};
use piplo_audio::{Drain, Resampler, Waveform, macos::Capture};
use piplo_perception::{Scope, Window};
use piplo_providers::{
    Profile,
    ledger::{Ledger, Unit},
};
use piplo_speech::{
    Call, Moonshine, OnsetEffect, Outcome, Plan, PlanKind, Reply, Segment, Segmenter, StopDetector,
    Turn, complete_endpoint, handle_onset,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const LIVE: u8 = 0;
const FINISH: u8 = 1;
const STOP: u8 = 2;

struct Job {
    audio: Vec<f32>,
    utterance: u64,
    phase: DecodePhase,
    last_voice: Instant,
    shared: Arc<CaptureState>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DecodePhase {
    Partial,
    Candidate,
    End,
}

type Decoder = Arc<Mutex<Option<Job>>>;

#[derive(Default)]
struct CaptureState {
    signal: AtomicU8,
    onset: AtomicU64,
    accepted: AtomicU64,
    lexical_stop: Mutex<Option<Instant>>,
    speaking: AtomicBool,
    closed: AtomicBool,
    waveform: Mutex<[f32; 24]>,
    error: Mutex<Option<String>>,
    partial: Mutex<Option<(u64, String)>>,
    committed: Mutex<Option<(u64, Instant, String)>>,
    diagnostic: bool,
    rms: AtomicU32,
    samples: AtomicU64,
}

enum LocalSpeech {
    Apple {
        engine: AppleSpeech,
        fallback: Option<PathBuf>,
    },
    Moonshine(Box<Moonshine>),
}

impl LocalSpeech {
    fn open(prefer_apple: bool, fallback: Option<PathBuf>) -> Result<Self, String> {
        if prefer_apple && std::env::var("PIPLO_DICTATION").as_deref() != Ok("moonshine") {
            let locale = std::env::var("PIPLO_DICTATION_LOCALE").ok();
            match AppleSpeech::new(locale.as_deref()) {
                Ok(engine) => return Ok(Self::Apple { engine, fallback }),
                Err(error) if fallback.is_none() => return Err(error),
                Err(_) => {}
            }
        }
        let path =
            fallback.ok_or("Set PIPLO_MOONSHINE_DIR to use the optional Moonshine model.")?;
        Moonshine::load(&path).map(|model| Self::Moonshine(Box::new(model)))
    }

    fn recognize(
        &mut self,
        job: &Job,
        valid: &impl Fn() -> bool,
    ) -> Option<Result<String, String>> {
        match self {
            Self::Apple { engine, fallback } => {
                if job.phase != DecodePhase::End {
                    return None;
                }
                let result = engine.decode(&job.audio, valid);
                if result.is_err()
                    && valid()
                    && let Some(path) = fallback.take()
                    && let Ok(model) = Moonshine::load(&path)
                {
                    *self = Self::Moonshine(Box::new(model));
                    return self.recognize(job, valid);
                }
                Some(result)
            }
            Self::Moonshine(model) => Some(match job.phase {
                DecodePhase::End => model.decode_endpoint(&job.audio),
                DecodePhase::Candidate => model.decode_candidate(&job.audio),
                DecodePhase::Partial => model.decode(&job.audio),
            }),
        }
    }
}

fn decode(
    prefer_apple: bool,
    fallback: Option<PathBuf>,
) -> (Decoder, mpsc::Receiver<Result<(), String>>) {
    let jobs: Decoder = Arc::new(Mutex::new(None));
    let inbox = jobs.clone();
    let (ready, readiness) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let Ok(mut model) = autoreleasepool(|_| LocalSpeech::open(prefer_apple, fallback))
            .inspect_err(|e| {
                let _ = ready.send(Err(e.clone()));
            })
        else {
            return;
        };
        if ready.send(Ok(())).is_err() {
            return;
        }
        while Arc::strong_count(&inbox) > 1 {
            let job = inbox.lock().expect("speech mailbox").take();
            let Some(mut job) = job else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let valid = || {
                job.shared.signal.load(Ordering::Acquire) != STOP
                    && job.shared.onset.load(Ordering::Acquire) == job.utterance
            };
            if valid()
                && let Some(result) = model.recognize(&job, &valid)
                && valid()
            {
                match result {
                    Ok(text) if text.trim().is_empty() => {}
                    Ok(text)
                        if job.phase == DecodePhase::End
                            || (job.phase == DecodePhase::Candidate
                                && complete_endpoint(&text)) =>
                    {
                        job.shared.accepted.store(job.utterance, Ordering::Release);
                        *job.shared.committed.lock().expect("speech reply") =
                            Some((job.utterance, job.last_voice, text));
                    }
                    Ok(text) => {
                        *job.shared.partial.lock().expect("speech reply") =
                            Some((job.utterance, text));
                    }
                    Err(error) => {
                        *job.shared.error.lock().expect("speech reply") = Some(error);
                        job.shared.signal.store(STOP, Ordering::Release);
                    }
                }
            }
            job.audio.fill(0.);
        }
    });
    (jobs, readiness)
}

fn capture(
    shared: Arc<CaptureState>,
    inbox: Decoder,
    listening: bool,
    call: bool,
    voice: Option<Drain>,
) {
    let result = capture_inner(&shared, &inbox, listening, call, voice);
    if let Err(error) = result {
        shared.signal.store(STOP, Ordering::Release);
        *shared.error.lock().expect("capture error") = Some(error);
    }
    shared.closed.store(true, Ordering::Release);
}

enum Mic {
    Voice(Drain),
    Plain(Capture),
}

impl Mic {
    fn drain(&mut self) -> &mut Drain {
        match self {
            Self::Voice(drain) => drain,
            Self::Plain(capture) => capture.drain(),
        }
    }

    fn finish(self) -> Drain {
        match self {
            Self::Voice(drain) => drain,
            Self::Plain(capture) => capture.finish(),
        }
    }
}

fn capture_inner(
    shared: &Arc<CaptureState>,
    inbox: &Decoder,
    listening: bool,
    call: bool,
    voice: Option<Drain>,
) -> Result<(), String> {
    if shared.signal.load(Ordering::Acquire) != LIVE {
        return Ok(());
    }
    let voice_processed = voice.is_some();
    let mut capture = match voice {
        Some(drain) => Mic::Voice(drain),
        None => Mic::Plain(Capture::start()?),
    };
    let mut resampler = Resampler::default();
    let mut segmenter = Segmenter::default();
    let mut waveform = Waveform::default();
    let detector = StopDetector::default();
    let mut gated = false;
    let mut meter = (0.0, 0_u32);
    let mut publish = |message: Segment<'_>| match message {
        Segment::Onset => {
            if shared.diagnostic {
                println!("VAD: onset");
            }
            gated = !voice_processed && shared.speaking.load(Ordering::Acquire);
            if !gated {
                shared.onset.fetch_add(1, Ordering::AcqRel);
            }
        }
        Segment::Continued => {
            gated |= !voice_processed && shared.speaking.load(Ordering::Acquire);
            if !gated {
                shared.onset.fetch_add(1, Ordering::AcqRel);
            }
        }
        Segment::Partial { audio, last_voice }
        | Segment::Candidate { audio, last_voice }
        | Segment::End { audio, last_voice } => {
            let phase = match message {
                Segment::End { .. } => DecodePhase::End,
                Segment::Candidate { .. } => DecodePhase::Candidate,
                _ => DecodePhase::Partial,
            };
            if shared.diagnostic && phase != DecodePhase::Partial {
                let kind = if phase == DecodePhase::End {
                    "end"
                } else {
                    "candidate"
                };
                println!("VAD: {kind} ({} ms)", audio.len() / 16);
            }
            if phase != DecodePhase::Partial && detector.detects(audio) {
                if shared.diagnostic {
                    println!("VAD: lexical Stop");
                } else {
                    *shared.lexical_stop.lock().expect("stop event") = Some(last_voice);
                    shared.signal.store(STOP, Ordering::Release);
                    return;
                }
            }
            if gated || (!voice_processed && shared.speaking.load(Ordering::Acquire)) {
                return;
            }
            let mut slot = inbox.lock().expect("speech mailbox");
            let utterance = shared.onset.load(Ordering::Acquire);
            if shared.accepted.load(Ordering::Acquire) == utterance {
                return;
            }
            if phase != DecodePhase::Partial
                || slot.as_ref().is_none_or(|job| {
                    job.phase == DecodePhase::Partial || job.utterance != utterance
                })
            {
                if let Some(job) = slot.as_mut() {
                    job.audio.fill(0.);
                }
                *slot = Some(Job {
                    audio: audio.to_vec(),
                    phase,
                    utterance,
                    last_voice,
                    shared: shared.clone(),
                });
            }
        }
    };
    let mut observed_accept = 0;
    let mut process = |drain: &mut Drain| -> Result<(), String> {
        if drain.overflowed() != 0 {
            return Err("Microphone buffer overflow; recording discarded".into());
        }
        for _ in 0..4096 {
            if shared.signal.load(Ordering::Acquire) == STOP {
                break;
            }
            let Some(frame) = drain.next_frame() else {
                break;
            };
            if !resampler.push(frame, |pcm, at| {
                waveform.push(pcm);
                meter.0 += pcm * pcm;
                meter.1 += 1;
                if meter.1 == 1600 {
                    shared
                        .rms
                        .store(f32::sqrt(meter.0 / 1600.).to_bits(), Ordering::Release);
                    shared
                        .samples
                        .fetch_add(u64::from(meter.1), Ordering::Release);
                    meter = (0., 0);
                }
                let accepted = shared.accepted.load(Ordering::Acquire);
                if accepted != observed_accept {
                    observed_accept = accepted;
                    if accepted == shared.onset.load(Ordering::Acquire) {
                        segmenter.clear();
                    }
                }
                segmenter.push(pcm, at, &mut publish);
            }) {
                return Err("Microphone timing or rate changed; start a fresh recording".into());
            }
        }
        *shared.waveform.lock().expect("waveform") = waveform.values();
        Ok(())
    };
    let started = Instant::now();
    let mut last_activity = started;
    let mut onset = 0;
    let mut check = started;
    let mut last_input = (0, started);
    while shared.signal.load(Ordering::Acquire) == LIVE {
        process(capture.drain())?;
        let now = Instant::now();
        let current = shared.onset.load(Ordering::Acquire);
        if current != onset {
            onset = current;
            last_activity = now;
        }
        if now.duration_since(check) >= Duration::from_millis(200) {
            if matches!(&capture, Mic::Plain(capture) if capture.device_changed()) {
                return Err("Microphone disconnected or format changed; start again".into());
            }
            let samples = shared.samples.load(Ordering::Acquire);
            if samples != last_input.0 {
                last_input = (samples, now);
            } else if now.duration_since(last_input.1) >= Duration::from_secs(3) {
                return Err("No microphone samples. Check System Settings → Sound → Input and microphone permission, then retry.".into());
            }
            check = now;
        }
        if !call
            && ((listening && now.duration_since(last_activity) >= Duration::from_secs(12))
                || now.duration_since(started) >= Duration::from_secs(60))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut drain = capture.finish();
    if shared.signal.load(Ordering::Acquire) != STOP {
        process(&mut drain)?;
        segmenter.finish(&mut publish);
    }
    drain.clear();
    *shared.waveform.lock().expect("waveform") = [0.; 24];
    Ok(())
}

enum Approval {
    Plan(Plan),
    Send,
    Cloud,
    Local,
    Desktop(desktop_call::Action),
}

struct State {
    window: Retained<VoiceWindow>,
    field: Retained<NSTextField>,
    status: Retained<NSTextField>,
    transcript: Retained<NSTextField>,
    indicator: Retained<NSTextField>,
    report: Retained<NSTextField>,
    turn: Turn,
    scope: Scope,
    decoder: Option<Decoder>,
    readiness: Option<mpsc::Receiver<Result<(), String>>>,
    capture: Option<Arc<CaptureState>>,
    onset: u64,
    held: Option<(Plan, Instant, Option<Instant>)>,
    delay: bool,
    local: Option<LocalPlanner>,
    cloud: CloudPlanner,
    cloud_receipt: Option<(Ledger, u64, Unit)>,
    profile: Retained<NSTextField>,
    call_idle: Option<Duration>,
    call: Option<Call<Approval>>,
    voice_turn: Option<u64>,
    speech: Option<Retained<AVSpeechSynthesizer>>,
    voice_io: Option<VoiceIo>,
    desktop_readback: Option<desktop_call::Pending>,
    call_status_item: Option<Retained<NSStatusItem>>,
    speech_until: Option<Instant>,
    speech_tail: Option<Instant>,
}

impl State {
    fn message(&self, message: &str) {
        self.status.setStringValue(&ns(message));
    }

    fn error(&self, message: &str) {
        self.message(message);
        if self.call_idle.is_some() {
            log_error(message);
        }
    }

    fn mic_badge(&self, title: &str) {
        if let Some(mtm) = MainThreadMarker::new()
            && let Some(item) = &self.call_status_item
            && let Some(button) = item.button(mtm)
        {
            button.setTitle(&ns(title));
        }
    }

    fn speak(&mut self, text: &str) {
        if self.call.is_none() || self.audio_changed() {
            return;
        }
        self.silence();
        if self.audio_changed() {
            return;
        }
        if let Some(io) = &mut self.voice_io
            && let Some(speech) = &self.speech
        {
            // SAFETY: The synthesizer and its utterance are used on the main thread.
            let utterance = unsafe { AVSpeechUtterance::speechUtteranceWithString(&ns(text)) };
            io.speak(speech, &utterance);
            return;
        }
        if let (Some(speech), Some(capture)) = (&self.speech, &self.capture) {
            capture.speaking.store(true, Ordering::Release);
            self.speech_until = Some(Instant::now() + Duration::from_millis(300));
            self.speech_tail = None;
            // SAFETY: Owned synthesizer and immutable utterance, accessed on the main thread.
            unsafe {
                speech.speakUtterance(&AVSpeechUtterance::speechUtteranceWithString(&ns(text)));
            }
        }
    }

    fn silence(&mut self) {
        if let Some(io) = &mut self.voice_io {
            io.silence();
        }
        if let Some(speech) = &self.speech {
            // SAFETY: Accessed on the main thread.
            unsafe { speech.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) };
        }
        self.speech_until = None;
        self.speech_tail = None;
        if let Some(capture) = &self.capture {
            capture.speaking.store(false, Ordering::Release);
        }
    }

    fn audio_changed(&self) -> bool {
        self.capture.as_ref().is_some_and(|capture| {
            capture.onset.load(Ordering::Acquire) != self.onset
                || capture.signal.load(Ordering::Acquire) != LIVE
        })
    }

    fn offer(&mut self, proposal: Approval, prompt: &str) {
        if self.audio_changed() {
            return;
        }
        if let Some(call) = &mut self.call {
            call.offer(proposal, Instant::now());
            self.speak(prompt);
        }
    }

    fn stop(&mut self) {
        self.desktop_readback = None;
        self.call = None;
        self.voice_turn = None;
        self.silence();
        if let Some(capture) = &self.capture {
            capture.signal.store(STOP, Ordering::Release);
            if let Some(decoder) = &self.decoder {
                let mut pending = decoder.lock().expect("speech mailbox");
                if pending
                    .as_ref()
                    .is_some_and(|job| Arc::ptr_eq(&job.shared, capture))
                    && let Some(mut job) = pending.take()
                {
                    job.audio.fill(0.);
                }
            }
            if !capture.closed.load(Ordering::Acquire) {
                self.indicator.setStringValue(&ns("MIC stopping"));
            }
        } else {
            self.indicator.setStringValue(&ns("Microphone off"));
        }
        self.voice_io = None;
        self.mic_badge(if self.capture.is_some() {
            "Piplo · Mic stopping"
        } else {
            "Piplo Call"
        });
        self.turn.stop();
        self.cloud.stop();
        self.cloud_receipt = None;
        if let Some(local) = &mut self.local {
            local.stop();
        }
        self.held = None;
        self.transcript.setStringValue(&ns(""));
        self.message("Stopped. No pending command.");
    }

    fn start(&mut self, listening: bool) {
        if self.capture.is_some() {
            return;
        }
        let Some(decoder) = self
            .decoder
            .as_ref()
            .filter(|_| self.readiness.is_none())
            .cloned()
        else {
            self.error(if self.readiness.is_some() {
                "Local dictation is loading. Wait for the ready message and start again."
            } else {
                "Local dictation unavailable. Check the speech settings, or configure the optional Moonshine model."
            });
            return;
        };
        // SAFETY: Use only Apple's static audio media type. The permission callback has no UI references.
        unsafe {
            let Some(audio) = AVMediaTypeAudio else {
                return;
            };
            match AVCaptureDevice::authorizationStatusForMediaType(audio) {
                AVAuthorizationStatus::Authorized => {
                    if self.call.is_some() {
                        log_error("Microphone permission granted.");
                    }
                }
                AVAuthorizationStatus::NotDetermined => {
                    let callback = RcBlock::new(|_| {});
                    AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &callback);
                    self.error(
                        "Microphone permission requested. Allow access, then start the call again.",
                    );
                    return;
                }
                _ => {
                    self.error(
                        "Microphone denied or restricted. Enable access for Piplo or its terminal in System Settings → Privacy & Security → Microphone.",
                    );
                    return;
                }
            }
        }
        let shared = Arc::new(CaptureState::default());
        self.onset = 0;
        self.voice_turn = None;
        self.capture = Some(shared.clone());
        let call = self.call.is_some();
        let voice = if call {
            match VoiceIo::start() {
                Ok((io, drain)) => {
                    self.voice_io = Some(io);
                    Some(drain)
                }
                Err(error) => {
                    eprintln!(
                        "Call: voice processing unavailable, gating microphone during speech: {error}"
                    );
                    None
                }
            }
        } else {
            None
        };
        self.indicator.setStringValue(&ns(if call {
            self.call_indicator()
        } else if listening {
            "MIC ON · Session listening · End in this window"
        } else {
            "MIC ON · Push to talk"
        }));
        self.message("Microphone authorized. Listening locally.");
        if call {
            self.mic_badge("Piplo · Mic on");
        }
        std::thread::spawn(move || capture(shared, decoder, listening, call, voice));
    }

    fn call_indicator(&self) -> &'static str {
        if self.voice_io.is_some() {
            "ON CALL · MIC ON · Barge-in"
        } else {
            "ON CALL · MIC ON · Barge-in unavailable; wait for replies"
        }
    }

    fn toggle_call(&mut self) {
        if self.capture.is_some() {
            self.stop();
            self.message("Call ended.");
        } else if let Some(idle) = self.call_idle {
            self.call
                .get_or_insert_with(|| Call::new(Instant::now(), idle));
            self.start(true);
        }
    }

    fn finish(&mut self) {
        if let Some(shared) = &self.capture {
            let _ =
                shared
                    .signal
                    .compare_exchange(LIVE, FINISH, Ordering::AcqRel, Ordering::Acquire);
        }
    }

    fn submit(&mut self, text: &str, last_voice: Option<Instant>) {
        self.cloud.stop();
        self.cloud_receipt = None;
        if let Some(local) = &mut self.local {
            local.stop();
        }
        if self.call.is_some() {
            let fixture = piplo_speech::parse(text);
            let is_report = matches!(fixture, piplo_speech::Command::Open(_))
                || text
                    .to_ascii_lowercase()
                    .split_whitespace()
                    .any(|word| word.trim_matches(|c: char| !c.is_alphanumeric()) == "report");
            if let Some(intent) = desktop_intent::parse(text)
                && !(is_report && matches!(intent, desktop_intent::Intent::OpenApp(_)))
            {
                eprintln!("Call: intent {}", intent.kind());
                match desktop_call::resolve(intent) {
                    Ok(Resolved::Read(result)) => {
                        self.message(&result);
                        self.speak(&result);
                    }
                    Ok(Resolved::Preview { action, label }) => {
                        let prompt = format!("{label} Please confirm.");
                        self.message(&prompt);
                        self.offer(Approval::Desktop(action), &prompt);
                    }
                    Err(error) => {
                        self.message(error);
                        self.speak(error);
                    }
                }
                return;
            }
            eprintln!("Call: intent {fixture:?}");
        }
        let now = Instant::now();
        match self.turn.submit(text, now) {
            Outcome::Planned(plan) => {
                if self.call.is_some()
                    && let PlanKind::Open(report) = plan.kind
                {
                    let prompt = format!("Open the {report:?} report? Please confirm.");
                    self.message(&prompt);
                    self.offer(Approval::Plan(plan), &prompt);
                    return;
                }
                let due = now
                    + if self.delay {
                        Duration::from_secs(2)
                    } else {
                        Duration::ZERO
                    };
                self.held = Some((plan, due, last_voice));
                self.message(if self.delay {
                    "Resolving (held planner diagnostic)"
                } else {
                    "Resolving report"
                });
            }
            Outcome::Stopped => {
                self.stop();
                if let Some(at) = last_voice {
                    println!("voice_cancel_recognition_ns={}", at.elapsed().as_nanos());
                }
            }
            Outcome::Choose => {
                self.held = None;
                if self.cloud.profile() != Profile::Offline && LocalPlanner::accepts(text) {
                    let preview = self.cloud.preview(text, self.scope);
                    self.message(&preview);
                    if self.cloud.awaiting_send() {
                        let destination = self.cloud.indicator();
                        self.offer(Approval::Send, &format!("{destination}. Send this request and the report titles? Please confirm."));
                    }
                    return;
                }
                if let Some(local) = &mut self.local
                    && LocalPlanner::accepts(text)
                {
                    let message = local.submit(text, self.scope);
                    self.message(message);
                    return;
                }
                self.message(
                    "Which report: December or November? Say 'open December' or 'open November'.",
                );
                self.speak("Which report, December or November?");
            }
            _ => {
                self.message("No clear command. Try 'open December' or 'show me November'.");
                self.speak("Please name the report.");
            }
        }
    }

    fn committed(&mut self, id: u64, text: &str, at: Option<Instant>) {
        if self.call.is_some() && at.is_some() {
            eprintln!("Call: heard {text:?}");
        }
        let now = Instant::now();
        match self.call.as_mut().map(|call| call.reply(id, text, now)) {
            Some(Reply::Ignore) => {}
            Some(Reply::Reject) => {
                self.turn.stop();
                self.cloud.stop();
                if let Some(local) = &mut self.local {
                    local.stop();
                }
                self.message("Proposal rejected.");
                self.speak("Cancelled.");
            }
            Some(Reply::Approve(approval)) => {
                if (!self.window.isKeyWindow() && !matches!(approval, Approval::Desktop(_)))
                    || self.audio_changed()
                {
                    self.stop();
                    return;
                }
                match approval {
                    Approval::Desktop(action) => {
                        eprintln!("Call: intent approve desktop action");
                        match action.dispatch(|| self.call.is_some() && !self.audio_changed()) {
                            Ok(Dispatched::AwaitingReadback(pending)) => {
                                self.desktop_readback = Some(pending);
                                self.message("Checking the result…");
                            }
                            Ok(Dispatched::Verified(status)) | Err(status) => {
                                self.message(status);
                                self.speak(status);
                            }
                        }
                    }
                    Approval::Plan(plan) => self.held = Some((plan, now, at)),
                    Approval::Send => {
                        let status = self.cloud.send();
                        self.message(status);
                        self.speak(status);
                    }
                    Approval::Cloud | Approval::Local => {
                        let command = match approval {
                            Approval::Cloud => self
                                .cloud
                                .approve(self.scope)
                                .map(|(text, ledger, day, unit)| (text, Some((ledger, day, unit)))),
                            Approval::Local => self
                                .local
                                .as_mut()
                                .and_then(|local| local.approve(self.scope))
                                .map(|text| (text, None)),
                            _ => unreachable!(),
                        };
                        if let Some((text, receipt)) = command {
                            if let Outcome::Planned(plan) = self.turn.submit(text, now) {
                                self.held = Some((plan, now, at));
                                self.cloud_receipt = receipt;
                            }
                        } else {
                            self.message("No fresh proposal to approve.");
                            self.speak("That proposal expired.");
                        }
                    }
                }
            }
            Some(Reply::Request) => {
                self.turn.interrupt();
                self.submit(text, at);
            }
            None => self.submit(text, at),
        }
    }

    fn tick(&mut self) {
        if self.voice_io.as_ref().is_some_and(|io| !io.healthy()) {
            self.stop();
            self.message("Voice processing disconnected or changed. Start a new call.");
        }
        if self
            .call
            .as_ref()
            .is_some_and(|call| call.expired(Instant::now()))
        {
            self.stop();
            self.message("Call ended after inactivity.");
        }
        let now = Instant::now();
        if self.speech_until.is_some_and(|until| now >= until) {
            // SAFETY: This synthesizer is owned by the main-thread controller.
            if self
                .speech
                .as_ref()
                .is_some_and(|speech| unsafe { speech.isSpeaking() })
            {
                self.speech_tail = None;
            } else {
                self.speech_tail
                    .get_or_insert(now + Duration::from_millis(200));
            }
        }
        if self.speech_tail.is_some_and(|until| now >= until) {
            self.silence();
        }
        if let Some(readiness) = &self.readiness {
            match readiness.try_recv() {
                Ok(Ok(())) => {
                    self.readiness = None;
                    self.message(if self.call_idle.is_some() {
                        "Local dictation ready. Start a call with Command-Shift-K."
                    } else {
                        "Local Moonshine ready. Hold to talk or type."
                    });
                }
                Ok(Err(error)) => {
                    self.readiness = None;
                    self.decoder = None;
                    self.error(&format!("Local dictation could not start: {error}"));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.readiness = None;
                    self.decoder = None;
                    self.error("Local dictation worker exited before loading.");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(shared) = self.capture.clone() {
            let lexical = shared.lexical_stop.lock().expect("stop event").take();
            if let Some(at) = lexical {
                self.stop();
                println!(
                    "voice_lexical_cancel_recognition_ns={}",
                    at.elapsed().as_nanos()
                );
            }
            let onset = shared.onset.load(Ordering::Acquire);
            if shared.signal.load(Ordering::Acquire) != STOP {
                handle_onset(self.onset, onset, |effect| match effect {
                    OnsetEffect::Silence => self.silence(),
                    OnsetEffect::BeginTurn(id) => self.begin_turn(id),
                });
            }
            if let Some(error) = shared.error.lock().expect("capture error").take() {
                self.stop();
                self.error(&error);
            } else {
                if shared.closed.load(Ordering::Acquire) {
                    self.indicator.setStringValue(&ns("Microphone off"));
                } else if shared.signal.load(Ordering::Acquire) != STOP {
                    let values = *shared.waveform.lock().expect("waveform");
                    let glyphs = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
                    let wave: String = values
                        .into_iter()
                        .map(|x| glyphs[(x * 8.).ceil() as usize])
                        .collect();
                    let mode = if self.call.is_some() {
                        self.call_indicator()
                    } else {
                        "MIC ON"
                    };
                    let rms = f32::from_bits(shared.rms.load(Ordering::Acquire));
                    let db = 20. * rms.max(0.0001).log10();
                    self.indicator
                        .setStringValue(&ns(&format!("{mode}  {wave}  {db:.0} dBFS")));
                }
                if let Some((id, text)) = shared.partial.lock().expect("partial reply").take()
                    && id == onset
                    && shared.signal.load(Ordering::Acquire) != STOP
                    && !text.trim().is_empty()
                {
                    let _ = self.turn.partial(&text);
                    self.transcript
                        .setStringValue(&ns(&format!("Partial: {text}")));
                }
                if let Some((id, at, text)) =
                    shared.committed.lock().expect("committed reply").take()
                    && id == onset
                    && id == shared.onset.load(Ordering::Acquire)
                    && shared.signal.load(Ordering::Acquire) != STOP
                    && !text.trim().is_empty()
                {
                    self.transcript
                        .setStringValue(&ns(&format!("Heard: {text}")));
                    if self.call.is_none() {
                        self.committed(id, &text, Some(at));
                    } else if let Some(turn) = self.voice_turn.take() {
                        self.committed(turn, &text, Some(at));
                    }
                }
            }
            if shared.closed.load(Ordering::Acquire) && Arc::strong_count(&shared) == 2 {
                self.capture = None;
                self.mic_badge("Piplo Call");
            }
        }
        if self.call.is_some() && self.audio_changed() {
            return;
        }
        if let Some(result) = self
            .desktop_readback
            .as_ref()
            .and_then(|pending| pending.result())
            .map(str::to_owned)
        {
            self.desktop_readback = None;
            self.message(&result);
            self.speak(&result);
        }
        if !self.audio_changed()
            && let Some(io) = &mut self.voice_io
            && let Err(error) = io.pump()
        {
            self.silence();
            self.message(error);
        }
        if let Some(local) = &mut self.local
            && let Some(status) = local.tick(self.scope)
        {
            let proposal = local.awaiting_approval();
            self.message(&status);
            if proposal {
                let prompt = status.trim_end_matches(" · click Approve");
                self.offer(Approval::Local, &format!("{prompt}. Please confirm."));
            } else {
                self.speak("No local proposal.");
            }
        }
        if let Some(status) = self.cloud.tick(self.scope) {
            self.message(&status);
            if self.cloud.awaiting_approval() {
                let prompt = status.trim_end_matches(" · click Approve");
                self.offer(Approval::Cloud, &format!("{prompt}. Please confirm."));
            } else {
                self.speak("No provider proposal.");
            }
        }
        let now = Instant::now();
        if let Some((plan, due, last_voice)) = self.held
            && now >= due
        {
            if self.capture.as_ref().is_some_and(|shared| {
                shared.onset.load(Ordering::Acquire) != self.onset
                    || shared.signal.load(Ordering::Acquire) == STOP
            }) {
                return;
            }
            self.held = None;
            if !self.window.isKeyWindow() {
                self.turn.interrupt();
                return;
            }
            let outcome = self.turn.dispatch(plan, self.scope, now);
            match outcome {
                Outcome::Opened {
                    current,
                    previously_opened,
                } => self.report.setStringValue(&ns(&match previously_opened {
                    Some(previous) if previous != current => {
                        format!("Previously opened {previous:?}; now open: {current:?} report")
                    }
                    _ => format!("Open: {current:?} report"),
                })),
                Outcome::Shown(report) => self
                    .report
                    .setStringValue(&ns(&format!("Found: {report:?} report"))),
                Outcome::Scrolled(down) => self.report.setStringValue(&ns(if down {
                    "Report list: bottom"
                } else {
                    "Report list: top"
                })),
                _ => return,
            }
            self.message("Fixture result observed");
            self.speak(match outcome {
                Outcome::Opened { .. } => "Report opened.",
                Outcome::Shown(_) => "Report found.",
                _ => "Done.",
            });
            if let Some((ledger, day, unit)) = self.cloud_receipt.take() {
                let _ = std::thread::Builder::new().spawn(move || {
                    if ledger.verified(day, unit).is_err() {
                        eprintln!("Could not record verified provider completion.");
                    }
                });
            }
            if let Some(at) = last_voice {
                println!(
                    "voice_last_voiced_to_dispatch_ns={}",
                    at.elapsed().as_nanos()
                );
            }
        }
    }

    fn begin_turn(&mut self, id: u64) {
        self.onset = id;
        let input = self
            .call
            .as_mut()
            .map(|call| call.begin_input(Instant::now()));
        self.voice_turn = input.map(|(id, _)| id);
        self.interrupt_turn(input.is_some_and(|(_, keep)| keep));
    }

    fn submit_typed(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if self.call_idle.is_none() {
            self.submit(text, None);
            return;
        }
        if text.trim().eq_ignore_ascii_case("stop") {
            self.stop();
            return;
        }
        if self.audio_changed() {
            self.message("Microphone turn changed. Submit again or press Stop.");
            return;
        }
        let now = Instant::now();
        let idle = self.call_idle.expect("Call mode");
        let call = self.call.get_or_insert_with(|| Call::new(now, idle));
        let (id, keep) = call.begin_input(now);
        self.voice_turn = None;
        self.silence();
        self.interrupt_turn(keep);
        self.committed(id, text, None);
    }

    fn interrupt_turn(&mut self, keep_approval: bool) {
        self.desktop_readback = None;
        self.cloud_receipt = None;
        self.held = None;
        if !keep_approval {
            self.turn.interrupt();
            self.cloud.stop();
            if let Some(local) = &mut self.local {
                local.stop();
            }
            self.message("Speech detected; pending dispatch paused.");
        }
    }
}

define_class!(
    // SAFETY: This window class is used and mutated only on the AppKit main thread.
    #[unsafe(super(NSWindow, objc2_app_kit::NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploVoiceWindow"]
    #[ivars = RefCell<Option<Weak<Controller>>>]
    struct VoiceWindow;
    impl VoiceWindow {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if event.r#type() == NSEventType::KeyDown
                && let Some(owner) = self.ivars().borrow().as_ref().and_then(Weak::load)
            {
                let mut state = owner.ivars().borrow_mut();
                if event.keyCode() == 53 { state.stop(); return; }
                if state.call.is_none() && (state.held.is_some() || state.capture.is_some()) { state.stop(); }
            }
            // SAFETY: Forward the event to its original window class.
            unsafe { msg_send![super(self), sendEvent: event] }
        }
    }
);

define_class!(
    // SAFETY: This control uses ordinary AppKit mouse tracking on the main thread.
    #[unsafe(super(NSButton, NSControl, NSView, objc2_app_kit::NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploHoldToTalk"]
    #[ivars = Weak<Controller>]
    struct HoldButton;
    impl HoldButton {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let Some(owner) = self.ivars().load() else { return };
            owner.ivars().borrow_mut().start(false);
            // SAFETY: NSButton performs native tracking until release.
            unsafe { msg_send![super(self), mouseDown: event] }
            owner.ivars().borrow_mut().finish();
        }
    }
);

define_class!(
    // SAFETY: All selectors run on the AppKit main thread and match their registered senders.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploVoiceController"]
    #[ivars = RefCell<State>]
    struct Controller;
    impl Controller {
        #[unsafe(method(tick:))]
        fn tick(&self, _: &NSTimer) { self.ivars().borrow_mut().tick(); }
        #[unsafe(method(listen:))]
        fn listen(&self, _: &AnyObject) { self.ivars().borrow_mut().start(true); }
        #[unsafe(method(toggleCall:))]
        fn toggle_call(&self, _: &AnyObject) { self.ivars().borrow_mut().toggle_call(); }
        #[unsafe(method(end:))]
        fn end(&self, _: &AnyObject) { self.ivars().borrow_mut().finish(); }
        #[unsafe(method(stop:))]
        fn stop(&self, _: &AnyObject) { self.ivars().borrow_mut().stop(); }
        #[unsafe(method(offline:))]
        fn offline(&self, _: &AnyObject) {
            self.change_profile(Profile::Offline);
        }
        #[unsafe(method(hybrid:))]
        fn hybrid(&self, _: &AnyObject) {
            self.change_profile(Profile::Hybrid);
        }
        #[unsafe(method(cloud:))]
        fn cloud(&self, _: &AnyObject) {
            self.change_profile(Profile::Cloud);
        }
        #[unsafe(method(sendPreview:))]
        fn send_preview(&self, _: &AnyObject) {
            let mut s = self.ivars().borrow_mut();
            if s.call.is_some() { return; }
            if s.window.isKeyWindow() && !s.capture.as_ref().is_some_and(|capture| {
                capture.onset.load(Ordering::Acquire) != s.onset || capture.signal.load(Ordering::Acquire) == STOP
            }) {
                let message = s.cloud.send();
                s.message(message);
            } else {
                s.stop();
            }
        }
        #[unsafe(method(approveLocal:))]
        fn approve_local(&self, _: &AnyObject) {
            let mut s = self.ivars().borrow_mut();
            if s.call.is_some() { return; }
            if !s.window.isKeyWindow() || s.capture.as_ref().is_some_and(|capture| {
                capture.onset.load(Ordering::Acquire) != s.onset || capture.signal.load(Ordering::Acquire) == STOP
            }) {
                s.stop();
                return;
            }
            let scope = s.scope;
            if let Some((command, ledger, day, unit)) = s.cloud.approve(scope) {
                s.submit(command, None);
                s.cloud_receipt = Some((ledger, day, unit));
            } else if let Some(command) = s.local.as_mut().and_then(|local| local.approve(scope)) {
                s.submit(command, None);
            } else {
                s.message("No fresh proposal to approve.");
            }
        }
        #[unsafe(method(sleep:))]
        fn sleep(&self, _: &NSNotification) { self.ivars().borrow_mut().stop(); }
        #[unsafe(method(resignKey:))]
        fn resign_key(&self, _: &NSNotification) {
            let mut state = self.ivars().borrow_mut();
            if state.call.is_none() { state.stop(); }
        }
        #[unsafe(method(typed:))]
        fn typed(&self, _: &AnyObject) {
            let mut s = self.ivars().borrow_mut();
            let text = s.field.stringValue().to_string();
            s.field.setStringValue(&ns(""));
            s.submit_typed(&text);
        }
        #[unsafe(method(delay:))]
        fn delay(&self, _: &AnyObject) {
            let mut s = self.ivars().borrow_mut();
            s.delay = !s.delay;
            s.message(if s.delay { "Planner diagnostic holds commands for 2 seconds" } else { "Planner diagnostic off" });
        }
        #[unsafe(method(quit:))]
        fn quit(&self, _: &AnyObject) { NSApplication::sharedApplication(self.mtm()).stop(None); }
    }
);

impl Controller {
    fn change_profile(&self, profile: Profile) {
        let mut state = self.ivars().borrow_mut();
        state.stop();
        let scope = state.scope;
        state.cloud.set_profile(profile, scope);
        state.profile.setStringValue(&ns(&state.cloud.indicator()));
    }
}

pub(crate) fn run_voice_fixture(model_root: Option<PathBuf>, call_idle: Option<Duration>) -> u8 {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("Piplo voice fixture must run on the main thread.");
        return 1;
    };
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        if !app.setActivationPolicy(NSApplicationActivationPolicy::Regular) {
            eprintln!(
                "Piplo voice fixture could not activate AppKit. Launch from Terminal in a logged-in macOS desktop session."
            );
            return 1;
        }
        let frame = rect(520., 370.);
        // SAFETY: Construct the main-thread window subclass with its initialized ivar.
        let window: Retained<VoiceWindow> = unsafe {
            msg_send![super(VoiceWindow::alloc(mtm).set_ivars(RefCell::new(None))),
            initWithContentRect: frame, styleMask: NSWindowStyleMask::Titled,
            backing: NSBackingStoreType::Buffered, defer: false]
        };
        window.setTitle(&ns(if call_idle.is_some() {
            "Piplo · Call"
        } else if model_root.is_some() {
            "Piplo · Local model opt-in · Voice and text"
        } else {
            "Piplo · Deterministic voice and text"
        }));
        let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
        window.setContentView(Some(&root));
        let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), at(15., 211., 490., 25.));
        field.setPlaceholderString(Some(&ns(if call_idle.is_some() {
            "Open Safari · type Yes to confirm"
        } else {
            "Open the December report"
        })));
        root.addSubview(&field);
        let label = |text: &str, y| {
            let view = NSTextField::labelWithString(&ns(text), mtm);
            view.setFrame(at(15., y, 490., 24.));
            root.addSubview(&view);
            view
        };
        let indicator = label("Microphone off", 174.);
        let transcript = label("", 145.);
        let status = label(
            if call_idle.is_some() {
                "Type a command, or start the microphone for voice."
            } else {
                "Type a command; set PIPLO_MOONSHINE_DIR for voice."
            },
            116.,
        );
        status.setFrame(at(15., 116., 490., 76.));
        status.setMaximumNumberOfLines(4);
        let profile = label("Offline · destination: none", 335.);
        indicator.setFrame(at(15., 235., 490., 24.));
        transcript.setFrame(at(15., 207., 490., 24.));
        field.setFrame(at(15., 270., 411., 25.));
        let report = label("No report opened", 87.);
        window.center();
        window.makeKeyAndOrderFront(None);
        app.activate();
        let (pid, process_started) = super::fixture_process_identity();
        let id = u32::try_from(window.windowNumber()).unwrap_or_default();
        if id == 0 {
            eprintln!(
                "Piplo voice fixture did not get a WindowServer window ID. Launch from a logged-in macOS desktop session."
            );
            return 1;
        }
        let scope = Scope {
            window: Window {
                pid,
                process_started,
                id,
            },
            generation: 1,
        };
        let moonshine = std::env::var_os("PIPLO_MOONSHINE_DIR").map(PathBuf::from);
        let (decoder, readiness) = if call_idle.is_some() || moonshine.is_some() {
            let (decoder, readiness) = decode(call_idle.is_some(), moonshine);
            (Some(decoder), Some(readiness))
        } else {
            (None, None)
        };
        let state = State {
            window: window.clone(),
            field: field.clone(),
            status,
            transcript,
            indicator,
            report,
            turn: Turn::new(scope),
            scope,
            decoder,
            readiness,
            capture: None,
            onset: 0,
            held: None,
            delay: false,
            local: model_root
                .map(|root| LocalPlanner::new(root, NSProcessInfo::processInfo().physicalMemory())),
            cloud: CloudPlanner::default(),
            cloud_receipt: None,
            profile,
            call_idle,
            call: None,
            voice_turn: None,
            // SAFETY: Create, use, and release the synthesizer on the main thread.
            speech: call_idle.map(|_| unsafe { AVSpeechSynthesizer::new() }),
            voice_io: None,
            desktop_readback: None,
            call_status_item: call_idle.map(|_| {
                NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength)
            }),
            speech_until: None,
            speech_tail: None,
        };
        // SAFETY: Bind live main-thread controls to this controller for the duration of app.run().
        let owner: Retained<Controller> = unsafe {
            msg_send![
                super(Controller::alloc(mtm).set_ivars(RefCell::new(state))),
                init
            ]
        };
        *window.ivars().borrow_mut() = Some(Weak::new(&owner));
        let notifications = NSWorkspace::sharedWorkspace().notificationCenter();
        let window_notifications = objc2_foundation::NSNotificationCenter::defaultCenter();
        let timer = unsafe {
            let hold: Retained<HoldButton> = msg_send![super(HoldButton::alloc(mtm).set_ivars(Weak::new(&owner))),
                initWithFrame: at(12., 44., 115., 32.)];
            hold.setTitle(&ns("Hold to talk"));
            if call_idle.is_none() {
                root.addSubview(&hold);
            }
            if call_idle.is_some() {
                let menu = NSMenu::new(mtm);
                let commands = NSMenu::new(mtm);
                let entry = NSMenuItem::new(mtm);
                entry.setTitle(&ns("Call"));
                entry.setSubmenu(Some(&commands));
                let toggle = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &ns("Start / End Call"),
                    Some(sel!(toggleCall:)),
                    &ns("k"),
                );
                toggle.setKeyEquivalentModifierMask(
                    NSEventModifierFlags::Command | NSEventModifierFlags::Shift,
                );
                toggle.setTarget(Some(&owner));
                commands.addItem(&toggle);
                menu.addItem(&entry);
                app.setMainMenu(Some(&menu));
                let status_menu = NSMenu::new(mtm);
                for (title, action) in [
                    ("Start / End Call", sel!(toggleCall:)),
                    ("Stop", sel!(stop:)),
                ] {
                    let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &ns(title),
                        Some(action),
                        &ns(""),
                    );
                    item.setTarget(Some(&owner));
                    status_menu.addItem(&item);
                }
                let state = owner.ivars().borrow();
                if let Some(item) = &state.call_status_item {
                    item.setMenu(Some(&status_menu));
                }
                state.mic_badge("Piplo Call");
            }
            for (title, pos, action) in [
                ("Send", at(429., 266., 78., 32.), sel!(typed:)),
                ("Session mic", at(134., 44., 115., 32.), sel!(listen:)),
                ("End mic", at(256., 44., 115., 32.), sel!(end:)),
                ("Stop / Esc", at(378., 44., 115., 32.), sel!(stop:)),
                ("Hold planner", at(134., 8., 115., 32.), sel!(delay:)),
                ("Quit", at(378., 8., 115., 32.), sel!(quit:)),
                ("Approve", at(256., 8., 115., 32.), sel!(approveLocal:)),
                ("Offline", at(12., 300., 115., 28.), sel!(offline:)),
                ("Hybrid (Jev)", at(134., 300., 115., 28.), sel!(hybrid:)),
                ("Cloud (OpenAI)", at(256., 300., 115., 28.), sel!(cloud:)),
                (
                    "Send preview",
                    at(378., 300., 115., 28.),
                    sel!(sendPreview:),
                ),
            ] {
                let (title, action) = if call_idle.is_some() {
                    match title {
                        "Session mic" => ("Start / End Call", sel!(toggleCall:)),
                        "End mic" | "Hold planner" | "Approve" | "Send preview" => continue,
                        _ => (title, action),
                    }
                } else {
                    (title, action)
                };
                let button = NSButton::initWithFrame(NSButton::alloc(mtm), pos);
                button.setTitle(&ns(title));
                button.setTarget(Some(&owner));
                button.setAction(Some(action));
                root.addSubview(&button);
            }
            field.setTarget(Some(&owner));
            field.setAction(Some(sel!(typed:)));
            notifications.addObserver_selector_name_object(
                &owner,
                sel!(sleep:),
                Some(NSWorkspaceWillSleepNotification),
                None,
            );
            window_notifications.addObserver_selector_name_object(
                &owner,
                sel!(resignKey:),
                Some(NSWindowDidResignKeyNotification),
                Some(&window),
            );
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                0.015,
                &owner,
                sel!(tick:),
                None,
                true,
            );
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };
        app.run();
        timer.invalidate();
        // SAFETY: Remove the observer while its controller is still retained.
        unsafe {
            notifications.removeObserver(&owner);
            window_notifications.removeObserver(&owner);
        }
        owner.ivars().borrow_mut().stop();
        if let Some(item) = owner.ivars().borrow_mut().call_status_item.take() {
            NSStatusBar::systemStatusBar().removeStatusItem(&item);
        }
        window.orderOut(None);
        0
    })
}

pub(crate) fn mic_check(seconds: u64) -> Result<(), String> {
    let dir = std::env::var_os("PIPLO_MOONSHINE_DIR").map(PathBuf::from);
    let (decoder, ready) = decode(true, dir);
    ready
        .recv()
        .map_err(|_| "Local dictation worker exited.")??;
    // SAFETY: The media type is an Apple constant; the asynchronous block owns its sender.
    unsafe {
        let audio = AVMediaTypeAudio.ok_or("macOS audio media type unavailable.")?;
        match AVCaptureDevice::authorizationStatusForMediaType(audio) {
            AVAuthorizationStatus::Authorized => {}
            AVAuthorizationStatus::NotDetermined => {
                println!("Microphone permission requested; allow access in the macOS prompt.");
                let (tx, rx) = mpsc::sync_channel(1);
                let callback = RcBlock::new(move |granted| {
                    let _ = tx.try_send(granted);
                });
                AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &callback);
                if !rx
                    .recv_timeout(Duration::from_secs(30))
                    .map_err(
                        |_| "Microphone prompt timed out. Check Privacy & Security → Microphone.",
                    )?
                    .as_bool()
                {
                    return Err("Microphone permission denied.".into());
                }
            }
            _ => {
                return Err(
                    "Microphone denied or restricted. Check Privacy & Security → Microphone."
                        .into(),
                );
            }
        }
    }
    let (io, drain) = match VoiceIo::start() {
        Ok((io, drain)) => (Some(io), Some(drain)),
        Err(error) => {
            eprintln!("Mic check: voice processing unavailable: {error}; using ordinary input.");
            (None, None)
        }
    };
    println!(
        "Microphone authorized. Input: {}. Speak now for {seconds} seconds.",
        if io.is_some() {
            "voice processing"
        } else {
            "ordinary capture"
        }
    );
    let shared = Arc::new(CaptureState {
        diagnostic: true,
        ..Default::default()
    });
    let input = Arc::clone(&shared);
    let jobs = Arc::clone(&decoder);
    let worker = std::thread::spawn(move || capture(input, jobs, true, true, drain));
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut next = Instant::now();
    while Instant::now() < deadline && !shared.closed.load(Ordering::Acquire) {
        if io.as_ref().is_some_and(|io| !io.healthy()) {
            shared.signal.store(STOP, Ordering::Release);
            let _ = worker.join();
            return Err("Voice processing disconnected or changed.".into());
        }
        if Instant::now() >= next {
            let rms = f32::from_bits(shared.rms.load(Ordering::Acquire));
            let samples = shared.samples.load(Ordering::Acquire);
            println!(
                "RMS {rms:.5} ({:.1} dBFS); samples={samples}",
                20. * rms.max(0.0001).log10()
            );
            next = Instant::now() + Duration::from_millis(250);
        }
        if let Some((_, _, text)) = shared.committed.lock().expect("committed reply").take() {
            println!("Heard: {text:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = shared
        .signal
        .compare_exchange(LIVE, FINISH, Ordering::AcqRel, Ordering::Acquire);
    worker.join().map_err(|_| "Microphone worker panicked.")?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Arc::strong_count(&shared) > 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some((_, _, text)) = shared.committed.lock().expect("committed reply").take() {
        println!("Heard: {text:?}");
    }
    if let Some(error) = shared.error.lock().expect("capture error").take() {
        return Err(error);
    }
    Ok(())
}

fn ns(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

fn log_error(message: &str) {
    eprintln!("Call: {message}");
}
fn rect(w: f64, h: f64) -> NSRect {
    at(0., 0., w, h)
}
fn at(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
