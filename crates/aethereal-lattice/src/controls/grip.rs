//! [`Grip`]: a seam a press and a drag move along its [`Axis`], as the one between a band and a console beneath it sets
//! how tall the console is, and the one beside a sidebar how wide the sidebar is. On its background, the well, it draws
//! a divider's thickness of near-black along its leading edge, its top in a column and its left in a row, the shadow the
//! panel after it casts on what it is laid over, and a short handle in its style's colour centred in its box, lying
//! across the axis; the whole box takes the drag, not only the handle, so the seam is easy to take hold of. While a
//! press on it is held it raises its `change` with each move, the logical pixels the pointer moved along the axis since
//! the last, down in a column and rightward in a row, as the window keeps sending moves to what a press reached
//! (ADR-0055: capture).
//!
//! Its axis is the widget library's [`Axis`], the one the container it sits in runs along: `Axis::Column` for a seam
//! between panels stacked down, `Axis::Row` for one between panels side by side.

use super::{Fill, paint};
use crate::styles::DIVIDER_PIXELS;
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_ui::{Arrange, Axis, Draws, Event, Input, Laid, Pointing, Raised, Raising, Style, Widget};
use aethereal_window::{Button, Cursor};

/// How long the handle is, across the grip's axis, in logical pixels: a mark to take hold of, while the whole grip
/// takes the drag.
const HANDLE_LENGTH_PIXELS: f32 = 28.0;

/// How thick the handle is, along the grip's axis, in logical pixels.
const HANDLE_PIXELS: f32 = 3.0;

/// The shadow along the grip's leading edge: black at 63%, dark enough to read as the panel's edge against graphs
/// beneath it, and soft enough to read as a shadow and not a line drawn.
const SHADOW: Colour = Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.63 };

/// A seam a drag moves along `axis`, raising `change` with how far it moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grip<E> {
    pub axis: Axis,
    pub change: E,
}

/// Whether a press on a grip is held, and the pointer's place along the grip's axis, in the window's pixels, as it last
/// raised its change.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.overlay.gripping")]
pub enum Gripping {
    #[default]
    Loose,
    Held {
        at: f32,
    },
}

impl<E: Event> Raising for Grip<E> {
    type Event = E;
}

/// What a grip laid in `rect` at `scale` draws, along `axis`: its shadow along the leading edge, then its handle.
fn marks(axis: Axis, rect: Rect2, scale: f32) -> [Rect2; 2] {
    let thick = (DIVIDER_PIXELS * scale).max(1.0);
    let length = (HANDLE_LENGTH_PIXELS * scale).round();
    let handle_thick = (HANDLE_PIXELS * scale).max(1.0).round();
    let (shadow_size, handle_size) = match axis {
        Axis::Column => (Vec2::new(rect.width(), thick), Vec2::new(length, handle_thick)),
        Axis::Row => (Vec2::new(thick, rect.height()), Vec2::new(handle_thick, length)),
    };
    let centred = |min: f32, room: f32, size: f32| (min + (room - size) / 2.0).round();
    let corner =
        Vec2::new(centred(rect.min.x, rect.width(), handle_size.x), centred(rect.min.y, rect.height(), handle_size.y));

    [Rect2::from_origin_size(rect.min, shadow_size), Rect2::from_origin_size(corner, handle_size)]
}

impl<E: Event> Widget for Grip<E> {
    type State = Gripping;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Gripping, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let [shadow, handle] = marks(self.axis, laid.rect, laid.scale);
        let fills = [Fill { area: shadow, colour: SHADOW }, Fill { area: handle, colour: style.colour }];
        paint(draws, fills, laid.clip);
    }

    fn pointer(&self, _: &Gripping) -> Pointer {
        let cursor = match self.axis {
            Axis::Row => Cursor::EwResize,
            Axis::Column => Cursor::NsResize,
        };

        Pointer::Blocks(cursor)
    }

    fn pointed(&self, gripping: &mut Gripping, pointing: Pointing, input: &mut Input<'_, '_>) {
        let origin = self.axis.along(input.laid().rect.min);
        match (pointing, *gripping) {
            (Pointing::Down { at, button: Button::Main, .. }, _) => {
                *gripping = Gripping::Held { at: origin + self.axis.along(at) };
            }
            (Pointing::Moved { at }, Gripping::Held { at: was }) => {
                let scale = input.laid().scale;
                let now = origin + self.axis.along(at);
                input.raise(Raised::Number(self.change, (now - was) / scale));
                *gripping = Gripping::Held { at: now };
            }
            (Pointing::Up { button: Button::Main, .. }, _) => *gripping = Gripping::Loose,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::marks;
    use aethereal_math::{Rect2, Vec2};
    use aethereal_ui::Axis;

    #[test]
    fn a_grip_s_shadow_lies_on_its_leading_edge_and_its_handle_across_its_axis() {
        // Catches a row's grip drawn as a column's, a shadow across its middle or its far edge, or a handle off its
        // centre or lying along the axis it drags, which would read as a bar to drag the other way.
        let rect = Rect2::from_origin_size(Vec2::new(100.0, 40.0), Vec2::new(10.0, 300.0));
        let [shadow, handle] = marks(Axis::Row, rect, 2.0);

        assert_eq!(shadow, Rect2::from_origin_size(rect.min, Vec2::new(2.0, 300.0)));
        assert_eq!(handle.size(), Vec2::new(6.0, 56.0));
        assert_eq!(handle.min, Vec2::new(102.0, 162.0));

        let rect = Rect2::from_origin_size(Vec2::new(0.0, 500.0), Vec2::new(800.0, 10.0));
        let [shadow, handle] = marks(Axis::Column, rect, 1.0);

        assert_eq!(shadow, Rect2::from_origin_size(rect.min, Vec2::new(800.0, 1.0)));
        assert_eq!(handle, Rect2::from_origin_size(Vec2::new(386.0, 504.0), Vec2::new(28.0, 3.0)));
    }

    #[test]
    fn grip_uses_directional_resize_cursors_for_row_and_column_splits() {
        // Catches Grip reverting to Grab/Grabbing or swapping EwResize and NsResize across split axes.
        use super::{Grip, Gripping};
        use aethereal_render::draw_list::Pointer;
        use aethereal_ui::Widget;
        use aethereal_window::Cursor;

        let row_grip = Grip { axis: Axis::Row, change: 0_u8 };
        let col_grip = Grip { axis: Axis::Column, change: 0_u8 };

        assert_eq!(row_grip.pointer(&Gripping::Loose), Pointer::Blocks(Cursor::EwResize));
        assert_eq!(row_grip.pointer(&Gripping::Held { at: 10.0 }), Pointer::Blocks(Cursor::EwResize));
        assert_eq!(col_grip.pointer(&Gripping::Loose), Pointer::Blocks(Cursor::NsResize));
        assert_eq!(col_grip.pointer(&Gripping::Held { at: 10.0 }), Pointer::Blocks(Cursor::NsResize));
    }
}
