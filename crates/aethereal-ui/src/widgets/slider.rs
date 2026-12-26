//! `Slider`: a value in a range, set by dragging along it (ADR-0056: Stock widgets). A press on it sets the value under
//! the pointer and holds it: every move sets it again, wherever the pointer goes, as the window keeps sending moves to
//! what a press reached (ADR-0055: capture), and each value that differs from the one shown raises its `change`. With
//! focus, the arrows step it, Page Up and Page Down step it ten times, and Home and End set its ends.
//!
//! It draws a track in its style's colour, faint, filled strongly to its value, with a knob at the value that grows
//! while the pointer is over it or drags it.

use super::press::{drop_ring, ring};
use crate::fonts::Measuring;
use crate::input::{Event, Hears, Input, Key, KeyCode, Pointing, Raised, Raises, Raising, Used, is_carry_tag};
use crate::style::{Easing, Motion, Style, Transition};
use crate::widget::{Arrange, Draws, Laid, Offer, Offered, Quad, Sample, Widget};
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_window::{Button, Cursor};

/// The keys that step a slider with focus.
const STEPS: &[&str] = &[
    KeyCode::ArrowLeft.as_str(),
    KeyCode::ArrowRight.as_str(),
    KeyCode::ArrowUp.as_str(),
    KeyCode::ArrowDown.as_str(),
    KeyCode::PageUp.as_str(),
    KeyCode::PageDown.as_str(),
    KeyCode::Home.as_str(),
    KeyCode::End.as_str(),
];

/// How many steps Page Up and Page Down take.
const PAGE: f32 = 10.0;

/// How many steps a slider with no step of its own is divided into, for its keys.
const STEPS_WITHOUT_STEP: f32 = 10.0;

/// How wide a slider is when nothing sizes it, in ems of its style's font.
const WIDTH_EMS: f32 = 10.0;

/// How strong a slider's track is, of its colour's alpha, beyond its value.
const TRACK_STRENGTH: f32 = 0.35;

/// How much a slider's knob grows while the pointer is over it or drags it, in logical pixels.
const GROWTH: f32 = 2.0;

/// Extra soft ring expansion around a hovered or dragged slider knob, in logical pixels.
const RING_HALO_PIXELS: f32 = 3.0;

/// Peak alpha multiplier of the hover/drag accent halo ring around the slider knob.
const RING_HALO_ALPHA: f32 = 0.28;

/// Duration of the slider knob hover/drag growth transition, in milliseconds.
const KNOB_TRANSITION_MILLIS: u32 = 110;

/// Custom animation channel slot for smooth slider knob radius and halo growth (`0.0 = rest`, `1.0 = active`).
const KNOB_GROWTH_SLOT: u16 = 0;

/// A value between `min` and `max`, set along the slider's box from left to right, raising `change` with each new
/// value; each a whole number of `step`s from `min`, or any value with a step of zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slider<E> {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub change: E,
    pub commit: Raises<E>,
    pub disabled: bool,
}

/// Whether the pointer is over a slider, and whether a press on it drags it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.ui.slider")]
pub struct Sliding {
    pub hovered: bool,
    pub dragging: bool,
}

impl<E> Slider<E> {
    /// A slider at `value` between `min` and `max` in steps of `step`, raising `change`.
    #[must_use]
    pub const fn new(value: f32, min: f32, max: f32, step: f32, change: E) -> Self {
        Self { value, min, max, step, change, commit: Raises::Nothing, disabled: false }
    }

    /// It, raising `commit` once when a pointer drag finishes or a keyboard step commits.
    #[must_use]
    pub fn commit(self, commit: E) -> Self {
        Self { commit: Raises::Event(commit), ..self }
    }

    /// It, disabled or not, as `disabled` says.
    #[must_use]
    pub fn with_disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    /// Its least and its greatest value, whichever way round they were given.
    fn ends(&self) -> (f32, f32) {
        (self.min.min(self.max), self.max.max(self.min))
    }

    /// `value` within its range, a whole number of steps from its least.
    fn fitted(&self, value: f32) -> f32 {
        let (least, most) = self.ends();
        let stepped = self.step > 0.0;
        let snapped = if stepped {
            ((value - least) / self.step).round().mul_add(self.step, least)
        } else {
            value
        };

        snapped.max(least).min(most)
    }

    /// How far its value is from its least to its greatest, from 0 to 1.
    fn fraction(&self) -> f32 {
        let (least, most) = self.ends();
        let span = most - least;
        let flat = span <= 0.0;
        if flat {
            return 0.0;
        }

        ((self.value - least) / span).clamp(0.0, 1.0)
    }

    /// How far one of its keys steps it: its step, or a tenth of its range with none.
    fn stride(&self) -> f32 {
        let (least, most) = self.ends();
        let stepped = self.step > 0.0;
        if stepped {
            self.step
        } else {
            (most - least) / STEPS_WITHOUT_STEP
        }
    }
}

impl<E: Event> Slider<E> {
    /// Raises `change` with `value`, fitted to the range, when it is not the value shown, returning the fitted value
    /// and whether it moved.
    fn set(&self, value: f32, input: &mut Input<'_, '_>) -> (f32, bool) {
        let value = self.fitted(value);
        let moved = value.to_bits() != self.value.to_bits();
        if moved {
            input.raise(Raised::Number(self.change, value));
        }

        (value, moved)
    }

    /// Raises `commit` with `value` when configured.
    fn committed(&self, value: f32, input: &mut Input<'_, '_>) {
        if let Raises::Event(commit) = self.commit {
            input.raise(Raised::Number(commit, value));
        }
    }

    /// The fitted value under `at`, across its content box, the pointer's place in its own coordinates.
    fn value_at(&self, at: Vec2, input: &Input<'_, '_>) -> f32 {
        let content = input.laid().content;
        let across = content.width();
        let narrow = across <= 0.0;
        let fraction = if narrow {
            0.0
        } else {
            ((at.x - content.min.x) / across).clamp(0.0, 1.0)
        };
        let (least, most) = self.ends();

        self.fitted(fraction.mul_add(most - least, least))
    }

    /// Sets the value under `at`, across its content box, the pointer's place in its own coordinates.
    fn dragged(&self, at: Vec2, input: &mut Input<'_, '_>) {
        let value = self.value_at(at, input);
        self.set(value, input);
    }
}

impl<E: Event> Raising for Slider<E> {
    type Event = E;
}

impl<E: Event> Widget for Slider<E> {
    type State = Sliding;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, _: &Self) -> bool {
        true
    }

    /// The width it is offered, or ten ems with none, and one em down, at its style's font size.
    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let em = style.font_size * measuring.scale();
        let width = match offer.width {
            Offered::Exactly(width) | Offered::AtMost(width) => width,
            Offered::MinContent | Offered::MaxContent => em * WIDTH_EMS,
        };

        Vec2::new(width, em)
    }

    fn draw(&self, sliding: &Sliding, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let track = laid.content;
        let faint = Colour { alpha: style.colour.alpha * TRACK_STRENGTH, ..style.colour };
        let reach = track.width().mul_add(self.fraction(), track.min.x);
        let filled = Rect2 { min: track.min, max: Vec2::new(reach, track.max.y) };
        let bar = |rect: Rect2, colour: Colour| Quad {
            rect,
            clip: laid.clip,
            colour,
            border_width: 0.0,
            border_colour: colour,
            radius: track.height() / 2.0,
            sample: Sample::Solid,
        };
        draws.quad(bar(track, faint));
        draws.quad(bar(filled, style.colour));
        let lively = !self.disabled && (sliding.hovered || sliding.dragging);
        let target = if lively {
            1.0
        } else {
            0.0
        };
        let motion = Motion::Ease(Transition::ease(KNOB_TRANSITION_MILLIS, Easing::EaseOutCubic));
        let growth_factor = draws.animate_scalar(KNOB_GROWTH_SLOT, target, motion).clamp(0.0, 1.0);
        let grown = GROWTH * laid.scale * growth_factor;
        let side = track.height() + grown * 2.0;
        let middle = Vec2::new(filled.max.x, track.min.y + track.height() / 2.0);
        if lively || growth_factor > 0.0 {
            let halo_pad = RING_HALO_PIXELS * laid.scale * growth_factor;
            let halo_side = side + halo_pad * 2.0;
            let halo_rect = Rect2::from_origin_size(
                middle - Vec2::new(halo_side / 2.0, halo_side / 2.0),
                Vec2::new(halo_side, halo_side),
            );
            let halo_colour = Colour { alpha: style.colour.alpha * RING_HALO_ALPHA * growth_factor, ..style.colour };
            draws.quad(Quad { radius: halo_side / 2.0, ..bar(halo_rect, halo_colour) });
        }
        let knob = Rect2::from_origin_size(middle - Vec2::new(side / 2.0, side / 2.0), Vec2::new(side, side));
        draws.quad(Quad { radius: side / 2.0, ..bar(knob, Colour::WHITE) });
        if self.disabled {
            drop_ring(style, laid, draws);
        } else {
            ring(style, laid, draws);
        }
    }

    fn pointer(&self, sliding: &Sliding) -> Pointer {
        if self.disabled {
            return Pointer::Blocks(Cursor::Default);
        }
        let cursor = if sliding.dragging {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        };

        Pointer::Blocks(cursor)
    }

    fn focusable(&self) -> bool {
        !self.disabled
    }

    fn hears(&self) -> Hears {
        if self.disabled {
            Hears::Keys(&[])
        } else {
            Hears::Keys(STEPS)
        }
    }

    fn disabled(&self) -> bool {
        self.disabled
    }

    fn pointed(&self, sliding: &mut Sliding, pointing: Pointing, input: &mut Input<'_, '_>) {
        if self.disabled {
            *sliding = Sliding::default();
            return;
        }
        match pointing {
            Pointing::Entered => sliding.hovered = true,
            Pointing::Left => sliding.hovered = false,
            Pointing::Down { at, button: Button::Main, .. } => {
                sliding.dragging = true;
                self.dragged(at, input);
            }
            Pointing::Moved { at } if sliding.dragging => self.dragged(at, input),
            Pointing::Up { at, button: Button::Main, .. } => {
                let was_dragging = sliding.dragging;
                sliding.dragging = false;
                if was_dragging {
                    let value = self.value_at(at, input);
                    self.set(value, input);
                    self.committed(value, input);
                }
            }
            Pointing::Moved { .. } | Pointing::Down { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, _: &mut Sliding, key: &Key, input: &mut Input<'_, '_>) -> Used {
        if self.disabled {
            return Used::Passed;
        }
        let (least, most) = self.ends();
        let stride = self.stride();
        let value = match key.key_code() {
            Some(KeyCode::ArrowLeft | KeyCode::ArrowDown) => self.value - stride,
            Some(KeyCode::ArrowRight | KeyCode::ArrowUp) => self.value + stride,
            Some(KeyCode::PageDown) => stride.mul_add(-PAGE, self.value),
            Some(KeyCode::PageUp) => stride.mul_add(PAGE, self.value),
            Some(KeyCode::Home) => least,
            Some(KeyCode::End) => most,
            _ => return Used::Passed,
        };
        let (fitted, moved) = self.set(value, input);
        if moved {
            self.committed(fitted, input);
        }

        Used::Used
    }
}
