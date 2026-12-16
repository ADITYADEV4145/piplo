use super::shortcuts::{Hotkeys, STOP};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSWorkspace, NSWorkspaceScreensDidSleepNotification,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSArray, NSNotification, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer, NSURL,
};
use piplo_workflows::{Draft, Receipt, Scope};
use std::{
    cell::RefCell,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

struct State {
    item: Retained<NSStatusItem>,
    detail: Retained<NSMenuItem>,
    stop_item: Retained<NSMenuItem>,
    undo_item: Retained<NSMenuItem>,
    reveal_item: Retained<NSMenuItem>,
    done_item: Retained<NSMenuItem>,
    stop: Arc<AtomicBool>,
    output: Arc<Scope>,
    phase: Phase,
    receipt: Option<Receipt>,
    failed: bool,
}

enum Phase {
    Waiting {
        at: Instant,
        source: Scope,
        draft: Box<Draft>,
    },
    Writing {
        pid: i32,
        replies: Receiver<io::Result<Receipt>>,
    },
    Finished,
}

thread_local! {
    static ACTIVE: RefCell<Option<Weak<Active>>> = const { RefCell::new(None) };
}

pub(super) fn stop_from_hotkey() -> bool {
    if let Some(active) = ACTIVE.with_borrow(|active| active.as_ref().and_then(Weak::load)) {
        active.request_stop();
        true
    } else {
        false
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploReportStatus"]
    #[ivars = RefCell<State>]
    struct Active;

    impl Active {
        #[unsafe(method(reportTimer:))]
        fn tick(&self, _: &NSTimer) {
            self.ivars().borrow_mut().tick(self.mtm());
        }

        #[unsafe(method(stopReport:))]
        fn stop_request(&self, _: Option<&AnyObject>) {
            self.request_stop();
        }

        #[unsafe(method(suspendReport:))]
        fn suspend(&self, _: &NSNotification) {
            if let Ok(mut state) = self.ivars().try_borrow_mut() {
                state.stop(self.mtm());
            }
        }

        #[unsafe(method(undoReport:))]
        fn undo(&self, _: Option<&AnyObject>) {
            let mut state = self.ivars().borrow_mut();
            let output = Arc::clone(&state.output);
            let Some(receipt) = state.receipt.as_mut() else { return; };
            match receipt.undo(&output) {
                Ok(()) => {
                    let detail = format!("Undo verified: removed {}", receipt.path.display());
                    state.receipt = None;
                    state.undo_item.setEnabled(false);
                    state.reveal_item.setEnabled(false);
                    state.message(self.mtm(), "Undone", &detail);
                }
                Err(error) => state.message(self.mtm(), "Undo refused", &format!("{error}")),
            }
        }

        #[unsafe(method(revealReport:))]
        fn reveal(&self, _: Option<&AnyObject>) {
            let state = self.ivars().borrow();
            if let Some(path) = state.receipt.as_ref().and_then(|receipt| receipt.path.to_str()) {
                let url = NSURL::fileURLWithPath(&NSString::from_str(path));
                NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(
                    &NSArray::from_retained_slice(&[url]),
                );
            }
        }

        #[unsafe(method(closeReport:))]
        fn done(&self, _: Option<&AnyObject>) {
            if matches!(self.ivars().borrow().phase, Phase::Finished) {
                NSApplication::sharedApplication(self.mtm()).stop(None);
            }
        }
    }
);

impl Active {
    fn request_stop(&self) {
        self.ivars().borrow_mut().stop(self.mtm());
    }
}

impl State {
    fn message(&self, mtm: MainThreadMarker, label: &str, detail: &str) {
        let text = NSString::from_str(detail);
        if let Some(button) = self.item.button(mtm) {
            button.setTitle(&NSString::from_str(&format!("Piplo · {label}")));
            button.setToolTip(Some(&text));
        }
        self.detail.setTitle(&text);
        println!("{detail}");
    }

    fn finish(&mut self) {
        self.phase = Phase::Finished;
        self.stop_item.setEnabled(false);
        self.done_item.setEnabled(true);
    }

    fn stop(&mut self, mtm: MainThreadMarker) {
        if matches!(self.phase, Phase::Finished) || self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        self.stop_item.setEnabled(false);
        if matches!(self.phase, Phase::Waiting { .. }) {
            self.finish();
            self.message(
                mtm,
                "Stopped",
                "Stopped before writing. No draft was created.",
            );
        } else {
            self.message(
                mtm,
                "Stopping",
                "Stop requested. Waiting for the verified outcome.",
            );
        }
    }

    fn tick(&mut self, mtm: MainThreadMarker) {
        match &self.phase {
            Phase::Waiting { at, .. } if Instant::now() >= *at => {
                let Some(pid) = textedit_pid() else {
                    self.finish();
                    self.failed = true;
                    self.message(mtm, "Needs attention", "TextEdit was not frontmost. Nothing written. Close and retry with a disposable document focused.");
                    return;
                };
                let Phase::Waiting {
                    source, mut draft, ..
                } = std::mem::replace(&mut self.phase, Phase::Finished)
                else {
                    unreachable!()
                };
                let stop = Arc::clone(&self.stop);
                let output = Arc::clone(&self.output);
                let (send, replies) = mpsc::sync_channel(1);
                std::thread::spawn(move || {
                    let _ = send.send(draft.publish(&source, &output, &stop));
                });
                self.phase = Phase::Writing { pid, replies };
                self.message(
                    mtm,
                    "Writing",
                    "Writing and verifying the approved draft without activating another app.",
                );
            }
            Phase::Writing { pid, replies } => {
                let pid = *pid;
                let result = match replies.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => {
                        Err(io::Error::other("draft worker did not return a receipt"))
                    }
                };
                self.finish();
                match result {
                    Ok(receipt) => {
                        let detail = format!(
                            "Verified {} ({} bytes). TextEdit frontmost before and after: {}.",
                            receipt.path.display(),
                            receipt.bytes,
                            textedit_pid() == Some(pid),
                        );
                        self.reveal_item.setEnabled(receipt.path.to_str().is_some());
                        self.undo_item.setEnabled(true);
                        self.receipt = Some(receipt);
                        let label = if self.stop.load(Ordering::Acquire) {
                            "Already written"
                        } else {
                            "Verified"
                        };
                        self.message(mtm, label, &detail);
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        self.message(
                            mtm,
                            "Stopped",
                            "Stopped before publication. No draft was created.",
                        );
                    }
                    Err(error) => {
                        self.failed = true;
                        self.message(mtm, "Check output", &format!("No verified receipt: {error}. Check the selected directory before retrying."));
                    }
                }
            }
            _ => {}
        }
    }
}

fn textedit_pid() -> Option<i32> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    (app.bundleIdentifier()?.to_string() == "com.apple.TextEdit").then(|| app.processIdentifier())
}

fn menu_item(menu: &NSMenu, title: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    menu.addItem(&item);
    item
}

pub(super) fn run(source: Scope, output: Scope, draft: Draft) -> io::Result<()> {
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other("report status requires the main thread"))?;
    let app = NSApplication::sharedApplication(mtm);
    if !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory) {
        return Err(io::Error::other(
            "could not open the inactive report status item",
        ));
    }
    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(NSVariableStatusItemLength);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let detail = menu_item(&menu, "Waiting for TextEdit", mtm);
    let stop_item = menu_item(&menu, "Stop", mtm);
    let undo_item = menu_item(&menu, "Undo unedited draft", mtm);
    let reveal_item = menu_item(&menu, "Reveal in Finder (changes focus)", mtm);
    let done_item = menu_item(&menu, "Close report status", mtm);
    for control in [&detail, &undo_item, &reveal_item, &done_item] {
        control.setEnabled(false);
    }
    item.setMenu(Some(&menu));
    let state = State {
        item,
        detail,
        stop_item,
        undo_item,
        reveal_item,
        done_item,
        stop: Arc::new(AtomicBool::new(false)),
        output: Arc::new(output),
        phase: Phase::Waiting {
            at: Instant::now() + Duration::from_secs(5),
            source,
            draft: Box::new(draft),
        },
        receipt: None,
        failed: false,
    };
    // SAFETY: All controls and callbacks are main-thread only and live through app.run().
    let active: Retained<Active> = unsafe {
        msg_send![
            super(Active::alloc(mtm).set_ivars(RefCell::new(state))),
            init
        ]
    };
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let timer = unsafe {
        let state = active.ivars().borrow();
        for (item, action) in [
            (&state.stop_item, sel!(stopReport:)),
            (&state.undo_item, sel!(undoReport:)),
            (&state.reveal_item, sel!(revealReport:)),
            (&state.done_item, sel!(closeReport:)),
        ] {
            item.setTarget(Some(&active));
            item.setAction(Some(action));
        }
        for notification in [
            NSWorkspaceWillSleepNotification,
            NSWorkspaceScreensDidSleepNotification,
            NSWorkspaceSessionDidResignActiveNotification,
        ] {
            workspace.addObserver_selector_name_object(
                &active,
                sel!(suspendReport:),
                Some(notification),
                None,
            );
        }
        let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
            0.1,
            &active,
            sel!(reportTimer:),
            None,
            true,
        );
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    };
    ACTIVE.with_borrow_mut(|slot| *slot = Some(Weak::new(&active)));
    let keys = Hotkeys::install(mtm).ok();
    let hint = if keys.as_ref().is_some_and(Hotkeys::has_stop) {
        format!(
            "Switch to TextEdit now; Stop in the Piplo menu or use {}.",
            STOP.label
        )
    } else {
        "Switch to TextEdit now; use Stop in the Piplo menu.".into()
    };
    active.ivars().borrow().message(mtm, "Waiting", &hint);
    app.run();
    ACTIVE.with_borrow_mut(|slot| *slot = None);
    timer.invalidate();
    unsafe { workspace.removeObserver(&active) };
    let state = active.ivars().borrow();
    bar.removeStatusItem(&state.item);
    if state.failed {
        Err(io::Error::other("no verified draft was produced"))
    } else {
        Ok(())
    }
}
