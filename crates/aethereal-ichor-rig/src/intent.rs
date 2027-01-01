use aethereal_data::{Migrate, Plain, Str};
use aethereal_ichor_sdf::ExpressionId;
use aethereal_math::Vec3;
use alloc::vec::Vec;

/// What whoever inhabits the character wants of it, held until the next. Its numbers are finite.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "ichor.rig.intent")]
pub struct Intent {
    /// Where it is to go, in metres a second. What of it is up or down is not read.
    pub velocity: Vec3,
    /// Which way it is to face, of any length: at none, or straight up or down, it turns nowhere.
    pub facing: Vec3,
    /// What it looks at.
    #[migrate(nested, default = Gaze::Ahead)]
    pub gaze: Gaze,
    /// The expressions it is to show. The weights given to one name are added.
    #[migrate(nested, default)]
    pub expressions: Vec<Wanted>,
}

impl Intent {
    /// Standing where it is, looking ahead.
    pub const REST: Self =
        Self { velocity: Vec3::ZERO, facing: Vec3::ZERO, gaze: Gaze::Ahead, expressions: Vec::new() };
}

/// What a character looks at.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub enum Gaze {
    /// The way it faces.
    Ahead,
    /// A place in the world.
    At(Vec3),
}

/// An expression wanted, by the name it has in the form. A name the form lacks plays nothing.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
pub struct Wanted {
    /// Its name.
    pub expression: Str,
    /// How much of it, held between 0 and 1.
    pub weight: f32,
}

/// An expression as the rig plays it, found in the form it stands in.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Weighted {
    /// Its place in the form.
    pub expression: ExpressionId,
    /// How much of it, from 0 to 1.
    pub weight: f32,
}
