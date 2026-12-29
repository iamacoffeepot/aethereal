pub mod extent;
mod leg;
mod make;

pub use leg::LegShape;

use crate::foot::{Foot, Sole, Tether};
use crate::strand::Strand;
use crate::turn::{holding, mix, turn_of};
use crate::{Contact, Footing, Hinge};
use aethereal_data::{Plain, Str};
use aethereal_ichor_sdf::{BoneId, Parent, RigidPose};
use aethereal_math::{Aabb, Quat, Vec3};
use alloc::vec::Vec;

/// How far a leg may be from its foot and still be said to reach it: far less than is seen, and more than is lost in
/// rounding.
const SLACK_METERS: f32 = 5e-5;

/// The most a body is let down, as a part of its longest leg's length.
const MOST_LET_DOWN: f32 = 0.25;

/// The part left of what a leg is kept short of straight as it lets go of its foot.
const GIVEN_UP: f32 = 0.5;

/// What of a character does not change as it moves: its form and its spec, read once.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Figure {
    pub center: BoneId,
    pub mass_kilograms: f32,
    pub bones: Vec<RestBone>,
    pub legs: Vec<LegShape>,
    pub strands: Vec<Strand>,
    pub hinges: Vec<Hinge>,
    /// The names of the form's expressions, each at its id.
    pub expressions: Vec<Str>,
}

/// A bone at rest.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct RestBone {
    pub parent: Parent,
    /// The point it turns about, in rest space.
    pub joint: Vec3,
    pub role: Role,
    /// What of the form it pulls, in rest space.
    pub extent: Aabb,
}

/// What moves a bone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Role {
    /// Its own turn from rest.
    Turned,
    /// The leg at that place in the figure's, solved from its foot.
    Leg(u16),
    /// Its parent alone: it is the first of a chain.
    Carried,
    /// The strand at that place in the figure's.
    Strand(u16),
    /// The hinge at that place in the figure's, by how much of its expression shows.
    Hinged(u16),
}

/// All that is drawn of a character at one step.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Moment {
    /// Where the form's origin is, but for how far the body is let down.
    pub place: Vec3,
    pub facing: Quat,
    /// How far below its height the body is, in metres.
    pub down_meters: f32,
    /// How far short of straight its legs are kept, as a part of their length.
    pub give: f32,
    /// Each bone's turn from rest, in its parent's. A leg's bones and a hinge's have none of their own.
    pub turns: Vec<Quat>,
    pub feet: Vec<Foot>,
    /// How much of each expression it shows.
    pub weights: Vec<f32>,
    /// The ground beneath it.
    pub floor: Footing,
}

/// What the bones are worked out from: a moment, or a way between two.
pub struct Stance {
    pub place: Vec3,
    pub facing: Quat,
    pub down_meters: f32,
    pub give: f32,
    pub turns: Vec<Quat>,
    pub feet: Vec<Placed>,
    /// How much of each expression it shows.
    pub weights: Vec<f32>,
}

/// A foot of a stance.
#[derive(Clone, Copy)]
pub struct Placed {
    pub sole: Sole,
    pub load: f32,
    pub tether: Tether,
    /// How far it is in the air: 0 on the ground, where its leg must reach it, and 1 where it goes no farther than its leg.
    /// It is between the two only between two steps, as it leaves the ground or lands.
    pub loose: f32,
}

impl Placed {
    fn new(foot: &Foot, leg: &LegShape) -> Self {
        let loose = match foot {
            Foot::Planted { .. } | Foot::Rolling { .. } | Foot::Landing { .. } => 0.0,
            Foot::Swinging(_) => 1.0,
        };
        Self { sole: foot.sole(&leg.sole), load: foot.load(), tether: foot.tether(), loose }
    }

    /// Whether it is on the ground.
    pub fn is_held(&self) -> bool {
        self.loose <= 0.0
    }

    fn mixed(&self, to: &Self, amount: f32) -> Self {
        Self {
            sole: self.sole.mixed(&to.sole, amount),
            load: self.load + (to.load - self.load) * amount,
            tether: self.tether.mixed(to.tether, amount),
            loose: self.loose + (to.loose - self.loose) * amount,
        }
    }
}

impl Stance {
    /// The body's move from rest space to world space.
    pub fn body(&self) -> RigidPose {
        RigidPose { rotation: self.facing, translation: self.place - Vec3::Y * self.down_meters }
    }
}

impl Moment {
    pub fn stance(&self, figure: &Figure) -> Stance {
        Stance {
            place: self.place,
            facing: self.facing,
            down_meters: self.down_meters,
            give: self.give,
            turns: self.turns.clone(),
            feet: self.feet.iter().zip(&figure.legs).map(|(foot, leg)| Placed::new(foot, leg)).collect(),
            weights: self.weights.clone(),
        }
    }

    /// The stance `amount` of the way from this moment to `to`.
    pub fn between(&self, to: &Self, figure: &Figure, amount: f32) -> Stance {
        let feet = self.feet.iter().zip(&to.feet).zip(&figure.legs);
        Stance {
            place: self.place.lerp(to.place, amount),
            facing: mix(self.facing, to.facing, amount),
            down_meters: self.down_meters + (to.down_meters - self.down_meters) * amount,
            give: self.give + (to.give - self.give) * amount,
            turns: self.turns.iter().zip(&to.turns).map(|(from, to)| mix(*from, *to, amount)).collect(),
            feet: feet.map(|((from, to), leg)| Placed::new(from, leg).mixed(&Placed::new(to, leg), amount)).collect(),
            weights: self.weights.iter().zip(&to.weights).map(|(from, to)| from + (to - from) * amount).collect(),
        }
    }
}

impl Figure {
    pub fn bone(&self, bone: BoneId) -> &RestBone {
        &self.bones[usize::from(bone.0)]
    }

    /// The length of its longest leg, or 0 for one with none.
    pub fn longest_leg(&self) -> f32 {
        self.legs.iter().map(LegShape::length).fold(0.0, f32::max)
    }

    /// Whether `leg` reaches its foot from where the stance has the body. One that is left behind for a step or two gives up
    /// some of what it is kept short of straight.
    pub fn is_reached(&self, leg: usize, stance: &Stance) -> bool {
        let shape = &self.legs[leg];
        let give = stance.give * GIVEN_UP;
        shape.need(self.hip(shape, stance), &stance.feet[leg].sole, give) <= stance.down_meters + SLACK_METERS
    }

    /// How far down the body is to be for every leg that stands to reach its foot, but for one that would need it lower
    /// than a body goes: no higher than it is.
    pub fn reaching(&self, stance: &Stance) -> f32 {
        let held = self.legs.iter().zip(&stance.feet).filter(|(_, placed)| placed.is_held());
        held.map(|(leg, placed)| leg.need(self.hip(leg, stance), &placed.sole, stance.give))
            .filter(|need| *need <= self.most_let_down())
            .fold(stance.down_meters, f32::max)
    }

    /// The move, among `moves`, of the bone that a chain's `bone` hangs from. No strand hangs from nothing.
    pub fn parent_of(&self, bone: BoneId, moves: &[RigidPose]) -> RigidPose {
        match self.bone(bone).parent {
            Parent::Root => RigidPose::IDENTITY,
            Parent::Bone(parent) => moves[usize::from(parent.0)],
        }
    }

    /// Every bone's move from rest space to world space.
    ///
    /// `swing` turns each strand, which it is given with its place among the figure's, its parent's move, and all of the
    /// moves before it.
    pub fn moves(&self, stance: &Stance, mut swing: impl FnMut(usize, &Strand, RigidPose) -> Swung) -> Vec<RigidPose> {
        let body = stance.body();
        let mut moves: Vec<RigidPose> = Vec::with_capacity(self.bones.len());
        let mut legs: Vec<[RigidPose; 4]> = self.legs.iter().map(|_| [RigidPose::IDENTITY; 4]).collect();
        for (index, bone) in self.bones.iter().enumerate() {
            let parent = match bone.parent {
                Parent::Root => body,
                Parent::Bone(parent) => moves[usize::from(parent.0)],
            };
            let turned =
                |turn: Quat| holding((parent.rotation * turn).normalize(), bone.joint, parent.apply(bone.joint));
            let made = match bone.role {
                Role::Turned => turned(stance.turns[index]),
                Role::Carried => parent,
                Role::Strand(strand) => {
                    let strand = usize::from(strand);
                    match swing(strand, &self.strands[strand], parent) {
                        Swung::AsItWas => turned(stance.turns[index]),
                        Swung::To(turn) => turned(turn),
                    }
                }
                Role::Hinged(hinge) => {
                    let Hinge { expression, turn, .. } = self.hinges[usize::from(hinge)];
                    turned(turn_of(turn * stance.weights[usize::from(expression.0)]))
                }
                Role::Leg(leg) => {
                    let leg = usize::from(leg);
                    let shape = &self.legs[leg];
                    let part = shape.part(index);
                    if part == 0 {
                        legs[leg] = shape.solve(parent, &stance.feet[leg], stance.give);
                    }
                    legs[leg][part]
                }
            };
            moves.push(made);
        }
        moves
    }

    /// The moves of a stance whose strands hang as it says.
    pub fn moves_as_they_are(&self, stance: &Stance) -> Vec<RigidPose> {
        self.moves(stance, |_, _, _| Swung::AsItWas)
    }

    pub fn contact(&self, leg: usize, placed: &Placed, moves: &[RigidPose]) -> Contact {
        let shape = &self.legs[leg];
        Contact {
            heel: moves[usize::from(shape.ankle.0)].apply(shape.sole.heel),
            toe: moves[usize::from(shape.ball.0)].apply(shape.sole.toe),
            normal: placed.sole.laid * shape.sole.up,
            load: placed.load,
        }
    }

    /// The most the body is let down.
    pub fn most_let_down(&self) -> f32 {
        self.longest_leg() * MOST_LET_DOWN
    }

    /// Where a leg's hip would be were the body not let down.
    pub fn hip(&self, leg: &LegShape, stance: &Stance) -> Vec3 {
        stance.facing * self.hip_from(leg, &stance.turns) + stance.place
    }

    /// Where a leg's hip is in the body's space, when its bones are turned by `turns`.
    pub fn hip_from(&self, leg: &LegShape, turns: &[Quat]) -> Vec3 {
        let hip = self.bone(leg.hip);
        let mut at = hip.joint;
        let mut above = hip.parent;
        while let Parent::Bone(bone) = above {
            let rest = self.bone(bone);
            at = rest.joint + turns[usize::from(bone.0)] * (at - rest.joint);
            above = rest.parent;
        }
        at
    }
}

/// What became of a strand.
pub enum Swung {
    /// It hangs as its stance says.
    AsItWas,
    /// It has turned so far from rest, in its parent's.
    To(Quat),
}
