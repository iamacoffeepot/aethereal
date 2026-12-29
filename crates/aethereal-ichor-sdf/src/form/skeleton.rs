use crate::{BoneId, RigidPose};
use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// The bones of a form, each after its parent.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Skeleton {
    /// The bones, each named by its place here.
    pub bones: Vec<Bone>,
}

/// One bone.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Bone {
    /// What it is known by from one form to the next, which no other bone of the form has.
    pub name: Str,
    /// What it hangs from.
    pub parent: Parent,
    /// Where it stands at rest, in rest space and not in its parent's.
    pub rest: RigidPose,
}

/// What a bone hangs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Parent {
    /// Nothing: it moves with the character.
    Root,
    /// A bone before it.
    Bone(BoneId),
}
