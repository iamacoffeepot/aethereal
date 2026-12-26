//! [`TabButton`]: a tab, pressed to open what it names, as a session tab of the overlay's console is (ADR-0057: The
//! console is the chat). Its children are its label, stacked in its box over its style's background, which is the open
//! tab's surface while it is open. The library's button shows the pointer over it as a fixed light tint, too bright for
//! a dark strip of tabs; a tab shows it as a soft shade of the palette's instead, a step between the strip and the open
//! tab, and only while it is closed, as the open tab is already lit. The open tab's line along its bottom edge is drawn
//! here too, inset from either side, so two tabs side by side never read as joined. It takes no focus, so a screen's
//! text input keeps the keys while a tab is pressed.

use super::{Fill, paint};
use crate::palette::{Ink, Palette, Surface};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_ui::widgets::Press;
use aethereal_ui::{Arrange, Draws, Event, Input, Laid, Motion, Pointing, Raised, Raising, Style, Transition, Widget};
use aethereal_window::Cursor;

/// How far in from either side of the open tab the line along its bottom edge stops, in logical pixels, so the lines of
/// two tabs side by side never read as one.
const ACCENT_INSET_PIXELS: f32 = 10.0;

/// How thick the line along the open tab's bottom edge is, in logical pixels: over the tab's own space beneath its
/// title, so an open tab stands as tall as the others.
const ACCENT_PIXELS: f32 = 2.0;

/// Custom animation channel slot for smooth closed-tab hover fill crossfades.
const TAB_HOVER_SLOT: u16 = 0;

/// A tab that raises `click` when pressed, open or not, drawn in `palette`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabButton<E> {
    pub click: E,
    pub open: bool,
    pub palette: Palette,
}

impl<E: Event> Raising for TabButton<E> {
    type Event = E;
}

impl<E: Event> Widget for TabButton<E> {
    type State = Press;

    fn arrange(&self) -> Arrange {
        Arrange::Stack
    }

    fn draw(&self, press: &Press, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let rect = laid.rect;
        let hover_target = if !self.open && press.hovered {
            1.0
        } else {
            0.0
        };
        let hover_mix =
            draws.animate_scalar(TAB_HOVER_SLOT, hover_target, Motion::Ease(Transition::fast())).clamp(0.0, 1.0);
        if self.open {
            let inset = (ACCENT_INSET_PIXELS * laid.scale).round();
            let thick = (ACCENT_PIXELS * laid.scale).round().max(1.0);
            let accent = Rect2 {
                min: Vec2::new(rect.min.x + inset, rect.max.y - thick),
                max: Vec2::new(rect.max.x - inset, rect.max.y),
            };
            paint(draws, [Fill { area: accent, colour: self.palette.ink(Ink::Lichen) }], laid.clip);
        } else if hover_mix > 0.0 || press.hovered {
            let mut hover_colour = self.palette.surface(Surface::Hover);
            hover_colour.alpha *= hover_mix;
            paint(draws, [Fill { area: rect, colour: hover_colour }], laid.clip);
        }
    }

    fn pointer(&self, _: &Press) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn pointed(&self, press: &mut Press, pointing: Pointing, input: &mut Input<'_, '_>) {
        let clicked = press.pointed(pointing);
        if clicked {
            input.raise(Raised::Event(self.click));
        }
    }
}
