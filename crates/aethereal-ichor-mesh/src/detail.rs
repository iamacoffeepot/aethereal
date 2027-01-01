//! How finely a form is cut, and the lattice its cells stand on.

use crate::BakeRefused;
use crate::place::Place;
use aethereal_data::{Migrate, Plain};
use aethereal_math::{Aabb, Vec3};

/// How finely a form is cut.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Detail {
    /// The side of the coarsest cell, in metres: what a flat place is cut into.
    pub cell_meters: f32,
    /// How often a cell may halve, [`Detail::MOST_HALVINGS`] times at the most: a place that is curved, bent by its
    /// bones, moved by an expression, or painted is cut this much finer.
    pub halvings: u8,
}

impl Detail {
    /// The most a cell may halve. All that is in a coarsest cell is compared at once where it is flat, and in one of 64
    /// finest cells a side that is some 4096 vertices.
    pub const MOST_HALVINGS: u8 = 6;

    /// This detail with `spared` halvings fewer, or none where it has no more than those.
    #[must_use]
    pub const fn sparing(self, spared: u8) -> Self {
        Self { halvings: self.halvings.saturating_sub(spared), ..self }
    }

    /// The side of the finest cell, in metres.
    /// # Errors
    /// Returns [`BakeRefused::Detail`] if the halving count or finest cell size is out of bounds.
    pub fn finest_meters(self) -> Result<f32, BakeRefused> {
        let halved = self.halvings <= Self::MOST_HALVINGS;
        let finest = self.cell_meters * libm::exp2f(-f32::from(self.halvings));
        let sized = finest >= Lattice::LEAST_CELL_METERS && self.cell_meters.is_finite();
        if halved && sized {
            Ok(finest)
        } else {
            Err(BakeRefused::Detail)
        }
    }
}

/// The places the corners of a solid's finest cells stand at: whole numbers of cells from the origin of rest space, so
/// a solid is cut alike wherever its box begins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lattice {
    pub finest: f32,
    pub halvings: u32,
    /// How far rounding may put a distance off, in metres.
    pub slack: f32,
}

impl Lattice {
    /// The least a finest cell may be, in metres: a sixteenth of a millimetre.
    const LEAST_CELL_METERS: f32 = 1.0 / 16_384.0;

    /// The coordinate of the origin, so that every coordinate is above zero.
    const MIDDLE: i32 = 1 << (Place::BITS - 1);

    /// The part of a coordinate's size that rounding may put a distance off by.
    const SLACK: f32 = 1.0 / 1_048_576.0;

    /// The lattice for what stands within `bounds`.
    pub fn over(bounds: Aabb, detail: Detail) -> Result<Self, BakeRefused> {
        let finest = detail.finest_meters()?;
        let farthest = [bounds.min, bounds.max].into_iter().flat_map(Vec3::to_array).map(f32::abs).fold(0.0, f32::max);
        // An empty box reaches forever and holds nothing.
        let reaches = farthest / finest < f32::from(i16::MAX) * 31.0;
        let is_empty = bounds.is_empty();
        if reaches || is_empty {
            Ok(Self { finest, halvings: u32::from(detail.halvings), slack: farthest * Self::SLACK })
        } else {
            Err(BakeRefused::Detail)
        }
    }

    /// Where `place` is.
    pub fn at(&self, place: Place) -> Vec3 {
        #[expect(clippy::cast_precision_loss, reason = "of 21 bits, where an f32 holds 24")]
        let along = |coordinate: u32| (coordinate.cast_signed() - Self::MIDDLE) as f32 * self.finest;
        Vec3::from_array(place.coordinates().map(along))
    }

    /// The cell that holds `at`, or the one nearest to it on the lattice.
    pub fn place_of(&self, at: Vec3) -> Place {
        #[expect(clippy::cast_possible_truncation, reason = "a number past the greatest is the greatest")]
        let along = |coordinate: f32| {
            let cells = libm::floorf(coordinate / self.finest) as i32;
            cells.saturating_add(Self::MIDDLE).clamp(0, 2 * Self::MIDDLE - 1).cast_unsigned()
        };
        Place::new(at.to_array().map(along))
    }

    /// The side of a cell that has been doubled `level` times.
    pub fn side(&self, level: u32) -> f32 {
        #[expect(clippy::cast_precision_loss, reason = "a power of two")]
        let cells = (1_u32 << level) as f32;
        self.finest * cells
    }
}
