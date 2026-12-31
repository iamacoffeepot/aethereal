//! What was sculpted outside a `Form`, kept as meshes in a file.
//!
//! [`Sculpt::to_file`] makes the bytes that are kept, and [`Sculpt::from_file`] reads them back to the same [`Sculpt`]
//! on every host, or [`SculptRead`] does so a slab at a time. A sculpt is worn with a form, whose bones and expressions
//! it names, and [`Sculpt::fitted`] finds them.

mod blocks;
mod columns;
mod contents;
mod file;
mod lattice;
mod sculpt_bake;
mod sculpt_read;
#[cfg(test)]
mod tests;

pub use contents::Contents as SculptContents;
pub use sculpt_bake::{SculptBake, SculptPart};
pub use sculpt_read::SculptRead;

use crate::{Layer, Progress};
use aethereal_data::{Plain, Str};
use aethereal_ichor_sdf::{BoneId, ExpressionId, Form, MaterialId};
use aethereal_math::Vec3;
use contents::Contents;

/// What a [`SculptVertex::flow`] is where nothing runs along the surface: no direction packs to it.
pub const NO_FLOW: u32 = 0x8000_8000;

/// Meshes made outside a form, to be worn with one.
#[derive(Debug, Clone, PartialEq)]
pub struct Sculpt {
    /// The bones its vertices are moved by, each by its name in the form it is worn with.
    pub bones: Vec<Str>,
    /// The expressions that move it, by their names there.
    pub expressions: Vec<Str>,
    /// Its meshes.
    pub pieces: Vec<Piece>,
}

/// One mesh of a sculpt, of one material: a head, an iris, the locks of one layer of hair.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// What it is known by to whoever edits it.
    pub name: Str,
    /// How it is drawn.
    pub layer: Layer,
    /// Its material, among those of the form it is worn with.
    pub material: MaterialId,
    /// Positions lie on a lattice of 2 to the minus this many metres, exactly. From 8, 4 mm, to 20, a micrometre.
    pub fineness: u8,
    /// The vertices of every level. Those of the coarsest come first, then what each finer one adds.
    pub vertices: Vec<SculptVertex>,
    /// Its triangles, from the finest level to the coarsest.
    pub levels: Vec<Level>,
    /// Which vertices each expression moves, in the order of the expressions and then of the vertices. No two of one
    /// expression share a vertex.
    pub runs: Vec<Run>,
    /// Where each vertex of every run is moved to, one after another.
    pub moves: Vec<Moved>,
}

/// One vertex in rest space. Directions are packed as [`unpack_direction`](crate::unpack_direction) reads them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SculptVertex {
    /// Where it is, in rest space.
    pub position: Vec3,
    /// Which way its surface faces.
    pub normal: u32,
    /// Which way the broad form beneath faces there.
    pub mass_normal: u32,
    /// The way hair or cloth runs there, or [`NO_FLOW`].
    pub flow: u32,
    /// The bones that move it, by their places in [`Sculpt::bones`], the heaviest first.
    pub bones: [u8; 4],
    /// How much each moves it, of 65535, which they sum to exactly.
    pub weights: [u16; 4],
    /// Its colour in Oklab, and how open to the sky it is: lightness and openness of 255, and `a` and `b` from -0.25 at
    /// 0 to 0.25 at 255.
    pub paint: [u8; 4],
    /// How thick its ink is, of 255, and the ink's colour in Oklab as `paint` has it.
    pub line: [u8; 4],
    /// How far shade gathers there, 128 neither more nor less; how far it is painted over, of 255; and on a lock how
    /// far across it and how far along.
    pub wash: [u8; 4],
}

/// The triangles a piece is drawn with from so near.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    /// How far its surface may lie from the finest one's.
    pub error_meters: f32,
    /// How many of the piece's vertices it is made of: the first so many.
    pub vertices: u32,
    /// Three places among them for each triangle, counter-clockwise from outside.
    pub indices: Vec<u32>,
}

/// Vertices one after another that an expression moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Run {
    /// The expression, by its place in [`Sculpt::expressions`].
    pub expression: ExpressionId,
    /// The first vertex it moves.
    pub first_vertex: u32,
    /// How many from there on.
    pub vertices: u32,
}

/// Where a vertex stands under an expression at its full weight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moved {
    /// Where it is then, in rest space.
    pub position: Vec3,
    /// Which way its surface faces there.
    pub normal: u32,
}

/// Why a sculpt is not written, read, or worn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum SculptRefused {
    /// The bytes are no sculpt's file, or not the whole of one, or more than one.
    Unreadable,
    /// The file was written by a release that laid sculpts out in another way.
    Layout,
    /// It was asked for before all of it was read.
    Unfinished,
    /// It takes more bytes unpacked than any may.
    TooLarge {
        /// How many it says it takes.
        bytes: u64,
    },
    /// A piece reaches farther than its lattice does, or its fineness is out of range.
    Reach {
        /// Its place among the pieces.
        piece: u32,
    },
    /// A piece's weights do not sum to a whole, are not the heaviest first, or name a bone the sculpt has not.
    Weights {
        /// Its place among the pieces.
        piece: u32,
        /// The vertex.
        vertex: u32,
    },
    /// A piece's levels are out of order, or one names a vertex that is not its own.
    Level {
        /// Its place among the pieces.
        piece: u32,
        /// The level's place in it.
        level: u32,
    },
    /// A run names a vertex or an expression that is not there, runs are out of order or overlap, or there are not as
    /// many moves as they have vertices.
    Runs {
        /// Its place among the pieces.
        piece: u32,
    },
    /// The form has no bone of this name.
    Bone {
        /// The bone's place in the sculpt.
        bone: u32,
    },
    /// The form has no expression of this name.
    Expression {
        /// The expression's place in the sculpt.
        expression: u32,
    },
    /// The form has fewer materials than a piece names.
    Material {
        /// Its place among the pieces.
        piece: u32,
    },
}

impl Sculpt {
    /// Finds its bones and expressions in `form` by their names.
    ///
    /// # Errors
    ///
    /// The first bone, expression, or material the form has not.
    pub fn fitted(&self, form: &Form) -> Result<Fitted, SculptRefused> {
        let bones = named(&self.bones, &form.skeleton.bones.iter().map(|bone| &bone.name));
        let bones = bones.map_err(|bone| SculptRefused::Bone { bone })?;
        let expressions = named(&self.expressions, &form.expressions.iter().map(|expression| &expression.name));
        let expressions = expressions.map_err(|expression| SculptRefused::Expression { expression })?;

        for (piece, content) in (0..).zip(&self.pieces) {
            if content.material.0 >= form.materials {
                return Err(SculptRefused::Material { piece });
            }
        }

        Ok(Fitted {
            bones: bones.into_iter().map(BoneId).collect(),
            expressions: expressions.into_iter().map(ExpressionId).collect(),
        })
    }

    /// Whether every number in it names something that is there.
    fn check(&self) -> Result<(), SculptRefused> {
        let contents = Contents::of(self)?;
        contents.check()?;
        contents.cut()?.iter().try_for_each(|block| block.check(self))
    }
}

/// Where a form keeps what a sculpt names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fitted {
    /// The form's bone for each of the sculpt's.
    pub bones: Vec<BoneId>,
    /// The form's expression for each of the sculpt's.
    pub expressions: Vec<ExpressionId>,
}

/// The place among `held` of each of `wanted`, or the place of the first that is not there.
fn named<'a>(wanted: &[Str], held: &(impl Iterator<Item = &'a Str> + Clone)) -> Result<Vec<u16>, u32> {
    let place = |(place, name): (u32, &Str)| {
        let found = held.clone().position(|other| other == name);
        found.and_then(|found| u16::try_from(found).ok()).ok_or(place)
    };
    (0..).zip(wanted).map(place).collect()
}
