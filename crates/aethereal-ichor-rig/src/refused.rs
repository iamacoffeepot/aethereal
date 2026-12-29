use aethereal_data::Plain;
use aethereal_ichor_sdf::{BoneId, ExpressionId, FormRefused};

/// The first thing found wrong with a character's documents, or with where it is to stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum RigRefused {
    /// The form.
    Form(FormRefused),
    /// Where it is to stand has a number not finite, or a rotation of no length.
    At,
    /// Its mass is not from a milligram to a million kilograms.
    Mass,
    /// A bone is named that the form has not.
    Bone {
        /// The bone named.
        bone: BoneId,
    },
    /// A leg's or a chain's bones do not follow one another.
    Unlinked {
        /// The bone whose parent is not the one before it.
        bone: BoneId,
    },
    /// Two of the legs, the chains, the hinges, the sways, and the center would each move the bone.
    Shared {
        /// The bone.
        bone: BoneId,
    },
    /// A number of a leg, a gaze joint, a chain, a hinge, or a sway is out of range, two of its joints are at one place, a
    /// leg's ball is not between its heel and its toe, or a sway names a leg that is not there.
    Number {
        /// The first bone of the leg or the chain, or the gaze joint's, the hinge's, or the sway's.
        bone: BoneId,
    },
    /// A habit's or a hinge's expression, which the form has not, or a number of that habit's out of range.
    Expression {
        /// The expression named.
        expression: ExpressionId,
    },
}

impl From<FormRefused> for RigRefused {
    fn from(refused: FormRefused) -> Self {
        Self::Form(refused)
    }
}
