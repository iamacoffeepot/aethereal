use crate::EntityId;
use aethereal_data::Plain;
use aethereal_math::Vec3;

/// The most glows one frame is lit by, those nearest for their reach.
pub const MOST_LIGHTS: usize = 32;

/// The most soles that darken the ground of one frame, the nearest to the eye.
pub const MOST_SOLES: usize = 32;

/// Every light one entity carries, told to [`Stage`](crate::Stage) by its [`Performer`](crate::Performer) in place of
/// all it told before.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ichor.render.entity_lights")]
pub struct EntityLights {
    /// Whose they are.
    pub entity: EntityId,
    /// All of them.
    pub lights: Vec<LocalLight>,
}

/// One light: 32 bytes, as the shader reads it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct LocalLight {
    /// Where it is, in the world.
    pub at: Vec3,
    /// How far away its light ends.
    pub reach_meters: f32,
    /// Its colour, linear.
    pub colour: Vec3,
    /// Kept at zero.
    pub flags: u32,
}
