//! Main-thread AppKit windows and presentation. Only the pill can take keyboard focus.
#![allow(unsafe_code)]

use super::App;
use crate::demo::View;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSButton, NSColor, NSEvent,
    NSEventModifierFlags, NSEventType, NSFloatingWindowLevel, NSFont, NSFontTextStyleBody,
    NSFontTextStyleCaption1, NSLineBreakMode, NSPanel, NSScreen, NSTextAlignment, NSTextField,
    NSView, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask,
    NSWorkspace,
};
use objc2_foundation::{NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CABasicAnimation, CALayer, CAMediaTiming, CATransaction};
use piplo_perception::{Rect, Transform};

const EDGE: f64 = 16.0;

define_class!(
    // SAFETY: This main-thread NSPanel subclass adds no storage or lifecycle overrides.
    #[unsafe(super(NSPanel, NSWindow, objc2_app_kit::NSResponder, objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PiploCompanionPanel"]
    pub(super) struct PillPanel;

    impl PillPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if event.r#type() == NSEventType::KeyDown && event.keyCode() == 53 {
                super::handle_hotkey(true);
            } else {
                // SAFETY: Forward the borrowed AppKit event to NSPanel for native handling.
                unsafe { msg_send![super(self), sendEvent: event] }
            }
        }
    }
);

pub(super) struct Panels {
    pub(super) pill: Retained<PillPanel>,
    pub(super) root: Retained<NSView>,
    pub(super) field: Retained<NSTextField>,
    backing: Retained<CALayer>,
    eyes: [Retained<CALayer>; 2],
    status: Retained<NSTextField>,
    ask: Retained<NSButton>,
    stop: Retained<NSButton>,
    approve: Retained<NSButton>,
    sample: Retained<NSPanel>,
    sample_backing: Retained<CALayer>,
    sample_caption: Retained<NSTextField>,
    sample_title: Retained<NSTextField>,
    annotation: Retained<NSPanel>,
    outline: Retained<CALayer>,
}

impl Panels {
    pub(super) fn new(mtm: MainThreadMarker) -> Self {
        // SAFETY: Use the designated NSPanel initializer on its allocated main-thread subclass.
        let pill: Retained<PillPanel> = unsafe {
            msg_send![
                super(PillPanel::alloc(mtm).set_ivars(())), initWithContentRect: rect(0., 0., 52., 52.),
                styleMask: NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered, defer: false
            ]
        };
        configure(&pill, "Piplo Demo", false, 0);
        let (root, backing) = layered_view(mtm);
        pill.setContentView(Some(&root));
        let eyes = [CALayer::new(), CALayer::new()];
        for eye in &eyes {
            eye.setCornerRadius(4.);
            backing.addSublayer(eye);
        }

        let status = label(mtm);
        let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), NSRect::ZERO);
        field.setEditable(true);
        field.setSelectable(true);
        field.setBezeled(true);
        if let Some(cell) = field.cell() {
            cell.setSendsActionOnEndEditing(false);
        }
        field.setPlaceholderString(Some(&NSString::from_str("Find the December report")));
        field.setAccessibilityLabel(Some(&NSString::from_str("Request text, Demo")));
        let ask = button("Ask", mtm);
        ask.setTitle(&NSString::from_str(""));
        ask.setBordered(false);
        ask.setToolTip(Some(&NSString::from_str("Ask Piplo (Demo)")));
        let stop = button("Stop", mtm);
        stop.setKeyEquivalent(&NSString::from_str("\u{1b}"));
        stop.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
        let approve = button("Verify", mtm);
        approve.setKeyEquivalent(&NSString::from_str("\r"));
        approve.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        approve.setToolTip(Some(&NSString::from_str(
            "Approve simulated highlight and verify readback",
        )));
        root.addSubview(&status);
        root.addSubview(&field);
        root.addSubview(&ask);
        root.addSubview(&stop);
        root.addSubview(&approve);
        pill.setInitialFirstResponder(Some(&field));

        let sample = passive_panel("Isolated synthetic desktop", mtm, 0);
        let (sample_view, sample_backing) = layered_view(mtm);
        sample.setContentView(Some(&sample_view));
        let sample_caption = label(mtm);
        sample_view.addSubview(&sample_caption);
        let sample_title = label(mtm);
        sample_view.addSubview(&sample_title);

        let annotation = passive_panel("Synthetic highlight outline", mtm, 1);
        let (annotation_view, outline) = layered_view(mtm);
        annotation.setContentView(Some(&annotation_view));
        outline.setCornerRadius(10.);

        Self {
            pill,
            root,
            field,
            backing,
            eyes,
            status,
            ask,
            stop,
            approve,
            sample,
            sample_backing,
            sample_caption,
            sample_title,
            annotation,
            outline,
        }
    }

    pub(super) fn bind(&self, app: &App) {
        // SAFETY: These selectors take one native sender. App outlives all controls and windows.
        unsafe {
            for (control, action) in [
                (&**self.ask, sel!(ask:)),
                (&**self.stop, sel!(stop:)),
                (&**self.approve, sel!(approve:)),
            ] {
                control.setTarget(Some(app));
                control.setAction(Some(action));
            }
            self.field.setTarget(Some(app));
            self.field.setAction(Some(sel!(submit:)));
            self.field.setNextKeyView(Some(&self.approve));
            self.approve.setNextKeyView(Some(&self.stop));
            self.stop.setNextKeyView(Some(&self.field));
        }
    }

    pub(super) fn focus(&self) {
        self.pill.makeKeyAndOrderFront(None);
        self.pill.makeFirstResponder(Some(&self.field));
    }

    pub(super) fn clear_input(&self) {
        self.pill.makeFirstResponder(None);
        self.field.setStringValue(&NSString::from_str(""));
    }

    pub(super) fn hide(&self) {
        self.annotation.orderOut(None);
        self.sample.orderOut(None);
        self.pill.orderOut(None);
    }

    pub(super) fn render(
        &self,
        view: &View,
        choose_display: bool,
        animate: bool,
        mtm: MainThreadMarker,
    ) {
        let Some(screen) = active_screen(&self.pill, choose_display, mtm) else {
            self.hide();
            return;
        };
        let workspace = NSWorkspace::sharedWorkspace();
        let contrast = workspace.accessibilityDisplayShouldIncreaseContrast();
        let dark = NSApplication::sharedApplication(mtm)
            .effectiveAppearance()
            .name()
            .to_string()
            .contains("Dark");
        let skin = Skin::new(dark, contrast);
        let (body, caption) = preferred_fonts();
        let compact = matches!(view, View::Compact);
        let listening = matches!(view, View::Listening);
        let font_growth = (body.pointSize() - 13.).max(0.);
        let bounds = safe_frame(&screen);
        let width = if compact {
            52.
        } else if listening {
            300.
        } else {
            420.
        };
        let height = if compact {
            52.
        } else if listening {
            52. + font_growth * 2.
        } else {
            90. + font_growth * 2.
        };
        let frame = anchor(bounds, width, height);
        let w = frame.size.width;
        let h = frame.size.height;
        let (status, target) = match view {
            View::Compact => ("Demo".into(), None),
            View::Listening => ("●  Ready to type  ·  Demo".into(), None),
            View::Working => ("◇  Demo planner held for 10 seconds".into(), None),
            View::Preview { title, target } => (
                format!("◇  Proposed: {title} (#{} • Demo)", target.id.0),
                Some((title.as_str(), false)),
            ),
            View::Verified { title, target } => (
                format!("✓  Verified: {title} (#{} • Demo)", target.id.0),
                Some((title.as_str(), true)),
            ),
            View::Message(message) => (format!("■  {message}"), None),
        };
        let has_preview = matches!(target, Some((_, false)));
        let working = matches!(view, View::Working);

        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.pill.setFrame_display(frame, true);
        self.backing
            .setCornerRadius(if compact || listening { 26. } else { 24. });
        color_layer(&self.backing, &skin.base, &skin.border, skin.border_width);
        for (index, eye) in self.eyes.iter().enumerate() {
            let eye_height = if working {
                6.
            } else if has_preview {
                10.
            } else {
                13.
            };
            let x = if compact { 14. } else { 12. };
            eye.setFrame(rect(
                x + 16. * index as f64,
                h - 26. - eye_height / 2.,
                8.,
                eye_height,
            ));
            eye.setBackgroundColor(Some(&skin.accent.CGColor()));
        }
        self.status.setFont(Some(&caption));
        self.status.setAlignment(if compact {
            NSTextAlignment::Center
        } else {
            NSTextAlignment::Left
        });
        self.field.setFont(Some(&body));
        self.status.setTextColor(Some(&skin.foreground));
        let status = NSString::from_str(&status);
        self.status.setStringValue(&status);
        self.status.setToolTip(Some(&status));
        self.status.setFrame(if compact {
            rect(0., 2., w, 15.)
        } else {
            rect(
                43.,
                h - if listening { 22. } else { 26. },
                (w - 58.).max(1.),
                19. + font_growth,
            )
        });
        let controls_y = if listening { 4. } else { 13. };
        let field_x = if listening { 43. } else { 14. };
        let controls_h = 24. + font_growth;
        let extra = if has_preview { 65. } else { 0. };
        self.field.setFrame(rect(
            field_x,
            controls_y,
            (w - field_x - 64. - extra).max(1.),
            controls_h,
        ));
        self.stop
            .setFrame(rect(w - 62., controls_y, 52., controls_h));
        self.approve
            .setFrame(rect(w - 127., controls_y, 64., controls_h));
        self.ask.setFrame(rect(0., 0., w, h));
        self.ask.setHidden(!compact);
        self.field.setHidden(compact);
        self.stop.setHidden(compact);
        self.approve.setHidden(!has_preview);
        self.root.layoutSubtreeIfNeeded();
        self.pill.orderFrontRegardless();
        if let Some((title, verified)) = target {
            self.show_target(frame, bounds, title, verified, &skin, &body, &caption);
        } else {
            self.annotation.orderOut(None);
            self.sample.orderOut(None);
        }
        CATransaction::commit();

        if animate && !workspace.accessibilityDisplayShouldReduceMotion() {
            if compact || listening {
                for eye in &self.eyes {
                    motion(eye, "transform.scale.y", 1., 0.16, 0.08, true);
                    if listening {
                        motion(eye, "transform.scale.x", 0.76, 1., 0.18, false);
                    }
                }
            } else {
                motion(&self.backing, "transform.scale", 0.98, 1., 0.16, false);
            }
        } else {
            self.backing.removeAllAnimations();
            for eye in &self.eyes {
                eye.removeAllAnimations();
            }
        }
    }

    pub(super) fn guide_status(&self, text: &str) {
        let text = NSString::from_str(text);
        self.status.setStringValue(&text);
        self.status.setToolTip(Some(&text));
    }

    pub(super) fn guide_outline(&self, bounds: Option<Rect>, mtm: MainThreadMarker) {
        let Some(screen) = NSScreen::screens(mtm).firstObject() else {
            self.annotation.orderOut(None);
            return;
        };
        let transform = Transform {
            scale_x: 1.,
            scale_y: -1.,
            offset_x: 0.,
            offset_y: screen.frame().size.height,
        };
        let Some(bounds) = bounds.and_then(|bounds| transform.map(bounds)) else {
            self.annotation.orderOut(None);
            return;
        };
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.outline
            .setBorderColor(Some(&NSColor::systemMintColor().CGColor()));
        self.outline.setBorderWidth(3.);
        self.annotation
            .setFrame_display(rect(bounds.x, bounds.y, bounds.width, bounds.height), true);
        self.annotation.orderFrontRegardless();
        CATransaction::commit();
    }

    #[allow(clippy::too_many_arguments)]
    fn show_target(
        &self,
        pill: NSRect,
        safe: NSRect,
        title: &str,
        verified: bool,
        skin: &Skin,
        body: &NSFont,
        caption: &NSFont,
    ) {
        let width = pill.size.width.min(320.);
        let height = (84. + (body.pointSize() - 13.).max(0.)).min(safe.size.height);
        let left = pill.origin.x + pill.size.width - width;
        let below = pill.origin.y - height - 10.;
        let y = if below >= safe.origin.y {
            below
        } else {
            (pill.origin.y + pill.size.height + 10.).min(safe.origin.y + safe.size.height - height)
        };
        let inset = 9.0_f64.min((width - 1.).max(0.) / 2.);
        let row_bottom = 8.0_f64.min((height - 1.).max(0.));
        let row = rect(
            inset,
            row_bottom,
            (width - inset * 2.).max(1.),
            (height - 38.).max(1.),
        );
        self.sample
            .setFrame_display(rect(left, y, width, height), true);
        self.annotation.setFrame_display(
            rect(
                left + row.origin.x,
                y + row.origin.y,
                row.size.width,
                row.size.height,
            ),
            true,
        );
        self.sample_backing.setCornerRadius(14.);
        color_layer(
            &self.sample_backing,
            &skin.base,
            &skin.border,
            skin.border_width,
        );
        self.outline.setBorderColor(Some(&skin.accent.CGColor()));
        self.outline.setBorderWidth(if verified { 3. } else { 2. });
        self.sample_caption.setFont(Some(caption));
        self.sample_caption.setTextColor(Some(&skin.foreground));
        self.sample_caption
            .setStringValue(&NSString::from_str(if verified {
                "✓  Verified highlight · Synthetic desktop"
            } else {
                "◇  Highlight preview · Synthetic desktop"
            }));
        self.sample_caption
            .setFrame(rect(14., height - 27., (width - 28.).max(1.), 20.));
        self.sample_title.setFont(Some(body));
        self.sample_title.setTextColor(Some(&skin.foreground));
        self.sample_title.setStringValue(&NSString::from_str(title));
        self.sample_title.setFrame(rect(
            20.,
            row.origin.y + 7.,
            (width - 40.).max(1.),
            (row.size.height - 12.).max(1.),
        ));
        self.sample.orderFrontRegardless();
        self.annotation.orderFrontRegardless();
    }
}

fn configure(panel: &NSPanel, title: &str, passive: bool, level_delta: isize) {
    panel.setTitle(&NSString::from_str(title));
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setHidesOnDeactivate(false);
    panel.setMovable(false);
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(!passive);
    panel.setIgnoresMouseEvents(passive);
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setLevel(NSFloatingWindowLevel + level_delta);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Transient
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
}

fn passive_panel(title: &str, mtm: MainThreadMarker, level_delta: isize) -> Retained<NSPanel> {
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        rect(0., 0., 1., 1.),
        NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    configure(&panel, title, true, level_delta);
    panel
}

fn layered_view(mtm: MainThreadMarker) -> (Retained<NSView>, Retained<CALayer>) {
    let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., 1., 1.));
    view.setWantsLayer(true);
    let layer = view.layer().expect("AppKit backing layer");
    (view, layer)
}

fn label(mtm: MainThreadMarker) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.setMaximumNumberOfLines(1);
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label
}

fn button(title: &str, mtm: MainThreadMarker) -> Retained<NSButton> {
    let button = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::ZERO);
    let title = NSString::from_str(title);
    button.setTitle(&title);
    button.setAccessibilityLabel(Some(&title));
    button
}

fn preferred_fonts() -> (Retained<NSFont>, Retained<NSFont>) {
    // SAFETY: Both text-style constants are AppKit-owned; empty options contain no invalid keys.
    unsafe {
        let options = NSDictionary::new();
        (
            NSFont::preferredFontForTextStyle_options(NSFontTextStyleBody, &options),
            NSFont::preferredFontForTextStyle_options(NSFontTextStyleCaption1, &options),
        )
    }
}

fn motion(layer: &CALayer, path: &str, from: f64, to: f64, duration: f64, reverses: bool) {
    let path = NSString::from_str(path);
    let animation = CABasicAnimation::animationWithKeyPath(Some(&path));
    // SAFETY: The callers use scalar transform key paths with NSNumber values.
    unsafe {
        animation.setFromValue(Some(&NSNumber::new_f64(from)));
        animation.setToValue(Some(&NSNumber::new_f64(to)));
    }
    animation.setDuration(duration);
    animation.setAutoreverses(reverses);
    layer.addAnimation_forKey(&animation, Some(&path));
}

struct Skin {
    base: Retained<NSColor>,
    foreground: Retained<NSColor>,
    accent: Retained<NSColor>,
    border: Retained<NSColor>,
    border_width: f64,
}

impl Skin {
    fn new(dark: bool, contrast: bool) -> Self {
        let rgb = |r, g, b| NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.);
        let (base, foreground, accent, border) = if dark {
            (
                rgb(0.07, 0.10, 0.10),
                rgb(0.96, 0.99, 0.98),
                rgb(0.57, 0.95, 0.77),
                if contrast {
                    rgb(0.96, 0.99, 0.98)
                } else {
                    rgb(0.24, 0.34, 0.31)
                },
            )
        } else {
            (
                rgb(0.94, 0.98, 0.96),
                rgb(0.08, 0.15, 0.13),
                rgb(0.03, 0.39, 0.29),
                if contrast {
                    rgb(0.08, 0.15, 0.13)
                } else {
                    rgb(0.44, 0.59, 0.53)
                },
            )
        };
        Self {
            base,
            foreground,
            accent,
            border,
            border_width: if contrast { 2. } else { 1. },
        }
    }
}

fn color_layer(layer: &CALayer, base: &NSColor, border: &NSColor, width: f64) {
    layer.setBackgroundColor(Some(&base.CGColor()));
    layer.setBorderColor(Some(&border.CGColor()));
    layer.setBorderWidth(width);
}

fn active_screen(
    panel: &NSWindow,
    choose_display: bool,
    mtm: MainThreadMarker,
) -> Option<Retained<NSScreen>> {
    let screens = NSScreen::screens(mtm);
    if !choose_display && let Some(current) = panel.screen() {
        for index in 0..screens.count() {
            let screen = screens.objectAtIndex(index);
            if screen.frame() == current.frame() {
                return Some(screen);
            }
        }
    }
    let mouse = NSEvent::mouseLocation();
    for index in 0..screens.count() {
        let screen = screens.objectAtIndex(index);
        let frame = screen.frame();
        if mouse.x >= frame.origin.x
            && mouse.x < frame.origin.x + frame.size.width
            && mouse.y >= frame.origin.y
            && mouse.y < frame.origin.y + frame.size.height
        {
            return Some(screen);
        }
    }
    NSScreen::mainScreen(mtm)
}

fn safe_frame(screen: &NSScreen) -> NSRect {
    let visible = screen.visibleFrame();
    let whole = screen.frame();
    let insets = screen.safeAreaInsets();
    let x = visible.origin.x.max(whole.origin.x + insets.left);
    let y = visible.origin.y.max(whole.origin.y + insets.bottom);
    let right = (visible.origin.x + visible.size.width)
        .min(whole.origin.x + whole.size.width - insets.right);
    let top = (visible.origin.y + visible.size.height)
        .min(whole.origin.y + whole.size.height - insets.top);
    rect(x, y, (right - x).max(1.), (top - y).max(1.))
}

fn anchor(safe: NSRect, width: f64, height: f64) -> NSRect {
    let margin_x = EDGE.min((safe.size.width - 1.).max(0.) / 2.);
    let margin_y = EDGE.min((safe.size.height - 1.).max(0.) / 2.);
    let w = width.min(safe.size.width - margin_x * 2.);
    let h = height.min(safe.size.height - margin_y * 2.);
    rect(
        safe.origin.x + safe.size.width - w - margin_x,
        safe.origin.y + safe.size.height - h - margin_y,
        w,
        h,
    )
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_panel_stays_in_small_or_negative_origin_display() {
        let frame = anchor(rect(-360., -200., 360., 180.), 420., 90.);
        assert_eq!(frame, rect(-344., -126., 328., 90.));
        let frame = anchor(rect(0., 0., 10., 10.), 420., 90.);
        assert_eq!(frame, rect(4.5, 4.5, 1., 1.));
    }
}
