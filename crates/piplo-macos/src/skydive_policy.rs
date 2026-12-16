#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DisplayBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl DisplayBounds {
    pub(crate) fn pixel_point(
        self,
        (x, y): (u32, u32),
        (width, height): (u32, u32),
    ) -> Option<(f64, f64)> {
        if x >= width || y >= height || !self.valid() {
            return None;
        }
        Some((
            self.x + (f64::from(x) + 0.5) * self.width / f64::from(width),
            self.y + (f64::from(y) + 0.5) * self.height / f64::from(height),
        ))
    }

    pub(crate) fn point(self, (x, y): (u16, u16)) -> Option<(f64, f64)> {
        if x > 1000 || y > 1000 || !self.valid() {
            return None;
        }
        let map = |origin: f64, size: f64, coordinate| {
            origin + (f64::from(coordinate) * size / 1000.).min(size - 1.)
        };
        Some((map(self.x, self.width, x), map(self.y, self.height, y)))
    }

    fn valid(self) -> bool {
        self.width >= 1.
            && self.height >= 1.
            && [self.x, self.y, self.width, self.height]
                .into_iter()
                .all(f64::is_finite)
    }
}

pub(crate) fn sensitive(description: &str) -> bool {
    let mut words = String::with_capacity(description.len());
    let mut previous_lower = false;
    for character in description.chars() {
        if previous_lower && character.is_uppercase() {
            words.push(' ');
        }
        words.push(character);
        previous_lower = character.is_lowercase();
    }
    words
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .any(|word| {
            matches!(
                word.as_str(),
                "send"
                    | "sending"
                    | "submit"
                    | "post"
                    | "publish"
                    | "share"
                    | "buy"
                    | "purchase"
                    | "pay"
                    | "checkout"
                    | "order"
                    | "payment"
                    | "delete"
                    | "trash"
                    | "remove"
                    | "erase"
                    | "discard"
                    | "password"
                    | "passcode"
                    | "passphrase"
                    | "pin"
                    | "card"
                    | "cvv"
                    | "cvc"
                    | "credential"
                    | "credentials"
                    | "secret"
                    | "login"
                    | "secure"
                    | "confirm"
                    | "continue"
                    | "ok"
            )
        })
}

pub(crate) fn input_requires_confirmation(
    utterance: &str,
    label: &str,
    secure: bool,
    opaque_click: bool,
    submitting_key: bool,
) -> bool {
    secure || opaque_click || submitting_key || sensitive(label) || sensitive(utterance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_normalized_image_coordinates_to_global_points_not_retina_pixels() {
        let display = DisplayBounds {
            x: -1920.,
            y: -400.,
            width: 1920.,
            height: 1080.,
        };
        assert_eq!(display.point((500, 500)), Some((-960., 140.)));
        assert_eq!(display.point((0, 0)), Some((-1920., -400.)));
        assert_eq!(display.point((1000, 1000)), Some((-1., 679.)));
        assert_eq!(display.point((1001, 0)), None);
    }

    #[test]
    fn maps_pixel_centers_without_normalization_or_rounding() {
        let display = DisplayBounds {
            x: -1920.,
            y: -400.,
            width: 1920.,
            height: 1080.,
        };
        assert_eq!(
            display.pixel_point((1921, 1080), (3840, 2160)),
            Some((-959.25, 140.25))
        );
        assert_eq!(
            display.pixel_point((3839, 2159), (3840, 2160)),
            Some((-0.25, 679.75))
        );
        assert_eq!(display.pixel_point((3840, 2159), (3840, 2160)), None);
        assert_eq!(display.pixel_point((0, 0), (0, 0)), None);
    }

    #[test]
    fn sensitive_affordances_require_review_without_substring_matches() {
        for label in [
            "Send message",
            "BUY NOW",
            "Move to Trash",
            "Delete",
            "Card number",
            "Enter password",
            "Confirm payment",
        ] {
            assert!(sensitive(label), "{label}");
        }
        for label in ["Open Settings", "Scroll", "Open Payroll"] {
            assert!(!sensitive(label), "{label}");
        }
    }

    #[test]
    fn gate_checks_the_local_target_and_user_request_independently() {
        assert!(input_requires_confirmation(
            "Click it",
            "sendMessageButton",
            false,
            false,
            false
        ));
        assert!(input_requires_confirmation(
            "Buy this", "Next", false, false, false
        ));
        assert!(input_requires_confirmation(
            "Type this",
            "Input",
            true,
            false,
            false
        ));
        assert!(input_requires_confirmation(
            "Click it", "", false, true, false
        ));
        assert!(input_requires_confirmation(
            "Press Enter",
            "Message",
            false,
            false,
            true
        ));
        assert!(!input_requires_confirmation(
            "Click it",
            "Preferences",
            false,
            false,
            false
        ));
    }
}
