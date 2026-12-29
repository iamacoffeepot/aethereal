use super::facing;
use crate::easing::{Drifting, Easing, Travel};
use crate::figure::LegShape;
use crate::foot::Foot;
use crate::turn::turn_of;
use crate::{STEP_SECONDS, Sway};
use aethereal_data::Plain;
use aethereal_ichor_sdf::BoneId;
use aethereal_math::{Quat, Vec3};

/// How strongly a bone is drawn to where its leg has it, in radians a second. A foot that lands or leaves the ground changes
/// its speed at once, and an arm does not.
const SWAYING: f32 = 30.0;

/// The part of a leg's length that a foot is ahead of its hip, or behind it, at the end of a full stride.
const STRIDE: f32 = 0.42;

/// The square of the speed at which half of what a run adds is seen.
const RUN_SQUARE: f32 = 9.0;

/// A bone that goes with a leg's stride, as it follows it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Swaying {
    sway: Sway,
    /// How far it is turned from rest.
    pub turned: Drifting,
}

impl Swaying {
    pub fn new(sway: &Sway) -> Self {
        Self { sway: *sway, turned: Drifting::REST }
    }

    pub fn bone(&self) -> BoneId {
        self.sway.bone
    }

    pub fn turn(&self) -> Quat {
        turn_of(self.turned.at)
    }

    /// Follows its leg on by a step, of a body on its way as `travel` has it, that faces `heading`.
    pub fn follow(&mut self, travel: &Travel, heading: f32, legs: &[LegShape], feet: &[Foot]) {
        let leg = usize::from(self.sway.leg);
        let Sway { ahead, behind, running, .. } = self.sway;
        let strode = strode(travel.place, heading, &legs[leg], &feet[leg]);
        let square = travel.velocity.length_squared();
        let goal = ahead * strode.max(0.0) + behind * (-strode).max(0.0) + running * (square / (square + RUN_SQUARE));
        self.turned = self.turned.toward(goal, Easing::spring(SWAYING, STEP_SECONDS));
    }
}

/// How far `foot` is ahead of where it stands at rest beneath a body at `place`, from -1 for a full stride behind to 1.
fn strode(place: Vec3, heading: f32, leg: &LegShape, foot: &Foot) -> f32 {
    let from_body: Vec3 = facing(-heading) * (foot.sole(&leg.sole).hinge - place);
    ((from_body.z - leg.sole.hinge.z) / (leg.length() * STRIDE)).clamp(-1.0, 1.0)
}
