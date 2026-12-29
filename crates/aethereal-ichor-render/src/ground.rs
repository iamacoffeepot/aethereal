use crate::{CharacterRefused, Material};
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain};
use aethereal_ichor_mesh::BakeRefused;
use aethereal_ichor_sdf::MaterialId;

/// Asks [`Stage`](crate::Stage) for the ground, in place of the last. Answered with [`Grounded`] as it is swapped in,
/// drawn and stood on.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.ichor.render.set_ground")]
pub struct SetGround {
    /// A `Terrain`, as plain data.
    pub terrain: Bytes,
    /// As many as the terrain says.
    pub materials: Vec<Material>,
}

/// What [`SetGround`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ichor.render.grounded")]
pub enum Grounded {
    /// It is drawn, and every foot stands on it.
    Set,
    /// The ground is as it was.
    Refused(GroundRefused),
}

/// Why a ground is not laid.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum GroundRefused {
    /// There are not as many materials as the terrain names.
    Materials {
        /// How many there are.
        given: u32,
        /// How many the terrain names.
        named: u16,
    },
    /// A material has a number out of its range.
    Material {
        /// Which.
        material: MaterialId,
    },
    /// It was not baked.
    Bake(BakeRefused),
    /// A newer [`SetGround`] came before it was drawn.
    Superseded,
    /// The renderer refused what it is drawn with, as the log says.
    Renderer,
}

impl From<CharacterRefused> for GroundRefused {
    /// What a performer refuses the ground with, which has no rig.
    fn from(refused: CharacterRefused) -> Self {
        match refused {
            CharacterRefused::Materials { given, named } => Self::Materials { given, named },
            CharacterRefused::Material { material } => Self::Material { material },
            CharacterRefused::Bake(why) => Self::Bake(why),
            CharacterRefused::Rig(_) | CharacterRefused::Likeness | CharacterRefused::Unreadable => {
                Self::Bake(BakeRefused::Unreadable)
            }
            CharacterRefused::Superseded => Self::Superseded,
            CharacterRefused::Renderer => Self::Renderer,
        }
    }
}
