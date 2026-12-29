//! The shapes, each made ready to evaluate. Each distance is exact outside its shape, is negative inside, and changes
//! by at most a metre over a metre.

mod ellipsoid;
mod round_box;
mod round_cone;

use crate::Shape;
use aethereal_math::{Aabb, Vec3};
use ellipsoid::Ellipsoid;
use round_box::RoundBox;
use round_cone::RoundCone;

/// The box of what has no edge.
const EVERYWHERE: Aabb = Aabb { min: Vec3::splat(f32::NEG_INFINITY), max: Vec3::splat(f32::INFINITY) };

/// A shape, ready to evaluate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Volume {
    Ball { center: Vec3, radius: f32 },
    RoundCone(RoundCone),
    Ellipsoid(Ellipsoid),
    RoundBox(RoundBox),
    HalfSpace { point: Vec3, normal: Vec3 },
}

impl From<Shape> for Volume {
    fn from(shape: Shape) -> Self {
        match shape {
            Shape::RoundCone { from, to, from_radius_meters, to_radius_meters } => {
                round_cone::volume(from, to, from_radius_meters, to_radius_meters)
            }
            Shape::Ellipsoid { at, radii_meters } => Self::Ellipsoid(Ellipsoid::new(at, radii_meters)),
            Shape::RoundBox { at, half_extents_meters, round_meters } => {
                Self::RoundBox(RoundBox::new(at, half_extents_meters, round_meters))
            }
            Shape::HalfSpace { point, normal } => Self::HalfSpace { point, normal: normal.normalize() },
        }
    }
}

impl Volume {
    /// How far `at` is from the surface, in metres, negative inside.
    pub fn distance(&self, at: Vec3) -> f32 {
        match self {
            Self::Ball { center, radius } => (at - *center).length() - radius,
            Self::RoundCone(cone) => cone.distance(at),
            Self::Ellipsoid(ellipsoid) => ellipsoid.distance(at),
            Self::RoundBox(solid) => solid.distance(at),
            Self::HalfSpace { point, normal } => (at - *point).dot(*normal),
        }
    }

    /// How far from the origin a shape may stand that its distance does not tell of: the plane of a half space may
    /// pass close by a place whose distance to it is worked out from a point far along it.
    pub fn remoteness(&self) -> f32 {
        match self {
            Self::HalfSpace { point, .. } => point.length(),
            Self::Ball { .. } | Self::RoundCone(_) | Self::Ellipsoid(_) | Self::RoundBox(_) => 0.0,
        }
    }

    /// A box that holds the shape.
    pub fn bounds(&self) -> Aabb {
        match self {
            Self::Ball { center, radius } => ball_bounds(*center, *radius),
            Self::RoundCone(cone) => cone.bounds(),
            Self::Ellipsoid(ellipsoid) => ellipsoid.bounds(),
            Self::RoundBox(solid) => solid.bounds(),
            Self::HalfSpace { .. } => EVERYWHERE,
        }
    }
}

fn ball_bounds(center: Vec3, radius: f32) -> Aabb {
    grown(Aabb { min: center, max: center }, radius)
}

/// `bounds` with each face moved out by `by`.
pub fn grown(bounds: Aabb, by: f32) -> Aabb {
    Aabb { min: bounds.min - Vec3::splat(by), max: bounds.max + Vec3::splat(by) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::Samples;
    use std::vec::Vec;

    fn slope(volume: &Volume, at: Vec3) -> Vec3 {
        let step = 1.0 / 512.0;
        let along = |axis: Vec3| volume.distance(at + axis * step) - volume.distance(at - axis * step);
        Vec3::new(along(Vec3::X), along(Vec3::Y), along(Vec3::Z)) / (2.0 * step)
    }

    #[test]
    fn a_shape_s_distance_outside_leads_straight_to_its_surface() {
        // Catches a distance that is only a bound, as the usual ellipsoid's is: walked down its own slope by itself
        // it stops short of the surface or passes through it, and a blend's band is another width on each side.
        let mut samples = Samples::new(1);
        let mut walked = 0_u32;
        for _ in 0..4000 {
            let volume = Volume::from(samples.bounded_shape());
            let at = samples.place(1.5);
            let distance = volume.distance(at);
            let direction = slope(&volume, at);
            // Within a step of a crease of the distance, the two sides' slopes are averaged and lead nowhere.
            let smooth = (direction.length() - 1.0).abs() < 1e-3;
            if distance > 0.02 && smooth {
                let landed = volume.distance(at - direction.normalize() * distance).abs();

                assert!(landed < 4e-3 * distance.max(0.25), "{volume:?} from {at:?} lands {landed} off");
                walked += 1;
            }
        }

        assert!(walked > 2000, "only {walked} of the walks began outside");
    }

    #[test]
    fn a_shape_s_box_touches_it_on_every_side() {
        // Catches a box of a turned shape that leaves a corner out, or that is the box of its unturned axes and so
        // far too large: the surface must come within the box and close to each face.
        let mut samples = Samples::new(2);
        for _ in 0..300 {
            let volume = Volume::from(samples.bounded_shape());
            let bounds = volume.bounds();
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                for outward in [axis, -axis] {
                    let corners = bounds.corners().map(|corner| corner.dot(outward));
                    let reach = corners.into_iter().fold(f32::NEG_INFINITY, f32::max);
                    // Seen from far off, a surface's nearest point is the one that reaches farthest toward the eye.
                    let away = 4000.0;
                    let seen = away - volume.distance(bounds.center() + outward * away);
                    let reached = bounds.center().dot(outward) + seen;

                    assert!(
                        (reach - reached).abs() < 4e-3,
                        "{volume:?} reaches {reached} of {reach} along {outward:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_cone_whose_one_end_holds_the_other_is_a_ball() {
        // Catches the cone's side worked out where it has none, which is the square root of a number below zero.
        let from = Vec3::new(0.0, 0.1, 0.0);
        let cones: Vec<Volume> = [(Vec3::ZERO, 0.3, 0.1), (from, 0.2, 0.2), (Vec3::ZERO, 0.3, 0.2)]
            .into_iter()
            .map(|(to, from_radius_meters, to_radius_meters)| {
                Volume::from(Shape::RoundCone { from, to, from_radius_meters, to_radius_meters })
            })
            .collect();

        assert_eq!(cones[0], Volume::Ball { center: from, radius: 0.3 });
        assert_eq!(cones[1], Volume::Ball { center: from, radius: 0.2 });
        assert_eq!(cones[2], Volume::Ball { center: from, radius: 0.3 });
    }
}
