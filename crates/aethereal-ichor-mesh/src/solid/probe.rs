use super::nearby::Nearby;
use crate::detail::Lattice;
use crate::place::Place;
use aethereal_ichor_sdf::{Field, Sample};
use aethereal_math::Vec3;

/// The four corners of a cube no two of which share an edge.
const TETRAHEDRON: [Vec3; 4] =
    [Vec3::new(1.0, -1.0, -1.0), Vec3::new(-1.0, -1.0, 1.0), Vec3::new(-1.0, 1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)];

/// The least slope a way out of a surface can be read from.
const LEAST_SLOPE: f32 = 1.0 / 64.0;

/// A field, and what it is asked with.
pub struct Probe<'a, F: Field> {
    pub near: &'a mut Nearby<F>,
    pub scratch: &'a mut F::Scratch,
    pub lattice: &'a Lattice,
}

impl<F: Field> Probe<'_, F> {
    /// Makes ready for points in and about the cube at `place` that has been doubled `level` times.
    pub fn go(&mut self, place: Place, level: u32) {
        self.near.go(place, level, self.lattice, self.scratch);
    }

    /// The same for points about `at`.
    pub fn go_to(&mut self, at: Vec3) {
        self.go(self.lattice.place_of(at), 0);
    }

    pub fn distance(&mut self, at: Vec3) -> f32 {
        self.near.field().distance(at, self.scratch)
    }

    pub fn sample(&mut self, at: Vec3) -> Sample {
        self.near.field().sample(at, self.scratch)
    }

    /// How the distance changes over a metre along each axis, from four points `reach` metres to each side of `at`.
    pub fn slope(&mut self, at: Vec3, reach: f32) -> Vec3 {
        let pulls = TETRAHEDRON.map(|corner| corner * self.distance(at + corner * reach));
        (pulls[0] + pulls[1] + pulls[2] + pulls[3]) / (4.0 * reach)
    }

    /// Which way is out at `at`, or `otherwise` where the field is level.
    pub fn facing(&mut self, at: Vec3, reach: f32, otherwise: Vec3) -> Vec3 {
        let slope = self.slope(at, reach);
        if slope.length() < LEAST_SLOPE {
            otherwise
        } else {
            slope.normalize()
        }
    }

    /// `at` moved along the slope to where the distance is 0, were the slope the same all the way. It stays where the
    /// field is all but level, as over the middle of a groove.
    pub fn settled(&mut self, at: Vec3) -> Vec3 {
        let slope = self.slope(at, self.fine_reach());
        let squared = slope.length_squared();
        if squared < 1.0 / 16.0 {
            at
        } else {
            at - slope * (self.distance(at) / squared)
        }
    }

    /// How far to each side a surface's own slope is read: well within a cell, and well over what rounding hides.
    pub fn fine_reach(&self) -> f32 {
        (self.lattice.finest * 0.25).max(self.lattice.slack * 64.0)
    }
}
