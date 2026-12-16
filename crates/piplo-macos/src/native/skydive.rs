use super::{
    ax,
    desktop_call::{self, Action, Dispatched, Pending, Resolved},
    skydive_input::{Frame as InputFrame, Prepared},
    skydive_screen::{Frame as ScreenFrame, Point, Screen},
    voice_io::VoiceIo,
};
use crate::desktop_intent;
use crate::skydive_policy::{DisplayBounds, sensitive};
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSButton, NSEvent, NSEventType, NSFloatingWindowLevel,
    NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{AVSpeechSynthesizer, AVSpeechUtterance};
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::{
    NSError, NSHTTPURLResponse, NSMutableURLRequest, NSPoint, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer, NSURL, NSURLRequest, NSURLSession,
    NSURLSessionConfiguration, NSURLSessionDelegate, NSURLSessionTask, NSURLSessionTaskDelegate,
    NSURLSessionWebSocketMessage, NSURLSessionWebSocketTask,
};
use piplo_audio::{Drain, Resampler, Waveform};
use piplo_providers::{
    OpenAiCredential, grounding,
    ledger::{Ledger, Rate, Reservation, Unit, Usage},
    realtime::{self, Approval, Event, Tool},
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "skydive_selftest.rs"]
mod selftest;
pub(super) use selftest::run as run_selftest;

const FRAME: usize = realtime::AUDIO_FRAME;
const REPLY_HOLD: u64 = 10_000_000;
const MIC_HOLD: u64 = 30_000_000;
const GROUND_HOLD: u64 = 12_000_000;
const INPUT_SENT: &str = "Sent desktop input. The resulting effect is not verified.";
const MIC_LEASE: Duration = Duration::from_secs(300);
const PLAYBACK_LEAD: Duration = Duration::from_millis(40);
const BUDGET_PAUSED: &str =
    "Cloud spending paused. You can leave this call open or continue offline in Call mode.";
const READY: &str = "Microphone off";
const DISCLOSURE: &str = "A call sends audio and, if permitted, your current display to OpenAI.";

thread_local! {
    static PANEL: RefCell<Option<Retained<Panel>>> = const { RefCell::new(None) };
}

struct Socket {
    request: Retained<NSMutableURLRequest>,
    credential: OpenAiCredential,
    session: Retained<NSURLSession>,
    task: Retained<NSURLSessionWebSocketTask>,
    events: Receiver<Event>,
    incoming: SyncSender<Event>,
    failed: Arc<AtomicBool>,
    sends: Arc<AtomicUsize>,
    audio_backpressure: bool,
    onsets: Arc<AtomicUsize>,
}

define_class!(
    // SAFETY: The delegate is stateless and only rejects redirects.
    #[unsafe(super(NSObject))]
    #[name = "PiploRealtimeConnectionDelegate"]
    struct ConnectionDelegate;

    unsafe impl NSObjectProtocol for ConnectionDelegate {}
    unsafe impl NSURLSessionDelegate for ConnectionDelegate {}
    unsafe impl NSURLSessionTaskDelegate for ConnectionDelegate {
        #[unsafe(method(URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:))]
        unsafe fn reject_redirect(
            &self,
            _: &NSURLSession,
            _: &NSURLSessionTask,
            _: &NSHTTPURLResponse,
            _: &NSURLRequest,
            completion: &DynBlock<dyn Fn(*mut NSURLRequest)>,
        ) {
            completion.call((std::ptr::null_mut(),));
        }
    }
);

fn load_credential() -> Result<OpenAiCredential, &'static str> {
    let started = Instant::now();
    let credential = OpenAiCredential::load().map_err(|status| {
        let reason = match status {
            -25300 => "OpenAI Keychain item not found.",
            -128 | -25293 => "OpenAI Keychain access cancelled or denied.",
            -25308 => {
                "OpenAI Keychain interaction not allowed. Unlock the login keychain and retry."
            }
            _ => "Could not read the OpenAI Keychain item.",
        };
        eprintln!("Skydive: {reason} OSStatus={status}");
        reason
    })?;
    eprintln!(
        "Skydive: session Keychain {} ms",
        started.elapsed().as_millis()
    );
    Ok(credential)
}

impl Socket {
    fn connect() -> Result<Self, &'static str> {
        let url = NSURL::URLWithString(&ns_string(realtime::ENDPOINT))
            .ok_or("Invalid Realtime endpoint.")?;
        let request = NSMutableURLRequest::requestWithURL(&url);
        let credential = load_credential()?;
        let auth = credential
            .authorization()
            .map_err(|_| "Invalid OpenAI credential.")?;
        let auth = ns_string(&auth);
        request.setValue_forHTTPHeaderField(Some(&auth), &ns_string("Authorization"));
        Ok(Self::open(request, credential))
    }

    fn open(request: Retained<NSMutableURLRequest>, credential: OpenAiCredential) -> Self {
        let config = NSURLSessionConfiguration::ephemeralSessionConfiguration();
        // SAFETY: This stateless delegate has no thread affinity and uses Foundation's default queue.
        let session = unsafe {
            let delegate: Retained<ConnectionDelegate> =
                msg_send![super(ConnectionDelegate::alloc().set_ivars(())), init];
            NSURLSession::sessionWithConfiguration_delegate_delegateQueue(
                &config,
                Some(ProtocolObject::from_ref(&*delegate)),
                None,
            )
        };
        let task = session.webSocketTaskWithRequest(&request);
        task.setMaximumMessageSize(realtime::MAX_SERVER_MESSAGE as isize);
        let (incoming, events) = mpsc::sync_channel(1);
        let socket = Self {
            session,
            request,
            credential,
            task,
            incoming,
            events,
            failed: Default::default(),
            sends: Default::default(),
            audio_backpressure: false,
            onsets: Default::default(),
        };
        socket.task.resume();
        socket.receive();
        socket.send(&realtime::configure());
        socket
    }

    fn receive(&self) {
        let incoming = self.incoming.clone();
        let onsets = self.onsets.clone();
        let callback = RcBlock::new(
            move |message: *mut NSURLSessionWebSocketMessage, error: *mut NSError| {
                // SAFETY: Foundation keeps the callback message alive for this invocation.
                let event = if error.is_null() {
                    unsafe { message.as_ref() }
                        .and_then(NSURLSessionWebSocketMessage::string)
                        .map_or(
                            Event::Malformed("expected a text WebSocket message"),
                            |message| realtime::event(&message.to_string()),
                        )
                } else {
                    // SAFETY: Foundation supplies this error for the duration of the callback.
                    log_io_error("receive", unsafe { &*error });
                    Event::Failed
                };
                if matches!(event, Event::SpeechStarted(_)) {
                    onsets.fetch_add(1, Ordering::AcqRel);
                }
                let _ = incoming.try_send(event);
            },
        );
        // SAFETY: Only a thread-safe, bounded sender is captured by the block.
        unsafe { self.task.receiveMessageWithCompletionHandler(&callback) };
    }

    fn send(&self, event: &str) {
        if self.failed.load(Ordering::Acquire) {
            return;
        }
        if self.sends.load(Ordering::Acquire) >= 32 {
            eprintln!("Skydive: local WebSocket control send backlog exhausted");
            self.failed.store(true, Ordering::Release);
            return;
        }
        self.sends.fetch_add(1, Ordering::AcqRel);
        let message = NSURLSessionWebSocketMessage::initWithString(
            NSURLSessionWebSocketMessage::alloc(),
            &ns_string(event),
        );
        let failed = self.failed.clone();
        let sends = self.sends.clone();
        let callback = RcBlock::new(move |error: *mut NSError| {
            if !error.is_null() {
                // SAFETY: Foundation supplies this error for the duration of the callback.
                log_io_error("send", unsafe { &*error });
                failed.store(true, Ordering::Release);
            }
            sends.fetch_sub(1, Ordering::AcqRel);
        });
        // SAFETY: The only block capture is an atomic failure flag.
        unsafe { self.task.sendMessage_completionHandler(&message, &callback) };
    }

    fn send_audio(&mut self, samples: &[i16]) {
        if self.sends.load(Ordering::Acquire) < 8 {
            self.audio_backpressure = false;
            self.send(&realtime::append(samples));
        } else if !std::mem::replace(&mut self.audio_backpressure, true) {
            eprintln!("Skydive: WebSocket send backpressure; dropping microphone frames");
        }
    }

    fn redact(&self, value: &str) -> String {
        self.request
            .valueForHTTPHeaderField(&ns_string("Authorization"))
            .and_then(|header| {
                header
                    .to_string()
                    .strip_prefix("Bearer ")
                    .map(str::to_owned)
            })
            .filter(|key| !key.is_empty())
            .map_or_else(|| value.to_owned(), |key| value.replace(&key, "[REDACTED]"))
    }

    fn log_server_error(&self, error: &realtime::ServerError) {
        eprintln!(
            "Skydive: server {}: type={:?} code={:?} message={:?} reason={:?}",
            error.event,
            self.redact(&error.kind),
            self.redact(&error.code),
            self.redact(&error.message),
            error.reason.as_deref().map(|reason| self.redact(reason))
        );
    }

    fn log_close(&self) {
        let reason = self
            .task
            .closeReason()
            .map(|data| self.redact(&String::from_utf8_lossy(&data.to_vec())));
        eprintln!(
            "Skydive: WebSocket close code={} reason={reason:?}",
            self.task.closeCode().0
        );
    }

    fn poll(&self) -> Option<Event> {
        if self.failed.load(Ordering::Acquire) {
            return Some(Event::Failed);
        }
        match self.events.try_recv() {
            Ok(event) => {
                self.receive();
                Some(event)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                eprintln!("Skydive: local WebSocket event channel disconnected");
                Some(Event::Failed)
            }
        }
    }

    fn at_turn(&self, turn: u64) -> bool {
        self.onsets.load(Ordering::Acquire) as u64 == turn && !self.failed.load(Ordering::Acquire)
    }
}

fn log_io_error(operation: &str, error: &NSError) {
    eprintln!(
        "Skydive: WebSocket {operation} failed domain={} code={}",
        error.domain(),
        error.code()
    );
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.task.cancel();
        self.session.invalidateAndCancel();
    }
}

struct Run {
    socket: Socket,
    connect_deadline: Instant,
    retry_at: Option<Instant>,
    retry_backoff: realtime::ReconnectBackoff,
    mic: Option<VoiceIo>,
    drain: Drain,
    capture_retry_at: Instant,
    reopen_capture_on_ready: bool,
    activity: realtime::Activity,
    lease_end: Instant,
    ledger: Ledger,
    mic_budget: Option<Reservation>,
    budget_cap: u64,
    budget_paused: bool,
    speech: Retained<AVSpeechSynthesizer>,
    reply_budget: Option<Reservation>,
    approval: Option<Approval<Effect>>,
    grounding: Option<Box<DesktopTask>>,
    task_narration: Option<&'static str>,
    last_task_narration: Option<Instant>,
    readback: Option<(Pending, Instant)>,
    screen: Option<Screen>,
    pending_screen: Option<(super::skydive_screen::Frame, Instant)>,
    last_frame: Option<Seen>,
    reply_frame: Option<u64>,
    frame_id: u64,
    point: Option<Point>,
    turn: u64,
    item: String,
    handled: bool,
    capture_watchdog: realtime::CaptureWatchdog,
    ready: bool,
    processed: bool,
    pcm: Vec<i16>,
    connecting_audio: realtime::ConnectingAudio,
    overflows: u64,
    resampler: Resampler,
    wave: Waveform,
    replying: bool,
    reply_turn: u64,
    interrupted: bool,
    playback: Option<(String, Instant, Instant)>,
    jitter: Option<(String, Instant, Vec<f32>)>,
    speech_ended: Option<Instant>,
    response_sent: Option<Instant>,
    debug_transcript: bool,
    user_speaking: bool,
    user: String,
    request_queued: bool,
    request_started: bool,
    active_request: Option<String>,
    waiting_tool: Option<(String, Option<Tool>)>,
    reply: String,
}

enum Effect {
    Desktop(Action),
    Input {
        input: Box<Prepared>,
        frame: InputFrame,
        resume: Box<DesktopTask>,
    },
}

struct Seen {
    fingerprint: u64,
    id: String,
    observed: Instant,
    bounds: DisplayBounds,
}

struct DesktopTask {
    credential: OpenAiCredential,
    instruction: String,
    utterance: String,
    screen: Screen,
    continuation: Option<grounding::Continuation>,
    pending: Option<PendingStep>,
    batch: Option<ActionBatch>,
    requests: usize,
    steps: usize,
    actions: usize,
    started: Instant,
    step_started: Instant,
}

struct ActionBatch {
    actions: VecDeque<realtime::Input>,
    frame: InputFrame,
    dimensions: (u32, u32),
}

struct PendingStep {
    job: grounding::Job,
    capture: CapturedInput,
    _budget: Reservation,
}

struct CapturedInput {
    frame: InputFrame,
    dimensions: (u32, u32),
    focus: Option<ax::InputTarget>,
}

enum TaskUpdate {
    Action(Box<Prepared>, InputFrame),
    Done,
}

const TASK_DONE: &str = "The task model reports completion after checking the screen.";

impl DesktopTask {
    fn start(
        instruction: String,
        utterance: String,
        credential: OpenAiCredential,
    ) -> Result<Box<Self>, &'static str> {
        if !grounding::valid_instruction(&instruction) || !grounding::valid_instruction(&utterance)
        {
            return Err("Invalid task instruction.");
        }
        if !ax::trusted(true) {
            return Err(
                "Allow Piplo or Terminal in Privacy & Security → Accessibility, then retry.",
            );
        }
        let now = Instant::now();
        Ok(Box::new(Self {
            credential,
            instruction,
            utterance,
            screen: Screen::for_task()?,
            continuation: None,
            pending: None,
            batch: None,
            requests: 0,
            steps: 0,
            actions: 0,
            started: now,
            step_started: now,
        }))
    }

    fn poll(
        &mut self,
        now: Instant,
        ledger: &Ledger,
        cap: u64,
    ) -> Result<Option<TaskUpdate>, &'static str> {
        if let Some(pending) = &self.pending {
            let Some(result) = pending.job.poll() else {
                return Ok(None);
            };
            let Some(pending) = self.pending.take() else {
                unreachable!()
            };
            match result {
                Ok(grounding::Step::Action { actions, next }) => {
                    let mut actions: VecDeque<_> = actions.into_iter().flatten().collect();
                    self.continuation = Some(next);
                    if let Some(action) = actions.pop_front() {
                        let capture = pending.capture;
                        let count = 1 + actions.len();
                        if self.actions + count > grounding::MAX_STEPS {
                            return Err(
                                "Task reached the action limit without verifying completion.",
                            );
                        }
                        self.actions += count;
                        self.steps += 1;
                        if !actions.is_empty() {
                            self.batch = Some(ActionBatch {
                                actions,
                                frame: capture.frame,
                                dimensions: capture.dimensions,
                            });
                        }
                        return self.prepare_action(
                            action,
                            capture.frame,
                            capture.dimensions,
                            capture.focus,
                        );
                    }
                    let now = Instant::now();
                    self.step_started = now;
                    self.screen.refresh();
                    return self.poll(now, ledger, cap);
                }
                Ok(grounding::Step::Done) => {
                    self.steps += 1;
                    self.log_step("Checked final screen.");
                    return Ok(Some(TaskUpdate::Done));
                }
                Ok(grounding::Step::Blocked) => {
                    return Err("The task model stopped without reporting completion.");
                }
                Ok(grounding::Step::SafetyCheck) => {
                    return Err(
                        "The provider requested a safety check. No unapproved input was sent.",
                    );
                }
                Err(error) => {
                    eprintln!("Skydive: computer-use request error: {error:?}");
                    return Err("Computer-use request failed or returned an unsupported action.");
                }
            }
        }
        if self.batch.is_none() && self.requests > grounding::MAX_STEPS {
            return Err("Task reached the request limit without verifying completion.");
        }
        let Some(frame) = self.screen.poll(now, Duration::ZERO) else {
            return Ok(None);
        };
        let frame = frame?;
        let input_frame = (frame.display, frame.bounds, frame.fingerprint);
        let focus = ax::input_target(None);
        if let Some(mut batch) = self.batch.take() {
            if (frame.display, frame.bounds, frame.dimensions)
                != (batch.frame.0, batch.frame.1, batch.dimensions)
            {
                return Err("The display changed during the action batch. No further input sent.");
            }
            let action = batch.actions.pop_front().expect("nonempty batch");
            if !batch.actions.is_empty() {
                self.batch = Some(batch);
            }
            return self.prepare_action(action, input_frame, frame.dimensions, focus);
        }
        self.request(ledger, cap, frame, focus)?;
        Ok(None)
    }

    fn request(
        &mut self,
        ledger: &Ledger,
        cap: u64,
        frame: ScreenFrame,
        focus: Option<ax::InputTarget>,
    ) -> Result<(), &'static str> {
        let capture = CapturedInput {
            frame: (frame.display, frame.bounds, frame.fingerprint),
            dimensions: frame.dimensions,
            focus,
        };
        let capture_elapsed = self.step_started.elapsed();
        let mut budget = cloud_hold(ledger, GROUND_HOLD, cap)?;
        eprintln!(
            "Skydive: computer-use capture/setup {} ms · budget {} ms",
            capture_elapsed.as_millis(),
            self.step_started
                .elapsed()
                .saturating_sub(capture_elapsed)
                .as_millis()
        );
        let job = grounding::Job::start(
            self.credential.clone(),
            &self.instruction,
            &self.utterance,
            grounding::Screenshot {
                jpeg: frame.jpeg,
                dimensions: frame.dimensions,
            },
            self.continuation.take(),
        )
        .map_err(|_| "Could not start the computer-use request.")?;
        budget.mark_sent();
        self.requests += 1;
        self.pending = Some(PendingStep {
            job,
            capture,
            _budget: budget,
        });
        Ok(())
    }

    fn prepare_action(
        &self,
        action: realtime::Input,
        frame: InputFrame,
        dimensions: (u32, u32),
        focus: Option<ax::InputTarget>,
    ) -> Result<Option<TaskUpdate>, &'static str> {
        if matches!(action, realtime::Input::Key(_) | realtime::Input::Text(_))
            && (focus.is_none() || ax::input_target(None) != focus)
        {
            return Err("Keyboard focus changed during the task. No input sent.");
        }
        let risk_context = format!("{} {}", self.utterance, self.instruction);
        let prepared = Prepared::new(action, frame, &risk_context, dimensions)?;
        Ok(Some(TaskUpdate::Action(Box::new(prepared), frame)))
    }

    fn log_step(&self, label: &'static str) {
        eprintln!(
            "Skydive: task step {} {} ms · {label}",
            self.steps.max(1),
            self.step_started.elapsed().as_millis()
        );
    }

    fn log_outcome(&self, outcome: &'static str) {
        eprintln!(
            "Skydive: task outcome after {} steps / {} ms · {outcome}",
            self.steps,
            self.started.elapsed().as_millis()
        );
    }
}

fn cloud_hold(ledger: &Ledger, amount: u64, cap: u64) -> Result<Reservation, &'static str> {
    ledger
        .reserve_realtime(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                / 86_400,
            Rate {
                dated: "2026-12-16",
                unit: Unit::NanoUsd,
                input: 1,
                cached_input: 1,
                output: 0,
                image: None,
                audio_millis: None,
                minimum: 0,
            },
            Usage {
                input: amount,
                ..Usage::default()
            },
            cap,
        )
        .map_err(|_| BUDGET_PAUSED)
}

pub(super) fn run_task_selftest(instruction: &str) -> Result<(), &'static str> {
    let ledger = Ledger::open_realtime_user()
        .map_err(|_| "Quit other Skydive calls before running the task self-test.")?;
    let cap = realtime::daily_cap(
        std::env::var("PIPLO_REALTIME_DAILY_CAP_CENTS")
            .ok()
            .as_deref(),
    );
    let mut task = DesktopTask::start(instruction.into(), instruction.into(), load_credential()?)?;
    eprintln!("Skydive: task self-test started; press Control-C to stop.");
    let result = loop {
        let update = objc2::rc::autoreleasepool(|_| {
            match task.poll(Instant::now(), &ledger, cap)? {
                Some(TaskUpdate::Action(input, frame)) => {
                    if input.review {
                        return Err(
                            "This step requires user approval; the headless runner did not send input.",
                        );
                    }
                    let progress = input.progress;
                    input.dispatch(|| ax::trusted(false), Some(frame))?;
                    task.log_step(progress);
                    task.step_started = Instant::now();
                    Ok(false)
                }
                Some(TaskUpdate::Done) => Ok(true),
                None => {
                    NSRunLoop::currentRunLoop().runUntilDate(
                        &objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.018),
                    );
                    Ok(false)
                }
            }
        });
        match update {
            Ok(true) => break Ok(()),
            Ok(false) => {}
            Err(error) => {
                task.log_step(error);
                break Err(error);
            }
        }
    };
    task.log_outcome(result.err().unwrap_or(TASK_DONE));
    result
}

fn open_capture() -> Result<(VoiceIo, Drain, bool), &'static str> {
    Ok(match VoiceIo::start() {
        Ok((mic, drain)) => (mic, drain, true),
        Err(error) => {
            eprintln!("Skydive: voice processing unavailable: {error}");
            let (mic, drain) = VoiceIo::open(false).map_err(|error| {
                eprintln!("Skydive: microphone capture start failed: {error}");
                "Could not open the default microphone and speaker."
            })?;
            (mic, drain, false)
        }
    })
}

impl Run {
    fn start(socket: Socket) -> Result<Self, &'static str> {
        let ledger = Ledger::open_realtime_user().map_err(|_| "Cloud spend ledger unavailable.")?;
        let budget_cap = realtime::daily_cap(
            std::env::var("PIPLO_REALTIME_DAILY_CAP_CENTS")
                .ok()
                .as_deref(),
        );
        let mic_budget = cloud_hold(&ledger, MIC_HOLD, budget_cap).ok();
        let (mic, drain, processed) = open_capture()?;
        eprintln!("Skydive: audio engine started (voice processing={processed})");
        let now = Instant::now();
        Ok(Self {
            socket,
            connect_deadline: now + Duration::from_secs(10),
            retry_at: None,
            retry_backoff: realtime::ReconnectBackoff::default(),
            mic: Some(mic),
            drain,
            capture_retry_at: now,
            reopen_capture_on_ready: false,
            activity: realtime::Activity::new(now),
            lease_end: now + MIC_LEASE,
            ledger,
            mic_budget,
            budget_cap,
            budget_paused: false,
            // SAFETY: The synthesizer is owned and used on the AppKit thread.
            speech: unsafe { AVSpeechSynthesizer::new() },
            reply_budget: None,
            approval: None,
            grounding: None,
            task_narration: None,
            last_task_narration: None,
            readback: None,
            screen: None,
            pending_screen: None,
            last_frame: None,
            reply_frame: None,
            frame_id: 0,
            point: None,
            turn: 0,
            item: String::new(),
            handled: false,
            capture_watchdog: realtime::CaptureWatchdog::new(now),
            ready: false,
            processed,
            pcm: Vec::with_capacity(FRAME),
            connecting_audio: realtime::ConnectingAudio::default(),
            overflows: 0,
            resampler: Resampler::at_rate(realtime::SAMPLE_RATE),
            wave: Waveform::default(),
            replying: false,
            reply_turn: 0,
            interrupted: false,
            playback: None,
            jitter: None,
            speech_ended: None,
            response_sent: None,
            debug_transcript: std::env::var("PIPLO_DEBUG_TRANSCRIPT").as_deref() == Ok("1"),
            user_speaking: false,
            user: String::new(),
            request_queued: false,
            request_started: false,
            active_request: None,
            waiting_tool: None,
            reply: String::new(),
        })
    }

    fn tick(&mut self, panel: &ViewState) -> Result<(), &'static str> {
        let now = Instant::now();
        if self.activity.expired(now) {
            return Err("Ended after five minutes of inactivity. Microphone off.");
        }
        if !self.budget_paused {
            if now >= self.lease_end {
                self.mic_budget = None;
                self.mic_budget = cloud_hold(&self.ledger, MIC_HOLD, self.budget_cap).ok();
                self.lease_end = now + MIC_LEASE;
            }
            if self.mic_budget.is_none() {
                self.pause_budget(panel);
            }
        }
        if self.budget_paused {
            if let Some(mic) = &mut self.mic {
                mic.pump()?;
            }
            self.drain.clear();
            panel.wave.setStringValue(&ns_string("Cloud paused"));
            return Ok(());
        }
        self.audio_tick(panel, now);
        if let Some(retry_at) = self.retry_at {
            if now >= retry_at {
                self.socket =
                    Socket::open(self.socket.request.clone(), self.socket.credential.clone());
                self.turn = 0;
                self.retry_at = None;
                self.connect_deadline = now + Duration::from_secs(10);
            }
            return Ok(());
        }
        if !self.ready && now >= self.connect_deadline {
            eprintln!("Skydive: timed out waiting for session.updated (10 s)");
            self.schedule_reconnect(panel, now);
            return Ok(());
        }
        if let Some(point) = &mut self.point {
            if now >= point.until && self.grounding.is_none() && self.readback.is_none() {
                self.point = None;
            } else {
                point.tick(now);
            }
        }
        for _ in 0..32 {
            let Some(event) = self.socket.poll() else {
                break;
            };
            match event {
                Event::Ready => {
                    eprintln!("Skydive: realtime session ready");
                    self.ready = true;
                    if std::mem::take(&mut self.reopen_capture_on_ready) {
                        self.restart_capture("reconnected to OpenAI");
                        self.try_capture(panel);
                    }
                    self.retry_backoff.reset();
                    if let Some(screen) = &mut self.screen {
                        screen.refresh();
                        panel.screen_status.setStringValue(&ns_string(
                            "SCREEN ON · Display under pointer sent to OpenAI",
                        ));
                    }
                    for frame in self.connecting_audio.take() {
                        self.socket.send_audio(&frame);
                    }
                    panel.status.setStringValue(&ns_string(if self.processed {
                        "MIC ON · Listening · Barge-in available"
                    } else {
                        "MIC ON · Listening · Mic pauses during speaker playback"
                    }));
                }
                Event::SpeechStarted(id) => {
                    self.activity.heard(now);
                    self.user_speaking = true;
                    if let Some(screen) = &mut self.screen {
                        screen.refresh();
                    }
                    if let Some(budget) = &mut self.mic_budget {
                        budget.mark_sent();
                    }
                    self.turn = self.turn.wrapping_add(1);
                    self.item = id;
                    self.readback = None;
                    self.point = None;
                    if self
                        .approval
                        .as_ref()
                        .is_some_and(|approval| !approval.valid(self.turn, now))
                    {
                        self.approval = None;
                    }
                    eprintln!("Skydive: speech started");
                    if let Some(mic) = &mut self.mic {
                        mic.silence();
                    }
                    let unplayed = self.jitter.take();
                    self.speech_ended = None;
                    self.response_sent = None;
                    self.interrupted = self.replying;
                    if self.replying {
                        self.socket.send(realtime::cancel_response());
                    }
                    if let Some((id, start, end)) = self.playback.take() {
                        let played_ms =
                            now.min(end).saturating_duration_since(start).as_millis() as u64;
                        self.socket.send(&realtime::truncate(&id, played_ms));
                    } else if let Some((id, _, _)) = unplayed {
                        self.socket.send(&realtime::truncate(&id, 0));
                    }
                    self.user.clear();
                    self.request_queued = false;
                    self.request_started = false;
                    self.active_request = None;
                    self.waiting_tool = None;
                    self.grounding = None;
                    self.task_narration = None;
                    self.last_task_narration = None;
                    panel.user.setStringValue(&ns_string("You: …"));
                }
                Event::SpeechStopped(id) if id == self.item => {
                    self.user_speaking = false;
                    self.speech_ended = Some(now);
                }
                Event::Committed(id)
                    if id == self.item && self.approval.is_none() && !self.request_started =>
                {
                    self.request_queued = true;
                }
                Event::UserDelta(id, text) if id == self.item => {
                    update(&mut self.user, &panel.user, "You", &text);
                }
                Event::UserDone(id, text) if id != self.item => {
                    eprintln!("Skydive: ignored final transcript for a superseded turn");
                    if self.debug_transcript {
                        eprintln!(
                            "Skydive: local transcript (superseded): text={:?}",
                            self.socket.redact(&text)
                        );
                    }
                }
                Event::UserDone(id, text) if id == self.item => {
                    if self.debug_transcript {
                        eprintln!(
                            "Skydive: local transcript turn {}: text={:?}",
                            self.turn,
                            self.socket.redact(&text)
                        );
                    }
                    if realtime::stop_word(&text) {
                        return Err("Stopped by voice. Microphone off.");
                    }
                    self.user.clear();
                    update(&mut self.user, &panel.user, "You", &text);
                    if let Some(approval) = self.approval.take() {
                        if let Some(effect) = approval.approve(self.turn, now, &text) {
                            eprintln!("Skydive: dispatching approved desktop action");
                            self.dispatch(panel, now, effect);
                            return Ok(());
                        }
                        panel
                            .status
                            .setStringValue(&ns_string("Proposal cancelled. No action."));
                        if matches!(
                            text.trim()
                                .trim_end_matches(['.', '!', '?'])
                                .to_ascii_lowercase()
                                .as_str(),
                            "no" | "cancel" | "no piplo"
                        ) {
                            return Ok(());
                        }
                    }
                    if !self.socket.at_turn(self.turn) {
                        eprintln!("Skydive: final transcript superseded by a newer speech onset");
                        return Ok(());
                    }
                    let local = if let Some(intent) = desktop_intent::skydive_fast_path(&text) {
                        Some((intent.kind(), desktop_call::resolve(intent)))
                    } else {
                        desktop_intent::skydive_blank_textedit(&text).map(|insert| {
                            (
                                "verified TextEdit insert",
                                desktop_call::resolve_blank_textedit(insert.to_owned()),
                            )
                        })
                    };
                    if let Some((kind, resolved)) = local {
                        eprintln!("Skydive: matched local {kind}");
                        self.handled = true;
                        self.request_queued = false;
                        let status = self.propose_desktop(panel, now, resolved, sensitive(&text));
                        if let Some((id, _)) = self.waiting_tool.take() {
                            self.socket.send(&realtime::tool_result(&id, status));
                        }
                        continue;
                    }
                    if text.trim().is_empty() {
                        self.request_queued = false;
                    } else {
                        self.active_request = Some(text);
                        if !self.request_started {
                            self.request_queued = true;
                        }
                    }
                    if let Some((id, tool)) = self.waiting_tool.take() {
                        self.finish_tool(panel, now, &id, tool);
                    }
                }
                Event::ToolCall(id, tool) => {
                    if self.interrupted
                        || !self.replying
                        || self.handled
                        || !self.socket.at_turn(self.turn)
                    {
                        self.socket.send(&realtime::tool_result(
                            &id,
                            "Ignored stale or duplicate tool call. No action.",
                        ));
                    } else {
                        self.handled = true;
                        if self.active_request.is_some() {
                            self.finish_tool(panel, now, &id, tool);
                        } else {
                            self.waiting_tool = Some((id, tool));
                        }
                    }
                }
                Event::ReplyStarted => eprintln!("Skydive: response started"),
                Event::ReplyAudio(id, samples)
                    if !self.interrupted && self.socket.at_turn(self.turn) =>
                {
                    if let Some(ended) = self.speech_ended.take() {
                        eprintln!(
                            "Skydive: speech end -> first audio {} ms",
                            now.duration_since(ended).as_millis()
                        );
                    }
                    if let Some(sent) = self.response_sent.take() {
                        eprintln!(
                            "Skydive: response.create -> first audio {} ms",
                            sent.elapsed().as_millis()
                        );
                    }
                    if self.playback.is_some() {
                        self.play_audio(id, &samples, now)?;
                    } else if let Some((_, _, buffered)) = &mut self.jitter {
                        buffered.extend(samples);
                    } else {
                        self.jitter = Some((id, now + PLAYBACK_LEAD, samples));
                    }
                }
                Event::ReplyDelta(text) if !self.interrupted => {
                    update(&mut self.reply, &panel.reply, "Piplo", &text);
                }
                event @ (Event::ReplyDone(..) | Event::ReplyUnsuccessful(..)) => {
                    let (cost, cancelled) = match event {
                        Event::ReplyDone(cost, cancelled) => (cost, cancelled),
                        Event::ReplyUnsuccessful(cost, status, error) => {
                            eprintln!("Skydive: response ended with status {status}");
                            self.socket.log_server_error(&error);
                            (cost, false)
                        }
                        _ => unreachable!(),
                    };
                    self.replying = false;
                    if let Some(budget) = self.reply_budget.take() {
                        let settled = match cost {
                            Some(cost) => budget.reconcile(Usage {
                                input: cost,
                                ..Usage::default()
                            }),
                            None if cancelled => budget.release_without_charge(),
                            None => Ok(()),
                        };
                        if settled.is_err() {
                            self.pause_budget(panel);
                            return Ok(());
                        }
                    }
                    eprintln!("Skydive: response finished");
                }
                Event::ServerError(error) => {
                    self.socket.log_server_error(&error);
                    if error.event_id.as_deref()
                        == Some(format!("piplo-reply-{}", self.reply_turn).as_str())
                    {
                        self.replying = false;
                        if let Some(budget) = self.reply_budget.take() {
                            let _ = budget.release_without_charge();
                        }
                        panel.status.setStringValue(&ns_string(
                            "OpenAI rejected this reply. Try speaking again.",
                        ));
                    }
                }
                Event::Malformed(reason) => {
                    eprintln!("Skydive: ignored malformed Realtime event: {reason}")
                }
                Event::Failed => {
                    self.schedule_reconnect(panel, now);
                    return Ok(());
                }
                _ => {}
            }
        }
        let narration = self.task_narration.filter(|_| {
            !self.user_speaking
                && self.playback.is_none()
                && self.jitter.is_none()
                && self
                    .last_task_narration
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(4))
        });
        if !self.replying
            && self.socket.at_turn(self.turn)
            && (self.request_queued || narration.is_some())
        {
            let reserve_started = Instant::now();
            let Ok(mut budget) = cloud_hold(&self.ledger, REPLY_HOLD, self.budget_cap) else {
                self.pause_budget(panel);
                return Ok(());
            };
            budget.mark_sent();
            self.reply_budget = Some(budget);
            self.replying = true;
            self.reply_turn = self.turn;
            self.interrupted = false;
            let narration = if self.request_queued {
                self.request_queued = false;
                self.request_started = true;
                self.handled = false;
                None
            } else {
                self.task_narration = None;
                self.last_task_narration = Some(now);
                narration
            };
            self.reply_frame = self.last_frame.as_ref().map(|frame| frame.fingerprint);
            self.reply.clear();
            panel.reply.setStringValue(&ns_string("Piplo: …"));
            let sent = Instant::now();
            self.response_sent = Some(sent);
            if let Some(ended) = self.speech_ended {
                eprintln!(
                    "Skydive: speech end -> response.create {} ms (local setup {} ms; {} writes pending)",
                    sent.saturating_duration_since(ended).as_millis(),
                    sent.duration_since(reserve_started).as_millis(),
                    self.socket.sends.load(Ordering::Acquire),
                );
            }
            self.socket.send(&narration.map_or_else(
                || realtime::respond_for_turn(self.turn),
                |status| realtime::task_narration(self.turn, status),
            ));
        }
        if self
            .jitter
            .as_ref()
            .is_some_and(|(_, play_at, _)| now >= *play_at)
            && self.socket.at_turn(self.turn)
            && let Some((id, _, samples)) = self.jitter.take()
        {
            self.play_audio(id, &samples, now)?;
        }
        self.ground_tick(panel, now);
        if let Some((status, started)) = self
            .readback
            .as_ref()
            .and_then(|(pending, started)| pending.result().map(|status| (status, *started)))
        {
            eprintln!(
                "Skydive: tool dispatch -> done {} ms",
                started.elapsed().as_millis()
            );
            panel.status.setStringValue(&ns_string(status));
            self.readback = None;
            if let Some(screen) = &mut self.screen {
                screen.refresh();
            }
        }
        if !self.replying
            && self
                .playback
                .as_ref()
                .is_some_and(|(_, _, end)| now >= *end + Duration::from_millis(200))
        {
            self.playback = None;
        }
        self.screen_tick(panel, now);
        Ok(())
    }

    fn play_audio(
        &mut self,
        id: String,
        samples: &[f32],
        now: Instant,
    ) -> Result<(), &'static str> {
        let Some(mic) = &mut self.mic else {
            return Ok(());
        };
        mic.play(samples)?;
        let duration =
            Duration::from_secs_f64(samples.len() as f64 / f64::from(realtime::SAMPLE_RATE));
        let (_, _, end) = self.playback.get_or_insert((id, now, now));
        *end = (*end).max(now) + duration;
        Ok(())
    }

    fn pause_budget(&mut self, panel: &ViewState) {
        self.budget_paused = true;
        if let Some(mic) = &mut self.mic {
            mic.silence();
        }
        self.jitter = None;
        self.reset_audio();
        self.stop_screen(panel);
        self.socket.task.cancel();
        panel.status.setStringValue(&ns_string(BUDGET_PAUSED));
        eprintln!("Skydive: {BUDGET_PAUSED}");
        // SAFETY: Speech synthesis and the graph are both owned on this thread.
        let utterance =
            unsafe { AVSpeechUtterance::speechUtteranceWithString(&ns_string(BUDGET_PAUSED)) };
        if let Some(mic) = &mut self.mic {
            mic.speak(&self.speech, &utterance);
        }
    }

    fn schedule_reconnect(&mut self, panel: &ViewState, now: Instant) {
        self.socket.log_close();
        self.socket.task.cancel();
        self.ready = false;
        if let Some(mic) = &mut self.mic {
            mic.silence();
        }
        self.reopen_capture_on_ready = true;
        self.jitter = None;
        self.speech_ended = None;
        self.response_sent = None;
        self.playback = None;
        self.replying = false;
        self.reply_budget = None;
        self.readback = None;
        self.point = None;
        self.last_frame = None;
        self.pending_screen = None;
        self.reply_frame = None;
        self.retry_at = Some(now + self.retry_backoff.next_delay());
        self.reset_audio();
        panel
            .status
            .setStringValue(&ns_string("Reconnecting to OpenAI…"));
        if self.screen.is_some() {
            panel
                .screen_status
                .setStringValue(&ns_string("Screen sharing paused · Reconnecting"));
        }
        eprintln!("Skydive: realtime connection lost; retrying");
    }

    fn restart_capture(&mut self, reason: &str) {
        eprintln!("Skydive: restarting microphone capture: {reason}");
        self.mic = None;
        self.drain.clear();
        self.capture_retry_at = Instant::now();
        self.reset_audio();
    }

    fn try_capture(&mut self, panel: &ViewState) {
        match open_capture() {
            Ok((mic, drain, processed)) => {
                self.mic = Some(mic);
                self.drain = drain;
                self.processed = processed;
                self.overflows = 0;
                self.capture_watchdog.observed(Instant::now());
                eprintln!("Skydive: microphone capture restarted (voice processing={processed})");
            }
            Err(_) => {
                self.capture_retry_at = Instant::now() + Duration::from_secs(2);
                panel
                    .wave
                    .setStringValue(&ns_string("Microphone unavailable · Retrying"));
            }
        }
    }

    fn audio_tick(&mut self, panel: &ViewState, now: Instant) {
        let Some(mic) = &self.mic else {
            if now >= self.capture_retry_at {
                self.try_capture(panel);
            }
            return;
        };
        if !mic.running() || mic.capture_failed() {
            let reason = if mic.capture_failed() {
                "microphone format or timestamp became invalid"
            } else {
                "audio engine stopped"
            };
            self.restart_capture(reason);
            return;
        }
        let processed = mic.voice_processing_active();
        if self.processed != processed {
            self.processed = processed;
            eprintln!("Skydive: audio route changed (voice processing={processed})");
        }
        let overflows = self.drain.overflowed();
        if overflows != self.overflows {
            eprintln!(
                "Skydive: microphone queue overflow; discarded {} samples and resumed capture",
                overflows.saturating_sub(self.overflows)
            );
            self.overflows = overflows;
            self.drain.clear();
            self.reset_audio();
            // A full queue proves input arrived, and the queued (oldest) samples were discarded.
            self.capture_watchdog.observed(now);
        }
        if realtime::gate_playback_capture(
            self.processed,
            self.playback.is_some() || self.jitter.is_some(),
        ) {
            if self.drain.next_frame().is_some() {
                self.capture_watchdog.observed(now);
            } else if self.capture_watchdog.stalled(now) {
                self.restart_capture("no microphone samples for three seconds");
                return;
            }
            self.drain.clear();
            self.resampler = Resampler::at_rate(realtime::SAMPLE_RATE);
            self.pcm.clear();
            panel
                .wave
                .setStringValue(&ns_string("Speaking · Mic paused · Barge-in unavailable"));
            return;
        }
        for _ in 0..4096 {
            let Some(sample) = self.drain.next_frame() else {
                break;
            };
            self.capture_watchdog.observed(now);
            if !self.resampler.push(sample, |pcm, _| {
                self.wave.push(pcm);
                self.pcm.push((pcm * 32768.).round() as i16);
                if self.pcm.len() == FRAME {
                    if self.ready {
                        self.socket.send_audio(&self.pcm);
                    } else if self.retry_at.is_none()
                        && let Ok(frame) = self.pcm.as_slice().try_into()
                    {
                        self.connecting_audio.keep(frame);
                    }
                    self.pcm.clear();
                }
            }) {
                self.reset_audio();
            }
        }
        if self.capture_watchdog.stalled(now) {
            self.restart_capture("no microphone samples for three seconds");
            return;
        }
        let bars = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let wave: String = self
            .wave
            .values()
            .map(|v| bars[(8. * v).ceil() as usize])
            .into_iter()
            .collect();
        let phase = if !self.ready {
            "Connecting"
        } else if self.user_speaking {
            "Hearing you"
        } else if self.playback.is_some() {
            "Speaking"
        } else if self.replying || self.jitter.is_some() {
            "Thinking"
        } else if self.grounding.is_some() || self.readback.is_some() {
            "Working"
        } else {
            "Listening"
        };
        let fallback = if self.ready && !self.processed {
            " · Barge-in unavailable"
        } else {
            ""
        };
        panel
            .wave
            .setStringValue(&ns_string(&format!("{phase}  {wave}{fallback}")));
    }

    fn reset_audio(&mut self) {
        self.user_speaking = false;
        self.resampler = Resampler::at_rate(realtime::SAMPLE_RATE);
        self.pcm.clear();
        let _ = self.connecting_audio.take();
        self.approval = None;
        self.item.clear();
        self.request_queued = false;
        self.active_request = None;
        self.waiting_tool = None;
        self.grounding = None;
        self.task_narration = None;
        self.interrupted = self.replying;
        if self.ready {
            self.socket.send(realtime::clear_audio());
        }
    }

    fn finish_tool(&mut self, panel: &ViewState, now: Instant, id: &str, tool: Option<Tool>) {
        let status = if self.socket.at_turn(self.turn) {
            self.propose(panel, now, tool)
        } else {
            "Ignored stale tool call. No action."
        };
        self.socket.send(&realtime::tool_result(id, status));
    }

    fn propose(&mut self, panel: &ViewState, now: Instant, tool: Option<Tool>) -> &'static str {
        let Some(utterance) = self.active_request.as_deref() else {
            return "No completed voice request. No action.";
        };
        let frame = self.last_frame.as_ref().filter(|frame| {
            self.reply_frame == Some(frame.fingerprint)
                && now.duration_since(frame.observed) < Duration::from_secs(3)
        });
        match tool {
            Some(Tool::DoTask(instruction)) => {
                if self.screen.is_none() {
                    return "Share the display before requesting a desktop task.";
                }
                match DesktopTask::start(
                    instruction,
                    utterance.to_owned(),
                    self.socket.credential.clone(),
                ) {
                    Ok(task) => {
                        self.grounding = Some(task);
                        panel
                            .status
                            .setStringValue(&ns_string("Working on the shared display…"));
                        "Started a desktop task. Piplo will report progress and the outcome separately."
                    }
                    Err(error) => {
                        panel.status.setStringValue(&ns_string(error));
                        error
                    }
                }
            }
            Some(Tool::Point { x, y, label }) => {
                let Some(location) = frame.and_then(|frame| frame.bounds.point((x, y))) else {
                    return "No fresh matching screen frame. Ask the user to try again.";
                };
                let Some(mtm) = MainThreadMarker::new() else {
                    return "Overlay unavailable.";
                };
                self.point = Point::show(mtm, location, &label, None, false, now);
                if self.point.is_some() {
                    "Displayed pointing annotation. No click."
                } else {
                    "Overlay unavailable."
                }
            }
            None => "Rejected: tool or arguments are not allowed.",
        }
    }

    fn propose_desktop(
        &mut self,
        panel: &ViewState,
        now: Instant,
        resolved: Result<Resolved, &'static str>,
        request_sensitive: bool,
    ) -> &'static str {
        match resolved {
            Ok(Resolved::Preview { action, label }) => {
                let effect = Effect::Desktop(action);
                if request_sensitive || sensitive(&label) {
                    self.confirm(panel, now, effect, &format!("{label} Say Yes to confirm."))
                } else {
                    self.dispatch(panel, now, effect)
                }
            }
            Ok(Resolved::Read(_)) => "No action available.",
            Err(status) => {
                panel.status.setStringValue(&ns_string(status));
                "Could not resolve a safe desktop target."
            }
        }
    }

    fn confirm(
        &mut self,
        panel: &ViewState,
        now: Instant,
        effect: Effect,
        label: &str,
    ) -> &'static str {
        self.approval = Some(Approval::new(self.turn, now, effect));
        panel.status.setStringValue(&ns_string(label));
        "Displayed an exact local preview. Nothing executed; only the user can approve."
    }

    fn dispatch(&mut self, panel: &ViewState, now: Instant, effect: Effect) -> &'static str {
        let started = Instant::now();
        let fresh = || self.socket.at_turn(self.turn);
        let mut awaiting_readback = false;
        let result = match effect {
            Effect::Desktop(action) => match action.dispatch(fresh) {
                Ok(Dispatched::AwaitingReadback(readback)) => {
                    awaiting_readback = true;
                    self.readback = Some((readback, started));
                    "Requested the action; waiting for independent verification."
                }
                Ok(Dispatched::Verified(status)) => {
                    self.task_narration = Some(status);
                    status
                }
                Err(status) => status,
            },
            Effect::Input {
                input,
                frame,
                mut resume,
            } => {
                let marker = input.marker;
                let marker_only = input.marker_only;
                let cue = input.cue.clone();
                let progress = input.progress;
                match input.dispatch(fresh, Some(frame)) {
                    Ok(()) => {
                        let previous = self.point.as_ref().map(Point::position);
                        self.point = marker.and_then(|(at, click)| {
                            Point::show(
                                MainThreadMarker::new()?,
                                at,
                                &cue,
                                Some(previous.unwrap_or((at.0 - 24., at.1))),
                                click,
                                now,
                            )
                        });
                        let result = if marker_only {
                            "Moved Piplo’s marker only. No mouse input sent."
                        } else {
                            INPUT_SENT
                        };
                        resume.log_step(progress);
                        resume.step_started = Instant::now();
                        self.grounding = Some(resume);
                        self.task_narration = Some(progress);
                        result
                    }
                    Err(error) => {
                        resume.log_step(error);
                        resume.log_outcome(error);
                        self.task_narration =
                            Some("Task stopped because the target changed or input failed.");
                        error
                    }
                }
            }
        };
        if !awaiting_readback {
            eprintln!(
                "Skydive: tool dispatch -> done {} ms",
                started.elapsed().as_millis()
            );
        }
        if let Some(screen) = &mut self.screen {
            screen.refresh();
        }
        panel.status.setStringValue(&ns_string(result));
        result
    }

    fn start_screen(&mut self, panel: &ViewState) {
        match Screen::start() {
            Ok(screen) => {
                self.screen = Some(screen);
                panel.share.setTitle(&ns_string("Stop screen sharing"));
                panel.screen_status.setStringValue(&ns_string(
                    "SCREEN ON · Display under pointer sent to OpenAI",
                ));
            }
            Err(error) => panel.screen_status.setStringValue(&ns_string(error)),
        }
    }

    fn ground_tick(&mut self, panel: &ViewState, now: Instant) {
        if !self.socket.at_turn(self.turn) || self.screen.is_none() {
            self.grounding = None;
            return;
        }
        let Some(mut task) = self.grounding.take() else {
            return;
        };
        match task.poll(now, &self.ledger, self.budget_cap) {
            Ok(None) => self.grounding = Some(task),
            Ok(Some(TaskUpdate::Action(input, frame))) => {
                let label = input
                    .review
                    .then(|| format!("{}? Say Yes to confirm.", input.description));
                let effect = Effect::Input {
                    input,
                    frame,
                    resume: task,
                };
                if let Some(label) = label {
                    self.confirm(panel, now, effect, &label);
                    self.task_narration = Some(
                        "This step needs your approval. Check the panel and say Yes to confirm.",
                    );
                } else {
                    self.dispatch(panel, now, effect);
                }
            }
            Ok(Some(TaskUpdate::Done)) => {
                task.log_outcome(TASK_DONE);
                panel.status.setStringValue(&ns_string(TASK_DONE));
                self.task_narration = Some(TASK_DONE);
            }
            Err(error) => {
                task.log_step(error);
                task.log_outcome(error);
                panel.status.setStringValue(&ns_string(error));
                self.task_narration = Some(error);
            }
        }
    }

    fn stop_screen(&mut self, panel: &ViewState) {
        self.screen = None;
        self.pending_screen = None;
        self.point = None;
        self.approval = None;
        self.grounding = None;
        self.task_narration = None;
        if let Some(frame) = self.last_frame.take() {
            self.socket.send(&realtime::delete_item(&frame.id));
        }
        panel.share.setTitle(&ns_string("Share display"));
        panel.screen_status.setStringValue(&ns_string("Screen off"));
    }

    fn screen_tick(&mut self, panel: &ViewState, now: Instant) {
        if !self.ready || self.grounding.is_some() {
            return;
        }
        let interval = realtime::screen_interval(
            self.user_speaking || self.replying || self.readback.is_some(),
        );
        match self
            .screen
            .as_mut()
            .and_then(|screen| screen.poll(now, interval))
        {
            Some(Ok(frame)) => self.pending_screen = Some((frame, now)),
            Some(Err(error)) => {
                self.stop_screen(panel);
                panel.screen_status.setStringValue(&ns_string(error));
                eprintln!("Skydive: {error}");
                return;
            }
            None => {}
        }
        // Keep new image writes out of the speech and first-audio critical path.
        if self.user_speaking
            || self.request_queued
            || self.replying
            || self
                .speech_ended
                .is_some_and(|ended| now.duration_since(ended) < Duration::from_millis(400))
        {
            return;
        }
        let Some((frame, observed)) = self.pending_screen.take() else {
            return;
        };
        if let Some(previous) = &mut self.last_frame
            && previous.fingerprint == frame.fingerprint
        {
            previous.observed = observed;
            return;
        }
        self.frame_id += 1;
        let id = format!("piplo_screen_{}", self.frame_id);
        if let Some(wire) = realtime::screen_image(&id, &frame.jpeg) {
            if let Some(previous) = self.last_frame.replace(Seen {
                fingerprint: frame.fingerprint,
                id,
                observed,
                bounds: frame.bounds,
            }) {
                self.socket.send(&realtime::delete_item(&previous.id));
            }
            self.socket.send(&wire);
        } else {
            self.stop_screen(panel);
            panel
                .screen_status
                .setStringValue(&ns_string("Screen frame exceeded the upload limit."));
        }
    }
}

fn update(buffer: &mut String, label: &NSTextField, prefix: &str, chunk: &str) {
    if buffer.len() + chunk.len() > 2048 {
        buffer.clear();
    }
    buffer.extend(chunk.chars().take(512));
    label.setStringValue(&ns_string(&format!("{prefix}: {buffer}")));
}

struct ViewState {
    window: Retained<VoicePanel>,
    status: Retained<NSTextField>,
    user: Retained<NSTextField>,
    reply: Retained<NSTextField>,
    wave: Retained<NSTextField>,
    share: Retained<NSButton>,
    screen_status: Retained<NSTextField>,
    run: Option<Run>,
    pending: Option<(Socket, Arc<AtomicU8>)>,
}

impl ViewState {
    fn start(&mut self) {
        if self.run.is_some() || self.pending.is_some() {
            return;
        }
        let result = (|| {
            // SAFETY: The static media type and permission callback do not borrow the UI.
            unsafe {
                let media = AVMediaTypeAudio.ok_or("Microphone media type unavailable.")?;
                match AVCaptureDevice::authorizationStatusForMediaType(media) {
                    AVAuthorizationStatus::Authorized => self.start_run(Socket::connect()?),
                    AVAuthorizationStatus::NotDetermined => {
                        let socket = Socket::connect()?;
                        let decision = Arc::new(AtomicU8::new(0));
                        let callback = Arc::clone(&decision);
                        AVCaptureDevice::requestAccessForMediaType_completionHandler(
                            media,
                            &RcBlock::new(move |granted: objc2::runtime::Bool| {
                                callback.store(
                                    if granted.as_bool() { 1 } else { 2 },
                                    Ordering::Release,
                                );
                            }),
                        );
                        self.pending = Some((socket, decision));
                        self.status.setStringValue(&ns_string(
                            "Allow microphone access to start the call.",
                        ));
                        Ok(())
                    }
                    _ => Err("Allow Piplo or Terminal in Privacy & Security → Microphone."),
                }
            }
        })();
        if let Err(error) = result {
            self.end(error);
        }
    }

    fn start_run(&mut self, socket: Socket) -> Result<(), &'static str> {
        let mut run = Run::start(socket)?;
        self.user.setStringValue(&ns_string(""));
        self.reply.setStringValue(&ns_string(""));
        self.status
            .setStringValue(&ns_string("Connecting to OpenAI…"));
        if run.mic_budget.is_some() && CGPreflightScreenCaptureAccess() {
            run.start_screen(self);
        } else {
            self.screen_status.setStringValue(&ns_string(
                "Screen off · Allow Screen Recording to share your display.",
            ));
        }
        self.run = Some(run);
        eprintln!("Skydive: connecting");
        Ok(())
    }

    fn end(&mut self, status: &str) {
        self.run = None;
        self.pending = None;
        self.wave.setStringValue(&ns_string(""));
        self.share.setTitle(&ns_string("Share display"));
        self.screen_status.setStringValue(&ns_string("Screen off"));
        self.status.setStringValue(&ns_string(status));
        eprintln!("Skydive: {status}");
    }
}

define_class!(
    // SAFETY: This window only receives AppKit main-thread events.
    #[unsafe(super(NSWindow, objc2_app_kit::NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploRealtimeVoicePanel"]
    struct VoicePanel;

    impl VoicePanel {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if event.r#type() == NSEventType::KeyDown && event.keyCode() == 53 {
                stop();
                return;
            }
            // SAFETY: Forward events the panel does not handle to AppKit.
            unsafe { msg_send![super(self), sendEvent: event] }
        }
    }
);

define_class!(
    // SAFETY: Targets and timer run on the main thread and own this panel's state.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploRealtimeVoiceController"]
    #[ivars = RefCell<ViewState>]
    struct Panel;

    impl Panel {
        #[unsafe(method(start:))]
        fn start(&self, _: &AnyObject) {
            self.ivars().borrow_mut().start();
        }

        #[unsafe(method(stop:))]
        fn stop_panel(&self, _: &AnyObject) { stop(); }

        #[unsafe(method(shareDisplay:))]
        fn share_display(&self, _: &AnyObject) {
            let mut state = self.ivars().borrow_mut();
            let Some(mut run) = state.run.take() else {
                state.screen_status.setStringValue(&ns_string("Start the mic session before sharing."));
                return;
            };
            if run.budget_paused {
                state.screen_status.setStringValue(&ns_string("Screen off · Cloud spending paused."));
            } else if run.screen.is_some() {
                run.stop_screen(&state);
            } else {
                run.start_screen(&state);
            }
            state.run = Some(run);
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _: &NSTimer) {
            let mut state = self.ivars().borrow_mut();
            if let Some(decision) = state.pending.as_ref()
                .map(|(_, decision)| decision.load(Ordering::Acquire))
                .filter(|decision| *decision != 0)
                && let Some((socket, _)) = state.pending.take()
            {
                if decision == 1 {
                    if let Err(error) = state.start_run(socket) {
                        state.end(error);
                    }
                } else {
                    state.end("Allow Piplo or Terminal in Privacy & Security → Microphone.");
                }
            }
            if let Some(mut run) = state.run.take() {
                match run.tick(&state) {
                    Ok(()) => state.run = Some(run),
                    Err(status) => {
                        drop(run);
                        state.end(status);
                    }
                }
            }
        }
    }
);

pub(super) fn stop() {
    PANEL.with_borrow(|panel| {
        if let Some(panel) = panel
            && let Ok(mut state) = panel.ivars().try_borrow_mut()
            && (state.run.is_some() || state.pending.is_some())
        {
            state.end("Stopped. Microphone off.");
        }
    });
}

pub(super) fn show(mtm: MainThreadMarker) {
    PANEL.with_borrow_mut(|current| {
        let panel = current.get_or_insert_with(|| build(mtm));
        panel.ivars().borrow().window.makeKeyAndOrderFront(None);
        NSApplication::sharedApplication(mtm).activate();
        panel.ivars().borrow_mut().start();
    });
}

fn build(mtm: MainThreadMarker) -> Retained<Panel> {
    let frame = rect(0., 0., 490., 293.);
    // SAFETY: Initialize AppKit controls on their owning main thread.
    unsafe {
        let window: Retained<VoicePanel> = msg_send![super(VoicePanel::alloc(mtm).set_ivars(())),
            initWithContentRect: frame, styleMask: NSWindowStyleMask::Titled,
            backing: NSBackingStoreType::Buffered, defer: false];
        window.setTitle(&ns_string("Piplo · Skydive preview"));
        window.setLevel(NSFloatingWindowLevel);
        window.center();
        let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
        window.setContentView(Some(&root));
        let label = |text, y, h| {
            let view = NSTextField::labelWithString(&ns_string(text), mtm);
            view.setFrame(rect(14., y, 460., h));
            view.setMaximumNumberOfLines(3);
            root.addSubview(&view);
            view
        };
        label(DISCLOSURE, 253., 28.);
        let share = NSButton::initWithFrame(NSButton::alloc(mtm), rect(278., 12., 194., 32.));
        share.setTitle(&ns_string("Share display"));
        root.addSubview(&share);
        let state = ViewState {
            window,
            status: label(READY, 184., 36.),
            wave: label("", 155., 26.),
            user: label("", 104., 48.),
            reply: label("", 54., 48.),
            share: share.clone(),
            screen_status: label(
                "Screen off · Starting shares the display under your pointer.",
                215.,
                34.,
            ),
            run: None,
            pending: None,
        };
        let panel: Retained<Panel> = msg_send![
            super(Panel::alloc(mtm).set_ivars(RefCell::new(state))),
            init
        ];
        share.setTarget(Some(&panel));
        share.setAction(Some(sel!(shareDisplay:)));
        for (title, x, action) in [
            ("Start call", 14., sel!(start:)),
            ("Stop (Esc)", 146., sel!(stop:)),
        ] {
            let button = NSButton::initWithFrame(NSButton::alloc(mtm), rect(x, 12., 124., 32.));
            button.setTitle(&ns_string(title));
            button.setTarget(Some(&panel));
            button.setAction(Some(action));
            root.addSubview(&button);
        }
        let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
            0.015,
            &panel,
            sel!(tick:),
            None,
            true,
        );
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        panel
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

fn ns_string(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}
