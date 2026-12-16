use super::{
    ax::{ChangeWatch, press_fixture, trusted},
    panel::Panels,
};
use crate::FixtureMode;
use dispatch2::DispatchQueue;
use objc2::rc::{Retained, Weak, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityLayoutChangedNotification, NSAccessibilityPostNotification,
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSButton, NSEvent,
    NSEventModifierFlags, NSEventType, NSScreen, NSScrollView, NSTextField, NSView, NSWindow,
    NSWindowDidMoveNotification, NSWindowDidResignKeyNotification, NSWindowStyleMask, NSWorkspace,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSString, NSTimer,
};
use piplo_actions::{
    DocumentId, Expected, Filter, FixtureCapability, FixtureNote, Operation, Proposal, Purpose,
    Receipt, ReportControls, ReportPage, Retry, Row, Snapshot, Submission, is_fixture_request,
};
use piplo_perception::{Element, Guidance, Guide, Observation, Rect, Role, Scope, Source, Window};
use piplo_policy::{Denial, Progress, Session, Staged};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const REQUEST: &str = "Filter reports to December and open the latest draft";
const TRIALS: usize = 30;
const NOTE: &str = "Review December reports";
const PAGE_OFFSET: f64 = 20.;
#[derive(Clone, Copy, Debug, PartialEq)]
struct ClickTarget {
    document: DocumentId,
    frame: NSRect,
}

impl ClickTarget {
    fn point(self) -> NSPoint {
        NSPoint::new(
            self.frame.origin.x + self.frame.size.width / 2.,
            self.frame.origin.y + self.frame.size.height / 2.,
        )
    }
}

#[derive(Default)]
struct LocalButton(Cell<Option<DocumentId>>);

impl LocalButton {
    fn press(&self, target: DocumentId) -> LocalPress<'_> {
        self.0.set(Some(target));
        LocalPress(self)
    }

    fn release(&self) -> Option<DocumentId> {
        self.0.take()
    }
}

struct LocalPress<'a>(&'a LocalButton);

impl Drop for LocalPress<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

thread_local! {
    static FIXTURE_CONTROLLER: RefCell<Option<Weak<Controller>>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, Debug)]
enum Wake {
    Accessibility,
    Poll,
}

#[derive(Clone, Copy)]
enum Step {
    Start,
    Cancel,
    Filter,
    Open,
    Check,
}

struct Script {
    step: Step,
    seed: u64,
    trial: usize,
    deadline: Instant,
    stops: Vec<u128>,
    readbacks: Vec<u128>,
}

impl Script {
    fn new() -> Self {
        Self {
            step: Step::Start,
            seed: 8213,
            trial: 0,
            deadline: Instant::now() + Duration::from_secs(45),
            stops: Vec::with_capacity(TRIALS),
            readbacks: Vec::with_capacity(TRIALS * 2),
        }
    }

    fn delay(&mut self) -> f64 {
        self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        0.03 + ((self.seed >> 32) % 90) as f64 / 1000.
    }
}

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
    note: Retained<NSTextField>,
    selection: Retained<NSTextField>,
    list: Retained<NSScrollView>,
    scope: Scope,
    revision: u64,
    user_epoch: u64,
    rotation: usize,
    tied: bool,
    foreground_drive: bool,
    click_confirmation: Option<ClickTarget>,
    drive_button: LocalButton,
    background_ax: bool,
    ax_admission: Option<AxAdmission>,
}

struct AxAdmission {
    button: Retained<NSButton>,
    operation: Operation,
    receipt: Receipt,
}

impl Fixture {
    fn submit_ax(&mut self, operation: Operation, receipt: Receipt) -> Submission {
        if self.ax_admission.is_some()
            || !matches!(
                operation,
                Operation::SetFilter(_) | Operation::ActivateElement(_)
            )
        {
            return Submission::Rejected;
        }
        let Some(controller) = self.window.ivars().borrow().as_ref().and_then(Weak::load) else {
            return Submission::Rejected;
        };
        let Some(root) = self.window.contentView() else {
            return Submission::Rejected;
        };
        let scope = self.read_state().scope;
        let identifier = format!("piplo-approved-{}-{}", scope.generation, receipt.serial);
        let control = button(
            &root,
            "AX executing approved step",
            412.,
            63.,
            self.window.mtm(),
        );
        control.setAccessibilityIdentifier(Some(&ns(&identifier)));
        // SAFETY: The owned controller implements this one-argument AppKit action.
        unsafe {
            control.setTarget(Some(&controller));
            control.setAction(Some(sel!(applyAx:)));
        }
        self.ax_admission = Some(AxAdmission {
            button: control,
            operation,
            receipt,
        });
        if press_fixture(scope.window, identifier, move || {
            DispatchQueue::main().exec_async(move || {
                let controller =
                    FIXTURE_CONTROLLER.with(|slot| slot.borrow().as_ref().and_then(Weak::load));
                if let Some(controller) = controller
                    && let Some(session) = controller.ivars().borrow_mut().session.as_mut()
                {
                    session.acknowledge(scope, receipt);
                }
            });
        })
        .is_err()
        {
            self.disarm_ax();
            return Submission::Rejected;
        }
        Submission::Submitted
    }

    fn disarm_ax(&mut self) {
        if let Some(admission) = self.ax_admission.take() {
            admission.button.removeFromSuperview();
        }
    }

    fn click_target(&self, id: DocumentId) -> Option<ClickTarget> {
        let index = ROWS.iter().position(|row| row.0 == id)?;
        let view = &self.rows[index];
        if view.isHidden()
            || !view.isEnabled()
            || !self.window.isKeyWindow()
            || !NSApplication::sharedApplication(self.window.mtm()).isActive()
        {
            return None;
        }
        let target = ClickTarget {
            document: id,
            frame: view.convertRect_toView(view.bounds(), None),
        };
        self.hit_row(target.point())
            .filter(|hit| *hit == id)
            .map(|_| target)
    }

    fn hit_row(&self, location_in_window: NSPoint) -> Option<DocumentId> {
        let root = self.window.contentView()?;
        // SAFETY: The window owns its attached content view and ancestor hierarchy on this thread.
        let parent = unsafe { root.superview() }?;
        let point = parent.convertPoint_fromView(location_in_window, None);
        let hit = root.hitTest(point)?;
        self.rows.iter().zip(ROWS).find_map(|(row, (id, _, _, _))| {
            let view: &NSView = row;
            std::ptr::eq(view, &*hit).then_some(id)
        })
    }

    fn click(&self, id: DocumentId) -> Option<DocumentId> {
        let target = self
            .click_confirmation
            .filter(|confirmed| confirmed.document == id)?;
        (self.click_target(id)? == target).then_some(())?;
        let event = |kind| {
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, target.point(), NSEventModifierFlags::empty(), 0.,
                self.window.windowNumber(), None, 0, 1, 0.,
            )
        };
        let down = event(NSEventType::LeftMouseDown)?;
        let up = event(NSEventType::LeftMouseUp)?;
        // Deliver privately rather than posting to the event queue or the WindowServer.
        let down = self
            .hit_row(down.locationInWindow())
            .filter(|hit| *hit == id)?;
        let _press = self.drive_button.press(down);
        let up = self.hit_row(up.locationInWindow())?;
        (self.drive_button.release() == Some(up)).then_some(up)
    }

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
        self.note.setStringValue(&ns(""));
        self.selection.setStringValue(&ns("Selected: none"));
        self.selection.setTag(0);
        self.scroll(ReportPage::First);
        self.revision += 1;
    }

    fn scroll(&self, page: ReportPage) {
        let clip = self.list.contentView();
        clip.scrollToPoint(NSPoint::new(
            0.,
            match page {
                ReportPage::First => PAGE_OFFSET,
                ReportPage::Last => 0.,
            },
        ));
        self.list.reflectScrolledClipView(&clip);
    }

    fn reorder(&mut self) {
        self.rotation = (self.rotation + 1) % ROWS.len();
        for (index, row) in self.rows.iter().enumerate() {
            let slot = (index + self.rotation) % ROWS.len();
            row.setFrame(rect(0., 77. - 26. * slot as f64, 540., 22.));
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
        let selected = ROWS
            .iter()
            .find(|(id, _, _, _)| {
                self.selection.tag() == id.0 as isize
                    && self.selection.stringValue().to_string() == format!("Selected: #{}", id.0)
            })
            .map(|row| row.0);
        let y = self.list.contentView().bounds().origin.y;
        Snapshot {
            scope,
            revision: self.revision,
            sampled: Instant::now(),
            focused: self.window.isKeyWindow()
                && NSApplication::sharedApplication(self.window.mtm()).isActive(),
            authorized: scope.window.id != 0
                && (!self.background_ax || trusted(false))
                && filter.is_some()
                && coherent
                && (tag == 0 || opened.is_some()),
            user_epoch: self.user_epoch,
            filter_enabled: self.filter.isEnabled(),
            filter: filter.unwrap_or(Filter::All),
            opened,
            controls: ReportControls {
                note: (self.note.stringValue().to_string() == NOTE)
                    .then_some(FixtureNote::ReviewDecember),
                page: if y == PAGE_OFFSET {
                    Some(ReportPage::First)
                } else if y == 0. {
                    Some(ReportPage::Last)
                } else {
                    None
                },
                selected,
            },
            rows: rows.into_iter().map(|(_, _, row)| row).collect(),
        }
    }

    fn submit(&mut self, operation: Operation, receipt: Receipt) -> Submission {
        if self.background_ax {
            return self.submit_ax(operation, receipt);
        }
        self.apply_operation(operation)
    }
}

impl Fixture {
    fn apply_operation(&mut self, operation: Operation) -> Submission {
        match operation {
            Operation::SetFilter(filter) => {
                if self.read_state().filter != filter {
                    self.set_filter(filter);
                    self.reorder();
                }
            }
            Operation::ActivateElement(document) => {
                let document = if self.foreground_drive {
                    let Some(hit) = self.click(document) else {
                        return Submission::Rejected;
                    };
                    hit
                } else {
                    document
                };
                let Some((id, name, _, _)) = ROWS.iter().find(|row| row.0 == document) else {
                    return Submission::Rejected;
                };
                self.document.setTag(id.0 as isize);
                self.document
                    .setStringValue(&ns(&format!("Open document: {name}")));
                self.revision += 1;
            }
            Operation::InsertText(FixtureNote::ReviewDecember) if self.note.isEnabled() => {
                self.note.setStringValue(&ns(NOTE));
                self.revision += 1;
            }
            Operation::Scroll(page) => {
                self.scroll(page);
                self.revision += 1;
            }
            Operation::SelectRow(id)
                if self
                    .read_state()
                    .rows
                    .iter()
                    .any(|row| row.document == id && row.enabled) =>
            {
                self.selection.setTag(id.0 as isize);
                self.selection
                    .setStringValue(&ns(&format!("Selected: #{}", id.0)));
                self.revision += 1;
            }
            _ => return Submission::Rejected,
        }
        Submission::Submitted
    }
}

struct State {
    fixture: Fixture,
    session: Option<Session>,
    shown: Option<Proposal>,
    shown_click: Option<ClickTarget>,
    timer: Option<Retained<NSTimer>>,
    field: Retained<NSTextField>,
    status: Retained<NSTextField>,
    approve: Retained<NSButton>,
    undo: Retained<NSButton>,
    stop: Retained<NSButton>,
    script: Option<Script>,
    script_exit: u8,
    verified: Option<DocumentId>,
    dispatched: Option<Instant>,
    hero: Option<HeroGuide>,
}

struct HeroGuide {
    panels: Panels,
    button: Retained<NSButton>,
    next: Retained<NSButton>,
    shown: bool,
}

fn guide_rect(rect: NSRect, screen_height: f64) -> Rect {
    Rect {
        x: rect.origin.x,
        y: screen_height - rect.origin.y - rect.size.height,
        width: rect.size.width,
        height: rect.size.height,
    }
}

impl State {
    fn message(&self, text: &str) {
        self.status.setStringValue(&ns(text));
    }

    fn clear_proposal(&mut self) {
        self.shown = None;
        self.shown_click = None;
        self.approve.setEnabled(false);
        if let Some(hero) = &self.hero {
            hero.panels.guide_outline(None, self.approve.mtm());
        }
    }

    fn stop(&mut self, started: Instant, reason: &str) -> Option<u128> {
        if self.hero.is_some() {
            self.verified = None;
        }
        self.fixture.drive_button.release();
        self.fixture.disarm_ax();
        let session = self.session.as_mut()?;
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
        Some(inhibit)
    }

    fn begin(&mut self, text: &str) {
        if self.timer.is_some() {
            self.message("Wait for the in-flight action to reconcile");
            return;
        }
        self.clear_proposal();
        self.undo.setEnabled(false);
        self.fixture.scope.generation += 1;
        self.verified = None;
        if let Some(hero) = &mut self.hero {
            hero.shown = false;
            if !is_fixture_request(text) {
                self.message("Enter the invited report filter and open request to start Drive");
                return;
            }
        }
        let state = self.fixture.read_state();
        let now = Instant::now();
        self.session = Some(if self.fixture.background_ax {
            Session::background_ax(state.scope, now)
        } else {
            Session::new(state.scope, now)
        });
        let proposal = match text.trim() {
            _ if is_fixture_request(text) => Proposal::december(&state, now),
            "Focus fixture" => Proposal::new(
                &state,
                now,
                Purpose::InspectFixture,
                Operation::FocusWindow,
                Expected::Focused,
                Retry::Never,
            ),
            "Read fixture" => Proposal::new(
                &state,
                now,
                Purpose::InspectFixture,
                Operation::ReadState,
                Expected::StateRead,
                Retry::Never,
            ),
            "Insert fixture note" => Proposal::new(
                &state,
                now,
                Purpose::EditFixtureNote,
                Operation::InsertText(FixtureNote::ReviewDecember),
                Expected::Note(FixtureNote::ReviewDecember),
                Retry::Never,
            ),
            "Scroll reports up" => Proposal::new(
                &state,
                now,
                Purpose::BrowseReports,
                Operation::Scroll(ReportPage::First),
                Expected::Page(ReportPage::First),
                Retry::Never,
            ),
            "Scroll reports down" => Proposal::new(
                &state,
                now,
                Purpose::BrowseReports,
                Operation::Scroll(ReportPage::Last),
                Expected::Page(ReportPage::Last),
                Retry::Never,
            ),
            "Select draft 12" => Proposal::new(
                &state,
                now,
                Purpose::BrowseReports,
                Operation::SelectRow(DocumentId(12)),
                Expected::Selected(DocumentId(12)),
                Retry::Never,
            ),
            _ => {
                self.fail(Denial::Unsupported);
                return;
            }
        };
        self.stage(proposal, &state, now);
    }

    fn stage(&mut self, proposal: Proposal, observed: &Snapshot, now: Instant) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match session.stage(proposal, observed, now) {
            Ok(Staged::Approve) => {
                if let Operation::ActivateElement(id) = proposal.operation
                    && self.fixture.foreground_drive
                {
                    self.shown_click = self.fixture.click_target(id);
                    if self.shown_click.is_none() {
                        self.fail(Denial::Changed);
                        return;
                    }
                }
                self.shown = Some(proposal);
                self.approve.setEnabled(true);
                self.message(&match proposal.operation {
                    Operation::SetFilter(Filter::December) => {
                        "Approve: set the fixture filter to December".into()
                    }
                    Operation::SetFilter(Filter::All) => {
                        "Approve: restore the previous filter (all months)".into()
                    }
                    Operation::ActivateElement(id) => {
                        if let Some(click) = self.shown_click {
                            let point = click.point();
                            format!(
                                "Approve Drive click: draft #{} at ({:.0}, {:.0})",
                                id.0, point.x, point.y
                            )
                        } else {
                            format!("Approve: open December draft #{}", id.0)
                        }
                    }
                    Operation::InsertText(_) => format!("Approve: insert fixture note ‘{NOTE}’"),
                    Operation::Scroll(page) => format!("Approve: scroll to {page:?} report page"),
                    Operation::SelectRow(id) => format!("Approve: select report row #{}", id.0),
                    Operation::FocusWindow | Operation::ReadState => "Inspect fixture state".into(),
                });
            }
            Ok(Staged::AlreadyObserved(Expected::Filter(Filter::December))) => self.next(),
            Ok(Staged::AlreadyObserved(Expected::Document(id))) => self.message(&format!(
                "Already open: verified draft #{} (no dispatch)",
                id.0
            )),
            Ok(Staged::AlreadyObserved(expected)) => {
                self.message(&format!("Verified: {expected:?} (no dispatch)"))
            }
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
        self.fixture.disarm_ax();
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

        #[unsafe(method(showHeroGuide:))]
        fn show_hero_guide(&self, _: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            let Some(screen) = NSScreen::screens(self.mtm()).firstObject() else { return };
            let Some(hero) = state.hero.as_ref() else { return };
            if !state.fixture.window.isKeyWindow() || !state.approve.isEnabled() {
                hero.panels.guide_outline(None, self.mtm());
                state.message("Guide: enter the invited Drive request first");
                return;
            }
            let window = &state.fixture.window;
            let actual = state.fixture.read_state();
            let height = screen.frame().size.height;
            let label = state.approve.title().to_string();
            let bounds = guide_rect(window.convertRectToScreen(
                state.approve.convertRect_toView(state.approve.bounds(), None)
            ), height);
            let snapshot = Observation {
                scope: actual.scope,
                revision: actual.revision,
                sampled: actual.sampled,
                window_bounds: guide_rect(window.frame(), height),
                elements: vec![Element {
                    role: Role::Button,
                    label,
                    bounds,
                    enabled: Some(true),
                    operations: vec![],
                    source: Source::Fixture,
                    confidence: 1.0,
                }],
            };
            let result = Guide::new(snapshot.scope, "Approve step")
                .and_then(|mut guide| guide.update(&snapshot));
            if let Some(Guidance::Outline(bounds)) = result {
                hero.panels.guide_outline(Some(bounds), self.mtm());
                state.hero.as_mut().unwrap().shown = true;
                state.message("Guide: outlined Approve step. No action was taken.");
            } else {
                hero.panels.guide_outline(None, self.mtm());
                state.message("Guide: the Approve step control is unavailable");
            }
        }

        #[unsafe(method(clearHeroGuide:))]
        fn clear_hero_guide(&self, _: &NSNotification) {
            if let Ok(state) = self.ivars().try_borrow()
                && let Some(hero) = &state.hero {
                hero.panels.guide_outline(None, self.mtm());
            }
        }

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
            if let Ok(mut state) = self.ivars().try_borrow_mut() && !state.fixture.background_ax {
                state.stop(Instant::now(), "Stopped: focus or session changed");
            }
        }

        #[unsafe(method(sleep:))]
        fn sleep(&self, _: &NSNotification) {
            if let Ok(mut state) = self.ivars().try_borrow_mut() {
                state.stop(Instant::now(), "Stopped: system sleeping");
            }
        }

        #[unsafe(method(applyAx:))]
        fn apply_ax(&self, sender: &NSButton) {
            let mut state = self.ivars().borrow_mut();
            let Some(admission) = state.fixture.ax_admission.as_ref() else { return };
            if !std::ptr::eq(sender, &*admission.button) {
                return;
            }
            let (operation, receipt) = (admission.operation, admission.receipt);
            state.fixture.disarm_ax();
            let actual = state.fixture.read_state();
            if state.session.as_mut().is_none_or(|session| {
                session.confirm_deferred(receipt, &actual, Instant::now()).is_err()
            }) {
                return;
            }
            let _ = state.fixture.apply_operation(operation);
            let window = state.fixture.window.clone();
            drop(state);
            // SAFETY: Signal a layout change for this exact, owned fixture window.
            unsafe { NSAccessibilityPostNotification(&window, NSAccessibilityLayoutChangedNotification) };
        }

        #[unsafe(method(poll:))]
        fn poll(&self, _: &NSTimer) { self.observe(Wake::Poll); }

        #[unsafe(method(scriptTick:))]
        fn script_tick(&self, _: &NSTimer) { self.run_script_step(); }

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
                | NSEventType::LeftMouseDragged
                | NSEventType::RightMouseDragged
                | NSEventType::OtherMouseDragged
                | NSEventType::KeyDown
                | NSEventType::FlagsChanged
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
            if hits(&state.approve, point)
                || hits(&state.undo, point)
                || state
                    .hero
                    .as_ref()
                    .is_some_and(|hero| hits(&hero.button, point) || hits(&hero.next, point))
            {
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
        if state.hero.as_ref().is_some_and(|hero| !hero.shown) {
            state.message("Choose Guide: Approve before approving the first Drive step");
            return;
        }
        let click = state.shown_click;
        state.clear_proposal();
        state.undo.setEnabled(false);
        let Some(session) = state.session.as_mut() else {
            return;
        };
        let started = Instant::now();
        state.fixture.click_confirmation = click;
        let result = session
            .approve(proposal, started)
            .and_then(|token| session.dispatch(token, &mut state.fixture, Instant::now()));
        state.fixture.click_confirmation = None;
        match result {
            Ok(receipt) => {
                state.dispatched = Some(started);
                state.message(&format!(
                    "Receipt #{} · {:?} in flight",
                    receipt.serial, receipt.purpose
                ));
                // SAFETY: The registered selector accepts this main-thread timer.
                let timer = unsafe {
                    NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                        0.1,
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
                let window = state.fixture.window.clone();
                drop(owner);
                // SAFETY: This owned AppKit window posts a layout change to accessibility clients.
                unsafe {
                    NSAccessibilityPostNotification(
                        &window,
                        NSAccessibilityLayoutChangedNotification,
                    )
                };
            }
            Err(reason) => state.fail(reason),
        }
    }

    fn observe(&self, wake: Wake) {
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
                if let Some(at) = state.dispatched.take()
                    && let Some(script) = state.script.as_mut()
                {
                    script.readbacks.push(at.elapsed().as_nanos());
                }
                println!(
                    "fixture_verified receipt={} purpose={:?} stopped={stopped} wake={wake:?}",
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
                        state.verified = Some(id);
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
                    expected => state.message(&format!("Verified: {expected:?}")),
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

impl Controller {
    fn schedule_script(&self, delay: f64) {
        // SAFETY: The one-shot timer targets this main-thread controller.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                delay,
                self,
                sel!(scriptTick:),
                None,
                false,
            );
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
    }

    fn run_script_step(&self) {
        let mut state = self.ivars().borrow_mut();
        let Some(mut script) = state.script.take() else {
            return;
        };
        let mut issue_approval = false;
        let mut finished = false;
        let result = if Instant::now() >= script.deadline {
            Err("script deadline expired")
        } else if !state.fixture.read_state().focused {
            Err("fixture lost foreground focus")
        } else {
            match script.step {
                Step::Start => {
                    state.fixture.reset();
                    state.fixture.reorder();
                    state.begin(REQUEST);
                    script.step = Step::Cancel;
                    Ok(())
                }
                Step::Cancel => {
                    let before = state.fixture.read_state();
                    let stop = state.stop(Instant::now(), "Script stopped before dispatch");
                    let after = state.fixture.read_state();
                    if let Some(sample) = stop
                        && state.shown.is_none()
                        && state.timer.is_none()
                        && before.revision == after.revision
                        && after.opened.is_none()
                        && after.filter == Filter::All
                    {
                        script.stops.push(sample);
                        state.begin(REQUEST);
                        script.step = Step::Filter;
                        Ok(())
                    } else {
                        Err("pre-dispatch cancellation did not preserve fixture state")
                    }
                }
                Step::Filter
                    if state
                        .shown
                        .is_some_and(|p| p.operation == Operation::SetFilter(Filter::December)) =>
                {
                    issue_approval = true;
                    script.step = Step::Open;
                    Ok(())
                }
                Step::Open | Step::Check if state.timer.is_some() => Ok(()),
                Step::Open
                    if state.shown.is_some_and(|p| {
                        p.operation == Operation::ActivateElement(DocumentId(12))
                    }) =>
                {
                    issue_approval = true;
                    script.step = Step::Check;
                    Ok(())
                }
                Step::Check
                    if state.verified == Some(DocumentId(12))
                        && state.fixture.read_state().opened == state.verified =>
                {
                    script.trial += 1;
                    finished = script.trial == TRIALS;
                    script.step = Step::Start;
                    Ok(())
                }
                _ => {
                    Err("expected staged or independently verified fixture state was not observed")
                }
            }
        };
        if let Err(reason) = result {
            eprintln!(
                "native fixture: {} / {TRIALS} verified; {reason}",
                script.trial
            );
            self.finish_script();
            return;
        }
        if finished {
            state.script_exit = 0;
            println!("native fixture: {TRIALS} / {TRIALS} verified, seed=8213");
            print_percentiles("stop_to_inhibition_ns", &mut script.stops);
            print_percentiles("dispatch_to_readback_ns", &mut script.readbacks);
            self.finish_script();
            return;
        }
        let delay = script.delay();
        state.script = Some(script);
        drop(state);
        if issue_approval {
            self.dispatch();
        }
        self.schedule_script(delay);
    }

    fn finish_script(&self) {
        let app = NSApplication::sharedApplication(self.mtm());
        app.stop(None);
        // A timer is not an AppKit event; wake only this process's event loop to complete stop.
        if let Some(wake) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined, NSPoint::ZERO, NSEventModifierFlags::empty(),
            0., 0, None, 0, 0, 0,
        ) {
            app.postEvent_atStart(&wake, true);
        }
    }
}

fn print_percentiles(name: &str, samples: &mut [u128]) {
    if samples.is_empty() {
        return;
    }
    samples.sort_unstable();
    let percentile = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
    println!(
        "{name} count={} p50={} p95={}",
        samples.len(),
        percentile(50),
        percentile(95)
    );
}

fn hits(button: &NSButton, point: NSPoint) -> bool {
    let frame = button.frame();
    button.isEnabled()
        && point.x >= frame.origin.x
        && point.y >= frame.origin.y
        && point.x < frame.origin.x + frame.size.width
        && point.y < frame.origin.y + frame.size.height
}

pub(crate) fn run_action_fixture(mode: FixtureMode) -> u8 {
    run_fixture(mode, false)
}

pub(super) fn run_hero_drive() -> u8 {
    run_fixture(FixtureMode::ForegroundDrive, true)
}

fn run_fixture(mode: FixtureMode, hero: bool) -> u8 {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("Piplo action fixture must run on the main thread.");
        return 1;
    };
    autoreleasepool(|_| {
        let scripted = matches!(mode, FixtureMode::Scripted);
        let foreground_drive = matches!(mode, FixtureMode::ForegroundDrive);
        let background_ax = matches!(mode, FixtureMode::BackgroundAx);
        if background_ax && !trusted(false) {
            eprintln!("Background fixture mode requires Accessibility permission; no fallback");
            return 1;
        }
        let app = NSApplication::sharedApplication(mtm);
        if !app.setActivationPolicy(NSApplicationActivationPolicy::Regular) {
            eprintln!(
                "Piplo action fixture could not activate AppKit. Launch from Terminal in a logged-in macOS desktop session."
            );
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
        window.setTitle(&ns(if hero {
            "Piplo · Report demo: Guide and Drive"
        } else if background_ax {
            "Piplo · Background AX fixture (synthetic data)"
        } else if foreground_drive {
            "Piplo · Foreground Drive fixture (synthetic data)"
        } else {
            "Piplo · Verified action fixture (synthetic data)"
        }));
        let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
        window.setContentView(Some(&root));
        let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), rect(18., 290., 540., 26.));
        field.setPlaceholderString(Some(&ns(REQUEST)));
        root.addSubview(&field);
        let status = label(
            &root,
            if hero {
                "Enter the invited request, choose Guide: Approve, then approve both steps."
            } else {
                "Type the fixture request and press Return"
            },
            253.,
            mtm,
        );
        let filter = label(&root, "", 235., mtm);
        let list_frame = rect(18., 124., 540., 84.);
        let list = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), list_frame);
        let content =
            NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., 540., 84. + PAGE_OFFSET));
        let rows = ROWS.map(|(_, name, _, _)| label(&content, name, 0., mtm));
        list.setDocumentView(Some(&content));
        root.addSubview(&list);
        let document = label(&root, "", 101., mtm);
        let note = label(&root, "", 212., mtm);
        let selection = label(&root, "", 41., mtm);
        let approve = button(&root, "Approve step", 10., 63., mtm);
        let stop = button(&root, "Stop (Esc)", 144., 63., mtm);
        let undo = button(&root, "Undo filter", 278., 63., mtm);
        let reorder = button(&root, "Reorder", 10., 18., mtm);
        let tie = button(&root, "Toggle tie", 144., 18., mtm);
        let reset = button(&root, "Reset fixture", 278., 18., mtm);
        let quit = button(
            &root,
            if hero { "Continue / close" } else { "Quit" },
            412.,
            18.,
            mtm,
        );
        let hero_button = hero.then(|| button(&root, "Guide: Approve", 412., 63., mtm));
        approve.setEnabled(false);
        undo.setEnabled(false);
        let (pid, process_started) = super::fixture_process_identity();
        let scope = Scope {
            window: Window {
                pid,
                process_started,
                id: 0,
            },
            generation: 0,
        };
        let mut fixture = Fixture {
            window: window.clone(),
            rows,
            document,
            filter,
            note,
            selection,
            list,
            scope,
            revision: 0,
            user_epoch: 0,
            rotation: 0,
            tied: false,
            foreground_drive,
            click_confirmation: None,
            drive_button: LocalButton::default(),
            background_ax,
            ax_admission: None,
        };
        fixture.reset();
        fixture.reorder();
        let state = State {
            fixture,
            session: None,
            shown: None,
            shown_click: None,
            timer: None,
            field: field.clone(),
            status,
            approve: approve.clone(),
            undo: undo.clone(),
            stop: stop.clone(),
            script: scripted.then(Script::new),
            script_exit: u8::from(scripted),
            verified: None,
            dispatched: None,
            hero: hero_button.as_ref().map(|button| HeroGuide {
                panels: Panels::new(mtm),
                button: button.clone(),
                next: quit.clone(),
                shown: false,
            }),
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
            if let Some(button) = hero_button.as_ref() {
                button.setTarget(Some(&controller));
                button.setAction(Some(sel!(showHeroGuide:)));
                global.addObserver_selector_name_object(
                    &controller,
                    sel!(clearHeroGuide:),
                    Some(NSWindowDidMoveNotification),
                    Some(&window),
                );
            }
            global.addObserver_selector_name_object(
                &controller,
                sel!(focusLost:),
                Some(NSWindowDidResignKeyNotification),
                Some(&window),
            );
            workspace.addObserver_selector_name_object(
                &controller,
                sel!(sleep:),
                Some(NSWorkspaceWillSleepNotification),
                None,
            );
        }
        window.center();
        window.setInitialFirstResponder(Some(&field));
        window.makeKeyAndOrderFront(None);
        app.activate();
        FIXTURE_CONTROLLER.with(|slot| slot.replace(Some(Weak::new(&controller))));
        let window_id = controller
            .ivars()
            .borrow()
            .fixture
            .read_state()
            .scope
            .window;
        let queued = Arc::new(AtomicBool::new(false));
        let observer = ChangeWatch::start(window_id, move || {
            if queued.swap(true, Ordering::AcqRel) {
                return;
            }
            let queued = Arc::clone(&queued);
            DispatchQueue::main().exec_async(move || {
                queued.store(false, Ordering::Release);
                let controller =
                    FIXTURE_CONTROLLER.with(|slot| slot.borrow().as_ref().and_then(Weak::load));
                if let Some(controller) = controller {
                    controller.observe(Wake::Accessibility);
                }
            });
        })
        .ok();
        if scripted {
            controller.schedule_script(0.3);
        }
        app.run();
        drop(observer);
        FIXTURE_CONTROLLER.with(|slot| slot.replace(None));
        unsafe {
            global.removeObserver(&controller);
            workspace.removeObserver(&controller);
        }
        let result = {
            let mut state = controller.ivars().borrow_mut();
            let result = if let Some(hero) = &state.hero {
                let observed = state.fixture.read_state();
                u8::from(
                    !hero.shown
                        || state.verified != Some(DocumentId(12))
                        || observed.opened != state.verified
                        || observed.filter != Filter::December,
                )
            } else {
                state.script_exit
            };
            state.stop(Instant::now(), "Fixture closed");
            state.dismiss_timer();
            result
        };
        window.orderOut(None);
        if result != 0 {
            eprintln!(
                "Piplo action fixture did not finish verification. Run it again and complete the staged report action before closing."
            );
        }
        result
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_drive_button_releases_after_scope_exit_and_unwind() {
        let drive_button = LocalButton::default();
        {
            let _press = drive_button.press(DocumentId(12));
            assert_eq!(drive_button.0.get(), Some(DocumentId(12)));
        }
        assert_eq!(drive_button.release(), None);
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _press = drive_button.press(DocumentId(12));
            panic!("fixture panic");
        }));
        assert!(unwind.is_err());
        assert_eq!(drive_button.release(), None);
    }
}
