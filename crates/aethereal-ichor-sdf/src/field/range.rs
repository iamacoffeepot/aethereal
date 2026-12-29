use crate::blend::Blend;

/// The part of what a distance is worked out from that rounding may put it off by, at each step.
const ROUNDING: f32 = 1.0 / 1_048_576.0;

/// All that a distance may be somewhere in a region: from `least` to `greatest`, and no less wide for rounding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    least: f32,
    greatest: f32,
}

impl Range {
    /// A shape's, whose distance is `distance` in the middle of a region that goes `reach` from there.
    pub fn about(distance: f32, reach: f32) -> Self {
        Self { least: distance - reach, greatest: distance + reach }
    }

    /// As wide as rounding may make it, where it is worked out from lengths that sum to `lengths`.
    pub fn rounded(self, lengths: f32) -> Self {
        let slack = lengths * ROUNDING;
        Self { least: self.least - slack, greatest: self.greatest + slack }
    }

    /// Of [`Blend::join`], which rises with each of its sides.
    pub fn joined(left: Self, right: Self, blend: f32) -> Self {
        let least = Blend::join(left.least, right.least, blend).distance;
        let greatest = Blend::join(left.greatest, right.greatest, blend).distance;
        Self { least, greatest }.rounded(least.abs() + greatest.abs() + blend)
    }

    /// Of [`Blend::carve`], which rises with what it cuts and falls with the cutter.
    pub fn carved(from: Self, cutter: Self, blend: f32) -> Self {
        Self::joined(from.negated(), cutter, blend).negated()
    }

    /// Of a stroke on it, which adds from `least` to `greatest`.
    pub fn worked(self, least: f32, greatest: f32) -> Self {
        let worked = Self { least: self.least + least, greatest: self.greatest + greatest };
        worked.rounded(worked.least.abs() + worked.greatest.abs())
    }

    pub fn negated(self) -> Self {
        Self { least: -self.greatest, greatest: -self.least }
    }

    /// Whether it is so far above `nearer` all through that a join of the two over `blend` metres is `nearer` alone.
    pub fn is_beyond(self, nearer: Self, blend: f32) -> bool {
        self.least - nearer.greatest > blend
    }
}
