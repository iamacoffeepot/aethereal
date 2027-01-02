use crate::material::MaterialsRefused;
use crate::{Likeness, Material};
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Plain};
use aethereal_ichor_mesh::{BakeRefused, Detail};
use aethereal_ichor_rig::{Intent, RigRefused};
use aethereal_ichor_sdf::{MaterialId, RigidPose};

/// One thing that stands in the scene: a character, a creature, or a landmark. 0 is the ground's and the dressing's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct EntityId(pub u16);

/// All that is authored of an entity.
#[derive(Debug, Clone, PartialEq, Bound)]
pub struct Character {
    /// A `Form`, as plain data.
    pub form: Bytes,
    /// Files of `Sculpt`s, each worn with the form's bones, expressions, and materials (ICDR-0004).
    pub sculpts: Vec<Bytes>,
    /// A `RigSpec`, as plain data.
    pub rig: Bytes,
    /// As many as the form says.
    pub materials: Vec<Material>,
    /// What its skin, hair, and eyes are painted by.
    pub likeness: Likeness,
    /// How finely its form is cut.
    pub detail: Detail,
}

/// All that is authored of a static prop or landmark entity, requiring no rig.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.prop")]
pub struct Prop {
    /// A `Form`, as plain data.
    pub form: Bytes,
    /// Files of `Sculpt`s, each worn with the form's bones, expressions, and materials (ICDR-0004).
    pub sculpts: Vec<Bytes>,
    /// As many as the form says.
    pub materials: Vec<Material>,
    /// What its surfaces are painted by.
    pub likeness: Likeness,
    /// How finely its form is cut.
    pub detail: Detail,
}

/// What an entity enters or is replaced as on a [`Stage`](crate::Stage).
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.subject")]
pub enum Subject {
    /// A rigged, animated character.
    Character(Box<Character>),
    /// A static prop or landmark with no rig.
    Prop(Box<Prop>),
}

impl From<Character> for Subject {
    fn from(character: Character) -> Self {
        Self::Character(Box::new(character))
    }
}

impl From<Prop> for Subject {
    fn from(prop: Prop) -> Self {
        Self::Prop(Box::new(prop))
    }
}

/// Why a character is not drawn.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum CharacterRefused {
    /// Its rig was refused.
    Rig(RigRefused),
    /// The bytes are no `Form`, or no `RigSpec`.
    Unreadable,
    /// There are not as many materials as the form names.
    Materials {
        /// How many there are.
        given: u32,
        /// How many the form names.
        named: u16,
    },
    /// A material has a number out of its range.
    Material {
        /// Which.
        material: MaterialId,
    },
    /// Its likeness has a number out of its range.
    Likeness,
    /// Its form was not baked, or what it wears does not fit.
    Bake(BakeRefused),
    /// A newer [`Replace`], or a [`Leave`], came before it was drawn.
    Superseded,
    /// The renderer refused what it is drawn with, as the log says.
    Renderer,
}

impl From<MaterialsRefused> for CharacterRefused {
    fn from(refused: MaterialsRefused) -> Self {
        match refused {
            MaterialsRefused::Count { given, named } => Self::Materials { given, named },
            MaterialsRefused::Material { material } => Self::Material { material },
        }
    }
}

/// Asks [`Stage`](crate::Stage) for a new entity, standing at `at`. Answered with [`Entered`] once it is drawn.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.enter")]
pub struct Enter {
    /// The number it is to have, which is not 0.
    pub entity: EntityId,
    /// Where it stands, and which way it faces.
    pub at: RigidPose,
    /// What it is.
    pub subject: Subject,
}

impl Enter {
    /// Enters a rigged [`Character`] at `at`.
    #[must_use]
    pub fn character(entity: EntityId, at: RigidPose, character: Character) -> Self {
        Self { entity, at, subject: Subject::Character(Box::new(character)) }
    }

    /// Enters a static [`Prop`] at `at`.
    #[must_use]
    pub fn prop(entity: EntityId, at: RigidPose, prop: Prop) -> Self {
        Self { entity, at, subject: Subject::Prop(Box::new(prop)) }
    }
}

/// What [`Enter`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.entered")]
pub enum Entered {
    /// It is drawn.
    Entered(EntityId),
    /// The number is another's, or 0.
    Taken(EntityId),
    /// It is not drawn, and its number is free unless something newer took its place.
    Refused(CharacterRefused),
}

/// Asks [`Stage`](crate::Stage) to draw an entity from another form, where it stands and as it moves. Answered with
/// [`Replaced`] once it is drawn so.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.replace")]
pub struct Replace {
    /// Which.
    pub entity: EntityId,
    /// What it is to be.
    pub subject: Subject,
}

impl Replace {
    /// Replaces `entity` with a rigged [`Character`].
    #[must_use]
    pub fn character(entity: EntityId, character: Character) -> Self {
        Self { entity, subject: Subject::Character(Box::new(character)) }
    }

    /// Replaces `entity` with a static [`Prop`].
    #[must_use]
    pub fn prop(entity: EntityId, prop: Prop) -> Self {
        Self { entity, subject: Subject::Prop(Box::new(prop)) }
    }
}

/// What [`Replace`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.replaced")]
pub enum Replaced {
    /// It is drawn from the new form.
    Replaced(EntityId),
    /// There is no such entity.
    Absent(EntityId),
    /// It is drawn as it was, or not at all if it never was.
    Refused(CharacterRefused),
}

/// Asks [`Stage`](crate::Stage) to take an entity away. Answered with [`Left`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.leave")]
pub struct Leave {
    /// Which.
    pub entity: EntityId,
}

/// What [`Leave`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.left")]
pub enum Left {
    /// It is gone, and its number is free.
    Left(EntityId),
    /// There is no such entity.
    Absent(EntityId),
}

/// Told to [`Stage`](crate::Stage) by an entity's inhabitant, and passed on to its
/// [`Performer`](crate::Performer). One with a number that is not finite is logged and dropped.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.render.direct")]
pub struct Direct {
    /// Whom.
    pub entity: EntityId,
    /// What it is to do.
    pub intent: Intent,
}

/// Which live target on a [`Stage`](crate::Stage) a [`Restyle`] updates in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.restyle_target")]
pub enum RestyleTarget {
    /// A live entity standing on the stage.
    Entity(EntityId),
    /// The stage's live ground.
    Ground,
}

/// Non-geometry slots to update in place on a live performer without re-baking its meshes.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.slot_change")]
pub enum SlotChange {
    /// Updates material rows and likeness uniforms without touching the rig or geometry.
    Materials { materials: Vec<Material>, likeness: Likeness },
    /// Updates only material rows without touching likeness, rig, or geometry.
    MaterialRows { materials: Vec<Material> },
    /// Updates only the likeness uniform block without touching materials, rig, or geometry.
    Likeness(Likeness),
    /// Replaces a character's [`RigSpec`](aethereal_ichor_rig::RigSpec) in place while keeping its live motion.
    Rig(Bytes),
    /// Updates materials, likeness, and rig together in one atomic turn.
    Appearance { materials: Vec<Material>, likeness: Likeness, rig: Bytes },
}

/// Asks [`Stage`](crate::Stage) to apply a zero-bake non-geometry update to a live entity or ground. Answered with
/// [`Restyled`].
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.render.restyle")]
pub struct Restyle {
    pub target: RestyleTarget,
    pub change: SlotChange,
}

/// What [`Restyle`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "ichor.render.restyled")]
pub enum Restyled {
    /// The slot update was applied in place without re-baking geometry.
    Applied,
    /// The update cannot be applied in place (for example, material count exceeds allocated storage capacity, a veil
    /// glass-medium slot changed, a rig change targeted a static prop or ground, or a rebuild or resize is in flight);
    /// callers should fall back to [`Replace`] or [`SetGround`](crate::SetGround).
    NeedsFullRebuild,
    /// No active entity or ground stands at the requested target.
    MissingTarget,
    /// The incoming materials, likeness, or rig failed validation; the live performer is unchanged.
    Refused(CharacterRefused),
}
