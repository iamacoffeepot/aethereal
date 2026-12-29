use crate::RigidPose;
use aethereal_math::{Aabb, Vec3};
use core::array;

/// The most steps the search for the nearest point takes, past which it stops wherever it is.
///
/// It ends by itself when a step gains nothing. Where the point is all but in the plane across the thinnest axis, and
/// near the rim, it starts far below its answer, and gains only half of what it has with each step until what that axis
/// adds to the length is less than an `f32` can tell from none: some twenty steps. It then doubles its digits with each.
const MOST_STEPS: u32 = 32;

/// The least a coordinate times its radius may be and not count as 0, in square metres. It moves no distance by as much
/// as an `f32` can tell, and one nearer 0 than this could give the search a slope past the greatest `f32`.
const LEAST_SCALED: f32 = 1e-30;

/// An ellipsoid, whose distance is the true one.
///
/// The usual closed form is right only at the surface. Its slope grows with the square of the ratio of the radii, and
/// it has no one value at the centre, so neither a blend's width nor a bound on its slope would mean anything.
///
/// The nearest point of the surface to `y` is `r²y / (t + r²)` on each axis, for the one `t` that puts it on the
/// surface, and the distance is `t` times the length of `y / (t + r²)`. It is sought here as `s = t + least²`, which
/// keeps its digits as `t` nears `-least²`, where the point is deep inside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ellipsoid {
    pose: RigidPose,
    radii: [f32; 3],
    least: f32,
    /// `r² - least²` on each axis: exactly 0 on the thinnest.
    excess: [f32; 3],
}

impl Ellipsoid {
    pub fn new(at: RigidPose, radii: Vec3) -> Self {
        let least = radii.x.min(radii.y).min(radii.z);
        let radii = radii.to_array();
        Self { pose: at.normalize(), radii, least, excess: radii.map(|radius| (radius - least) * (radius + least)) }
    }

    pub fn distance(&self, at: Vec3) -> f32 {
        let local = self.pose.undo(at).to_array();
        let scaled: [f32; 3] = array::from_fn(|axis| {
            let scaled = self.radii[axis] * local[axis].abs();
            if scaled < LEAST_SCALED {
                0.0
            } else {
                scaled
            }
        });
        // Each axis alone gives an `s` no greater than the answer, so the greatest is a start on the near side of it.
        let start = scaled.iter().zip(self.excess).fold(0.0_f32, |start, (scaled, excess)| start.max(scaled - excess));

        // The point lies in the plane across the thinnest axis, near enough the middle that the nearest point is
        // straight out of that plane, and no `s` above 0 puts it there.
        let level = self.nearest(scaled, start);
        let spent = square_sum(level);
        let centered = start <= 0.0;
        let short = spent <= 1.0;
        if centered && short {
            let aside = self.pull(level) * self.least * self.least;
            return -libm::sqrtf(self.least * self.least * (1.0 - spent) + aside * aside);
        }

        // Newton's method on the reciprocal of the length, which is nearly straight, and curves so that a step from
        // the near side never passes the answer.
        let mut offset = start;
        for _ in 0..MOST_STEPS {
            let nearest = self.nearest(scaled, offset);
            let length = libm::sqrtf(square_sum(nearest));
            let slope: f32 =
                nearest.iter().zip(self.excess).map(|(part, excess)| ratio(part * part, offset + excess)).sum();
            let next = offset + length * length * (length - 1.0) / slope;
            if next <= offset {
                break;
            }
            offset = next;
        }
        (offset - self.least * self.least) * self.pull(self.nearest(scaled, offset))
    }

    /// The surface's point that `s = offset` gives, with each axis over its radius.
    fn nearest(&self, scaled: [f32; 3], offset: f32) -> [f32; 3] {
        array::from_fn(|axis| ratio(scaled[axis], offset + self.excess[axis]))
    }

    /// The length of the slope `y / (t + r²)` at a point [`Self::nearest`] gave.
    fn pull(&self, nearest: [f32; 3]) -> f32 {
        libm::sqrtf(square_sum(array::from_fn(|axis| nearest[axis] / self.radii[axis])))
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.radii;
        let sides = [Vec3::X * x, Vec3::Y * y, Vec3::Z * z].map(|side| self.pose.rotation * side);
        let across = |axis: Vec3| libm::sqrtf(square_sum(sides.map(|side| side.dot(axis))));
        let half = Vec3::new(across(Vec3::X), across(Vec3::Y), across(Vec3::Z));
        Aabb::from_half_extents(half).translate(self.pose.translation)
    }
}

/// `part / whole`, and 0 for no part, whatever the whole.
fn ratio(part: f32, whole: f32) -> f32 {
    if part > 0.0 {
        part / whole
    } else {
        0.0
    }
}

fn square_sum(parts: [f32; 3]) -> f32 {
    parts.into_iter().map(|part| part * part).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::Samples;
    use aethereal_math::Quat;

    /// The distance by halving a bracket 200 times in `f64`: slow, plain, and with none of the above in it but `s`, sought
    /// by the ratio of its ends, which finds one near 0 with all its digits. A coordinate of 0 is taken as all but 0.
    fn bisected(radii: [f32; 3], at: [f32; 3]) -> f64 {
        let radii = radii.map(f64::from);
        let at = at.map(|along| f64::from(along).abs().max(1e-30));
        let least = radii.into_iter().fold(f64::INFINITY, f64::min);
        let foot = |s: f64| -> [f64; 3] {
            array::from_fn(|axis| {
                let radius = radii[axis];
                radius * radius * at[axis] / (s + (radius - least) * (radius + least))
            })
        };
        let mut low = 1e-60_f64;
        let mut high = 1e3_f64;
        for _ in 0..200 {
            let middle = (low * high).sqrt();
            let reached: f64 = foot(middle).iter().zip(radii).map(|(along, radius)| (along / radius).powi(2)).sum();
            if reached > 1.0 {
                low = middle;
            } else {
                high = middle;
            }
        }
        let apart: f64 = foot(high).iter().zip(at).map(|(along, from)| (along - from).powi(2)).sum();
        apart.sqrt() * (high - least * least).signum()
    }

    #[test]
    fn the_distance_is_the_true_one_inside_and_out() {
        // Catches a search that stops early or starts past its answer, and the flat middle of the inside, where no
        // `s` is right: on axes, at the centre, for thin discs, needles, and two or three equal radii.
        let mut samples = Samples::new(3);
        let shapes = [[0.1, 0.1, 0.1], [0.3, 0.3, 0.02], [0.02, 0.02, 0.5], [0.3, 0.1, 0.02], [0.2, 0.200_001, 0.1]];
        for radii in shapes {
            let ellipsoid = Ellipsoid::new(RigidPose::IDENTITY, Vec3::from_array(radii));
            for case in 0_u32..2000 {
                let mut at = samples.place(0.4).to_array();
                for (axis, along) in at.iter_mut().enumerate() {
                    if case >> axis & 1 == 1 {
                        *along = 0.0;
                    }
                }
                let distance = f64::from(ellipsoid.distance(Vec3::from_array(at)));
                let truth = bisected(radii, at);

                assert!((distance - truth).abs() < 1e-6, "{radii:?} at {at:?}: {distance}, and truly {truth}");
            }
        }
    }

    #[test]
    fn a_disc_s_rim_is_told_from_its_middle_plane() {
        // Catches a search that stops before it reaches its answer, which calls a point just outside the rim inside. It
        // has farthest to go from a point all but in the middle plane, by any amount an `f32` holds, whose nearest point
        // is all but at the rim: the coordinates across it are `(r² - least²) / r` along a unit direction.
        let mut samples = Samples::new(9);
        for radii in [[0.002, 0.03, 0.026], [0.013_670_079, 0.294_487_98, 0.257_229_36], [0.02, 0.3, 0.3]] {
            let ellipsoid = Ellipsoid::new(RigidPose::IDENTITY, Vec3::from_array(radii));
            let rim = |axis: usize| (radii[axis] - radii[0]) * (radii[axis] + radii[0]) / radii[axis];
            for aside in [0.0, 1e-42, 1e-35, 1e-25, 1e-15, 1e-9, 1e-7, 1e-5, 1e-3] {
                for _ in 0..200 {
                    let (across, up) = (samples.between(0.0, 1.0), samples.between(0.98, 1.02));
                    let at = [aside, rim(1) * across * up, rim(2) * libm::sqrtf(1.0 - across * across) * up];
                    let distance = f64::from(ellipsoid.distance(Vec3::from_array(at)));
                    let truth = bisected(radii, at);

                    assert!((distance - truth).abs() < 1e-6, "{radii:?} at {at:?}: {distance}, and truly {truth}");
                }
            }
        }
    }

    #[test]
    fn a_turned_disc_has_the_distance_of_one_that_is_not() {
        // Catches the same early stop where it is met in a form: a turned lens asked in its middle plane has a thin
        // coordinate that is only what rounding left.
        let mut samples = Samples::new(10);
        let radii = [0.03, 0.026, 0.002];
        for _ in 0..4000 {
            let turn =
                Quat::from_euler(samples.between(-3.0, 3.0), samples.between(-1.5, 1.5), samples.between(-3.0, 3.0));
            let pose = RigidPose { rotation: turn, translation: Vec3::ZERO };
            let at = [samples.between(-0.032, 0.032), samples.between(-0.028, 0.028), 0.0];
            let turned = Ellipsoid::new(pose, Vec3::from_array(radii)).distance(turn * Vec3::from_array(at));
            let truth = bisected(radii, at);

            assert!((f64::from(turned) - truth).abs() < 1e-6, "{pose:?} at {at:?}: {turned}, and truly {truth}");
        }
    }
}
