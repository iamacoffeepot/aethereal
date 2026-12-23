//! Typed physical key codes ([`KeyCode`]) matching the W3C UI Events `KeyboardEvent.code` wire vocabulary
//! (ADR-0024).
//!
//! The wire protocol keeps [`Str`] so browser and native hosts forward any physical key (including international,
//! media, or future keys) without translation tables or schema breaks; Rust callers match [`KeyCode`] for
//! compile-time typo checking and editor autocomplete.

use aethereal_data::Str;
use std::fmt;

macro_rules! define_key_codes {
    ($( $variant:ident ),+ $(,)?) => {
        /// A physical key on the keyboard, named after the W3C UI Events `KeyboardEvent.code` specification (ADR-0024).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum KeyCode {
            $( $variant, )+
        }

        impl KeyCode {
            /// Every defined [`KeyCode`] variant in declaration order.
            pub const ALL: &'static [Self] = &[ $( Self::$variant, )+ ];

            /// The W3C UI Events wire string for this physical key (e.g. `"ArrowLeft"`, `"KeyZ"`, `"Escape"`).
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => stringify!($variant), )+
                }
            }

            /// Parses a W3C UI Events `code` wire string into its typed [`KeyCode`], returning `None` for unlisted
            /// international, media, or vendor-specific keys.
            #[must_use]
            pub fn parse(code: &str) -> Option<Self> {
                match code {
                    $( stringify!($variant) => Some(Self::$variant), )+
                    _ => None,
                }
            }

            /// The W3C wire string as an `aethereal_data::Str` without allocating.
            #[must_use]
            pub const fn to_wire(self) -> Str {
                Str::from_static(self.as_str())
            }
        }
    };
}

define_key_codes!(
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    NumpadEnter,
    Space,
    Tab,
    Escape,
    Backspace,
    Delete,
    Insert,
    ShiftLeft,
    ShiftRight,
    ControlLeft,
    ControlRight,
    AltLeft,
    AltRight,
    MetaLeft,
    MetaRight,
    CapsLock,
    Backquote,
    Minus,
    Equal,
    BracketLeft,
    BracketRight,
    Backslash,
    Semicolon,
    Quote,
    Comma,
    Period,
    Slash,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    NumpadAdd,
    NumpadSubtract,
    NumpadMultiply,
    NumpadDivide,
    NumpadDecimal,
);

impl AsRef<str> for KeyCode {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for KeyCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for KeyCode {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for KeyCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

#[cfg(test)]
mod tests {
    use super::KeyCode;

    #[test]
    fn every_key_code_round_trips_between_enum_and_w3c_wire_name() {
        for &code in KeyCode::ALL {
            assert_eq!(KeyCode::parse(code.as_str()), Some(code));
            assert_eq!(code.to_wire().as_str(), code.as_str());
            assert_eq!(code, code.as_str());
        }
        assert_eq!(KeyCode::parse("UnknownVendorKey"), None);
    }
}
