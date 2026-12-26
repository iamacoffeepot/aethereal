//! `Button`: a box pressed to act (ADR-0056: Stock widgets). A press and a release of the main button both on it raise
//! its `click`, as Enter or Space do while it has focus. Its children are its label, stacked in its box; it shows the
//! pointer over it and a press held as a tint over its background, and focus as a ring, and the pointer over it shows
//! the hand.

use super::press::{PRESSES, Press, drop_ring, shade};
use crate::input::{Event, Hears, Input, Key, Pointing, Raised, Raising, Used, is_carry_tag};
use crate::style::Style;
use crate::widget::{Arrange, Draws, Laid, Widget};
use aethereal_render::draw_list::Pointer;
use aethereal_window::Cursor;

/// A box that raises `click` when pressed, its children its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Button<E> {
    pub click: E,
    pub disabled: bool,
}

impl<E> Button<E> {
    /// A button that raises `click`.
    #[must_use]
    pub const fn new(click: E) -> Self {
        Self { click, disabled: false }
    }

    /// It, disabled or not, as `disabled` says.
    #[must_use]
    pub fn with_disabled(self, disabled: bool) -> Self {
        Self { click: self.click, disabled }
    }
}

impl<E: Event> Raising for Button<E> {
    type Event = E;
}

impl<E: Event> Widget for Button<E> {
    type State = Press;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Stack
    }

    fn draw(&self, press: &Press, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        if self.disabled {
            drop_ring(style, laid, draws);
            return;
        }
        shade(*press, style, laid, draws);
    }

    fn pointer(&self, _: &Press) -> Pointer {
        if self.disabled {
            Pointer::Blocks(Cursor::Default)
        } else {
            Pointer::Blocks(Cursor::Hand)
        }
    }

    fn focusable(&self) -> bool {
        !self.disabled
    }

    fn hears(&self) -> Hears {
        if self.disabled {
            Hears::Keys(&[])
        } else {
            Hears::Keys(PRESSES)
        }
    }

    fn presses_within(&self) -> bool {
        !self.disabled
    }

    fn pressed(&self, press: &Press) -> bool {
        !self.disabled && press.pressed && press.hovered
    }

    fn draws_hover(&self) -> bool {
        !self.disabled
    }

    fn disabled(&self) -> bool {
        self.disabled
    }

    fn pointed(&self, press: &mut Press, pointing: Pointing, input: &mut Input<'_, '_>) {
        if self.disabled {
            *press = Press::default();
            return;
        }
        let clicked = press.pointed(pointing);
        if clicked {
            input.raise(Raised::Event(self.click));
        }
    }

    fn key(&self, _: &mut Press, key: &Key, input: &mut Input<'_, '_>) -> Used {
        if self.disabled {
            return Used::Passed;
        }
        let presses = PRESSES.contains(&key.code.as_str());
        if !presses {
            return Used::Passed;
        }
        if !key.repeat {
            input.raise(Raised::Event(self.click));
        }

        Used::Used
    }
}
