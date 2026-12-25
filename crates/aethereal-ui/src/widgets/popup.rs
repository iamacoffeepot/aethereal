//! `Popup`: content shown over the rest of its screen, against the widget it is opened from (ADR-0056: Popups draw in
//! one top layer per screen). Its first child is its anchor, laid out in its box as a `Stack`'s child is; the rest are
//! its content, laid out and drawn in its screen's top layer while it is open, placed against its box on its `side`,
//! never cut by any widget around it.
//!
//! Whether it is open is its own state, as hover is a button's: it is the button of its anchor, drawn over it and
//! reached over it, so a click on its anchor opens it and a second shuts it, as Enter and Space do while it has focus.
//! Its screen shuts it when a press it hears lands outside it, when Escape is pressed while it is the topmost open, when
//! its anchor goes, and, for one whose `inside` closes, when a click within its content raises an event. A `modal`
//! popup blocks the pointer from the rest of its screen and holds Tab within its content while it is open.
//!
//! ```text
//! Popup { side: Side::Below, inside: Inside::Closes,    Popup::new().closing()
//!     Row { style: field, Text { "{label}" } }          its anchor: what it is opened from
//!     Column { style: menu, … }                         its content, in the top layer while it is open
//! }
//! ```

use super::press::{PRESSES, Press, shade};
use crate::input::{Hears, Input, Key, Pointing, Used};
use crate::style::Style;
use crate::widget::{Arrange, Draws, Inside, Laid, Layer, Opens, Side, Widget};
use aethereal_data::Plain;
use aethereal_math::Vec2;
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_window::Cursor;

/// What user interaction opens a [`Popup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Trigger {
    /// A primary click (or Enter/Space while focused) on the anchor toggles the popup.
    #[default]
    Primary,
    /// A secondary (right) click anywhere on the anchor opens the popup at the cursor without stealing primary clicks
    /// from widgets inside the anchor.
    Secondary,
    /// Hovering the anchor or the open content keeps the popup open as an interactive submenu without stealing primary
    /// clicks from the anchor.
    Hover,
}

/// Content shown over its screen while it is open, placed on `side` of its anchor: blocking the rest of its screen when
/// `modal`, opened as `trigger` says, and shut by a click within it as `inside` says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Popup {
    pub side: Side,
    pub modal: bool,
    pub inside: Inside,
    pub trigger: Trigger,
    pub scrim: Option<Colour>,
}

/// Whether a popup is open, its anchor's press state, and an optional cursor coordinate (in physical screen pixels) for
/// secondary-click context menus.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.ui.popped")]
pub struct Popped {
    pub press: Press,
    pub open: Opened,
    pub at: Option<Vec2>,
}

/// Whether a popup's content shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
pub enum Opened {
    #[default]
    Shut,
    Open,
}

impl Opened {
    /// The other.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Shut => Self::Open,
            Self::Open => Self::Shut,
        }
    }
}

impl Popup {
    /// A popup whose content is placed below its anchor, blocks nothing beneath it, and stays open while it is clicked.
    #[must_use]
    pub const fn new() -> Self {
        Self { side: Side::Below, modal: false, inside: Inside::Stays, trigger: Trigger::Primary, scrim: None }
    }

    /// A secondary-click (right-click) context menu anchored at the cursor that closes once a choice raises an event.
    #[must_use]
    pub const fn context_menu() -> Self {
        Self { side: Side::Below, modal: false, inside: Inside::Closes, trigger: Trigger::Secondary, scrim: None }
    }

    /// A hover-opened interactive submenu placed to the right of its anchor that closes once a choice raises an event.
    #[must_use]
    pub const fn submenu() -> Self {
        Self { side: Side::Right, modal: false, inside: Inside::Closes, trigger: Trigger::Hover, scrim: None }
    }

    /// It, its content placed on `side` of its anchor.
    #[must_use]
    pub const fn side(self, side: Side) -> Self {
        Self { side, ..self }
    }

    /// It, blocking the pointer from the rest of its screen and holding Tab within its content while it is open.
    #[must_use]
    pub const fn modal(self) -> Self {
        Self { modal: true, ..self }
    }

    /// It, shut by a click within its content that raises an event, once the event is raised.
    #[must_use]
    pub const fn closing(self) -> Self {
        Self { inside: Inside::Closes, ..self }
    }

    /// It, opened by `trigger`.
    #[must_use]
    pub const fn trigger(self, trigger: Trigger) -> Self {
        Self { trigger, ..self }
    }

    /// It, tinting the viewport behind its modal content with `colour` while open.
    #[must_use]
    pub const fn scrim(self, colour: Colour) -> Self {
        Self { scrim: Some(colour), ..self }
    }
}

impl Default for Popup {
    fn default() -> Self {
        Self::new()
    }
}

impl Widget for Popup {
    type State = Popped;

    fn arrange(&self) -> Arrange {
        let Self { side, modal, inside, trigger, scrim: _ } = *self;
        let opens = match trigger {
            Trigger::Primary => Opens::Pressed { modal, inside },
            Trigger::Secondary => Opens::Secondary { inside },
            Trigger::Hover => Opens::Hovered { inside },
        };

        Arrange::Popup(Layer { side, opens })
    }

    fn open(&self, popped: &Popped) -> bool {
        popped.open == Opened::Open
    }

    fn open_at(&self, popped: &mut Popped, at: Option<Vec2>) {
        popped.open = Opened::Open;
        popped.at = at;
    }

    fn anchor_at(&self, popped: &Popped) -> Option<Vec2> {
        match self.trigger {
            Trigger::Secondary => popped.at,
            Trigger::Primary | Trigger::Hover => None,
        }
    }

    fn shut(&self, popped: &mut Popped) {
        popped.open = Opened::Shut;
        popped.at = None;
    }

    fn scrim(&self) -> Option<Colour> {
        self.scrim
    }

    fn draw(&self, popped: &Popped, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        if self.trigger == Trigger::Primary {
            shade(popped.press, style, laid, draws);
        }
    }

    fn pointer(&self, _: &Popped) -> Pointer {
        match self.trigger {
            Trigger::Primary => Pointer::Blocks(Cursor::Hand),
            Trigger::Secondary | Trigger::Hover => Pointer::Passes(Cursor::Default),
        }
    }

    fn focusable(&self) -> bool {
        self.trigger == Trigger::Primary
    }

    fn hears(&self) -> Hears {
        match self.trigger {
            Trigger::Primary => Hears::Keys(PRESSES),
            Trigger::Secondary | Trigger::Hover => Hears::Keys(&[]),
        }
    }

    fn pressed(&self, popped: &Popped) -> bool {
        self.trigger == Trigger::Primary && popped.press.pressed && popped.press.hovered
    }

    fn draws_hover(&self) -> bool {
        self.trigger == Trigger::Primary
    }

    fn pointed(&self, popped: &mut Popped, pointing: Pointing, _: &mut Input<'_, '_>) {
        if self.trigger != Trigger::Primary {
            return;
        }
        let clicked = popped.press.pointed(pointing);
        if clicked {
            popped.open = popped.open.toggled();
        }
    }

    fn key(&self, popped: &mut Popped, key: &Key, _: &mut Input<'_, '_>) -> Used {
        if self.trigger != Trigger::Primary {
            return Used::Passed;
        }
        let presses = PRESSES.contains(&key.code.as_str());
        if !presses {
            return Used::Passed;
        }
        if !key.repeat {
            popped.open = popped.open.toggled();
        }

        Used::Used
    }
}
