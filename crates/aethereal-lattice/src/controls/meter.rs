//! [`MeterBar`]: how much of something is spent, a fraction of its box filled from the left, against a budget marked
//! across it. The fill is the healthy ink while it is within its budget and the warning ink once it is over, so a meter
//! past its mark reads as one at a glance; the budget is a tick across the bar, in the text ink. Its track is its
//! style's background, drawn beneath it by the library.

use super::{Fill, paint};
use crate::palette::{Ink, Palette};
use crate::styles::DIVIDER_PIXELS;
use aethereal_math::{Rect2, Vec2};
use aethereal_ui::{Arrange, Draws, Laid, Stateless, Style, Widget};

/// How wide a budget's tick is, in logical pixels: twice a divider, so it reads over the fill.
const TICK_PIXELS: f32 = 2.0 * DIVIDER_PIXELS;

/// What a meter is measured against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Budget {
    /// Nothing: no tick, and the fill always healthy.
    Unbounded,
    /// This fraction of the meter's span, from 0 to 1: a tick there, and the fill a warning once past it.
    At(f32),
}

/// `fraction`, from 0 to 1, of its box filled, measured against `budget`, in `palette`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterBar {
    pub palette: Palette,
    pub fraction: f32,
    pub budget: Budget,
}

/// `fraction` within 0 and 1, none for no number.
fn clamped(fraction: f32) -> f32 {
    if fraction.is_nan() {
        return 0.0;
    }

    fraction.clamp(0.0, 1.0)
}

impl MeterBar {
    /// The ink its fill is drawn in: the warning's once it is past its budget, the healthy one's otherwise.
    #[must_use]
    pub fn ink(&self) -> Ink {
        match self.budget {
            Budget::At(budget) if clamped(self.fraction) > clamped(budget) => Ink::Warn,
            Budget::At(_) | Budget::Unbounded => Ink::Lichen,
        }
    }

    /// What it draws in `rect` at `scale`: its fill, then its budget's tick, which stays within the box at either end.
    fn fills(&self, rect: Rect2, scale: f32) -> Vec<Fill> {
        let across = (rect.width() * clamped(self.fraction)).round();
        let filled = Rect2::from_origin_size(rect.min, Vec2::new(across, rect.height()));
        let mut fills = vec![Fill { area: filled, colour: self.palette.ink(self.ink()) }];
        if let Budget::At(budget) = self.budget {
            let wide = (TICK_PIXELS * scale).round().max(1.0);
            let left =
                rect.width().mul_add(clamped(budget), -wide / 2.0).round().clamp(0.0, (rect.width() - wide).max(0.0));
            let tick =
                Rect2::from_origin_size(Vec2::new(rect.min.x + left, rect.min.y), Vec2::new(wide, rect.height()));
            fills.push(Fill { area: tick, colour: self.palette.ink(Ink::Text) });
        }

        fills
    }
}

impl Widget for MeterBar {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        paint(draws, self.fills(laid.content, laid.scale), laid.clip);
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, MeterBar};
    use crate::palette::{Ink, Palette, Theme};
    use aethereal_math::{Rect2, Vec2};

    fn meter(fraction: f32, budget: Budget) -> MeterBar {
        MeterBar { palette: Palette::new(Theme::Lichen), fraction, budget }
    }

    #[test]
    fn a_meter_warns_only_past_its_budget_and_never_draws_outside_its_box() {
        // Catches a meter that warns at its budget rather than past it, warns with no budget, fills past its box or
        // backwards for a fraction out of range, or draws its tick off either end.
        let rect = Rect2::from_origin_size(Vec2::new(10.0, 20.0), Vec2::new(200.0, 8.0));

        assert_eq!(meter(0.5, Budget::At(0.5)).ink(), Ink::Lichen);
        assert_eq!(meter(0.51, Budget::At(0.5)).ink(), Ink::Warn);
        assert_eq!(meter(2.0, Budget::Unbounded).ink(), Ink::Lichen);

        let fills = meter(1.5, Budget::At(1.0)).fills(rect, 1.0);
        assert_eq!(fills[0].area, rect);
        assert_eq!(fills[1].area.max.x, rect.max.x);

        let fills = meter(-1.0, Budget::At(0.25)).fills(rect, 1.0);
        assert_eq!(fills[0].area.width(), 0.0);
        assert_eq!(fills[1].area, Rect2::from_origin_size(Vec2::new(59.0, 20.0), Vec2::new(2.0, 8.0)));
        assert_eq!(meter(f32::NAN, Budget::Unbounded).fills(rect, 1.0).len(), 1);
    }
}
