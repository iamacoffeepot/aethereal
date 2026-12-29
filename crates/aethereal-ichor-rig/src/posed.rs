use crate::{DualQuat, Weighted};
use aethereal_data::Plain;
use aethereal_math::{Aabb, Vec3};
use alloc::vec::Vec;

/// What the renderer takes of a moving character.
#[derive(Debug, Clone, PartialEq)]
pub struct Posed {
    /// The move from rest space to world space of each bone.
    pub palette: Vec<DualQuat>,
    /// Where each leg's sole is.
    pub contacts: Vec<Contact>,
    /// The expressions with any weight, in the form's order.
    pub expressions: Vec<Weighted>,
    /// A box about it in world space.
    pub bounds: Aabb,
}

impl Posed {
    /// Nothing, for [`Rig::pose`](crate::Rig::pose) to write over.
    pub const EMPTY: Self = Self {
        palette: Vec::new(),
        contacts: Vec::new(),
        expressions: Vec::new(),
        bounds: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
    };
}

/// One sole.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Contact {
    /// The end of the sole at the heel, in world space.
    pub heel: Vec3,
    /// The end of the sole at the toe, in world space.
    pub toe: Vec3,
    /// Which way the ground it was set on faces, a unit direction.
    pub normal: Vec3,
    /// How much of the foot stands: 0 in the air, 1 planted, and between them as it lands and as its heel lifts.
    pub load: f32,
}
