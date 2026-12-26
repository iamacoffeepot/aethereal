//! The keys a screen declares, and how its focus moves (ADR-0056: Focus and keys).
//!
//! The library writes the screen's `Keys` entries (ADR-0055) from its focus and its hotkeys:
//!
//! - **The screen says it takes every key now** ([`Controls::takes_every_key`](crate::Controls::takes_every_key)):
//!   every key, blocking, whatever has its focus, as a console takes every key while it is open though a press on its
//!   panel moved focus off its line.
//! - **A widget that types has focus,** a text input: every key, blocking, so a key typed into it never reaches the
//!   game, and the window's input method is allowed while it has (ADR-0051).
//! - **Otherwise,** the screen's hotkeys; and, while a widget has focus, Tab, Escape, the keys that widget hears, and
//!   the keys each widget it is within hears, as a scroll hears Page Up and Page Down around a focused row; all
//!   blocking. Beside them, the modifiers, Shift, Control, Alt, and Meta, which the screen watches go down and come up and lets through, so
//!   Shift-Tab and a chord read their modifiers without taking Shift from the game.
//!
//! So a shown screen whose widgets have no focus takes only its hotkeys: a HUD does not take the game's Tab or Escape. A
//! screen that wants Tab to bring focus to its first widget lists Tab among its hotkeys. While a popup is open, the
//! screen also takes Escape, which shuts the topmost; and while a modal one is, Tab, which stays within it (ADR-0056:
//! Popups draw in one top layer per screen). The widgets around the focus that hear its keys end at the popup whose
//! content it is in.

use super::popups::{Open, boundary};
use super::{Fresh, Screen, Target};
use crate::input::{Hears, Held};
use crate::table::Focus;
use crate::tree::{Flat, KeyPath};
use aethereal_data::{Plain, Str};
use aethereal_render::frame::Frame;
use aethereal_window::{AllowIme, KeyCode, KeySet};

/// The key that moves focus to the next focusable widget, and with Shift to the one before.
pub(super) const TAB: &str = KeyCode::Tab.as_str();

/// The key that clears focus.
pub(super) const ESCAPE: &str = KeyCode::Escape.as_str();

/// Arrow and jump keys that step focus across items inside an open popup menu.
pub const ARROW_UP: &str = KeyCode::ArrowUp.as_str();
pub const ARROW_DOWN: &str = KeyCode::ArrowDown.as_str();
pub const HOME: &str = KeyCode::Home.as_str();
pub const END: &str = KeyCode::End.as_str();

/// Direction of keyboard navigation inside an open popup's focusable items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuMove {
    Next,
    Previous,
    First,
    Last,
}

/// The Shift keys, by place.
const SHIFTS: [&str; 2] = [KeyCode::ShiftLeft.as_str(), KeyCode::ShiftRight.as_str()];

/// The Control keys, by place.
const CONTROLS: [&str; 2] = [KeyCode::ControlLeft.as_str(), KeyCode::ControlRight.as_str()];

/// The Alt keys, by place: Option on a Mac.
const ALTS: [&str; 2] = [KeyCode::AltLeft.as_str(), KeyCode::AltRight.as_str()];

/// The Meta keys, by place: Command on a Mac.
const METAS: [&str; 2] = [KeyCode::MetaLeft.as_str(), KeyCode::MetaRight.as_str()];

/// Every modifier the screen watches.
const WATCHED: [&str; 8] = [
    KeyCode::ShiftLeft.as_str(),
    KeyCode::ShiftRight.as_str(),
    KeyCode::ControlLeft.as_str(),
    KeyCode::ControlRight.as_str(),
    KeyCode::AltLeft.as_str(),
    KeyCode::AltRight.as_str(),
    KeyCode::MetaLeft.as_str(),
    KeyCode::MetaRight.as_str(),
];

/// Keys a screen declares: the set, whether it blocks them from what is beneath, and what the screen does with them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(super) struct Declared {
    pub keys: KeySet,
    pub blocks: bool,
    pub role: Role,
}

/// What a screen does with keys it declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum Role {
    /// The keys its focus and the screen hear: each goes to the focused widget, then the focus keys, then the screen.
    Screen,
    /// The modifiers, which it watches go down and come up, and lets through.
    Modifiers,
}

/// Whether a screen takes every key of its window, as its `Controls` last said at a `Prepare`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum Taking {
    /// The keys its hotkeys and its focus declare.
    Declared,
    /// Every key, blocking, whatever has its focus.
    Every,
}

/// What a screen last asked of its window's input method: it starts stopped, as every window's does (ADR-0051).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum Ime {
    Stopped,
    Allowed,
}

/// The modifier keys down, by place, as the screen saw them go down and come up.
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
pub(super) struct Modifiers {
    down: Vec<String>,
}

impl Modifiers {
    /// Notes that the key at `code` went down, when it is a modifier.
    pub(super) fn pressed(&mut self, code: &str) {
        let modifier = is_modifier(code);
        let noted = self.down.iter().any(|down| down == code);
        if modifier && !noted {
            self.down.push(String::from(code));
        }
    }

    /// Notes that the key at `code` came up.
    pub(super) fn released(&mut self, code: &str) {
        self.down.retain(|down| down != code);
    }

    /// The modifiers held.
    pub(super) fn held(&self) -> Held {
        let down = |keys: [&str; 2]| self.down.iter().any(|down| keys.contains(&down.as_str()));

        Held { shift: down(SHIFTS), control: down(CONTROLS), alt: down(ALTS), meta: down(METAS) }
    }
}

/// Whether the key at `code` is a modifier the screen watches.
pub(super) fn is_modifier(code: &str) -> bool {
    WATCHED.contains(&code)
}

/// What the widget with `focus` among `flat` hears, when one has it.
fn heard(flat: &[Flat<'_>], focus: &Focus) -> Option<Hears> {
    let Focus::On(path) = focus else {
        return None;
    };

    flat.iter().find(|flat| flat.path == path).map(|flat| flat.node.widget().hears())
}

/// The keys the widgets among `flat` that the one with `focus` is within hear, up to the popup whose content it is in.
fn around(flat: &[Flat<'_>], focus: &Focus) -> Vec<&'static str> {
    let Focus::On(path) = focus else {
        return Vec::new();
    };
    let bound = boundary(flat, path);
    let mut codes = Vec::new();
    for within in flat.iter().filter(|flat| flat.path.holds(path)) {
        let beyond = bound.is_some_and(|bound| !bound.holds(within.path));
        if beyond {
            continue;
        }
        if let Hears::Keys(keys) = within.node.widget().hears() {
            codes.extend(keys);
        }
    }

    codes
}

/// Whether the widget with `focus` among `flat` types, so it hears every key and the input method.
pub(super) fn typing(flat: &[Flat<'_>], focus: &Focus) -> bool {
    heard(flat, focus) == Some(Hears::Typing)
}

/// The keys a screen whose widgets are `flat` declares, with `focus`, `hotkeys` its own, its popups `open` as they
/// are, and taking every key or not as `taking` says, in the order they are listed.
pub(super) fn declared(
    flat: &[Flat<'_>],
    focus: &Focus,
    hotkeys: &[&'static str],
    (open, modal_hears): (Open, Option<Hears>),
    taking: Taking,
) -> Vec<Declared> {
    let every = vec![Declared { keys: KeySet::All, blocks: true, role: Role::Screen }];
    if taking == Taking::Every {
        return every;
    }
    let mut codes: Vec<&'static str> = hotkeys.to_vec();
    match open {
        Open::Nothing => {}
        Open::Popup => codes.extend([ESCAPE, ARROW_UP, ARROW_DOWN, HOME, END]),
        Open::Modal => codes.extend([TAB, ESCAPE, ARROW_UP, ARROW_DOWN, HOME, END]),
    }
    if let Some(hears) = modal_hears {
        match hears {
            Hears::Typing => return every,
            Hears::Keys(modal_codes) => codes.extend(modal_codes),
        }
    }
    match heard(flat, focus) {
        Some(Hears::Typing) => return every,
        Some(Hears::Keys(hears)) => {
            codes.extend([TAB, ESCAPE]);
            codes.extend(hears);
            codes.extend(around(flat, focus));
        }
        None => {}
    }
    codes.sort_unstable();
    codes.dedup();
    if codes.is_empty() {
        return Vec::new();
    }
    let watched = WATCHED.into_iter().map(Str::from_static).collect();

    vec![
        Declared {
            keys: KeySet::Of(codes.into_iter().map(Str::from_static).collect()),
            blocks: true,
            role: Role::Screen,
        },
        Declared { keys: KeySet::Of(watched), blocks: false, role: Role::Modifiers },
    ]
}

/// The focus Tab moves to from `focus` among `flat`, of which it reaches those `reaches` says: the next it reaches in
/// tree order, or with `back` the one before, round from the last to the first; from none, or from one it does not
/// reach, the first, or the last; none when it reaches none.
pub(super) fn tabbed(flat: &[Flat<'_>], reaches: &[bool], focus: &Focus, back: bool) -> Focus {
    let focusable: Vec<&KeyPath> =
        flat.iter().zip(reaches).filter(|(_, reached)| **reached).map(|(flat, _)| flat.path).collect();
    let count = focusable.len();
    if count == 0 {
        return Focus::Nowhere;
    }
    let at = match focus {
        Focus::On(path) => focusable.iter().position(|focusable| *focusable == path),
        Focus::Nowhere => None,
    };
    let next = if back {
        at.map_or(count - 1, |index| (index + count - 1) % count)
    } else {
        at.map_or(0, |index| (index + 1) % count)
    };

    Focus::On(focusable[next].clone())
}

/// The focus `movement` selects among `flat`'s nodes where `reaches` is true (items inside the topmost open popup):
/// `Next`/`Previous` wrap around, `First`/`Last` jump to the ends, and `Focus::Nowhere` when no items are reachable.
pub fn stepped(flat: &[Flat<'_>], reaches: &[bool], focus: &Focus, movement: MenuMove) -> Focus {
    let focusable: Vec<&KeyPath> =
        flat.iter().zip(reaches).filter(|(_, reached)| **reached).map(|(flat, _)| flat.path).collect();
    let count = focusable.len();
    if count == 0 {
        return Focus::Nowhere;
    }
    let at = match focus {
        Focus::On(path) => focusable.iter().position(|focusable| *focusable == path),
        Focus::Nowhere => None,
    };
    let next = match (movement, at) {
        (MenuMove::Next, Some(at)) => (at + 1) % count,
        (MenuMove::Next, None) | (MenuMove::First, _) => 0,
        (MenuMove::Previous, Some(at)) => (at + count - 1) % count,
        (MenuMove::Previous, None) | (MenuMove::Last, _) => count - 1,
    };

    Focus::On(focusable[next].clone())
}

impl Screen {
    /// Says whether the screen takes every key of its window now, whatever has its focus, as its `Controls` answers at
    /// each `Prepare`: a change lays it out at that `Prepare` though its tree is the same, so its list declares it.
    pub fn take_keys(&mut self, every: bool) {
        let taking = if every {
            Taking::Every
        } else {
            Taking::Declared
        };
        if taking != self.taking {
            self.taking = taking;
            self.fresh = Fresh::Stale;
        }
    }

    /// What to ask of the window's input method as a widget that types gains or loses focus, `typing`: allowed while
    /// one has it, and stopped after (ADR-0051), each asked only as it changes, and never for a screen that draws into
    /// a texture, which has no window.
    pub(super) fn typing(&mut self, typing: bool) -> Vec<AllowIme> {
        let Target { frame: Frame::Main(window), .. } = self.target else {
            return Vec::new();
        };
        let wanted = if typing {
            Ime::Allowed
        } else {
            Ime::Stopped
        };
        if wanted == self.ime {
            return Vec::new();
        }
        self.ime = wanted;

        vec![AllowIme { window, allowed: typing }]
    }
}
