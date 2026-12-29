use crate::detail::Lattice;
use crate::place::Place;
use aethereal_ichor_sdf::Field;
use aethereal_math::{Aabb, Vec3};

/// The smallest cube a field is narrowed to, as how often a cell doubles to it: eight cells along each side. In a
/// smaller one there are too few points to ask of to pay for the narrowing.
const SMALLEST: u32 = 3;

/// A field narrowed to the cubes about a cell, each to half of the one before.
///
/// Every pass takes its cells in order, so the next one shares all but the last few cubes with the one before, and only
/// those are narrowed again. A figure of a hundred nodes comes down to the handful that make its surface there.
#[derive(Debug)]
pub struct Nearby<F> {
    whole: F,
    /// From the widest to the narrowest.
    cubes: Vec<Cube<F>>,
    /// How far out of a cube its field is still asked about, in metres.
    margin: f32,
}

#[derive(Debug)]
struct Cube<F> {
    level: u32,
    number: u64,
    field: F,
}

impl<F: Field> Nearby<F> {
    pub fn new(whole: F, margin: f32) -> Self {
        Self { whole, cubes: Vec::new(), margin }
    }

    /// How far out of a cube its field is still asked about, in metres.
    pub const fn margin(&self) -> f32 {
        self.margin
    }

    /// Everywhere.
    pub fn whole(&self) -> &F {
        &self.whole
    }

    /// About where it was last moved to.
    pub fn field(&self) -> &F {
        self.cubes.last().map_or(&self.whole, |cube| &cube.field)
    }

    /// The level of the widest cube about where both were last moved to in which `other` is alike, or `None` where there
    /// is none. Both are asked about as far out of a cube.
    pub fn alike(&self, other: &Self) -> Option<u32> {
        let pairs = self.cubes.iter().zip(&other.cubes);
        pairs.into_iter().find(|(own, other)| own.field.is_alike(&other.field)).map(|(own, _)| own.level)
    }

    /// From here on asked about as far as `margin` metres out of a cube.
    pub fn reaching(&mut self, margin: f32) {
        self.margin = margin;
        self.cubes.clear();
    }

    /// Moves to the cube at `place` that has been doubled `level` times, or to the smallest one that holds it.
    pub fn go(&mut self, place: Place, level: u32, lattice: &Lattice, scratch: &mut F::Scratch) {
        let level = level.max(SMALLEST);
        let holds = |cube: &&Cube<F>| cube.level >= level && cube.number == place.cube(cube.level);
        let kept = self.cubes.iter().take_while(holds).count();
        self.cubes.truncate(kept);

        let above = self.cubes.last().map_or(Place::BITS, |cube| cube.level);
        for level in (level..above).rev() {
            let half = lattice.side(level) * 0.5;
            let middle = lattice.at(place.first_of(level)) + Vec3::splat(half);
            let region = Aabb::from_half_extents(Vec3::splat(half + self.margin)).translate(middle);
            let field = self.field().within(region, scratch);
            self.cubes.push(Cube { level, number: place.cube(level), field });
        }
    }
}
