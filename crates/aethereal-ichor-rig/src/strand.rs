use crate::turn::{arc, mix};
use crate::{Chain, Footing, Ground, STEP_SECONDS};
use aethereal_data::Plain;
use aethereal_ichor_sdf::{BoneId, RigidPose};
use aethereal_math::{Quat, Vec3};
use core::f32::consts::TAU;

/// How many parts a step is cut into for what swings.
const PARTS: u16 = 4;

/// The standard pull of the earth, in metres a second squared.
pub const GRAVITY: f32 = 9.806_65;

/// The cosine and the sine of the farthest a bone of a chain turns from the one before it, 75 degrees.
pub const MOST_BENT: (f32, f32) = (0.258_819_05, 0.965_925_8);

/// A bone of a chain, which swings: a length that cannot change, from a joint that is carried to an end that is not.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Strand {
    pub bone: BoneId,
    pub joint: Vec3,
    pub end: Vec3,
    /// How strongly it is drawn to its rest, in radians a second.
    pull: f32,
    damping: f32,
    radius_meters: f32,
}

/// The end of a strand.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Bead {
    /// Where it is from the strand's joint, along the world's axes: far from the origin a place in the world is too coarse to
    /// come to rest in.
    pub from_joint: Vec3,
    /// How fast it goes in the world.
    pub velocity: Vec3,
}

impl Bead {
    /// The end of `strand` as it hangs at rest from a parent that is turned by `rotation`.
    pub fn hung(strand: &Strand, rotation: Quat, velocity: Vec3) -> Self {
        Self { from_joint: rotation * (strand.end - strand.joint), velocity }
    }
}

impl Strand {
    pub fn new(chain: &Chain, bone: BoneId, joint: Vec3, end: Vec3) -> Self {
        let (pull, damping, radius_meters) = (TAU * chain.stiffness, chain.damping, chain.radius_meters);
        Self { bone, joint, end, pull, damping, radius_meters }
    }

    /// Moves `bead` on by a step in which the bone before this one goes from `was` to `now`, and answers how this one is
    /// turned from that one.
    ///
    /// Each part of the step is one of extended position-based dynamics: the bead goes on as it went, is drawn toward its
    /// rest by a compliant constraint, and is put back at its bone's length by a stiff one, in which only the bead gives
    /// way. So a chain is worked out once from root to tip, and however hard it is pulled no bead is farther from its
    /// joint than its bone is long: there is nothing in it that can grow.
    pub fn swing<G: Ground>(&self, bead: &mut Bead, was: RigidPose, now: RigidPose, ground: &G) -> Quat {
        let seconds = STEP_SECONDS / f32::from(PARTS);
        let rest = self.end - self.joint;
        let length = rest.length();
        let to = now.apply(self.joint);
        let carry = (to - was.apply(self.joint)) / f32::from(PARTS);
        let left = libm::expf(-2.0 * self.damping * self.pull * seconds);
        let drawn = self.pull * self.pull * seconds * seconds;
        let given = drawn / (1.0 + drawn);

        let mut last_goal = was.rotation * rest;
        let mut turned = now.rotation;
        for part in 1..=PARTS {
            let amount = f32::from(part) / f32::from(PARTS);
            let rotation = mix(was.rotation, now.rotation, amount);
            let joint = to - carry * f32::from(PARTS - part);
            let goal = rotation * rest;
            let carried = (goal - last_goal + carry) / seconds;

            // It hangs at rest as it was drawn, so only what its parent's turn changes of the earth's pull is felt.
            let sag = (rotation * Vec3::Y - Vec3::Y) * GRAVITY;
            let velocity = carried + (bead.velocity - carried) * left + sag * seconds;
            let free = bead.from_joint + velocity * seconds - carry;
            let pulled = free + (goal - free) * given;

            let straight = goal.normalize();
            let along = bent(pulled.normalize_or(straight), straight);
            let end = self.above(along * length, joint, length, ground);
            *bead = Bead { from_joint: end, velocity: (end - bead.from_joint + carry) / seconds };
            last_goal = goal;
            turned = arc(straight, end.normalize_or(straight)) * rotation;
        }
        (now.rotation.conjugate() * turned).normalize()
    }

    /// `end`, from `joint`, raised about it to clear the ground beneath, as far as its length lets it.
    fn above<G: Ground>(&self, end: Vec3, joint: Vec3, length: f32, ground: &G) -> Vec3 {
        let Footing::On { height_meters, .. } = ground.under(joint + end) else {
            return end;
        };
        let least = height_meters + self.radius_meters - joint.y;
        if end.y >= least {
            return end;
        }

        let climb = least.clamp(-length, length);
        let level = Vec3::new(end.x, 0.0, end.z).normalize_or(Vec3::ZERO);
        Vec3::Y * climb + level * libm::sqrtf((length * length - climb * climb).max(0.0))
    }
}

/// Unit `along`, turned back toward unit `straight` where it is bent farther from it than a bone goes.
fn bent(along: Vec3, straight: Vec3) -> Vec3 {
    let (cosine, sine) = MOST_BENT;
    if along.dot(straight) >= cosine {
        return along;
    }
    let aside = (along - straight * along.dot(straight)).normalize_or(Vec3::ZERO);
    (straight * cosine + aside * sine).normalize()
}
