use super::{
    ax::{self, InputTarget},
    skydive_screen::display_bounds,
};
use crate::skydive_policy::{DisplayBounds, input_requires_confirmation};
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventType, CGMouseButton, CGScrollEventUnit,
};
use piplo_providers::realtime::{Input, Pointer};

type Position = (f64, f64);
type Frame = (u32, DisplayBounds, u64);
type Events = Vec<CFRetained<CGEvent>>;

enum AccessibilityAction {
    Press,
    Type(String),
}

pub(super) struct Prepared {
    frame: Option<Frame>,
    at: Option<Position>,
    endpoint: Option<(Position, InputTarget)>,
    target: InputTarget,
    keyboard: bool,
    paired: bool,
    events: Events,
    accessibility: Option<AccessibilityAction>,
    pub cue: String,
    pub marker_only: bool,
    pub review: bool,
    pub description: String,
    pub marker: Option<(Position, bool)>,
}

impl Prepared {
    pub fn new(input: Input, frame: Option<Frame>, user: &str) -> Result<Self, &'static str> {
        Self::in_space(input, frame, user, None)
    }

    pub fn pixel_click(
        at: (u32, u32),
        dimensions: (u32, u32),
        frame: Frame,
        user: &str,
    ) -> Result<Self, &'static str> {
        let x = u16::try_from(at.0).map_err(|_| "Invalid display coordinate.")?;
        let y = u16::try_from(at.1).map_err(|_| "Invalid display coordinate.")?;
        Self::in_space(
            Input::Pointer(Pointer::Click, x, y),
            Some(frame),
            user,
            Some(dimensions),
        )
    }

    fn in_space(
        input: Input,
        frame: Option<Frame>,
        user: &str,
        pixels: Option<(u32, u32)>,
    ) -> Result<Self, &'static str> {
        let (cue, marker_only, paired) = match &input {
            Input::Pointer(Pointer::DoubleClick, ..) => ("Double-clicking", false, true),
            Input::Pointer(Pointer::Click | Pointer::RightClick, ..) => ("Clicking", false, false),
            Input::Pointer(Pointer::Move, ..) => ("Pointing", true, false),
            Input::Text(_) => ("Typing", false, true),
            Input::Key(_) => ("Pressing key", false, true),
            Input::Scroll { .. } => ("Scrolling", false, false),
            Input::Drag { .. } => ("Dragging", false, false),
        };
        let frame = if matches!(&input, Input::Text(_) | Input::Key(_)) {
            None
        } else {
            Some(frame.ok_or(
                "Share the display and request that action again; no fresh matching frame.",
            )?)
        };
        let map = |pos: (u16, u16)| {
            frame
                .and_then(|(_, bounds, _)| match pixels {
                    Some(size) => bounds.pixel_point((u32::from(pos.0), u32::from(pos.1)), size),
                    None => bounds.point(pos),
                })
                .ok_or("Invalid display coordinate.")
        };
        let mut events = Vec::new();
        let mut endpoint = None;
        let mut keyboard = false;
        let mut submitting_key = false;
        let mut marker = None;
        let mut accessibility = None;
        let (at, description) = match input {
            Input::Pointer(kind, x, y) => {
                let at = map((x, y))?;
                let (down, up, button) = if kind == Pointer::RightClick {
                    (
                        CGEventType::RightMouseDown,
                        CGEventType::RightMouseUp,
                        CGMouseButton::Right,
                    )
                } else {
                    (
                        CGEventType::LeftMouseDown,
                        CGEventType::LeftMouseUp,
                        CGMouseButton::Left,
                    )
                };
                let click = kind != Pointer::Move;
                if kind == Pointer::Click {
                    accessibility = Some(AccessibilityAction::Press);
                }
                if click {
                    for state in 1..=if kind == Pointer::DoubleClick { 2 } else { 1 } {
                        for event_type in [down, up] {
                            let event = mouse(event_type, at, button)?;
                            CGEvent::set_integer_value_field(
                                Some(&event),
                                CGEventField::MouseEventClickState,
                                state,
                            );
                            events.push(event);
                        }
                    }
                }
                marker = Some((at, click));
                (Some(at), format!("{kind:?} at ({x}, {y})"))
            }
            Input::Drag { from, to } => {
                let start = map(from)?;
                let end = map(to)?;
                endpoint = Some((
                    end,
                    ax::input_target(Some(end))
                        .ok_or("The drop target could not be identified.")?,
                ));
                let button = CGMouseButton::Left;
                events.push(mouse(CGEventType::LeftMouseDown, start, button)?);
                for step in 1..=8 {
                    let mix = |a, b| a + (b - a) * f64::from(step) / 8.;
                    events.push(mouse(
                        CGEventType::LeftMouseDragged,
                        (mix(start.0, end.0), mix(start.1, end.1)),
                        button,
                    )?);
                }
                events.push(mouse(CGEventType::LeftMouseUp, end, button)?);
                marker = Some((end, true));
                (Some(start), format!("Drag from {from:?} to {to:?}"))
            }
            Input::Scroll { at, dx, dy } => {
                let point = map(at)?;
                let event =
                    CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Line, 2, -dy, -dx, 0)
                        .ok_or("Could not create scroll event.")?;
                CGEvent::set_location(Some(&event), CGPoint::new(point.0, point.1));
                events.push(event);
                marker = Some((point, false));
                (Some(point), format!("Scroll at {at:?}"))
            }
            Input::Text(text) => {
                keyboard = true;
                for character in text.chars() {
                    let mut storage = [0; 2];
                    let unicode = character.encode_utf16(&mut storage);
                    for down in [true, false] {
                        let event = keyboard_event(0, down)?;
                        // SAFETY: The bounded UTF-16 slice is valid and CoreGraphics copies it into the event.
                        unsafe {
                            CGEvent::keyboard_set_unicode_string(
                                Some(&event),
                                unicode.len() as u64,
                                unicode.as_ptr(),
                            )
                        };
                        events.push(event);
                    }
                }
                let description = format!("Type {text:?}");
                accessibility = Some(AccessibilityAction::Type(text));
                (None, description)
            }
            Input::Key(combo) => {
                keyboard = true;
                let (code, flags, may_submit) =
                    key(&combo).ok_or("That keyboard shortcut is not allowed.")?;
                submitting_key = may_submit;
                for down in [true, false] {
                    let event = keyboard_event(code, down)?;
                    CGEvent::set_flags(Some(&event), flags);
                    events.push(event);
                }
                (None, format!("Press {combo}"))
            }
        };
        let target =
            ax::input_target(at).ok_or("The Accessibility target could not be identified.")?;
        if endpoint
            .as_ref()
            .is_some_and(|(_, end)| end.pid != target.pid)
        {
            return Err("Dragging between applications is not supported.");
        }
        if keyboard {
            marker = target.center().map(|at| (at, false));
        }
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid)
            .and_then(|app| app.bundleIdentifier())
            .map(|id| id.to_string())
            .ok_or("Could not identify the target app.")?;
        if keyboard
            && [
                "com.apple.Terminal",
                "com.googlecode.iterm2",
                "dev.warp.Warp-Stable",
                "com.apple.ScriptEditor2",
            ]
            .contains(&app.as_str())
        {
            return Err("Keyboard automation is not available in terminals or script editors.");
        }
        let click = marker.is_some_and(|(_, click)| click);
        let review = input_requires_confirmation(
            user,
            &target.label,
            target.secure,
            click && target.label.trim().is_empty(),
            submitting_key,
        ) || endpoint.as_ref().is_some_and(|(_, end)| {
            input_requires_confirmation(
                "",
                &end.label,
                end.secure,
                end.label.trim().is_empty(),
                false,
            )
        });
        let label = if target.label.is_empty() {
            &target.role
        } else {
            &target.label
        };
        let description = format!(
            "{description} in {app}: {}",
            label.chars().take(100).collect::<String>()
        );
        let cue = format!(
            "Piplo · {cue} {}",
            label.chars().take(32).collect::<String>()
        );
        Ok(Self {
            frame,
            at,
            endpoint,
            target,
            keyboard,
            paired,
            events,
            accessibility,
            cue,
            marker_only,
            review,
            description,
            marker,
        })
    }

    pub fn dispatch(
        self,
        fresh: impl Fn() -> bool,
        current: Option<Frame>,
    ) -> Result<(), &'static str> {
        let target = self.target;
        if !fresh()
            || self.frame.is_some_and(|(id, bounds, _)| {
                self.frame != current || display_bounds(id) != bounds
            })
            || ax::input_target(self.at).as_ref() != Some(&target)
            || self
                .endpoint
                .as_ref()
                .is_some_and(|(at, end)| ax::input_target(Some(*at)).as_ref() != Some(end))
            || (self.keyboard
                && NSWorkspace::sharedWorkspace()
                    .frontmostApplication()
                    .is_none_or(|app| app.processIdentifier() != target.pid))
            || !fresh()
        {
            return Err("The turn, focus, or target changed. No input sent.");
        }
        match self.accessibility {
            Some(AccessibilityAction::Press) if target.press()? => return Ok(()),
            Some(AccessibilityAction::Type(text)) if target.replace_selection(&text, &fresh)? => {
                return Ok(());
            }
            _ => {}
        }
        for (index, event) in self.events.iter().enumerate() {
            // Keep a matching release after cancellation; never begin another key or mouse gesture.
            if (index == 0 || self.paired && index % 2 == 0) && !fresh() {
                return Err("Interrupted; remaining events were not sent.");
            }
            CGEvent::post_to_pid(target.pid, Some(event));
        }
        Ok(())
    }
}

fn mouse(
    kind: CGEventType,
    (x, y): Position,
    button: CGMouseButton,
) -> Result<CFRetained<CGEvent>, &'static str> {
    CGEvent::new_mouse_event(None, kind, CGPoint::new(x, y), button)
        .ok_or("Could not create mouse event.")
}

fn keyboard_event(code: u16, down: bool) -> Result<CFRetained<CGEvent>, &'static str> {
    CGEvent::new_keyboard_event(None, code, down).ok_or("Could not create keyboard event.")
}

fn key(combo: &str) -> Option<(u16, CGEventFlags, bool)> {
    let plain = CGEventFlags::empty();
    let shift = CGEventFlags::MaskShift;
    let command = CGEventFlags::MaskCommand;
    Some(match combo.to_ascii_lowercase().as_str() {
        "tab" => (48, plain, false),
        "shift+tab" => (48, shift, false),
        "escape" | "esc" => (53, plain, false),
        "enter" | "return" => (36, plain, true),
        "space" => (49, plain, true),
        "backspace" => (51, plain, true),
        "delete" => (117, plain, true),
        "left" | "arrowleft" => (123, plain, false),
        "right" | "arrowright" => (124, plain, false),
        "down" | "arrowdown" => (125, plain, false),
        "up" | "arrowup" => (126, plain, false),
        "cmd+a" => (0, command, false),
        "cmd+c" => (8, command, false),
        "cmd+z" => (6, command, true),
        "cmd+shift+z" => (6, command | shift, true),
        _ => return None,
    })
}
