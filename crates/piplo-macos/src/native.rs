//! AppKit entry points and run-loop ownership.
#![allow(unsafe_code)]

mod menu;
mod panel;
mod shortcuts;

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

const ASK_KEY: &str = "PiploAskShortcutPreset";
const FRAME_WINDOW: Duration = Duration::from_millis(750);

thread_local! {
    static CONTROLLER: RefCell<Option<Retained<App>>> = const { RefCell::new(None) };
}

pub(super) fn run() -> u8 {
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
        fn stop(&self, _sender: Option<&AnyObject>) { self.dismiss(true, true); }

        #[unsafe(method(submit:))]
        fn submit(&self, _sender: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            if state.shutting_down || !state.visible { return; }
            let entered = state.panels.field.stringValue().to_string();
            state.panels.field.setStringValue(&NSString::from_str(""));
            state.demo.submit(&entered);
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
        fn suspend(&self, _notification: &NSNotification) { self.dismiss(false, false); }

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

    fn start_delay(&self) {
        let mut state = self.ivars().borrow_mut();
        if state.shutting_down || state.worker.is_some() {
            return;
        }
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
        let mut state = self.ivars().borrow_mut();
        if state.shutting_down {
            return None;
        }
        state.shutting_down = true;
        state.demo.stop();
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
