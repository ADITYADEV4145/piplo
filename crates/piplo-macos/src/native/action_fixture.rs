use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSButton, NSEvent,
    NSEventType, NSRunningApplication, NSTextField, NSView, NSWindow,
    NSWindowDidResignKeyNotification, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSString, NSTimer,
};
use piplo_actions::{
    DocumentId, Expected, Filter, FixtureCapability, Operation, Proposal, Receipt, Row, Snapshot,
    Submission, is_fixture_request,
};
use piplo_perception::{Scope, Window};
use piplo_policy::{Denial, Progress, Session, Staged};
use std::cell::RefCell;
use std::time::Instant;

const ROWS: [(DocumentId, &str, bool, u32); 3] = [
    (DocumentId(11), "December draft · #11", true, 1),
    (DocumentId(12), "December draft · #12 (latest)", true, 2),
    (DocumentId(21), "November draft · #21", false, 3),
];

struct Fixture {
    window: Retained<ActionWindow>,
    rows: [Retained<NSTextField>; ROWS.len()],
    document: Retained<NSTextField>,
    filter: Retained<NSTextField>,
    scope: Scope,
    revision: u64,
    user_epoch: u64,
    rotation: usize,
    tied: bool,
}

impl Fixture {
    fn set_filter(&mut self, filter: Filter) {
        self.filter.setStringValue(&ns(match filter {
            Filter::All => "Filter: all months",
            Filter::December => "Filter: December",
        }));
        for (index, row) in self.rows.iter().enumerate() {
            row.setHidden(filter == Filter::December && !ROWS[index].2);
        }
    }

    fn reset(&mut self) {
        self.set_filter(Filter::All);
        self.document.setTag(0);
        self.document.setStringValue(&ns("Open document: none"));
        self.revision += 1;
    }

    fn reorder(&mut self) {
        self.rotation = (self.rotation + 1) % ROWS.len();
        for (index, row) in self.rows.iter().enumerate() {
            let slot = (index + self.rotation) % ROWS.len();
            row.setFrame(rect(18., 213. - 28. * slot as f64, 540., 22.));
        }
        self.revision += 1;
    }
}

impl FixtureCapability for Fixture {
    fn read_state(&self) -> Snapshot {
        let filter = match self.filter.stringValue().to_string().as_str() {
            "Filter: all months" => Some(Filter::All),
            "Filter: December" => Some(Filter::December),
            _ => None,
        };
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, view)| !view.isHidden())
            .map(|(index, view)| {
                (
                    index,
                    view.frame().origin.y,
                    Row {
                        document: ROWS[index].0,
                        december: ROWS[index].2,
                        enabled: view.isEnabled(),
                        draft_rank: Some(if self.tied && index == 0 {
                            2
                        } else {
                            ROWS[index].3
                        }),
                    },
                )
            })
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        let coherent = self.rows.iter().enumerate().all(|(index, row)| {
            row.isHidden() == (filter == Some(Filter::December) && !ROWS[index].2)
        });
        let tag = self.document.tag();
        let shown = self.document.stringValue();
        let opened = ROWS
            .iter()
            .find(|(id, name, _, _)| {
                isize::try_from(id.0) == Ok(tag)
                    && !self.document.isHidden()
                    && shown.to_string() == format!("Open document: {name}")
            })
            .map(|row| row.0);
        let mut scope = self.scope;
        scope.window.id = u32::try_from(self.window.windowNumber()).unwrap_or(0);
        Snapshot {
            scope,
            revision: self.revision,
            sampled: Instant::now(),
            focused: self.window.isKeyWindow()
                && NSApplication::sharedApplication(self.window.mtm()).isActive(),
            authorized: scope.window.id != 0
                && filter.is_some()
                && coherent
                && (tag == 0 || opened.is_some()),
            user_epoch: self.user_epoch,
            filter_enabled: self.filter.isEnabled(),
            filter: filter.unwrap_or(Filter::All),
            opened,
            rows: rows.into_iter().map(|(_, _, row)| row).collect(),
        }
    }

    fn submit(&mut self, operation: Operation, _: Receipt) -> Submission {
        match operation {
            Operation::SetFilter(filter) => {
                if self.read_state().filter != filter {
                    self.set_filter(filter);
                    self.reorder();
                }
            }
            Operation::OpenDraft(document) => {
                let Some((id, name, _, _)) = ROWS.iter().find(|row| row.0 == document) else {
                    return Submission::Rejected;
                };
                self.document.setTag(id.0 as isize);
                self.document
                    .setStringValue(&ns(&format!("Open document: {name}")));
                self.revision += 1;
            }
        }
        Submission::Submitted
    }
}

struct State {
    fixture: Fixture,
    session: Option<Session>,
    shown: Option<Proposal>,
    timer: Option<Retained<NSTimer>>,
    field: Retained<NSTextField>,
    status: Retained<NSTextField>,
    approve: Retained<NSButton>,
    undo: Retained<NSButton>,
    stop: Retained<NSButton>,
}

impl State {
    fn message(&self, text: &str) {
        self.status.setStringValue(&ns(text));
    }

    fn clear_proposal(&mut self) {
        self.shown = None;
        self.approve.setEnabled(false);
    }

    fn stop(&mut self, started: Instant, reason: &str) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let progress = session.cancel();
        let inhibit = started.elapsed().as_nanos();
        self.clear_proposal();
        self.undo.setEnabled(false);
        match progress {
            Progress::InFlight(receipt) => self.message(&format!(
                "{reason} · receipt #{} still in flight",
                receipt.serial
            )),
            _ => {
                self.session = None;
                self.message(reason);
            }
        }
        println!("fixture_stop_to_inhibition_ns={inhibit}");
    }

    fn begin(&mut self, text: &str) {
        if self.timer.is_some() {
            self.message("Wait for the in-flight action to reconcile");
            return;
        }
        if !is_fixture_request(text) {
            self.message("This fixture accepts only the December report journey");
            return;
        }
        self.clear_proposal();
        self.undo.setEnabled(false);
        self.fixture.scope.generation += 1;
        let state = self.fixture.read_state();
        let now = Instant::now();
        self.session = Some(Session::new(state.scope, now));
        self.stage(Proposal::december(&state, now), &state, now);
    }

    fn stage(&mut self, proposal: Proposal, observed: &Snapshot, now: Instant) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match session.stage(proposal, observed, now) {
            Ok(Staged::Approve) => {
                self.shown = Some(proposal);
                self.approve.setEnabled(true);
                self.message(&match proposal.operation {
                    Operation::SetFilter(Filter::December) => {
                        "Approve: set the fixture filter to December".into()
                    }
                    Operation::SetFilter(Filter::All) => {
                        "Approve: restore the previous filter (all months)".into()
                    }
                    Operation::OpenDraft(id) => format!("Approve: open December draft #{}", id.0),
                });
            }
            Ok(Staged::AlreadyObserved(Expected::Filter(Filter::December))) => self.next(),
            Ok(Staged::AlreadyObserved(Expected::Document(id))) => self.message(&format!(
                "Already open: verified draft #{} (no dispatch)",
                id.0
            )),
            Ok(Staged::AlreadyObserved(_)) => self.message("Previous filter already observed"),
            Err(reason) => self.fail(reason),
        }
    }

    fn next(&mut self) {
        let observed = self.fixture.read_state();
        let now = Instant::now();
        match Proposal::latest(&observed, now) {
            Ok(proposal) => self.stage(proposal, &observed, now),
            Err(error) => {
                self.clear_proposal();
                self.undo.setEnabled(false);
                self.session = None;
                self.message(&format!("No safe latest draft ({error:?}); nothing opened"));
            }
        }
    }

    fn fail(&mut self, reason: Denial) {
        self.clear_proposal();
        self.undo.setEnabled(false);
        self.session = None;
        self.message(&format!(
            "Stopped before dispatch ({reason:?}); start a fresh request"
        ));
    }

    fn dismiss_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }
}

define_class!(
    // SAFETY: The native fixture intercepts only its own main-thread event delivery.
    #[unsafe(super(NSWindow, objc2_app_kit::NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploActionFixtureWindow"]
    #[ivars = RefCell<Option<Weak<Controller>>>]
    struct ActionWindow;

    impl ActionWindow {
        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            let controller = self.ivars().borrow().as_ref().and_then(Weak::load);
            if let Some(controller) = controller && controller.input(event) {
                return;
            }
            // SAFETY: Forward the unmodified AppKit event to NSWindow.
            unsafe { msg_send![super(self), sendEvent: event] }
        }
    }
);

define_class!(
    // SAFETY: Selectors are bound to native controls, timer and notifications on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploActionFixtureController"]
    #[ivars = RefCell<State>]
    struct Controller;

    impl Controller {
        #[unsafe(method(begin:))]
        fn begin(&self, _: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            let text = state.field.stringValue().to_string();
            state.field.setStringValue(&ns(""));
            state.begin(&text);
        }

        #[unsafe(method(approve:))]
        fn approve(&self, _: Option<&AnyObject>) { self.dispatch(); }

        #[unsafe(method(stop:))]
        fn stop(&self, _: Option<&AnyObject>) {
            self.ivars().borrow_mut().stop(Instant::now(), "Stopped");
        }

        #[unsafe(method(undo:))]
        fn undo(&self, _: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            let actual = state.fixture.read_state();
            let now = Instant::now();
            if let Some(session) = state.session.as_ref() {
                match session.undo_proposal(&actual, now) {
                    Ok(proposal) => state.stage(proposal, &actual, now),
                    Err(reason) => state.fail(reason),
                }
            }
        }

        #[unsafe(method(reorder:))]
        fn reorder(&self, _: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            state.fixture.user_epoch += 1;
            state.fixture.reorder();
        }

        #[unsafe(method(tie:))]
        fn tie(&self, _: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            state.fixture.user_epoch += 1;
            state.fixture.tied = !state.fixture.tied;
            let title = if state.fixture.tied { "December draft · #11 (tied rank)" } else { ROWS[0].1 };
            state.fixture.rows[0].setStringValue(&ns(title));
            state.fixture.revision += 1;
        }

        #[unsafe(method(reset:))]
        fn reset(&self, _: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            state.stop(Instant::now(), "Fixture reset");
            state.fixture.user_epoch += 1;
            state.fixture.reset();
        }

        #[unsafe(method(focusLost:))]
        fn focus_lost(&self, _: &NSNotification) {
            if let Ok(mut state) = self.ivars().try_borrow_mut() {
                state.stop(Instant::now(), "Stopped: focus or session changed");
            }
        }

        #[unsafe(method(poll:))]
        fn poll(&self, _: &NSTimer) { self.observe(); }

        #[unsafe(method(quit:))]
        fn quit(&self, _: Option<&AnyObject>) {
            NSApplication::sharedApplication(self.mtm()).stop(None);
        }
    }
);

impl Controller {
    fn input(&self, event: &NSEvent) -> bool {
        let started = Instant::now();
        let kind = event.r#type();
        if !matches!(
            kind,
            NSEventType::LeftMouseDown
                | NSEventType::RightMouseDown
                | NSEventType::OtherMouseDown
                | NSEventType::KeyDown
                | NSEventType::ScrollWheel
        ) {
            return false;
        }
        let mut state = self.ivars().borrow_mut();
        if kind == NSEventType::KeyDown && event.keyCode() == 53 {
            state.stop(started, "Stopped");
            return true;
        }
        if kind == NSEventType::LeftMouseDown {
            let point = event.locationInWindow();
            if hits(&state.stop, point) {
                state.stop(started, "Stopped");
                return true;
            }
            if hits(&state.approve, point) || hits(&state.undo, point) {
                return false;
            }
        }
        state.stop(started, "Stopped: user took over");
        false
    }

    fn dispatch(&self) {
        let mut owner = self.ivars().borrow_mut();
        let state = &mut *owner;
        let Some(proposal) = state.shown else { return };
        state.clear_proposal();
        state.undo.setEnabled(false);
        let Some(session) = state.session.as_mut() else {
            return;
        };
        let started = Instant::now();
        match session
            .approve(proposal, started)
            .and_then(|token| session.dispatch(token, &mut state.fixture, Instant::now()))
        {
            Ok(receipt) => {
                state.message(&format!(
                    "Receipt #{} · {:?} in flight",
                    receipt.serial, receipt.purpose
                ));
                // SAFETY: The registered selector accepts this main-thread timer.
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
                state.timer = Some(timer);
            }
            Err(reason) => state.fail(reason),
        }
    }

    fn observe(&self) {
        let mut owner = self.ivars().borrow_mut();
        let state = &mut *owner;
        let Some(session) = state.session.as_mut() else {
            state.dismiss_timer();
            return;
        };
        let now = Instant::now();
        match session.poll(&state.fixture, now) {
            Progress::InFlight(_) => {}
            Progress::Verified {
                receipt,
                observed,
                stopped,
            } => {
                state.dismiss_timer();
                println!(
                    "fixture_verified receipt={} purpose={:?} stopped={stopped}",
                    receipt.serial, receipt.purpose
                );
                if stopped {
                    state.session = None;
                    state.message("Stopped; the already dispatched effect was observed");
                    return;
                }
                match observed {
                    Expected::Filter(Filter::December) => state.next(),
                    Expected::Document(id) => {
                        state.message(&format!(
                            "Verified document #{} from the visible fixture state",
                            id.0
                        ));
                        if let Some(session) = state.session.as_ref() {
                            state.undo.setEnabled(
                                session
                                    .undo_proposal(&state.fixture.read_state(), Instant::now())
                                    .is_ok(),
                            );
                        }
                    }
                    Expected::Filter(Filter::All) => {
                        state.message("Verified previous filter restored; document left open")
                    }
                }
            }
            Progress::RetryAvailable(receipt) => {
                state.dismiss_timer();
                println!("fixture_retry_available receipt={}", receipt.serial);
                let observed = state.fixture.read_state();
                state.stage(
                    Proposal::december(&observed, now),
                    &observed,
                    now.max(observed.sampled),
                );
            }
            Progress::Uncertain(receipt) => {
                state.dismiss_timer();
                state.session = None;
                state.message(&format!(
                    "Receipt #{} uncertain; no further action",
                    receipt.serial
                ));
            }
            Progress::Idle => state.dismiss_timer(),
        }
    }
}

fn hits(button: &NSButton, point: NSPoint) -> bool {
    let frame = button.frame();
    button.isEnabled()
        && point.x >= frame.origin.x
        && point.y >= frame.origin.y
        && point.x < frame.origin.x + frame.size.width
        && point.y < frame.origin.y + frame.size.height
}

pub(crate) fn run_action_fixture() -> u8 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 1;
    };
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        if !app.setActivationPolicy(NSApplicationActivationPolicy::Regular) {
            return 1;
        }
        let frame = rect(0., 0., 580., 340.);
        // SAFETY: This initializer constructs a titled main-thread-only NSWindow subclass.
        let window: Retained<ActionWindow> = unsafe {
            msg_send![super(ActionWindow::alloc(mtm).set_ivars(RefCell::new(None))),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Titled,
                backing: NSBackingStoreType::Buffered,
                defer: false]
        };
        window.setTitle(&ns("Piplo · Verified action fixture (synthetic data)"));
        let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
        window.setContentView(Some(&root));
        let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(18., 290., 540., 26.));
        field.setPlaceholderString(Some(&ns(
            "Filter reports to December and open the latest draft",
        )));
        root.addSubview(&field);
        let status = label(
            &root,
            "Type the fixture request and press Return",
            253.,
            mtm,
        );
        let filter = label(&root, "", 235., mtm);
        let rows = ROWS.map(|(_, name, _, _)| label(&root, name, 0., mtm));
        let document = label(&root, "", 112., mtm);
        let approve = button(&root, "Approve step", 10., 63., mtm);
        let stop = button(&root, "Stop (Esc)", 144., 63., mtm);
        let undo = button(&root, "Undo filter", 278., 63., mtm);
        let reorder = button(&root, "Reorder", 10., 18., mtm);
        let tie = button(&root, "Toggle tie", 144., 18., mtm);
        let reset = button(&root, "Reset fixture", 278., 18., mtm);
        let quit = button(&root, "Quit", 412., 18., mtm);
        approve.setEnabled(false);
        undo.setEnabled(false);
        let process = NSRunningApplication::currentApplication();
        let Some(started) = process.launchDate() else {
            return 1;
        };
        let scope = Scope {
            window: Window {
                pid: process.processIdentifier(),
                process_started: started.timeIntervalSince1970().to_bits(),
                id: 0,
            },
            generation: 0,
        };
        let mut fixture = Fixture {
            window: window.clone(),
            rows,
            document,
            filter,
            scope,
            revision: 0,
            user_epoch: 0,
            rotation: 0,
            tied: false,
        };
        fixture.reset();
        fixture.reorder();
        let state = State {
            fixture,
            session: None,
            shown: None,
            timer: None,
            field: field.clone(),
            status,
            approve: approve.clone(),
            undo: undo.clone(),
            stop: stop.clone(),
        };
        // SAFETY: Bind only fixed selectors and retain the target until after the run loop.
        let controller: Retained<Controller> = unsafe {
            msg_send![
                super(Controller::alloc(mtm).set_ivars(RefCell::new(state))),
                init
            ]
        };
        *window.ivars().borrow_mut() = Some(Weak::new(&controller));
        let global = NSNotificationCenter::defaultCenter();
        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        unsafe {
            field.setTarget(Some(&controller));
            field.setAction(Some(sel!(begin:)));
            for (button, selector) in [
                (&approve, sel!(approve:)),
                (&stop, sel!(stop:)),
                (&undo, sel!(undo:)),
                (&reorder, sel!(reorder:)),
                (&tie, sel!(tie:)),
                (&reset, sel!(reset:)),
                (&quit, sel!(quit:)),
            ] {
                button.setTarget(Some(&controller));
                button.setAction(Some(selector));
            }
            global.addObserver_selector_name_object(
                &controller,
                sel!(focusLost:),
                Some(NSWindowDidResignKeyNotification),
                Some(&window),
            );
            workspace.addObserver_selector_name_object(
                &controller,
                sel!(focusLost:),
                Some(NSWorkspaceWillSleepNotification),
                None,
            );
        }
        window.center();
        window.setInitialFirstResponder(Some(&field));
        window.makeKeyAndOrderFront(None);
        app.activate();
        app.run();
        unsafe {
            global.removeObserver(&controller);
            workspace.removeObserver(&controller);
        }
        {
            let mut state = controller.ivars().borrow_mut();
            state.stop(Instant::now(), "Fixture closed");
            state.dismiss_timer();
        }
        window.orderOut(None);
        0
    })
}

fn label(root: &NSView, text: &str, y: f64, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let view = NSTextField::labelWithString(&ns(text), mtm);
    view.setFrame(rect(18., y, 540., 22.));
    root.addSubview(&view);
    view
}

fn button(root: &NSView, title: &str, x: f64, y: f64, mtm: MainThreadMarker) -> Retained<NSButton> {
    let button = NSButton::initWithFrame(NSButton::alloc(mtm), rect(x, y, 128., 28.));
    button.setTitle(&ns(title));
    root.addSubview(&button);
    button
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

fn ns(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}
