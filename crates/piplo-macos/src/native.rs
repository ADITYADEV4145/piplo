//! AppKit entry points and run-loop ownership.
#![allow(unsafe_code)]

mod action_fixture;
mod ax;
mod capture;
mod cloud_planner;
mod desktop_call;
mod fixture;
mod guide;
mod local_planner;
mod menu;
mod panel;
mod report_demo;
mod report_status;
mod shortcuts;
mod skydive;
mod skydive_input;
mod skydive_screen;
mod speech_native;
mod voice_fixture;
mod voice_io;

use crate::demo::{DelayedWorker, Demo};
use crate::metrics::Metrics;
use menu::Menus;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy,
    NSApplicationDidChangeScreenParametersNotification, NSApplicationWillTerminateNotification,
    NSMenuItem, NSRunningApplication, NSSystemColorsDidChangeNotification, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSRunLoop,
    NSRunLoopCommonModes, NSString, NSTimer, NSUserDefaults,
};
use objc2_quartz_core::CADisplayLink;
use panel::Panels;
use shortcuts::{ASK_OPTIONS, Hotkeys};
use std::cell::RefCell;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

pub(super) use report_demo::run_report_demo;
pub(super) use voice_fixture::mic_check;
pub(super) use voice_fixture::run_voice_fixture;

pub(super) fn skydive_selftest() -> Result<(), &'static str> {
    skydive::run_selftest()
}

pub(super) fn task_selftest(instruction: &str) -> Result<(), &'static str> {
    skydive::run_task_selftest(instruction)
}

fn fixture_process_identity() -> (i32, u64) {
    static IDENTITY: std::sync::OnceLock<(i32, u64)> = std::sync::OnceLock::new();
    *IDENTITY.get_or_init(|| {
        let app = NSRunningApplication::currentApplication();
        let started = app.launchDate().map_or_else(
            || {
                eprintln!("Piplo fixture: LaunchServices has no launch date; using a local process identity.");
                let unique = objc2_foundation::NSProcessInfo::processInfo().globallyUniqueString();
                std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), unique.to_string())
            },
            |date| date.timeIntervalSince1970().to_bits(),
        );
        (std::process::id() as i32, started)
    })
}
pub(super) use {action_fixture::run_action_fixture, fixture::run_fixture};

const ASK_KEY: &str = "PiploAskShortcutPreset";
const FRAME_WINDOW: Duration = Duration::from_millis(750);

thread_local! {
    static CONTROLLER: RefCell<Option<Retained<App>>> = const { RefCell::new(None) };
}

pub(super) fn run(show_skydive: bool) -> u8 {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("Piplo Desktop must launch on its main thread.");
        return 1;
    };
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        if !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory) {
            eprintln!("Piplo could not initialize its menu-bar application.");
            return 1;
        }
        let controller = App::new(mtm);
        CONTROLLER.with_borrow_mut(|slot| *slot = Some(controller.clone()));
        controller.start();
        if show_skydive {
            skydive::show(mtm);
        }
        app.run();
        let worker = controller.shutdown();
        CONTROLLER.with_borrow_mut(|slot| *slot = None);
        if let Some(worker) = worker {
            worker.finish();
        }
        0
    })
}

fn handle_hotkey(stop: bool) {
    if stop {
        skydive::stop();
    }
    if stop && report_status::stop_from_hotkey() {
        return;
    }
    let input = Instant::now();
    if let Some(app) = CONTROLLER.with_borrow(Clone::clone) {
        if stop {
            app.dismiss(true, true);
        } else {
            app.show_ask(input);
        }
    }
}

struct State {
    demo: Demo,
    panels: Panels,
    menus: Menus,
    hotkeys: Option<Hotkeys>,
    metrics: Metrics,
    frames: Option<(Retained<CADisplayLink>, Instant)>,
    worker: Option<DelayedWorker>,
    poll_timer: Option<Retained<NSTimer>>,
    guide: Option<guide::Session>,
    guide_timer: Option<Retained<NSTimer>>,
    guide_generation: u64,
    guide_notice: Option<&'static str>,
    previous_app: Option<Retained<NSRunningApplication>>,
    visible: bool,
    shutting_down: bool,
}

define_class!(
    // SAFETY: NSObject subclass; these selectors are wired only to main-loop UI objects.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploDesktopController"]
    #[ivars = RefCell<State>]
    struct App;

    impl App {
        #[unsafe(method(ask:))]
        fn ask(&self, _sender: Option<&AnyObject>) { self.show_ask(Instant::now()); }

        #[unsafe(method(stop:))]
        fn stop(&self, _sender: Option<&AnyObject>) {
            skydive::stop();
            self.dismiss(true, true);
        }

        #[unsafe(method(skydive:))]
        fn skydive(&self, _sender: Option<&AnyObject>) { skydive::show(self.mtm()); }

        #[unsafe(method(guide:))]
        fn guide(&self, _sender: Option<&AnyObject>) { self.start_guide(); }

        #[unsafe(method(pollGuide:))]
        fn poll_guide(&self, _timer: &NSTimer) { self.update_guide(); }

        #[unsafe(method(captureRegion:))]
        fn capture_region(&self, _sender: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            let message = if let Some(guide) = state.guide.as_mut() {
                guide.capture();
                guide.capture_status.as_str()
            } else {
                "Start Guide and outline a match before capture"
            };
            let message = NSString::from_str(message);
            state.menus.capture_status.setTitle(&message);
        }

        #[unsafe(method(submit:))]
        fn submit(&self, _sender: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            if state.shutting_down || !state.visible { return; }
            let entered = state.panels.field.stringValue().to_string();
            state.panels.field.setStringValue(&NSString::from_str(""));
            if let Some(guide) = state.guide.as_mut() {
                guide.submit(&entered);
            } else if state.guide_notice.is_none() {
                state.demo.submit(&entered);
            }
            state.render(false, true, self.mtm());
        }

        #[unsafe(method(approve:))]
        fn approve(&self, _sender: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            if state.shutting_down || !state.visible { return; }
            state.demo.approve();
            state.render(false, true, self.mtm());
        }

        #[unsafe(method(delay:))]
        fn delay(&self, _sender: Option<&AnyObject>) { self.start_delay(); }

        #[unsafe(method(remap:))]
        fn remap(&self, sender: &NSMenuItem) {
            if let Ok(index) = usize::try_from(sender.tag()) {
                self.set_shortcut(index);
            }
        }

        #[unsafe(method(redraw:))]
        fn redraw(&self, _notification: &NSNotification) {
            if let Ok(state) = self.ivars().try_borrow() && state.visible && !state.shutting_down {
                state.render(false, false, self.mtm());
            }
        }

        #[unsafe(method(suspend:))]
        fn suspend(&self, _notification: &NSNotification) {
            skydive::stop();
            self.dismiss(false, false);
        }

        #[unsafe(method(poll:))]
        fn poll(&self, _timer: &NSTimer) { self.poll_delay(); }

        #[unsafe(method(frame:))]
        fn frame(&self, link: &CADisplayLink) {
            let now = Instant::now();
            let mut state = self.ivars().borrow_mut();
            let Some((current, deadline)) = state.frames.as_ref() else { return; };
            if !std::ptr::eq(&**current, link) { return; }
            let finished = now >= *deadline;
            state.metrics.frame(link.timestamp(), link.targetTimestamp(), now);
            if finished { state.stop_frames(); }
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            // The loop returns after this menu event; the native callback never joins a worker.
            NSApplication::sharedApplication(self.mtm()).stop(None);
        }

        #[unsafe(method(terminating:))]
        fn terminating(&self, _notification: &NSNotification) { let _ = self.shutdown(); }
    }
);

impl App {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let state = State {
            demo: Demo::default(),
            panels: Panels::new(mtm),
            menus: Menus::new(mtm),
            hotkeys: None,
            metrics: Metrics::default(),
            frames: None,
            worker: None,
            poll_timer: None,
            guide: None,
            guide_timer: None,
            guide_generation: 0,
            guide_notice: None,
            previous_app: None,
            visible: true,
            shutting_down: false,
        };
        let this = Self::alloc(mtm).set_ivars(RefCell::new(state));
        // SAFETY: NSObject's initializer on the main thread with initialized Rust ivars.
        unsafe { msg_send![super(this), init] }
    }

    fn start(&self) {
        let mtm = self.mtm();
        let mut state = self.ivars().borrow_mut();
        state.panels.bind(self);
        state.menus.bind(self);
        state.hotkeys = Hotkeys::install(mtm).ok();
        let index = usize::try_from(
            NSUserDefaults::standardUserDefaults().integerForKey(&NSString::from_str(ASK_KEY)),
        )
        .ok()
        .filter(|&index| index < ASK_OPTIONS.len())
        .unwrap_or(0);
        let result = state.hotkeys.as_mut().map(|hotkeys| hotkeys.remap(index));
        state
            .menus
            .shortcut_status(state.hotkeys.as_ref(), result.and_then(Result::err));
        state.render(true, false, mtm);
        drop(state);
        self.observe();
    }

    fn show_ask(&self, input: Instant) {
        let mtm = self.mtm();
        let mut state = self.ivars().borrow_mut();
        if state.shutting_down {
            return;
        }
        state.stop_guide();
        state.remember_focus();
        state.visible = true;
        state.demo.open();
        state.panels.clear_input();
        state.render(true, true, mtm);
        state.panels.focus();
        state.stop_frames();
        state.metrics.begin(input);
        // SAFETY: The view-owned link calls frame: on the main loop, and is invalidated
        // by the owning controller on dismissal, expiry or shutdown.
        let link = unsafe {
            state
                .panels
                .root
                .displayLinkWithTarget_selector(self, sel!(frame:))
        };
        unsafe {
            link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes);
        }
        state.frames = Some((link, input + FRAME_WINDOW));
    }

    fn dismiss(&self, collapse: bool, restore: bool) {
        let mut state = self.ivars().borrow_mut();
        if state.shutting_down {
            return;
        }
        state.demo.stop();
        state.stop_guide();
        if !collapse && let Some(worker) = state.worker.as_mut() {
            worker.request_shutdown();
        }
        state.stop_frames();
        state.panels.clear_input();
        state.panels.hide();
        state.restore_focus(restore);
        state.visible &= collapse;
        if state.visible {
            state.render(false, true, self.mtm());
        }
    }

    fn start_guide(&self) {
        let mtm = self.mtm();
        let mut state = self.ivars().borrow_mut();
        if state.shutting_down {
            return;
        }
        state.stop_guide();
        state.stop_frames();
        state.remember_focus();
        state.demo.open();
        state.visible = true;
        state.panels.clear_input();
        state.guide_generation = state.guide_generation.saturating_add(1);
        if !ax::trusted(true) {
            state.guide_notice =
                Some("Guide needs Accessibility · Allow in System Settings and retry");
        } else {
            match guide::Session::start(state.guide_generation) {
                Ok(guide) => {
                    state.guide = Some(guide);
                    // SAFETY: Timer targets a selector taking the timer on this application's main run loop.
                    let timer = unsafe {
                        NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                            0.06,
                            self,
                            sel!(pollGuide:),
                            None,
                            true,
                        )
                    };
                    unsafe {
                        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
                    }
                    state.guide_timer = Some(timer);
                }
                Err(message) => state.guide_notice = Some(message),
            }
        }
        state.render(true, false, mtm);
        if state.guide.is_some() {
            state.panels.focus();
        }
    }

    fn update_guide(&self) {
        let mut state = self.ivars().borrow_mut();
        let Some(guide) = state.guide.as_mut() else {
            return;
        };
        let reply = guide.poll();
        if reply.is_ok() {
            guide.poll_capture();
        }
        let capture_status = NSString::from_str(&guide.capture_status);
        let diagnostics = guide.diagnostics();
        state.menus.capture_status.setTitle(&capture_status);
        state
            .menus
            .guide_status
            .setTitle(&NSString::from_str(&diagnostics));
        match reply {
            Ok(true) => state.render_guide(self.mtm()),
            Ok(false) => {}
            Err(message) => {
                state.stop_guide();
                state.guide_notice = Some(message);
                state.render_guide(self.mtm());
            }
        }
    }

    fn start_delay(&self) {
        let mut state = self.ivars().borrow_mut();
        if state.shutting_down || state.worker.is_some() {
            return;
        }
        state.stop_guide();
        let Some(job) = state.demo.start_delayed() else {
            return;
        };
        match DelayedWorker::spawn(job, state.demo.delay_origin()) {
            Ok(worker) => {
                state.worker = Some(worker);
                state.menus.delay.setEnabled(false);
                state
                    .menus
                    .worker_status
                    .setTitle(&NSString::from_str("Fixture planner holding a reply"));
                // SAFETY: Main-run-loop timer sends poll: with itself as the native argument.
                let timer = unsafe {
                    NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                        0.05,
                        self,
                        sel!(poll:),
                        None,
                        true,
                    )
                };
                unsafe {
                    NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
                }
                state.poll_timer = Some(timer);
            }
            Err(_) => state.demo.worker_failed(),
        }
        state.visible = true;
        state.render(true, true, self.mtm());
    }

    fn poll_delay(&self) {
        let mut state = self.ivars().borrow_mut();
        let Some(worker) = state.worker.as_ref() else {
            return;
        };
        let now = worker.clock_time();
        let reply = worker.try_reply();
        if state.demo.tick_delay(now) && state.visible {
            state.render(false, true, self.mtm());
        }
        let (changed, status) = match reply {
            Ok(reply) => {
                if state.demo.deliver(reply) {
                    (true, "Fixture planner finished")
                } else {
                    (false, "Obsolete demo reply discarded")
                }
            }
            Err(TryRecvError::Disconnected) => {
                let waiting = state.demo.waiting();
                state.demo.worker_failed();
                (waiting, "Fixture planner stopped")
            }
            Err(TryRecvError::Empty) => return,
        };
        if changed && state.visible {
            state.render(false, true, self.mtm());
        }
        state
            .menus
            .worker_status
            .setTitle(&NSString::from_str(status));
        state.menus.delay.setEnabled(true);
        state.stop_polling();
        state.worker.take();
    }

    fn set_shortcut(&self, index: usize) {
        let mut state = self.ivars().borrow_mut();
        let result = state.hotkeys.as_mut().map(|hotkeys| hotkeys.remap(index));
        if result == Some(Ok(())) {
            NSUserDefaults::standardUserDefaults()
                .setInteger_forKey(index as isize, &NSString::from_str(ASK_KEY));
        }
        state
            .menus
            .shortcut_status(state.hotkeys.as_ref(), result.and_then(Result::err));
    }

    fn observe(&self) {
        let global = NSNotificationCenter::defaultCenter();
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        let distributed = NSDistributedNotificationCenter::defaultCenter();
        // SAFETY: System and workspace notifications below arrive on the main loop and
        // pass one NSNotification. The observer remains retained until shutdown removes it.
        unsafe {
            for (name, callback) in [
                (
                    NSApplicationDidChangeScreenParametersNotification,
                    sel!(redraw:),
                ),
                (NSSystemColorsDidChangeNotification, sel!(redraw:)),
                (NSApplicationWillTerminateNotification, sel!(terminating:)),
            ] {
                global.addObserver_selector_name_object(self, callback, Some(name), None);
            }
            for (name, callback) in [
                (NSWorkspaceWillSleepNotification, sel!(suspend:)),
                (NSWorkspaceScreensDidSleepNotification, sel!(suspend:)),
                (
                    NSWorkspaceSessionDidResignActiveNotification,
                    sel!(suspend:),
                ),
                (
                    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
                    sel!(redraw:),
                ),
            ] {
                workspace.addObserver_selector_name_object(self, callback, Some(name), None);
            }
            // Supplemental lock and appearance signals; workspace observers remain independent.
            for (name, callback) in [
                ("com.apple.screenIsLocked", sel!(suspend:)),
                ("AppleInterfaceThemeChangedNotification", sel!(redraw:)),
            ] {
                distributed.addObserver_selector_name_object(
                    self,
                    callback,
                    Some(&NSString::from_str(name)),
                    None,
                );
            }
        }
    }

    fn shutdown(&self) -> Option<DelayedWorker> {
        skydive::stop();
        let mut state = self.ivars().borrow_mut();
        if state.shutting_down {
            return None;
        }
        state.shutting_down = true;
        state.demo.stop();
        state.stop_guide();
        state.panels.clear_input();
        state.panels.hide();
        state.restore_focus(true);
        state.stop_frames();
        state.stop_polling();
        state.hotkeys.take();
        state.menus.uninstall();
        if let Some(worker) = state.worker.as_mut() {
            worker.request_shutdown();
        }
        // SAFETY: The matching registrations were made in observe on this main thread.
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver(self);
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver(self);
            NSDistributedNotificationCenter::defaultCenter().removeObserver(self);
        }
        state.worker.take()
    }
}

impl State {
    fn render(&self, choose_display: bool, animate: bool, mtm: MainThreadMarker) {
        self.panels
            .render(self.demo.view(), choose_display, animate, mtm);
        self.render_guide(mtm);
    }

    fn render_guide(&self, mtm: MainThreadMarker) {
        if let Some(guide) = self.guide.as_ref() {
            self.panels.guide_status(&guide.status);
            self.panels.guide_outline(guide.outline, mtm);
        } else if let Some(notice) = self.guide_notice {
            self.panels.guide_status(notice);
            self.panels.guide_outline(None, mtm);
        }
    }

    fn stop_guide(&mut self) {
        self.guide = None;
        self.guide_notice = None;
        if let Some(timer) = self.guide_timer.take() {
            timer.invalidate();
        }
        self.menus
            .guide_status
            .setTitle(&NSString::from_str("Guide idle"));
        self.menus
            .capture_status
            .setTitle(&NSString::from_str("Capture idle · AX-only Guide"));
    }

    fn stop_frames(&mut self) {
        if let Some((link, _)) = self.frames.take() {
            link.invalidate();
        }
        self.metrics.end();
        for (item, label) in self.menus.metrics.iter().zip(self.metrics.describe()) {
            item.setTitle(&NSString::from_str(&label));
        }
    }

    fn stop_polling(&mut self) {
        if let Some(timer) = self.poll_timer.take() {
            timer.invalidate();
        }
    }

    fn remember_focus(&mut self) {
        if let Some(frontmost) = NSWorkspace::sharedWorkspace().frontmostApplication()
            && frontmost.processIdentifier()
                != NSRunningApplication::currentApplication().processIdentifier()
        {
            self.previous_app = Some(frontmost);
        }
    }

    fn restore_focus(&mut self, restore: bool) {
        let previous = self.previous_app.take();
        let current = NSRunningApplication::currentApplication();
        if restore
            && current.isActive()
            && let Some(previous) = previous
            && !previous.isTerminated()
        {
            previous
                .activateFromApplication_options(&current, NSApplicationActivationOptions::empty());
        }
    }
}
