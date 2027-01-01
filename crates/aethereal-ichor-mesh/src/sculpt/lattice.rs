//! Where a piece's places lie: steps of a power of two of a metre, counted from a corner of its own.

use aethereal_data::{Migrate, Plain};
use aethereal_math::Vec3;
use core::ops::RangeInclusive;

/// The fineness a piece may have.
const FINENESS: RangeInclusive<u8> = 8..=20;

/// How many steps from the origin a place may be: an `f32` holds each up to here exactly.
const FARTHEST: f32 = 16_777_216.0;

/// A lattice whose steps are 2 to the minus `fineness` of a metre, 65536 of them along each axis.
#[derive(Debug, Clone, Copy, Plain, Migrate)]
pub struct Lattice {
    pub fineness: u8,
    /// Where its first place is, in steps from the origin.
    pub corner: [i32; 3],
}

impl Lattice {
    /// The lattice of `fineness` whose corner is the least of `places`, or nothing where one is out of its reach.
    pub fn around(places: impl Iterator<Item = Vec3>, fineness: u8) -> Option<Self> {
        let lattice = Self { fineness, corner: [0; 3] };
        let steps_per_meter = lattice.steps_per_meter()?;
        let mut corner = [i32::MAX; 3];
        for at in places {
            let steps = stepped(at, steps_per_meter)?;
            for (least, step) in corner.iter_mut().zip(steps) {
                *least = step.min(*least);
            }
        }

        let is_empty = corner[0] == i32::MAX;
        Some(if is_empty {
            lattice
        } else {
            Self { fineness, corner }
        })
    }

    /// The steps from the corner to the place of the lattice nearest to `at`, or nothing where 16 bits do not count
    /// them.
    pub fn steps(&self, at: Vec3) -> Option<[u16; 3]> {
        let steps = stepped(at, self.steps_per_meter()?)?;
        let along = |axis: usize| u16::try_from(steps[axis].checked_sub(self.corner[axis])?).ok();
        Some([along(0)?, along(1)?, along(2)?])
    }

    /// The place so many `steps` from the corner, or nothing where an `f32` might not hold it.
    pub fn place(&self, steps: [u32; 3]) -> Option<Vec3> {
        let steps_per_meter = self.steps_per_meter()?;
        let along = |axis: usize| {
            let steps = i64::from(self.corner[axis]) + i64::from(steps[axis]);
            #[expect(clippy::cast_precision_loss, reason = "a whole number that `FARTHEST` lets an f32 hold")]
            let steps = steps as f32;
            (steps.abs() <= FARTHEST).then_some(steps / steps_per_meter)
        };
        Some(Vec3::new(along(0)?, along(1)?, along(2)?))
    }

    /// A power of two, so that a place in steps is one in metres exactly.
    fn steps_per_meter(&self) -> Option<f32> {
        #[expect(clippy::cast_precision_loss, reason = "a power of two")]
        FINENESS.contains(&self.fineness).then(|| (1_u32 << self.fineness) as f32)
    }
}

/// The steps from the origin to the place nearest to `at`.
fn stepped(at: Vec3, steps_per_meter: f32) -> Option<[i32; 3]> {
    let steps = at.to_array().map(|coordinate| libm::roundf(coordinate * steps_per_meter));
    let is_held = steps.iter().all(|step| step.abs() <= FARTHEST);
    #[expect(clippy::cast_possible_truncation, reason = "whole, and held to `FARTHEST`")]
    is_held.then(|| steps.map(|step| step as i32))
}
