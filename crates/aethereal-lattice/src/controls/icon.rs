//! [`StatusIcon`]: a small shape that marks a status, as the one before a session's tab's title does (ADR-0057: The
//! console is the chat). The engine has no font with such symbols, so each is drawn as quads, rounded to circles where
//! it is round, centred in its box, which its style makes a fixed slot so the title beside it never moves as the shape
//! changes. A status that is under way, a turn running or a request waiting, [`pulse`]s: its ink fades and returns,
//! slowly, as the program's time passes.

use super::{Fill, paint};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::Colour;
use aethereal_ui::svg::SvgSource;
use aethereal_ui::widgets::{PictureFit, Svg};
use aethereal_ui::{Arrange, Cycle, Draws, Laid, Quad, Sample, Stateless, Style, Widget};
use core::f32::consts::TAU as TAU_F32;
use core::f64::consts::TAU;

/// How wide a ring's line is, in logical pixels.
const RING_PIXELS: f32 = 1.5;

/// How wide a dash is, and a square's side, in logical pixels: short of the slot, so each reads as small beside the
/// round shapes that fill it.
const SHORT_PIXELS: f32 = 6.0;

/// How tall a dash is, in logical pixels.
const DASH_PIXELS: f32 = 1.5;

/// How far a square's corners are rounded, in logical pixels: a little, so it reads as a mark and not a hole.
const SQUARE_RADIUS_PIXELS: f32 = 1.0;

/// How long a status icon's pulse takes, from its brightest round to its brightest again, in nanoseconds.
const PULSE_NANOS: u64 = 1_400_000_000;

/// How opaque a pulsing status icon is at its faintest: still seen, so what it marks never looks unmarked.
const PULSE_FAINTEST: f32 = 0.3;

/// How opaque a pulsing status icon is at `nanos` of the program's time: from opaque down to its faintest and back,
/// smoothly, once each pulse. A screen draws the icon's ink faded to it, `palette.faded(ink, pulse(now_nanos))`.
#[must_use]
pub fn pulse(nanos: u64) -> f32 {
    // Nanoseconds within one pulse, under two seconds, which an f64 holds exactly enough to draw by.
    #[allow(clippy::cast_precision_loss)]
    let phase = (nanos % PULSE_NANOS) as f64 / PULSE_NANOS as f64;
    // A share from nothing to one, which an f32 holds.
    #[allow(clippy::cast_possible_truncation)]
    let lit = 0.5f64.mul_add((phase * TAU).cos(), 0.5) as f32;

    (1.0 - PULSE_FAINTEST).mul_add(lit, PULSE_FAINTEST)
}

/// A shape a status is drawn as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A circle's outline, the slot's width across.
    Ring,
    /// A filled circle, the slot's width across.
    Dot,
    /// A ring with its lower half filled.
    HalfRing,
    /// A short line across the slot's middle.
    Dash,
    /// A small square, slightly rounded.
    Square,
    /// Nothing: what has no status, as the console's own tab.
    Blank,
}

/// A status's shape, in its colour, at the opacity it is drawn at now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusIcon {
    pub shape: Shape,
    pub colour: Colour,
}

impl Widget for StatusIcon {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale;
        let rect = laid.rect;
        let across = rect.width().min(rect.height()).round();
        let circle = centred(rect, Vec2::new(across, across));
        let round = |border: f32, colour: Colour, clip: Rect2| Quad {
            rect: circle,
            clip,
            colour,
            border_width: border,
            border_colour: self.colour,
            radius: across / 2.0,
            sample: Sample::Solid,
        };
        let ring = (RING_PIXELS * scale).max(1.0);

        match self.shape {
            Shape::Blank => {}
            Shape::Ring => draws.quad(round(ring, Colour::CLEAR, laid.clip)),
            Shape::Dot => draws.quad(round(0.0, self.colour, laid.clip)),
            Shape::HalfRing => {
                let lower = Rect2 { min: Vec2::new(circle.min.x, circle.center().y), max: circle.max };
                draws.quad(round(0.0, self.colour, laid.clip.intersection(lower)));
                draws.quad(round(ring, Colour::CLEAR, laid.clip));
            }
            Shape::Dash => {
                let dash = Vec2::new((SHORT_PIXELS * scale).round(), (DASH_PIXELS * scale).round().max(1.0));
                paint(draws, [Fill { area: centred(rect, dash), colour: self.colour }], laid.clip);
            }
            Shape::Square => {
                let square = (SHORT_PIXELS * scale).round();
                draws.quad(Quad {
                    rect: centred(rect, Vec2::new(square, square)),
                    clip: laid.clip,
                    colour: self.colour,
                    border_width: 0.0,
                    border_colour: self.colour,
                    radius: SQUARE_RADIUS_PIXELS * scale,
                    sample: Sample::Solid,
                });
            }
        }
    }
}

/// Full revolution period of a busy spinner icon, in milliseconds.
pub const BUSY_SPINNER_PERIOD_MILLIS: u32 = 900;

/// Stateless periodic cycle driving [`BusySpinner`] rotation with zero actor `Tick` subscription.
const BUSY_SPINNER_CYCLE: Cycle = Cycle::new(BUSY_SPINNER_PERIOD_MILLIS);

/// Self-animating SVG mark spinner driven by [`Draws::animate_cycle`] (`900 ms` period under `MotionPolicy::Full`,
/// static at angle `0.0` under `Reduced` and `Instant`).
#[derive(Debug, Clone, PartialEq)]
pub struct BusySpinner {
    pub source: SvgSource,
}

impl BusySpinner {
    /// A spinning mark rendering `source` fitted with [`PictureFit::Contain`].
    #[must_use]
    pub const fn new(source: SvgSource) -> Self {
        Self { source }
    }
}

impl Widget for BusySpinner {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn svg_source(&self) -> Option<&SvgSource> {
        Some(&self.source)
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let angle = draws.animate_cycle(BUSY_SPINNER_CYCLE).map_or(0.0, |phase| phase * TAU_F32);
        Svg::draw_mark(&self.source, PictureFit::Contain, angle, style, laid, draws);
    }
}

/// A box `size` across and down, centred in `rect` on whole pixels, so its edges fall crisply.
fn centred(rect: Rect2, size: Vec2) -> Rect2 {
    let min = Vec2::new(
        (rect.min.x + (rect.width() - size.x) / 2.0).round(),
        (rect.min.y + (rect.height() - size.y) / 2.0).round(),
    );

    Rect2 { min, max: Vec2::new(min.x + size.x, min.y + size.y) }
}

#[cfg(test)]
mod tests {
    use super::{PULSE_FAINTEST, PULSE_NANOS, pulse};

    #[test]
    fn a_pulse_runs_from_opaque_to_its_faintest_and_back_each_round() {
        // Catches a phase taken in whole rounds rather than within one, so the icon never moves; a pulse that fades past
        // its faintest into nothing, so what it marks looks unmarked; or one that jumps as a round ends.
        assert!((pulse(0) - 1.0).abs() < 1e-6);
        assert!((pulse(PULSE_NANOS / 2) - PULSE_FAINTEST).abs() < 1e-6);
        assert!((pulse(PULSE_NANOS) - pulse(0)).abs() < 1e-6);
        assert!((pulse(3 * PULSE_NANOS + PULSE_NANOS / 4) - pulse(PULSE_NANOS / 4)).abs() < 1e-6);
        for step in 0..=100 {
            let opacity = pulse(PULSE_NANOS / 100 * step);

            assert!((PULSE_FAINTEST..=1.0).contains(&opacity), "{step}: {opacity}");
        }
    }
}
