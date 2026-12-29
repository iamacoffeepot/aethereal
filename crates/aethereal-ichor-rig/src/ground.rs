use aethereal_data::Plain;
use aethereal_ichor_sdf::{Facet, Heights};
use aethereal_math::Vec3;

/// The ground a foot stands on.
pub trait Ground {
    /// What is straight above or below `foot`.
    fn under(&self, foot: Vec3) -> Footing;
}

/// The ground at one place.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Footing {
    /// There is none.
    Air,
    /// It is there.
    On {
        /// How high it is, in metres.
        height_meters: f32,
        /// Which way it faces: a unit direction that points up.
        normal: Vec3,
    },
}

impl Ground for Heights {
    fn under(&self, foot: Vec3) -> Footing {
        match self.facet(foot) {
            Facet::Outside => Footing::Air,
            Facet::On { corners: [first, second, third], .. } => {
                let normal = (second - first).cross(third - first).normalize();
                let away = foot - first;
                Footing::On { height_meters: first.y - (away.x * normal.x + away.z * normal.z) / normal.y, normal }
            }
        }
    }
}

/// Flat ground that never ends, at a height or on a slope.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    /// A point of it.
    pub point: Vec3,
    /// Which way it faces, a unit direction that points up.
    pub normal: Vec3,
}

impl Plane {
    pub const fn level(height_meters: f32) -> Self {
        Self { point: Vec3::new(0.0, height_meters, 0.0), normal: Vec3::Y }
    }
}

impl Ground for Plane {
    fn under(&self, foot: Vec3) -> Footing {
        let away = foot - self.point;
        let height_meters = self.point.y - (away.x * self.normal.x + away.z * self.normal.z) / self.normal.y;
        Footing::On { height_meters, normal: self.normal }
    }
}
