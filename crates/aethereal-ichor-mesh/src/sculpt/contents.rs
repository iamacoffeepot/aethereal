//! What a sculpt's file says of itself before any vertex: its names, its pieces, and how its rows are cut into blocks.

use super::blocks::{Block, Rows};
use super::lattice::Lattice;
use super::{Level, Piece, Run, Sculpt, SculptRefused};
use crate::Layer;
use aethereal_data::{Migrate, Plain, Str};
use aethereal_ichor_sdf::{ExpressionId, MaterialId};

/// The most bytes a sculpt's rows may take unpacked, so that a file of a few does not ask for all there are.
const MOST_BYTES: u64 = 1 << 28;

/// All of a sculpt but its rows. Its shape is the file's alone: it names no type that changes for another's sake.
#[derive(Debug, Plain, Migrate)]
#[kind(name = "ichor.mesh.sculpt_contents")]
pub struct Contents {
    #[migrate(default)]
    pub bones: Vec<Str>,
    #[migrate(default)]
    pub expressions: Vec<Str>,
    #[migrate(nested)]
    pub pieces: Vec<KeptPiece>,
    /// How many bytes each block takes deflated, in the order of [`Contents::cut`].
    pub blocks: Vec<u32>,
}

#[derive(Debug, Plain, Migrate)]
pub struct KeptPiece {
    pub name: Str,
    #[migrate(nested)]
    pub layer: KeptLayer,
    pub material: u16,
    #[migrate(nested)]
    pub lattice: Lattice,
    pub vertices: u32,
    #[migrate(nested)]
    pub levels: Vec<KeptLevel>,
    #[migrate(nested, default)]
    pub runs: Vec<KeptRun>,
    #[migrate(default)]
    pub moves: u32,
}

/// A [`Layer`] as files know it, so that the baker's may gain one and every file kept before is still read.
#[derive(Debug, Clone, Copy, Plain, Migrate)]
pub enum KeptLayer {
    Solid,
    Sheet,
    Veil,
}

#[derive(Debug, Clone, Copy, Plain, Migrate)]
pub struct KeptLevel {
    pub error_meters: f32,
    pub vertices: u32,
    pub indices: u32,
}

#[derive(Debug, Clone, Copy, Plain, Migrate)]
pub struct KeptRun {
    pub expression: u16,
    pub first_vertex: u32,
    pub vertices: u32,
}

impl Contents {
    /// What the file of `sculpt` says, with no block yet.
    pub fn of(sculpt: &Sculpt) -> Result<Self, SculptRefused> {
        let kept = |(place, piece): (u32, &Piece)| KeptPiece::of(piece).ok_or(SculptRefused::Reach { piece: place });
        Ok(Self {
            bones: sculpt.bones.clone(),
            expressions: sculpt.expressions.clone(),
            pieces: (0..).zip(&sculpt.pieces).map(kept).collect::<Result<_, _>>()?,
            blocks: Vec::new(),
        })
    }

    /// The blocks its rows are cut into, in the order they lie in the file: of each piece its vertices, its moves, and
    /// its levels from the finest.
    pub fn cut(&self) -> Result<Vec<Block>, SculptRefused> {
        let columns = |(place, piece): (usize, &KeptPiece)| {
            let levels = piece.levels.iter().enumerate();
            let levels = levels.map(|(level, kept)| (Rows::Indices { level }, kept.indices));
            let rows = [(Rows::Vertices, piece.vertices), (Rows::Moves, piece.moves)].into_iter().chain(levels);
            rows.map(|(rows, count)| (place, rows, count)).collect::<Vec<_>>()
        };
        let columns: Vec<_> = self.pieces.iter().enumerate().flat_map(columns).collect();

        let bytes = columns.iter().map(|(_, rows, count)| u64::from(*count) * rows.bytes() as u64).sum();
        if bytes > MOST_BYTES {
            return Err(SculptRefused::TooLarge { bytes });
        }
        Ok(columns.into_iter().flat_map(|(piece, rows, count)| rows.cut(piece, count as usize)).collect())
    }

    /// Whether its pieces are sound, before any of their rows is looked at.
    pub fn check(&self) -> Result<(), SculptRefused> {
        for (place, piece) in (0..).zip(&self.pieces) {
            piece.check_levels(place)?;
            piece.check_runs(place, self.expressions.len())?;
        }

        Ok(())
    }

    /// The sculpt of it, with room for its rows and none of them.
    pub fn emptied(&self) -> Sculpt {
        Sculpt {
            bones: self.bones.clone(),
            expressions: self.expressions.clone(),
            pieces: self.pieces.iter().map(KeptPiece::emptied).collect(),
        }
    }
}

impl KeptPiece {
    /// What a file says of `piece`, or nothing where it reaches farther than its lattice does.
    fn of(piece: &Piece) -> Option<Self> {
        let count = |length: usize| u32::try_from(length).ok();
        let level = |level: &Level| {
            let indices = count(level.indices.len())?;
            Some(KeptLevel { error_meters: level.error_meters, vertices: level.vertices, indices })
        };
        let run = |run: &Run| KeptRun {
            expression: run.expression.0,
            first_vertex: run.first_vertex,
            vertices: run.vertices,
        };
        let places = piece.vertices.iter().map(|vertex| vertex.position);

        Some(Self {
            name: piece.name.clone(),
            layer: match piece.layer {
                Layer::Solid => KeptLayer::Solid,
                Layer::Sheet => KeptLayer::Sheet,
                Layer::Veil => KeptLayer::Veil,
            },
            material: piece.material.0,
            lattice: Lattice::around(places.chain(piece.moves.iter().map(|moved| moved.position)), piece.fineness)?,
            vertices: count(piece.vertices.len())?,
            levels: piece.levels.iter().map(level).collect::<Option<_>>()?,
            runs: piece.runs.iter().map(run).collect(),
            moves: count(piece.moves.len())?,
        })
    }

    fn emptied(&self) -> Piece {
        let level = |level: &KeptLevel| Level {
            error_meters: level.error_meters,
            vertices: level.vertices,
            indices: Vec::with_capacity(level.indices as usize),
        };
        let run = |run: &KeptRun| Run {
            expression: ExpressionId(run.expression),
            first_vertex: run.first_vertex,
            vertices: run.vertices,
        };

        Piece {
            name: self.name.clone(),
            layer: match self.layer {
                KeptLayer::Solid => Layer::Solid,
                KeptLayer::Sheet => Layer::Sheet,
                KeptLayer::Veil => Layer::Veil,
            },
            material: MaterialId(self.material),
            fineness: self.lattice.fineness,
            vertices: Vec::with_capacity(self.vertices as usize),
            levels: self.levels.iter().map(level).collect(),
            runs: self.runs.iter().map(run).collect(),
            moves: Vec::with_capacity(self.moves as usize),
        }
    }

    /// The finest level has every vertex, and each after it no more than the last and a greater error.
    fn check_levels(&self, piece: u32) -> Result<(), SculptRefused> {
        let first = self.levels.first().map_or(0, |level| level.vertices);
        if first != self.vertices {
            return Err(SculptRefused::Level { piece, level: 0 });
        }

        for (place, level) in (0..).zip(&self.levels) {
            let is_error = level.error_meters.is_finite() && level.error_meters >= 0.0;
            let is_triangles = level.indices.is_multiple_of(3);
            if !(is_error && is_triangles) {
                return Err(SculptRefused::Level { piece, level: place });
            }
        }
        for (place, pair) in (1..).zip(self.levels.windows(2)) {
            let is_coarser = pair[1].vertices <= pair[0].vertices && pair[1].error_meters > pair[0].error_meters;
            if !is_coarser {
                return Err(SculptRefused::Level { piece, level: place });
            }
        }

        Ok(())
    }

    /// Each run is within the piece, they are in order of expression and then of vertex, and no two overlap.
    fn check_runs(&self, piece: u32, expressions: usize) -> Result<(), SculptRefused> {
        let end = |run: &KeptRun| u64::from(run.first_vertex) + u64::from(run.vertices);
        let is_there =
            |run: &KeptRun| end(run) <= u64::from(self.vertices) && usize::from(run.expression) < expressions;
        let is_in_order = |pair: &[KeptRun]| {
            let is_later = pair[0].expression < pair[1].expression;
            let is_same = pair[0].expression == pair[1].expression;
            is_later || is_same && end(&pair[0]) <= u64::from(pair[1].first_vertex)
        };
        let moved: u64 = self.runs.iter().map(|run| u64::from(run.vertices)).sum();

        let is_sound =
            self.runs.iter().all(is_there) && self.runs.windows(2).all(is_in_order) && moved == u64::from(self.moves);
        if is_sound {
            Ok(())
        } else {
            Err(SculptRefused::Runs { piece })
        }
    }
}
