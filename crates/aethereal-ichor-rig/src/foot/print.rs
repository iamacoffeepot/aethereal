use super::{Sole, SoleShape};
use crate::easing::smooth;
use crate::turn::holding;
use crate::{Footing, Ground};
use aethereal_data::Plain;
use aethereal_math::{Quat, Vec3};
use core::f32::consts::FRAC_PI_6;

/// How many times a half of the sole is pitched toward the ground. On a plane it lies there at the first, and over a
/// crease each time leaves about the square of what was left.
const SETTLING: u32 = 6;

/// The most a half of the sole is pitched to meet the ground, in radians.
const MOST_PITCH: f32 = 1.0;

/// How far the heel lifts over the ball before the foot leaves the ground: 30 degrees.
const TOE_OFF: f32 = FRAC_PI_6;

/// The part of a roll by which the heel has lifted all of its way. The rest is the last push, at that angle.
const ROLLED_BY: f32 = 0.7;

/// Where a foot stands: heel, ball, and toe on the ground.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Print {
    /// The place of the sole's ball, on the ground.
    pub ball: Vec3,
    /// Which way the foot points, level and of length one.
    pub heading: Vec3,
    /// Which way the ground at the ball faces.
    pub normal: Vec3,
    pub sole: Sole,
}

impl Print {
    /// The foot set down with its ball straight above or below `at`, or `None` where the ground is not under all of it.
    pub fn on<G: Ground>(ground: &G, shape: &SoleShape, at: Vec3, heading: Vec3) -> Option<Self> {
        let Footing::On { height_meters, normal } = ground.under(at) else {
            return None;
        };
        let ball = Vec3::new(at.x, height_meters, at.z);
        let laid = shape.laid(normal, heading);
        let pitched = |pitch: f32| laid * Quat::from_axis_angle(shape.side, pitch);

        let fore_pitch = settled(ground, ball, |pitch| pitched(pitch) * (shape.toe - shape.ball))?;
        let hinge = ball + pitched(fore_pitch) * (shape.hinge - shape.ball);
        let rear_pitch = settled(ground, hinge, |pitch| pitched(pitch) * (shape.heel - shape.hinge))?;
        Some(Self { ball, heading, normal, sole: Sole { hinge, laid, rear_pitch, fore_pitch } })
    }

    /// The sole with its heel where it stands and its toe raised by `pitch`.
    pub fn struck(&self, shape: &SoleShape, pitch: f32) -> Sole {
        let heel = self.sole.rear(shape).apply(shape.heel);
        let rear_pitch = self.sole.rear_pitch - pitch;
        let turned = self.sole.laid * Quat::from_axis_angle(shape.side, rear_pitch);
        Sole {
            hinge: holding(turned, shape.heel, heel).apply(shape.hinge),
            laid: self.sole.laid,
            rear_pitch,
            fore_pitch: self.sole.fore_pitch - pitch,
        }
    }

    /// The sole `part` of the way through a roll: its forefoot where it stands, and its heel raised.
    pub fn rolling(&self, part: f32) -> Sole {
        let raised = TOE_OFF * smooth(part / ROLLED_BY);
        Sole { rear_pitch: self.sole.rear_pitch + raised, ..self.sole }
    }
}

/// The pitch at which the end of an arm from `pivot` lies on the ground, where `arm` is the arm at a pitch.
fn settled<G: Ground>(ground: &G, pivot: Vec3, arm: impl Fn(f32) -> Vec3) -> Option<f32> {
    let mut pitch = 0.0_f32;
    for _ in 0..SETTLING {
        let reach = arm(pitch);
        let end = pivot + reach;
        let Footing::On { height_meters, normal } = ground.under(end) else {
            return None;
        };

        // How fast the end leaves the ground as the arm is pitched on: across the arm, less what the ground climbs.
        let ahead = arm(pitch + 0.5) - arm(pitch - 0.5);
        let rate = ahead.dot(normal) / normal.y;
        if rate.abs() < 1e-4 {
            break;
        }
        pitch = (pitch - (end.y - height_meters) / rate).clamp(-MOST_PITCH, MOST_PITCH);
    }
    Some(pitch)
}
