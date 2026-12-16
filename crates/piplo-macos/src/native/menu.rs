//! Native status-item menu and user-configurable shortcuts.
#![allow(unsafe_code)]

use super::{
    App,
    shortcuts::{ASK_OPTIONS, Hotkeys, SKYDIVE, STOP},
};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::NSString;

pub(super) struct Menus {
    item: Retained<NSStatusItem>,
    ask: Retained<NSMenuItem>,
    skydive: Retained<NSMenuItem>,
    guide: Retained<NSMenuItem>,
    stop: Retained<NSMenuItem>,
    quit: Retained<NSMenuItem>,
    shortcuts: [Retained<NSMenuItem>; ASK_OPTIONS.len()],
    ask_status: Retained<NSMenuItem>,
    stop_status: Retained<NSMenuItem>,
    pub(super) metrics: [Retained<NSMenuItem>; 2],
    pub(super) worker_status: Retained<NSMenuItem>,
    pub(super) delay: Retained<NSMenuItem>,
    pub(super) guide_status: Retained<NSMenuItem>,
    capture: Retained<NSMenuItem>,
    pub(super) capture_status: Retained<NSMenuItem>,
}

impl Menus {
    pub(super) fn new(mtm: MainThreadMarker) -> Self {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            button.setTitle(&NSString::from_str("Piplo"));
        }
        let root = menu(mtm);
        root.addItem(&disabled("Piplo · Offline", mtm));
        let ask = menu_item("Ask…", mtm);
        root.addItem(&ask);
        let skydive = menu_item("Skydive voice preview…", mtm);
        root.addItem(&skydive);
        let guide = menu_item("Guide focused window…", mtm);
        root.addItem(&guide);
        let stop = menu_item("Stop", mtm);
        root.addItem(&stop);
        root.addItem(&NSMenuItem::separatorItem(mtm));
        let settings = menu(mtm);
        let ask_status = disabled("Ask shortcut unavailable", mtm);
        let stop_status = disabled("Stop: Escape when the panel has focus", mtm);
        settings.addItem(&ask_status);
        let shortcuts = std::array::from_fn(|index| {
            let shortcut = menu_item(ASK_OPTIONS[index].label, mtm);
            shortcut.setTag(index as isize);
            settings.addItem(&shortcut);
            shortcut
        });
        settings.addItem(&NSMenuItem::separatorItem(mtm));
        settings.addItem(&stop_status);
        let settings_item = menu_item("Settings", mtm);
        settings_item.setSubmenu(Some(&settings));
        root.addItem(&settings_item);
        let diagnostics = menu(mtm);
        let metrics = [
            disabled("First frame callback: no samples", mtm),
            disabled("Frame intervals: no samples", mtm),
        ];
        for item in &metrics {
            diagnostics.addItem(item);
        }
        let worker_status = disabled("Fixture planner idle", mtm);
        diagnostics.addItem(&worker_status);
        let guide_status = disabled("Guide idle", mtm);
        diagnostics.addItem(&guide_status);
        let capture_status = disabled("Capture idle · AX-only Guide", mtm);
        diagnostics.addItem(&capture_status);
        let capture = menu_item("Inspect outlined region (Screen Recording)", mtm);
        diagnostics.addItem(&capture);
        let delay = menu_item("Run 10-second delayed planner", mtm);
        diagnostics.addItem(&delay);
        let diagnostics_item = menu_item("Diagnostics", mtm);
        diagnostics_item.setSubmenu(Some(&diagnostics));
        root.addItem(&diagnostics_item);
        root.addItem(&NSMenuItem::separatorItem(mtm));
        let quit = menu_item("Quit Piplo", mtm);
        root.addItem(&quit);
        item.setMenu(Some(&root));
        Self {
            item,
            ask,
            skydive,
            guide,
            stop,
            delay,
            quit,
            shortcuts,
            ask_status,
            stop_status,
            metrics,
            worker_status,
            guide_status,
            capture,
            capture_status,
        }
    }

    pub(super) fn bind(&self, app: &App) {
        // SAFETY: Each target takes one AppKit sender and the menu is uninstalled before release.
        unsafe {
            for (item, action) in [
                (&self.ask, sel!(ask:)),
                (&self.skydive, sel!(skydive:)),
                (&self.guide, sel!(guide:)),
                (&self.capture, sel!(captureRegion:)),
                (&self.stop, sel!(stop:)),
                (&self.delay, sel!(delay:)),
                (&self.quit, sel!(quit:)),
            ] {
                item.setTarget(Some(app));
                item.setAction(Some(action));
            }
            for choice in &self.shortcuts {
                choice.setTarget(Some(app));
                choice.setAction(Some(sel!(remap:)));
            }
        }
    }

    pub(super) fn shortcut_status(&self, hotkeys: Option<&Hotkeys>, conflict: Option<i32>) {
        let index = hotkeys.and_then(Hotkeys::ask_index);
        let label = index.map_or("use menu Ask", |index| ASK_OPTIONS[index].label);
        let message = match conflict {
            Some(status) => format!("Shortcut unavailable ({status}); Ask: {label}"),
            None => format!("Ask: {label}"),
        };
        self.ask_status.setTitle(&NSString::from_str(&message));
        for (choice_index, choice) in self.shortcuts.iter().enumerate() {
            choice.setState(if Some(choice_index) == index {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            choice.setEnabled(hotkeys.is_some());
        }
        let stop = if hotkeys.is_some_and(Hotkeys::has_stop) {
            format!("Stop: {} globally, or Escape in panel", STOP.label)
        } else {
            "Global Stop unavailable; Escape in panel or use menu Stop".into()
        };
        self.stop_status.setTitle(&NSString::from_str(&stop));
        let skydive = if hotkeys.is_some_and(Hotkeys::has_skydive) {
            format!("Skydive voice preview…  ({})", SKYDIVE.label)
        } else {
            "Skydive voice preview…".into()
        };
        self.skydive.setTitle(&NSString::from_str(&skydive));
    }

    pub(super) fn uninstall(&self) {
        self.item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

fn menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    menu
}

fn menu_item(title: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    item
}

fn disabled(title: &str, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = menu_item(title, mtm);
    item.setEnabled(false);
    item
}
