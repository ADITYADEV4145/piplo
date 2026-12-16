//! Application-local Carbon event registration. No keyboard event tap or input permission.
#![allow(unsafe_code)]

use objc2::MainThreadMarker;
use std::ffi::{c_ulong, c_void};
use std::ptr::{NonNull, null_mut};

const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const HOT_KEY_PRESSED: u32 = 6;
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const PIPLO: u32 = u32::from_be_bytes(*b"Pplo");
const NOT_HANDLED: i32 = -9874;
const EXCLUSIVE: u32 = 1;
const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;

#[derive(Clone, Copy)]
pub(super) struct Shortcut {
    pub(super) label: &'static str,
    code: u32,
    modifiers: u32,
}

pub(super) const ASK_OPTIONS: [Shortcut; 3] = [
    Shortcut {
        label: "Control–Shift–Space",
        code: 49,
        modifiers: CONTROL | SHIFT,
    },
    Shortcut {
        label: "Control–Option–K",
        code: 40,
        modifiers: CONTROL | OPTION,
    },
    Shortcut {
        label: "Option–Shift–P",
        code: 35,
        modifiers: OPTION | SHIFT,
    },
];
pub(super) const STOP: Shortcut = Shortcut {
    label: "Control–Shift–Period",
    code: 47,
    modifiers: CONTROL | SHIFT,
};
pub(super) const SKYDIVE: Shortcut = Shortcut {
    label: "Control–Shift–V",
    code: 9,
    modifiers: CONTROL | SHIFT,
};

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[repr(C)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

type EventHandler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        callback: EventHandler,
        count: c_ulong,
        types: *const EventTypeSpec,
        data: *mut c_void,
        handler: *mut *mut c_void,
    ) -> i32;
    fn RemoveEventHandler(handler: *mut c_void) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: *mut c_void,
        options: u32,
        hot_key: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hot_key: *mut c_void) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        size: c_ulong,
        actual_size: *mut c_ulong,
        out: *mut c_void,
    ) -> i32;
}

extern "C" fn receive(_: *mut c_void, event: *mut c_void, _: *mut c_void) -> i32 {
    if event.is_null() || MainThreadMarker::new().is_none() {
        return NOT_HANDLED;
    }
    let mut key = EventHotKeyId {
        signature: 0,
        id: 0,
    };
    // Carbon owns the event for this callback; the out buffer has the exact Carbon ABI size.
    let status = unsafe {
        GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID,
            null_mut(),
            size_of::<EventHotKeyId>() as c_ulong,
            null_mut(),
            (&mut key as *mut EventHotKeyId).cast(),
        )
    };
    if status != 0 || key.signature != PIPLO {
        return NOT_HANDLED;
    }
    match key.id {
        1..=3 => super::handle_hotkey(false),
        10 => super::handle_hotkey(true),
        11 => {
            if let Some(mtm) = MainThreadMarker::new() {
                super::skydive::show(mtm);
            }
        }
        _ => return NOT_HANDLED,
    }
    0
}

pub(super) struct Hotkeys {
    _main_thread: MainThreadMarker,
    target: NonNull<c_void>,
    handler: NonNull<c_void>,
    ask: Option<(usize, Registration)>,
    stop: Option<Registration>,
    skydive: Option<Registration>,
}

impl Hotkeys {
    pub(super) fn install(main_thread: MainThreadMarker) -> Result<Self, i32> {
        // One application target, one handler. The callback has no borrowed userdata.
        let target = NonNull::new(unsafe { GetApplicationEventTarget() }).ok_or(NOT_HANDLED)?;
        let mut handler = null_mut();
        let event_type = EventTypeSpec {
            class: KEYBOARD,
            kind: HOT_KEY_PRESSED,
        };
        let status = unsafe {
            InstallEventHandler(
                target.as_ptr(),
                receive,
                1,
                &event_type,
                null_mut(),
                &mut handler,
            )
        };
        let handler = handle(status, handler)?;
        let stop = register(target, STOP, 10).ok();
        let skydive = register(target, SKYDIVE, 11).ok();
        Ok(Self {
            _main_thread: main_thread,
            target,
            handler,
            ask: None,
            stop,
            skydive,
        })
    }

    pub(super) fn remap(&mut self, index: usize) -> Result<(), i32> {
        if self.ask_index() == Some(index) {
            return Ok(());
        }
        let shortcut = ASK_OPTIONS.get(index).ok_or(NOT_HANDLED)?;
        // Keep the existing registration if macOS rejects the proposed combination.
        let candidate = register(self.target, *shortcut, index as u32 + 1)?;
        self.ask = Some((index, candidate));
        Ok(())
    }

    pub(super) fn ask_index(&self) -> Option<usize> {
        self.ask.as_ref().map(|(index, _)| *index)
    }

    pub(super) fn has_stop(&self) -> bool {
        self.stop.is_some()
    }

    pub(super) fn has_skydive(&self) -> bool {
        self.skydive.is_some()
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.ask.take();
        self.stop.take();
        self.skydive.take();
        // This owns the handler returned by InstallEventHandler on the main thread.
        unsafe {
            RemoveEventHandler(self.handler.as_ptr());
        }
    }
}

struct Registration(NonNull<c_void>);

impl Drop for Registration {
    fn drop(&mut self) {
        // Each registration owns exactly one successful RegisterEventHotKey result.
        unsafe {
            UnregisterEventHotKey(self.0.as_ptr());
        }
    }
}

fn register(target: NonNull<c_void>, shortcut: Shortcut, id: u32) -> Result<Registration, i32> {
    let mut key = null_mut();
    let id = EventHotKeyId {
        signature: PIPLO,
        id,
    };
    // The out pointer is valid through the registration call; the target is app-owned.
    let status = unsafe {
        RegisterEventHotKey(
            shortcut.code,
            shortcut.modifiers,
            id,
            target.as_ptr(),
            EXCLUSIVE,
            &mut key,
        )
    };
    handle(status, key).map(Registration)
}

fn handle(status: i32, pointer: *mut c_void) -> Result<NonNull<c_void>, i32> {
    if status != 0 {
        return Err(status);
    }
    NonNull::new(pointer).ok_or(NOT_HANDLED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combo_choices_do_not_conflict_with_one_another_or_stop() {
        for (index, shortcut) in ASK_OPTIONS.iter().enumerate() {
            assert_ne!(
                (shortcut.code, shortcut.modifiers),
                (STOP.code, STOP.modifiers)
            );
            assert!(
                ASK_OPTIONS[..index]
                    .iter()
                    .all(|prior| (prior.code, prior.modifiers)
                        != (shortcut.code, shortcut.modifiers))
            );
        }
    }
}
