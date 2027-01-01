//! What input a primitive takes in, and what it raises (ADR-0056: Events call the screen's methods; Focus and keys):
//! the pointer at it, in its own coordinates; a key, and typed text, while it has its screen's focus or a widget within
//! it has; and the events it raises, each a value of its screen's event type, with the value a widget hands with it.
//! The wheel is not a widget's: it slides the innermost scroll under the pointer that can still move that way.
//!
//! An event is a value, never a closure, so a tree still compares by value: the markup compiles each event
//! into a variant of one enum of the screen's, holding the arguments the view copied as it was built, and the screen's
//! [`View::on`](crate::View::on) matches each variant to the method it names.

mod raised;
mod raises;
mod shortcut;

pub use raised::{Erased, Event, Raised, erase_raised};
pub use raises::{CarryTag, DefaultWith, Raises, Raising, is_carry_tag, raising};
pub use shortcut::{
    MAX_SHORTCUT_CODE_BYTES, Shortcut, ShortcutBinding, ShortcutConflict, ShortcutMap, ShortcutModifiers, ShortcutStyle,
};

use crate::fonts::Measuring;
use crate::style::Style;
use crate::widget::Laid;
use aethereal_data::{Plain, Str};
use aethereal_math::{Rect2, Vec2};
use aethereal_window::Button;
pub use aethereal_window::KeyCode;

/// What the pointer did at a widget, each place in the widget's own coordinates: from its border box's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pointing {
    /// The pointer now reaches it.
    Entered,
    /// The pointer no longer reaches it.
    Left,
    /// The pointer moved, to `at`: over it, or anywhere while a press on it is held.
    Moved { at: Vec2 },
    /// A button went down over it, at `at`: every move and the release come to it until every button is up. `presses`
    /// counts the presses of the main button in a row on it, each soon after and near the one before, from 1: 2 is a
    /// double click, 3 a triple; any other button's press counts 1.
    Down { at: Vec2, button: Button, presses: u32 },
    /// A button came up, at `at`, after a press on it; `over` when what the pointer reaches at the release is this
    /// widget, as a click needs.
    Up { at: Vec2, button: Button, over: bool },
}

/// A key pressed, or repeated as it is held, as the window names it (ADR-0024): its place on the keyboard, `code`,
/// whatever the layout (`"KeyW"`, `"ArrowLeft"`); what it means under the layout, `key` (`"w"`, `"Enter"`); whether it
/// is the keyboard's repeat; and the modifiers held as it went down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub code: Str,
    pub key: Str,
    pub repeat: bool,
    pub held: Held,
}

impl Key {
    /// The typed physical [`KeyCode`] for this key press (`None` for unlisted international/media keys).
    #[must_use]
    pub fn key_code(&self) -> Option<KeyCode> {
        KeyCode::parse(&self.code)
    }

    /// Whether it types text when pressed as it was: a key whose meaning is one character, with neither Control nor
    /// Meta held, as the window sends its text after it (ADR-0051).
    #[must_use]
    pub fn types(&self) -> bool {
        let mut characters = self.key.chars();
        let one = characters.next().is_some() && characters.next().is_none();

        one && !self.held.command()
    }
}

/// A key a screen takes before its focused widget hears it ([`Controls::FIRST`](crate::Controls::FIRST)), by its place
/// on the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    /// The key, whatever is held with it.
    Key(&'static str),
    /// The key while Alt is held, Option on a Mac: a chord whose key alone types, so the key alone still reaches the
    /// focus.
    Alt(&'static str),
}

impl First {
    /// A [`First::Key`] constructed from a typed [`KeyCode`].
    #[must_use]
    pub const fn key(code: KeyCode) -> Self {
        Self::Key(code.as_str())
    }

    /// A [`First::Alt`] constructed from a typed [`KeyCode`].
    #[must_use]
    pub const fn alt(code: KeyCode) -> Self {
        Self::Alt(code.as_str())
    }

    /// Whether `key`, pressed, is this.
    #[must_use]
    pub fn takes(self, key: &Key) -> bool {
        match self {
            Self::Key(code) => key.code == code,
            Self::Alt(code) => {
                let chorded = key.held.alt;
                let named = key.code == code;
                chorded && named
            }
        }
    }
}

/// The modifiers held, as the screen saw their keys go down and come up: Shift, Control, Alt (Option on a Mac), and
/// Meta (Command on a Mac).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each modifier is held or not apart from the others, as on a keyboard"
)]
pub struct Held {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Held {
    /// Whether the key a command is chorded with is held, on either kind of keyboard: Control, or Meta.
    #[must_use]
    pub const fn command(self) -> bool {
        self.control || self.meta
    }
}

/// What a widget hears while it has its screen's focus: the keys at these places on the keyboard, declared with the
/// screen's own, or every key, blocking, with typed text and the window's input method, as a text field does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hears {
    Keys(&'static [&'static str]),
    Typing,
}

impl Hears {
    /// Whether it names the key at `code` among the keys it hears: a widget that types names none, as it hears every
    /// key only while it has focus itself.
    #[must_use]
    pub fn holds(self, code: &str) -> bool {
        match self {
            Self::Keys(keys) => keys.contains(&code),
            Self::Typing => false,
        }
    }
}

/// Whether a widget used a key: a key it passes goes on to its screen's focus keys, then to the screen's own `key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used {
    Used,
    Passed,
}

/// What a widget asks of its screen's clipboard (ADR-0056: Copy and paste).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clip {
    /// Write this text to it.
    Copy(String),
    /// Write this text to it, cut from the widget's selection, which goes once it is written.
    Cut(String),
    /// Read it, and type what it holds into the widget that asked, at its caret as it stands once the read is answered.
    Paste,
}

/// What a widget asks of its screen's selection (ADR-0056: Copy and paste).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selecting {
    /// Select all the scroll at or around the widget holds, or the whole widget outside a scroll.
    All,
    /// Write the selection, as it stands, to the clipboard.
    Copy,
}

/// What a widget is given as input reaches it: its style; where layout put it, in its own coordinates, its border box
/// from `0, 0`; the fonts its text measures by; where the events it raises go; where what it asks of the clipboard
/// goes; and where what it asks of its screen's selection goes.
pub struct Input<'input, 'fonts> {
    style: &'input Style,
    laid: Laid,
    origin: Vec2,
    held: Held,
    measuring: &'input mut Measuring<'fonts>,
    raised: &'input mut Vec<Raised<Erased>>,
    clips: &'input mut Vec<Clip>,
    selecting: &'input mut Vec<Selecting>,
}

impl<'input, 'fonts> Input<'input, 'fonts> {
    /// Input to a widget styled `style`, laid at `laid` in its screen's pixels, measuring with `measuring`, raising into
    /// `raised`, asking the clipboard into `clips`, and its screen's selection into `selecting`.
    pub(crate) fn new(
        style: &'input Style,
        laid: Laid,
        measuring: &'input mut Measuring<'fonts>,
        (raised, clips, selecting): (
            &'input mut Vec<Raised<Erased>>,
            &'input mut Vec<Clip>,
            &'input mut Vec<Selecting>,
        ),
    ) -> Self {
        let origin = laid.rect.min;
        Self {
            style,
            laid: laid.relative_to(origin),
            origin,
            held: Held::default(),
            measuring,
            raised,
            clips,
            selecting,
        }
    }

    /// Attaches the keyboard modifiers currently held on the screen.
    #[must_use]
    pub const fn with_held(mut self, held: Held) -> Self {
        self.held = held;
        self
    }

    /// The keyboard modifiers currently held on the screen (Shift, Control, Alt, Meta).
    #[must_use]
    pub const fn held(&self) -> Held {
        self.held
    }

    /// Its style, resolved from the style its markup names.
    #[must_use]
    pub const fn style(&self) -> &Style {
        self.style
    }

    /// Where layout put it, in its own coordinates.
    #[must_use]
    pub const fn laid(&self) -> &Laid {
        &self.laid
    }

    /// Converts a widget-local physical pixel coordinate `at` (as [`Pointing`] delivers) into screen-logical
    /// coordinates.
    pub fn screen_logical(&self, at: Vec2) -> Vec2 {
        let scale = self.laid.scale.max(0.001);
        Vec2::new((self.origin.x + at.x) / scale, (self.origin.y + at.y) / scale)
    }

    /// The fonts its text measures by, as layout measured them.
    pub const fn measuring(&mut self) -> &mut Measuring<'fonts> {
        self.measuring
    }

    /// Raises `raised`, which calls its screen's method once the input is taken in.
    pub fn raise<E: Event>(&mut self, raised: Raised<E>) {
        self.raised.push(raised.erase());
    }

    /// Hands `take` the input as a widget drawn within this one, in its content box `content`, would have it: what it
    /// asks of the clipboard and the selection is asked for this widget, and what it raises is dropped, as it stands in
    /// no tree and raises nothing of its own.
    pub fn within<T>(&mut self, content: Rect2, take: impl FnOnce(&mut Input<'_, 'fonts>) -> T) -> T {
        let mut dropped = Vec::new();
        let mut input = Input {
            style: self.style,
            laid: Laid { content, ..self.laid },
            origin: self.origin,
            held: self.held,
            measuring: self.measuring,
            raised: &mut dropped,
            clips: self.clips,
            selecting: self.selecting,
        };

        take(&mut input)
    }

    /// Number of events already raised during this input pass.
    #[doc(hidden)]
    #[must_use]
    pub fn raised_len(&self) -> usize {
        self.raised.len()
    }

    /// Rewrites events raised at or after `start` using `map`.
    #[doc(hidden)]
    pub fn rewrite_raised_from(&mut self, start: usize, mut map: impl FnMut(Raised<Erased>) -> Raised<Erased>) {
        let tail = self.raised.split_off(start);
        for item in tail {
            self.raised.push(map(item));
        }
    }

    /// Writes `text` to the host's clipboard, once the input is taken in.
    pub fn copy(&mut self, text: String) {
        self.clips.push(Clip::Copy(text));
    }

    /// Writes `text`, the widget's selection, to the host's clipboard once the input is taken in, and once it is written
    /// types nothing over the widget's selection as it stands then, while it still has its screen's focus: so a write
    /// the host refuses cuts nothing.
    pub fn cut(&mut self, text: String) {
        self.clips.push(Clip::Cut(text));
    }

    /// Reads the host's clipboard once the input is taken in: what it holds is typed into this widget, at its caret as
    /// it stands when the read is answered, while it still has its screen's focus.
    pub fn paste(&mut self) {
        self.clips.push(Clip::Paste);
    }

    /// Selects all the scroll at or around the widget holds, or the whole widget outside a scroll, once the input is
    /// taken in.
    pub fn select_all(&mut self) {
        self.selecting.push(Selecting::All);
    }

    /// Writes its screen's selection, as it stands, to the host's clipboard, once the input is taken in.
    pub fn copy_selection(&mut self) {
        self.selecting.push(Selecting::Copy);
    }

    /// Takes in `key` as the keys of a text read or a scroll of them take it: Control or Command with A selects all, and
    /// with C copies the screen's selection; any other key is passed.
    pub fn selection_key(&mut self, key: &Key) -> Used {
        let command = key.held.command();
        match key.key_code() {
            Some(KeyCode::KeyA) if command => self.select_all(),
            Some(KeyCode::KeyC) if command => self.copy_selection(),
            _ => return Used::Passed,
        }

        Used::Used
    }
}
