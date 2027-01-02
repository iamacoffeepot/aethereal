//! What a bake makes, and why one is refused.

use crate::SculptRefused;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Digest, Plain, Str};
use aethereal_ichor_sdf::{BoneId, ExpressionId, FormRefused, TerrainRefused};
use aethereal_math::{Aabb, Vec3};

/// All that a vertex may drop: about 0.5 mm, where the bones dropped would carry it 256 mm from where the four kept do.
pub const MOST_DROPPED_WEIGHT: f32 = 1.0 / 512.0;

/// One vertex in rest space: 56 bytes, little-endian, with no padding. A form's and a sculpt's are the same.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct RestVertex {
    /// Where it is, in rest space.
    pub position: Vec3,
    /// Which way its surface faces, as [`unpack_direction`](crate::unpack_direction) reads it.
    pub normal: u32,
    /// Which way the broad form beneath faces there, by which washes are shaded.
    pub mass_normal: u32,
    /// Along the hair, the limb, or the grain, and along the surface, or [`NO_FLOW`](crate::NO_FLOW).
    pub flow: u32,
    /// The bones that move it, the heaviest first.
    pub bones: [u16; 4],
    /// How much each moves it, of 65535, which they sum to exactly.
    pub weights: [u16; 4],
    /// Its material, the same at all three corners of a triangle.
    pub material: u16,
    /// How much it stands out, of 255.
    pub crest: u8,
    /// How much of the material's own colour `paint` lies over, of 255.
    pub cover: u8,
    /// Its colour in Oklab, and how open to the sky it is: lightness and openness of 255, and `a` and `b` from -0.25 at
    /// 0 to 0.25 at 255.
    pub paint: [u8; 4],
    /// How thick its ink is, of 255, and the ink's colour in Oklab as `paint` has it. One of no lightness is the mood's.
    pub line: [u8; 4],
    /// How far shade gathers there, 128 neither more nor less; how far it is painted over, of 255; and how far across
    /// its ribbon it is and how far from root to tip. The third is 0 on a solid, and on a ribbon from 1 at one edge to
    /// 255 at the other, alike on both of its faces.
    pub wash: [u8; 4],
}

impl RestVertex {
    /// How many bytes one takes.
    pub const BYTES: usize = 56;

    /// Reads one that [`write`](Self::write) wrote.
    #[must_use]
    pub fn read(bytes: &[u8; Self::BYTES]) -> Self {
        let word = |at: usize| [0, 1, 2, 3].map(|byte| bytes[at + byte]);
        let whole = |at: usize| u32::from_le_bytes(word(at));
        let real = |at: usize| f32::from_le_bytes(word(at));
        let halves = |at: usize| [0, 2, 4, 6].map(|half| u16::from_le_bytes([bytes[at + half], bytes[at + half + 1]]));
        Self {
            position: Vec3::new(real(0), real(4), real(8)),
            normal: whole(12),
            mass_normal: whole(16),
            flow: whole(20),
            bones: halves(24),
            weights: halves(32),
            material: u16::from_le_bytes([bytes[40], bytes[41]]),
            crest: bytes[42],
            cover: bytes[43],
            paint: word(44),
            line: word(48),
            wash: word(52),
        }
    }

    /// Writes it as a mesh's vertices are laid out.
    pub fn write(&self, out: &mut Vec<u8>) {
        for part in self.position.to_array() {
            out.extend(part.to_le_bytes());
        }
        for direction in [self.normal, self.mass_normal, self.flow] {
            out.extend(direction.to_le_bytes());
        }
        for part in self.bones.into_iter().chain(self.weights).chain([self.material]) {
            out.extend(part.to_le_bytes());
        }
        out.extend([self.crest, self.cover]);
        for quarter in [self.paint, self.line, self.wash] {
            out.extend(quarter);
        }
    }
}

/// One vertex's move under an expression at its full weight: 16 bytes, little-endian.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Delta {
    /// How far it moves, in rest space.
    pub position: Vec3,
    /// Which way its surface then faces, packed as [`RestVertex::normal`] is, which is that normal where it stays.
    pub normal: u32,
}

impl Delta {
    /// How many bytes one takes.
    pub const BYTES: usize = 16;

    /// Writes it as a storage buffer of them is laid out.
    pub fn write(&self, out: &mut Vec<u8>) {
        for part in self.position.to_array() {
            out.extend(part.to_le_bytes());
        }
        out.extend(self.normal.to_le_bytes());
    }
}

/// The run of a part's vertices that one expression moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Span {
    /// The expression.
    pub expression: ExpressionId,
    /// The first vertex it moves.
    pub first_vertex: u32,
    /// How many vertices from there on it has a delta for.
    pub vertices: u32,
    /// Where the first one's delta is among the part's.
    pub first_delta: u32,
}

/// How a part is drawn, which decides what fixed state its pass needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Layer {
    /// Seen from outside alone: the closed surfaces of solids and locks, and the ground, which is seen from above.
    Solid,
    /// Open, and seen from both sides.
    Sheet,
    /// Seen from both sides, and blended over what is behind it.
    Veil,
}

/// Which part of a form, ground, or worn sculpt a baked mesh came from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.part_label")]
pub enum PartLabel {
    /// One draw layer baked directly from the form or terrain.
    FormLayer(Layer),
    /// One named piece baked from a worn sculpt.
    SculptPiece(Str),
}

/// What an expression moves of a part.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub enum Morphs {
    /// No expression moves it.
    Still,
    /// Some do.
    Moves {
        /// Which vertices each moves, one span at the most for each expression and solid.
        spans: Vec<Span>,
        /// The [`Delta`]s of every span, one after another.
        deltas: Bytes,
    },
}

/// The run of a part's triangles that it is drawn with from so near.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct BakedLevel {
    /// How far its surface may lie from the finest one's.
    pub error_meters: f32,
    /// Where its first index is among the part's.
    pub first_index: u32,
    /// How many indices it has.
    pub indices: u32,
}

/// One layer of a baked form, or one piece of a sculpt: a mesh of its own.
#[derive(Debug, Clone, PartialEq, Bound)]
pub struct BakedPart {
    /// How it is drawn.
    pub layer: Layer,
    /// Which layer of the form or named piece of a sculpt this mesh came from.
    pub label: PartLabel,
    /// Its [`RestVertex`]es.
    pub vertices: Bytes,
    /// The triangles of every level, three `u32`s each, counter-clockwise from outside.
    pub indices: Bytes,
    /// Its levels, the finest first. What is baked from a form has one.
    pub levels: Vec<BakedLevel>,
    /// The bone that moves the most of a sculpt's piece, by which its level is picked. What is baked from a form has
    /// one level, and names the first bone whatever moves it: its vertices say what does.
    pub bone: BoneId,
    /// A box that holds it in rest space, however one expression moves it.
    pub bounds: Aabb,
    /// What its expressions move of it.
    pub morphs: Morphs,
}

/// A form with what it wears, or a terrain, as meshes.
#[derive(Debug, Clone, PartialEq, Bound)]
pub struct BakedForm {
    /// The digest of the document, what it wears, the detail, and the baker's revision: a bake of the same is the same
    /// bytes.
    pub key: Digest,
    /// A box that holds every vertex, and every place one expression at its full weight moves one to: empty when there
    /// are none.
    pub bounds: Aabb,
    /// The layers that have triangles, in the order of [`Layer`], and then the pieces of each sculpt in its own order.
    pub parts: Vec<BakedPart>,
}

impl BakedForm {
    /// Total byte length of every blob this baked form pins: vertices, indices, and morph deltas.
    #[must_use]
    pub fn byte_len(&self, mut blob_bytes: impl FnMut(&Bytes) -> usize) -> u64 {
        self.parts.iter().fold(0_u64, |total, part| {
            let vertices = u64::try_from(blob_bytes(&part.vertices)).unwrap_or(u64::MAX);
            let indices = u64::try_from(blob_bytes(&part.indices)).unwrap_or(u64::MAX);
            let deltas = match &part.morphs {
                Morphs::Still => 0,
                Morphs::Moves { deltas, .. } => u64::try_from(blob_bytes(deltas)).unwrap_or(u64::MAX),
            };
            total.saturating_add(vertices).saturating_add(indices).saturating_add(deltas)
        })
    }
}

/// What [`Bake`](crate::Bake) and [`BakeGround`](crate::BakeGround) are answered with.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.mesh.baked")]
pub enum Baked {
    /// It is made.
    Made(BakedForm),
    /// It is not, and why.
    Refused(BakeRefused),
}

/// Why a bake is refused.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum BakeRefused {
    /// The bytes are no form, or no terrain.
    Unreadable,
    /// The form is not sound.
    Form(FormRefused),
    /// A sculpt is not read, or names what the form has not.
    Sculpt {
        /// Its place among those that are worn.
        sculpt: u32,
        /// What is wrong with it.
        why: SculptRefused,
    },
    /// The terrain is not sound.
    Terrain(TerrainRefused),
    /// The cell is not finite and above zero, it halves more than [`Detail::MOST_HALVINGS`](crate::Detail::MOST_HALVINGS)
    /// times, or the detail is finer than the baker cuts so large a thing.
    Detail,
    /// All but the four heaviest bones of a vertex weigh more than [`MOST_DROPPED_WEIGHT`] together.
    Crowded {
        /// Where the vertex is.
        at: Vec3,
        /// The heaviest bone that found no place.
        fifth: BoneId,
        /// What it and those lighter weigh together.
        dropped: f32,
    },
    /// A vertex found no place on an expression's surface.
    Unsettled {
        /// The expression.
        expression: ExpressionId,
        /// Where the vertex is when no expression moves it.
        at: Vec3,
    },
    /// The meshes take more bytes than the engine's blobs have room for, or than the baker makes.
    TooLarge {
        /// How many they had taken when it stopped.
        bytes: u64,
    },
    /// The asker asked for another bake in its place, or what baked it ended.
    Interrupted,
}

impl From<FormRefused> for BakeRefused {
    fn from(refused: FormRefused) -> Self {
        Self::Form(refused)
    }
}

impl From<TerrainRefused> for BakeRefused {
    fn from(refused: TerrainRefused) -> Self {
        Self::Terrain(refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vertex_and_a_delta_are_laid_out_as_the_shader_reads_them() {
        // Tripwire: the offsets are the vertex layout `render` reads (ICDR-0001): 12, 16, 20, 24, 32, 40, 42, 43, 44, 48,
        // 52.
        let vertex = RestVertex {
            position: Vec3::new(1.0, 2.0, 3.0),
            normal: 0x0403_0201,
            mass_normal: 0x0807_0605,
            flow: 0x0c0b_0a09,
            bones: [0x0e0d, 0x100f, 0x1211, 0x1413],
            weights: [0x1615, 0x1817, 0x1a19, 0x1c1b],
            material: 0x1e1d,
            crest: 31,
            cover: 32,
            paint: [33, 34, 35, 36],
            line: [37, 38, 39, 40],
            wash: [41, 42, 43, 44],
        };
        let mut bytes = Vec::new();
        vertex.write(&mut bytes);
        let mut delta = Vec::new();
        Delta { position: Vec3::new(1.0, 2.0, 3.0), normal: 0x0403_0201 }.write(&mut delta);

        assert_eq!(bytes.len(), RestVertex::BYTES);
        assert_eq!(bytes[..12], [0, 0, 128, 63, 0, 0, 0, 64, 0, 0, 64, 64]);
        assert_eq!(bytes[12..], (1..=44).collect::<Vec<u8>>());
        assert_eq!(bytes.first_chunk().map(RestVertex::read), Some(vertex), "it is read as it was written");
        assert_eq!(delta.len(), Delta::BYTES);
        assert_eq!(delta, bytes[..16]);
    }
}
