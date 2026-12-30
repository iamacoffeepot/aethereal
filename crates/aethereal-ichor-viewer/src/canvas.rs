//! The widget that a stage's picture is shown in, and dragged by.

use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::frame::Size;
use aethereal_render::text::Colour;
use aethereal_ui::widgets::Texture;
use aethereal_ui::{
    Arrange, Draws, Event, EventData, Handed, Input, Laid, Measuring, Offer, Offered, Pointing, Quad, Raised, Raises,
    Raising, Sample, Slices, Style, Used, Widget, is_carry_tag,
};
use aethereal_window::{Button, Cursor};

/// The box it asks for where nothing bounds it, in logical pixels.
const NATURAL_PIXELS: Vec2 = Vec2::new(320.0, 240.0);

/// How far one notch of a wheel scrolls, in logical pixels, as `aethereal-window` counts it.
const NOTCH_PIXELS: f32 = 40.0;

/// The most notches that one turn of the wheel counts for.
const MOST_STEPS: f32 = 4.0;

/// The longest side of a picture asked for, in pixels: what every adapter takes.
const MOST_SIDE_PIXELS: f32 = 8192.0;

/// The line round the placeholder, in logical pixels.
const HAIRLINE_PIXELS: f32 = 1.0;

/// What is done to a [`StageCanvas`]. Pixels are the screen's own, as its size is, and go right and down.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.viewer.canvas_event")]
pub enum CanvasEvent {
    /// It was dragged with the main button.
    Orbit { delta_x_pixels: f32, delta_y_pixels: f32 },
    /// It was dragged with the secondary or the middle button.
    Pan { delta_x_pixels: f32, delta_y_pixels: f32 },
    /// The wheel was turned over it, by so many notches: nearer above 0, and farther off below it.
    Zoom { delta_steps: f32 },
    /// Its box is now of this size, in the screen's own pixels. No widget hears of its layout, so the canvas does not
    /// raise this: whoever holds the screen reads it with [`CanvasEvent::resized`].
    Resized(Size),
}

impl CanvasEvent {
    /// That a canvas laid out at `laid` is of another size than `last`, if it is. One with no room has none.
    #[must_use]
    pub fn resized(laid: &Laid, last: Size) -> Option<Self> {
        let size = Size { width: whole_pixels(laid.content.width()), height: whole_pixels(laid.content.height()) };
        let has_room = size.width > 0 && size.height > 0;
        let is_new = size != last;

        (has_room && is_new).then_some(Self::Resized(size))
    }
}

impl Handed for CanvasEvent {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<Self>::handed(raised).map(|data| data.0)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        EventData(self).raise(event)
    }
}

/// A side of a box, in whole pixels: a layout may put it a part of one off.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "from 0 to `MOST_SIDE_PIXELS`")]
fn whole_pixels(side: f32) -> u32 {
    libm::roundf(side.clamp(0.0, MOST_SIDE_PIXELS)) as u32
}

/// What a canvas is being dragged for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.canvas_grip")]
pub enum CanvasGrip {
    /// To go round.
    Orbit,
    /// To go across.
    Pan,
}

impl CanvasGrip {
    /// What a drag with `button` is for, if anything.
    const fn of(button: Button) -> Option<Self> {
        match button {
            Button::Main => Some(Self::Orbit),
            Button::Secondary | Button::Middle => Some(Self::Pan),
            _ => None,
        }
    }

    /// A drag by `moved`.
    const fn event(self, moved: Vec2) -> CanvasEvent {
        match self {
            Self::Orbit => CanvasEvent::Orbit { delta_x_pixels: moved.x, delta_y_pixels: moved.y },
            Self::Pan => CanvasEvent::Pan { delta_x_pixels: moved.x, delta_y_pixels: moved.y },
        }
    }
}

/// Whether a [`StageCanvas`] is being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "ichor.viewer.canvas_drag")]
pub enum CanvasDrag {
    /// It is not.
    #[default]
    Idle,
    /// It is, and the pointer was last at `last_pixels`, in the screen's own pixels.
    Dragging { grip: CanvasGrip, last_pixels: Vec2 },
}

/// The picture a stage draws, stretched over its box, or a frame with nothing in it until there is one.
///
/// It fills what room it is given. The picture is drawn as it is, and the placeholder's line in the style's colour. The
/// button that went down first keeps the drag until it comes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageCanvas<E> {
    /// What the stage draws into.
    pub texture: Option<Texture>,
    /// Raised with each [`CanvasEvent`] but [`CanvasEvent::Resized`].
    pub steer: Raises<E>,
}

impl<E: Event> StageCanvas<E> {
    fn raise(&self, event: CanvasEvent, input: &mut Input<'_, '_>) {
        if let Raises::Event(raised) = self.steer {
            input.raise(event.raise(raised));
        }
    }
}

impl<E: Event> Raising for StageCanvas<E> {
    type Event = E;
}

impl<E: Event> Widget for StageCanvas<E> {
    type State = CanvasDrag;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, _: &Self) -> bool {
        true
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let natural = NATURAL_PIXELS * measuring.scale();
        let filled = |offered: Offered, natural: f32| match offered {
            Offered::Exactly(pixels) | Offered::AtMost(pixels) => pixels.max(0.0),
            Offered::MinContent | Offered::MaxContent => natural,
        };

        Vec2::new(filled(offer.width, natural.x), filled(offer.height, natural.y))
    }

    fn draw(&self, _: &CanvasDrag, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let empty = Quad {
            rect: laid.content,
            clip: laid.clip,
            colour: Colour::CLEAR,
            border_width: HAIRLINE_PIXELS * laid.scale,
            border_colour: style.colour,
            radius: style.radius * laid.scale,
            sample: Sample::Solid,
        };
        let quad = self.texture.map_or(empty, |texture| Quad {
            colour: Colour::WHITE,
            border_width: 0.0,
            sample: Sample::Texture {
                texture: texture.id,
                uv: Rect2 { min: Vec2::ZERO, max: Vec2::ONE },
                slices: Slices::NONE,
            },
            ..empty
        });
        draws.quad(quad);
    }

    fn pointer(&self, drag: &CanvasDrag) -> Pointer {
        match drag {
            CanvasDrag::Dragging { .. } => Pointer::Blocks(Cursor::Grabbing),
            CanvasDrag::Idle => Pointer::Blocks(Cursor::Grab),
        }
    }

    fn wheel(&self, _: &mut CanvasDrag, delta: Vec2, input: &mut Input<'_, '_>) -> Used {
        let notch_pixels = NOTCH_PIXELS * input.laid().scale.max(f32::MIN_POSITIVE);
        // A wheel turned away from whoever is at it scrolls up, and brings what is looked at nearer.
        let delta_steps = -delta.y / notch_pixels;
        let is_turned = delta_steps.is_finite() && delta_steps != 0.0;
        if is_turned {
            self.raise(CanvasEvent::Zoom { delta_steps: delta_steps.clamp(-MOST_STEPS, MOST_STEPS) }, input);
        }

        Used::Used
    }

    fn pointed(&self, drag: &mut CanvasDrag, pointing: Pointing, input: &mut Input<'_, '_>) {
        match (pointing, *drag) {
            (Pointing::Down { at, button, .. }, CanvasDrag::Idle) => {
                if let Some(grip) = CanvasGrip::of(button) {
                    *drag = CanvasDrag::Dragging { grip, last_pixels: at };
                }
            }
            (Pointing::Moved { at }, CanvasDrag::Dragging { grip, last_pixels }) => {
                *drag = CanvasDrag::Dragging { grip, last_pixels: at };
                let moved = at - last_pixels;
                if moved != Vec2::ZERO {
                    self.raise(grip.event(moved), input);
                }
            }
            (Pointing::Up { button, .. }, CanvasDrag::Dragging { grip, .. })
                if CanvasGrip::of(button) == Some(grip) =>
            {
                *drag = CanvasDrag::Idle;
            }
            _ => {}
        }
    }
}
