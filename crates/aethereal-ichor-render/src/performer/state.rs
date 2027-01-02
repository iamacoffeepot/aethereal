//! What a performer keeps from one turn to the next, which has one layout in every build (ADR-0006).

use super::{Performed, Piece, Restaged};
use crate::pick::CutMaterial;
use crate::stage::Screen;
use crate::{Likeness, Material};
use aethereal_actor::{Bytes, Held};
use aethereal_data::{Bound, Plain};
use aethereal_ichor_mesh::{BakedLevel, Layer, PartLabel, Span};
use aethereal_ichor_rig::{Rig, RigSpec};
use aethereal_ichor_sdf::{BoneId, Form, Heights, RigidPose, Terrain};
use aethereal_math::Aabb;
use aethereal_render::mesh::MeshId;
use aethereal_render::placement::PlacementId;
use aethereal_render::storage::StorageId;
use aethereal_render::uniforms::UniformsId;

/// What is drawn now.
#[derive(Bound)]
pub enum Act {
    Offstage,
    On { part: Part, wardrobe: Wardrobe },
}

/// What is being made to be drawn in its place.
#[derive(Bound)]
pub enum Next {
    Nothing,
    Fitting(Box<Fitting>),
}

/// Whether it is moving to another frame.
#[derive(Bound)]
pub enum Hanging {
    /// All it has placed joins its studio's frame.
    Settled,
    /// All it places joins the next frame, and what is drawn is still in the last.
    Moving(Box<Moving>),
}

/// The placements of what is drawn now, made again in the next frame.
#[derive(Bound)]
pub struct Moving {
    pub number: u64,
    pub screen: Screen,
    pub hung: Hung,
    pub telling: Telling,
}

/// Whether what is drawn now is placed in the next frame.
#[derive(Debug, Clone, PartialEq, Plain)]
pub enum Hung {
    Asked,
    Placed(Vec<(Piece, Sewn)>),
}

/// Whether the stage was told that all of it is made.
#[derive(Bound)]
pub enum Telling {
    Owed(Held<Restaged>),
    Told,
}

/// The ground as feet ask it.
#[derive(Debug, Clone, PartialEq, Plain)]
pub enum Underfoot {
    /// The level plane at height 0.
    Level,
    Terrain(Heights),
}

/// What a performer plays, read from its documents.
#[derive(Debug, Clone, PartialEq, Plain)]
pub enum Part {
    Character(Box<Acting>),
    Prop(Box<StaticProp>),
    Ground(Box<Terrain>),
}

#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Acting {
    pub form: Form,
    pub spec: RigSpec,
    pub rig: Rig,
}

/// A static prop's form, world placement, and rest bounds, posed directly without a rig.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct StaticProp {
    pub form: Form,
    pub at: RigidPose,
    pub bounds: Aabb,
}

/// One piece the renderer made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Sewn {
    Mesh(MeshId),
    Storage(StorageId),
    Uniforms(UniformsId),
    Placement(PlacementId),
}

/// A part of the baked form: how it is drawn, which of its vertices each expression moves, and its levels.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Cut {
    pub layer: Layer,
    pub label: PartLabel,
    pub material: CutMaterial,
    pub spans: Vec<Span>,
    /// The finest first.
    pub levels: Vec<BakedLevel>,
    /// The level it is drawn at.
    pub drawn: u32,
    /// The bone it is taken to move with, and the box it is in at rest, by which its distance is told.
    pub bone: BoneId,
    pub bounds: Aabb,
}

/// All that an entity is drawn from.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
pub struct Wardrobe {
    pub cuts: Vec<Cut>,
    pub pieces: Vec<(Piece, Sewn)>,
    /// Mapping from draw-list entry index to [`Cut`] index, recorded whenever `list()` builds a `DrawList`.
    pub entries: Vec<(u32, u32)>,
}

/// How far a fitting has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Stitch {
    Baking,
    /// All it is drawn from but its placements is asked for.
    Sewing,
    /// Its placements are asked for.
    Placing,
    /// It waits for an `Advance` to be swapped in at.
    Ready,
}

/// A wardrobe being made, for the part to be played in it, and whom to tell.
#[derive(Bound)]
pub struct Fitting {
    pub number: u64,
    pub held: Held<Performed>,
    pub part: Part,
    pub materials: Vec<Material>,
    pub likeness: Likeness,
    /// The ground's bytes, when it is the ground.
    pub terrain: Vec<Bytes>,
    pub stitch: Stitch,
    pub wardrobe: Wardrobe,
}
