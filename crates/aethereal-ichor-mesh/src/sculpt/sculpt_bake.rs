use super::{Fitted, Moved, Piece, SculptRead, SculptRefused, SculptVertex};
use crate::pack::write_indices;
use crate::part::including;
use crate::{BakedLevel, Delta, Layer, PartLabel, Progress, RestVertex, Span};
use aethereal_ichor_sdf::{BoneId, Form};
use aethereal_math::Aabb;

/// A sculpt on its way out of its file and into the vertices a form's meshes are made of, a slab at a time.
///
/// What each block holds is laid out as the GPU reads it in the slab that read the block, so that nothing is left to be
/// done all at once at the end.
#[derive(Debug)]
pub struct SculptBake {
    read: SculptRead,
    fitted: Fitted,
    /// One for each of the sculpt's pieces, as far as they are read.
    parts: Vec<SculptPart>,
}

/// A piece of a sculpt as a mesh is laid out, with the bones, the expressions, and the materials of the form that
/// wears it.
#[derive(Debug, Clone, PartialEq)]
pub struct SculptPart {
    /// How it is drawn.
    pub layer: Layer,
    /// Which piece of the sculpt this mesh came from.
    pub label: PartLabel,
    /// Its [`RestVertex`]es.
    pub vertices: Vec<u8>,
    /// The triangles of every level, three `u32`s each, the finest level's first.
    pub indices: Vec<u8>,
    /// Its levels, the finest first: none before all of it is read.
    pub levels: Vec<BakedLevel>,
    /// Which vertices each expression moves.
    pub spans: Vec<Span>,
    /// The [`Delta`]s of every span, one after another.
    pub deltas: Vec<u8>,
    /// A box that holds every vertex, and every place one expression moves one to.
    pub bounds: Aabb,
    /// How much each of the sculpt's bones moves of it.
    pulls: Vec<u64>,
    /// The bone that moves the most of it.
    pub bone: BoneId,
}

impl SculptBake {
    /// Reads what `file` says it holds, and finds in `form` what it names.
    ///
    /// # Errors
    ///
    /// The file is refused, or the form has not all that it names.
    pub fn new(file: &[u8], form: &Form) -> Result<Self, SculptRefused> {
        let read = SculptRead::new(file)?;
        let fitted = read.so_far().fitted(form)?;
        let parts = read.so_far().pieces.iter().map(|piece| SculptPart::of(piece, &fitted)).collect();
        Ok(Self { read, fitted, parts })
    }

    /// Goes on by about `bytes` more of the `file` it was made with, as [`SculptRead::advance`] does.
    ///
    /// # Errors
    ///
    /// What is wrong with the next block.
    pub fn advance(&mut self, file: &[u8], bytes: u32) -> Result<Progress, SculptRefused> {
        let progress = self.read.advance(file, bytes)?;
        for (piece, part) in self.read.so_far().pieces.iter().zip(&mut self.parts) {
            part.take(piece, &self.fitted);
        }

        Ok(progress)
    }

    /// The pieces that have triangles.
    ///
    /// # Errors
    ///
    /// [`SculptRefused::Unfinished`] before [`SculptBake::advance`] has said it is done.
    pub fn finish(self) -> Result<Vec<SculptPart>, SculptRefused> {
        let sculpt = self.read.finish()?;
        let parts = self.parts.into_iter().zip(&sculpt.pieces);
        let parts = parts.filter(|(part, _)| !part.indices.is_empty());
        Ok(parts.map(|(part, piece)| part.settled(piece, &self.fitted)).collect())
    }
}

impl SculptPart {
    /// `piece` with its spans and room for its rows, none of which it holds yet.
    fn of(piece: &Piece, fitted: &Fitted) -> Self {
        let mut first_delta = 0;
        let span = |run: &super::Run| {
            let expression = fitted.expressions[usize::from(run.expression.0)];
            let span = Span { expression, first_vertex: run.first_vertex, vertices: run.vertices, first_delta };
            first_delta += run.vertices;
            span
        };

        let indices = piece.levels.iter().map(|level| level.indices.capacity()).sum::<usize>();
        Self {
            layer: piece.layer,
            label: PartLabel::SculptPiece(piece.name.clone()),
            vertices: Vec::with_capacity(piece.vertices.capacity() * RestVertex::BYTES),
            indices: Vec::with_capacity(indices * 4),
            levels: Vec::with_capacity(piece.levels.len()),
            spans: piece.runs.iter().map(span).collect(),
            deltas: Vec::with_capacity(piece.moves.capacity() * Delta::BYTES),
            bounds: Aabb::EMPTY,
            pulls: vec![0; fitted.bones.len()],
            bone: BoneId(0),
        }
    }

    /// Lays out what `piece` holds and this does not yet.
    fn take(&mut self, piece: &Piece, fitted: &Fitted) {
        for vertex in &piece.vertices[self.vertices.len() / RestVertex::BYTES..] {
            self.bounds = including(self.bounds, vertex.position);
            for (bone, weight) in vertex.bones.into_iter().zip(vertex.weights) {
                self.pulls[usize::from(bone)] += u64::from(weight);
            }
            vertex.rest(piece, fitted).write(&mut self.vertices);
        }

        let taken = self.deltas.len() / Delta::BYTES;
        if taken < piece.moves.len() {
            let moved = piece.runs.iter().flat_map(|run| run.first_vertex..run.first_vertex + run.vertices);
            for (vertex, moved) in moved.zip(&piece.moves).skip(taken) {
                self.bounds = including(self.bounds, moved.position);
                moved.from(&piece.vertices[vertex as usize]).write(&mut self.deltas);
            }
        }

        // The levels are read one after another, so what is taken is all of some and the beginning of the next.
        let mut taken = self.indices.len() / 4;
        for level in &piece.levels {
            let new = &level.indices[taken.min(level.indices.len())..];
            write_indices(new, &mut self.indices);
            taken = taken.saturating_sub(level.indices.len());
        }
    }

    /// It with its levels and the bone that moves the most of it, now that all of `piece` is read.
    fn settled(mut self, piece: &Piece, fitted: &Fitted) -> Self {
        let mut first_index = 0;
        for level in &piece.levels {
            let indices = u32::try_from(level.indices.len()).unwrap_or(u32::MAX);
            self.levels.push(BakedLevel { error_meters: level.error_meters, first_index, indices });
            first_index += indices;
        }
        let most = fitted.bones.iter().zip(&self.pulls).max_by_key(|(_, pull)| **pull);
        self.bone = most.map_or(BoneId(0), |(bone, _)| *bone);

        self
    }
}

impl SculptVertex {
    /// It as the GPU reads it, moved by the form's own bones.
    fn rest(&self, piece: &Piece, fitted: &Fitted) -> RestVertex {
        RestVertex {
            position: self.position,
            normal: self.normal,
            mass_normal: self.mass_normal,
            flow: self.flow,
            bones: self.bones.map(|bone| fitted.bones[usize::from(bone)].0),
            weights: self.weights,
            material: piece.material.0,
            crest: 0,
            // A sculpt's paint is the whole of its colour.
            cover: u8::MAX,
            paint: self.paint,
            line: self.line,
            wash: self.wash,
        }
    }
}

impl Moved {
    /// How far it moves `vertex`.
    fn from(&self, vertex: &SculptVertex) -> Delta {
        Delta { position: self.position - vertex.position, normal: self.normal }
    }
}
