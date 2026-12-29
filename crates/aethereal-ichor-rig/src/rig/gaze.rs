use super::{facing, held_to};
use crate::easing::{Drifting, Easing};
use crate::{Gaze, GazeJoint, STEP_SECONDS};
use aethereal_data::Plain;
use aethereal_ichor_sdf::BoneId;
use aethereal_math::{Quat, Vec3};
use core::f32::consts::{FRAC_PI_6, PI};

/// The farthest a look turns aside, and up or down, in radians: 80 degrees and 50.
const MOST_ASIDE: f32 = 1.396_263_4;
const MOST_RAISED: f32 = 0.872_664_63;

/// How far from straight behind, in radians, a look changes sides: up to 30 degrees past it, it stays on the side it is
/// on, so that it does not swing across and back as what it looks at drifts behind.
const BEHIND: f32 = FRAC_PI_6;

/// The farthest off that what is looked at is taken to be, in metres.
const FARTHEST: f32 = 1e6;

/// How far a critically damped spring turns through on its way to half of a step, in radians.
const HALF_WAY: f32 = 1.678_347;

/// A bone that takes part in a look, as it follows it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Glance {
    pub bone: BoneId,
    share: f32,
    lag_seconds: f32,
    /// How far it is turned: down in `x`, and aside in `y`.
    pub turned: Drifting,
}

impl Glance {
    #[expect(clippy::cast_precision_loss, reason = "a lag, of which a millionth more or less is not seen")]
    pub fn new(joint: &GazeJoint) -> Self {
        let lag_seconds = joint.lag_nanos as f32 / 1e9;
        Self { bone: joint.bone, share: joint.share, lag_seconds, turned: Drifting::REST }
    }

    pub fn turn(&self) -> Quat {
        Quat::from_euler(self.turned.at.y, self.turned.at.x, 0.0)
    }

    /// Follows a look `wanted` on by a step.
    pub fn follow(&mut self, wanted: Vec3) {
        // One that lags by less than a step comes half of the way within it.
        let by = Easing::spring(HALF_WAY / self.lag_seconds.max(STEP_SECONDS), STEP_SECONDS);
        self.turned = self.turned.toward(wanted * self.share, by);
    }
}

/// How far a body at `place` with `heading` is to turn its look from straight ahead, from eyes at `eyes` at rest: down in
/// `x`, and aside in `y`. `side` is which way it is turned aside now, by its sign.
pub fn look(gaze: Gaze, eyes: Vec3, place: Vec3, heading: f32, side: f32) -> Vec3 {
    let Gaze::At(target) = gaze else {
        return Vec3::ZERO;
    };
    let away = facing(-heading) * held_to(target - place, FARTHEST) - eyes;
    if away.length_squared() < 1e-6 {
        return Vec3::ZERO;
    }

    let level = libm::sqrtf(away.x * away.x + away.z * away.z);
    let angle = libm::atan2f(away.x, away.z);
    let crosses = angle * side < 0.0;
    let behind = angle.abs() > PI - BEHIND;
    let kept = if crosses && behind {
        -angle
    } else {
        angle
    };
    let aside = kept.clamp(-MOST_ASIDE, MOST_ASIDE);
    let raised = libm::atan2f(away.y, level).clamp(-MOST_RAISED, MOST_RAISED);
    Vec3::new(-raised, aside, 0.0)
}
