use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAlert, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
    NSButton, NSSecureTextField, NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::cell::Cell;

const LABELS: [&str; 3] = ["November report", "December report", "Annual report"];

pub(in crate::native) struct FixtureState {
    rows: [Retained<NSTextField>; LABELS.len()],
    reversed: Cell<bool>,
    renamed: Cell<bool>,
    duplicated: Cell<bool>,
}

define_class!(
    // SAFETY: This controller and its selectors stay on the fixture's main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploGuideFixture"]
    #[ivars = FixtureState]
    struct Fixture;

    impl Fixture {
        #[unsafe(method(reorder:))]
        fn reorder(&self, _: Option<&AnyObject>) {
            let state = self.ivars();
            state.reversed.set(!state.reversed.get());
            state.layout();
        }

        #[unsafe(method(rename:))]
        fn rename(&self, _: Option<&AnyObject>) {
            let state = self.ivars();
            state.renamed.set(!state.renamed.get());
            state.layout();
        }

        #[unsafe(method(duplicate:))]
        fn duplicate(&self, _: Option<&AnyObject>) {
            let state = self.ivars();
            state.duplicated.set(!state.duplicated.get());
            state.layout();
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _: Option<&AnyObject>) {
            NSApplication::sharedApplication(self.mtm()).stop(None);
        }

        #[unsafe(method(dialog:))]
        fn dialog(&self, _: Option<&AnyObject>) {
            let dialog = NSAlert::new(self.mtm());
            dialog.setMessageText(&NSString::from_str("December report"));
            dialog.setInformativeText(&NSString::from_str("Synthetic dialog outside the selected window"));
            dialog.addButtonWithTitle(&NSString::from_str("Close"));
            dialog.runModal();
        }
    }
);

impl FixtureState {
    fn layout(&self) {
        for (index, row) in self.rows.iter().enumerate() {
            let slot = if self.reversed.get() {
                (index + 1) % self.rows.len()
            } else {
                index
            };
            row.setFrame(rect(24., 174. - slot as f64 * 36., 280., 26.));
            let label = match index {
                1 if self.renamed.get() => "Winter summary",
                2 if self.duplicated.get() => "December report",
                _ => LABELS[index],
            };
            let label = NSString::from_str(label);
            row.setStringValue(&label);
            row.setAccessibilityLabel(Some(&label));
        }
    }
}

pub(crate) fn run_fixture() -> u8 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 1;
    };
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        if !app.setActivationPolicy(NSApplicationActivationPolicy::Regular) {
            return 1;
        }
        let frame = rect(0., 0., 480., 224.);
        // SAFETY: This titled fixture is created and retained on the main thread.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled | NSWindowStyleMask::Miniaturizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setTitle(&NSString::from_str(
            "Piplo Guide Fixture · Synthetic Reports",
        ));
        let root = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let rows = std::array::from_fn(|i| {
            let row = NSTextField::labelWithString(&NSString::from_str(LABELS[i]), mtm);
            root.addSubview(&row);
            row
        });
        let secure = NSSecureTextField::initWithFrame(
            NSSecureTextField::alloc(mtm),
            rect(24., 56., 160., 24.),
        );
        secure.setStringValue(&NSString::from_str("December report"));
        secure.setAccessibilityLabel(Some(&NSString::from_str("Synthetic secure field")));
        root.addSubview(&secure);
        let state = FixtureState {
            rows,
            reversed: Cell::new(false),
            renamed: Cell::new(false),
            duplicated: Cell::new(false),
        };
        state.layout();
        // SAFETY: Initialize the main-thread target before connecting actions; kept live while run() executes.
        let controller: Retained<Fixture> =
            unsafe { msg_send![super(Fixture::alloc(mtm).set_ivars(state)), init] };
        for (i, (title, selector)) in [
            ("Reorder", sel!(reorder:)),
            ("Rename", sel!(rename:)),
            ("Duplicate", sel!(duplicate:)),
            ("Dialog", sel!(dialog:)),
            ("Quit", sel!(quit:)),
        ]
        .into_iter()
        .enumerate()
        {
            let button = NSButton::initWithFrame(
                NSButton::alloc(mtm),
                rect(12. + i as f64 * 92., 16., 90., 26.),
            );
            button.setTitle(&NSString::from_str(title));
            // SAFETY: Each fixture action accepts exactly one sender on the main thread.
            unsafe {
                button.setTarget(Some(&controller));
                button.setAction(Some(selector));
            }
            root.addSubview(&button);
        }
        window.setContentView(Some(&root));
        window.center();
        window.makeKeyAndOrderFront(None);
        app.activate();
        app.run();
        window.orderOut(None);
        0
    })
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
