use aethereal_data::{Migrate, Plain};
use aethereal_ichor_sdf::{BoneId, ExpressionId};
use aethereal_math::Vec3;
use alloc::vec::Vec;

/// How a form's bones move: what is authored of a character beside its form.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "ichor.rig.spec")]
pub struct RigSpec {
    /// The bone that all but the legs is carried by, which leans.
    pub center: BoneId,
    /// What it weighs, by which a push moves it.
    pub mass_kilograms: f32,
    /// Its legs, in the order left, right, and from the front back. Those that step together are every other one of the
    /// first pair, and the other two of the next.
    #[migrate(nested, default)]
    pub legs: Vec<Leg>,
    /// The bones that turn to what it looks at.
    #[migrate(nested, default)]
    pub gaze: Vec<GazeJoint>,
    /// What hangs from it and swings.
    #[migrate(nested, default)]
    pub chains: Vec<Chain>,
    /// The bones that its expressions turn.
    #[migrate(nested, default)]
    pub hinges: Vec<Hinge>,
    /// The bones that go with its stride.
    #[migrate(nested, default)]
    pub sways: Vec<Sway>,
    /// What it does unasked.
    #[migrate(nested, default)]
    pub habits: Vec<Habit>,
}

/// A leg of two bones, and a foot of two that hinges at its ball. Each bone's parent is the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Leg {
    /// The thigh.
    pub hip: BoneId,
    /// The shin.
    pub knee: BoneId,
    /// The foot behind its ball.
    pub ankle: BoneId,
    /// The foot before its ball.
    pub ball: BoneId,
    /// The sole's end at the heel, in rest space.
    pub heel: Vec3,
    /// The sole's end at the toe, in rest space.
    pub toe: Vec3,
}

/// A bone that takes part in a look.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct GazeJoint {
    /// The bone.
    pub bone: BoneId,
    /// How much of the whole turn it makes, from 0 to 1. The bones beneath it carry it by theirs.
    pub share: f32,
    /// How long it takes to come half of the way. The eyes have the least, then the head, then the shoulders.
    pub lag_nanos: u64,
}

/// Hair, cloth, or a prop: bones that hang one from the next. The first moves as its parent does, exactly.
///
/// It hangs in the form as it would with its parent at rest, so nothing sags until something moves.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
pub struct Chain {
    /// The bones, root to tip, each the next one's parent.
    pub bones: Vec<BoneId>,
    /// How many times a second a bone of it would swing about its rest, from 1/8 to 30.
    pub stiffness: f32,
    /// How soon a swing dies: at 1 it comes to rest without passing it, and at most 4. At 0 it still dies, as it is stepped:
    /// one of 2.5 swings a second goes on for seconds, and a stiff one, of 10 or more, for about one.
    pub damping: f32,
    /// How near its bones' ends come to the ground, in metres.
    pub radius_meters: f32,
}

/// A bone that an expression turns: an eyelid, a beak, or a jaw, which goes round where no surface could be followed.
///
/// Nothing else moves it, and no leg hangs from it.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Hinge {
    /// The bone, which turns about its own joint.
    pub bone: BoneId,
    /// What turns it. It may be one that changes no shape.
    pub expression: ExpressionId,
    /// The axis it turns about in its parent's space, as long as it turns in radians at the expression's full weight: at
    /// most half round.
    pub turn: Vec3,
}

/// A bone that goes with the stride of a leg: an arm, which goes with the leg across from it, or a tail.
///
/// It turns from rest by three turns, each an axis in its parent's space as long as the turn is in radians, at most half
/// round. A chain may hang from it.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Sway {
    /// The bone, which turns about its own joint.
    pub bone: BoneId,
    /// The place of its leg among the character's.
    pub leg: u16,
    /// How far it is turned when that leg's foot is a full stride ahead.
    pub ahead: Vec3,
    /// How far it is turned when that leg's foot is a full stride behind.
    pub behind: Vec3,
    /// What it is turned by besides, more the faster the character goes: half of it at 3 metres a second.
    pub running: Vec3,
}

/// What a character does unasked, played by the rig over whatever its intent weighs.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub enum Habit {
    /// It swells and sinks.
    Breath {
        /// What it plays.
        expression: ExpressionId,
        /// How long one breath is, in and out: a step to an hour.
        cycle_nanos: u64,
        /// The most weight it gives, from 0 to 1.
        depth: f32,
    },
    /// It shuts and opens again, after gaps no two of which are alike.
    Blink {
        /// What it plays.
        expression: ExpressionId,
        /// How long it is from one to the next, on the whole: at most an hour. Each gap is from half of it to half as much
        /// again.
        mean_nanos: u64,
        /// How long one is, from open to open: a step to half of the mean.
        shut_nanos: u64,
        /// What sets its gaps apart from another character's.
        seed: u32,
    },
}
