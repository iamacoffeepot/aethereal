//! A sculpt's rows as its file holds them: whole numbers in columns, a few thousand rows a block, so that a block is
//! read by itself and in a small part of a frame.

use super::columns::{read, write};
use super::contents::Contents;
use super::lattice::Lattice;
use super::{Moved, Sculpt, SculptRefused, SculptVertex};
use aethereal_math::Vec3;
use core::ops::Range;

/// How many vertices or moves a block holds, but for the last of a piece's.
const BLOCK_VERTICES: usize = 2048;

/// How many indices a block holds, but for the last of a level's.
const BLOCK_INDICES: usize = 3 * 6144;

/// What rows a block holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    Vertices,
    Moves,
    /// Those of the level at `level` of the piece's.
    Indices {
        level: usize,
    },
}

/// Some of a piece's rows of one sort, which the file deflates by themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The piece's place among the sculpt's.
    pub piece: usize,
    pub rows: Rows,
    pub range: Range<usize>,
}

impl Rows {
    /// How many bytes a row takes unpacked.
    pub const fn bytes(self) -> usize {
        match self {
            Self::Vertices => 40,
            Self::Moves => 10,
            Self::Indices { .. } => 4,
        }
    }

    /// The blocks that `count` such rows of `piece` are cut into.
    pub fn cut(self, piece: usize, count: usize) -> impl Iterator<Item = Block> {
        let most = match self {
            Self::Vertices | Self::Moves => BLOCK_VERTICES,
            Self::Indices { .. } => BLOCK_INDICES,
        };
        (0..count).step_by(most).map(move |first| Block { piece, rows: self, range: first..count.min(first + most) })
    }
}

impl Block {
    /// How many bytes it takes unpacked.
    pub fn bytes(&self) -> usize {
        self.range.len() * self.rows.bytes()
    }

    /// Its rows of `sculpt` in columns.
    pub fn pack(&self, sculpt: &Sculpt, contents: &Contents) -> Result<Vec<u8>, SculptRefused> {
        let piece = &sculpt.pieces[self.piece];
        let lattice = &contents.pieces[self.piece].lattice;
        let packed = match self.rows {
            Rows::Vertices => vertex_columns(&piece.vertices[self.range.clone()], lattice),
            Rows::Moves => move_columns(&piece.moves[self.range.clone()], lattice),
            Rows::Indices { level } => Some(index_column(&piece.levels[level].indices[self.range.clone()])),
        };
        packed.ok_or_else(|| self.out_of_reach())
    }

    /// Reads its rows from `bytes` and adds them to `sculpt`, which has every row before them and is left as it was
    /// where one of these names what is not there.
    pub fn unpack(&self, bytes: &[u8], contents: &Contents, sculpt: &mut Sculpt) -> Result<(), SculptRefused> {
        let bones = sculpt.bones.len();
        let piece = &mut sculpt.pieces[self.piece];
        let lattice = &contents.pieces[self.piece].lattice;
        let mut columns = bytes;
        match self.rows {
            Rows::Vertices => {
                let vertices = read_vertices(&mut columns, self.range.len(), lattice);
                let vertices = vertices.ok_or_else(|| self.out_of_reach())?;
                self.check_vertices(&vertices, bones)?;
                piece.vertices.extend(vertices);
            }
            Rows::Moves => {
                let moves = read_moves(&mut columns, self.range.len(), lattice);
                piece.moves.extend(moves.ok_or_else(|| self.out_of_reach())?);
            }
            Rows::Indices { level } => {
                let indices = read::<4>(&mut columns, self.range.len()).ok_or(SculptRefused::Unreadable)?;
                let into = &mut piece.levels[level];
                self.check_indices(&indices, level, into.vertices)?;
                into.indices.extend(indices);
            }
        }

        Ok(())
    }

    /// Whether its rows of `sculpt` name only what is there.
    pub fn check(&self, sculpt: &Sculpt) -> Result<(), SculptRefused> {
        let piece = &sculpt.pieces[self.piece];
        match self.rows {
            Rows::Vertices => self.check_vertices(&piece.vertices[self.range.clone()], sculpt.bones.len()),
            Rows::Moves => Ok(()),
            Rows::Indices { level } => {
                let from = &piece.levels[level];
                self.check_indices(&from.indices[self.range.clone()], level, from.vertices)
            }
        }
    }

    /// Each vertex is moved by bones that are there, the heaviest first, and by a whole of them.
    fn check_vertices(&self, vertices: &[SculptVertex], bones: usize) -> Result<(), SculptRefused> {
        let is_moved = |vertex: &SculptVertex| {
            let sum: u32 = vertex.weights.into_iter().map(u32::from).sum();
            let is_whole = sum == u32::from(u16::MAX);
            let is_in_order = vertex.weights.is_sorted_by(|heavier, lighter| heavier >= lighter);
            is_whole && is_in_order && vertex.bones.into_iter().all(|bone| usize::from(bone) < bones)
        };
        let astray = vertices.iter().position(|vertex| !is_moved(vertex));
        astray.map_or(Ok(()), |place| {
            Err(SculptRefused::Weights { piece: number(self.piece), vertex: number(self.range.start + place) })
        })
    }

    fn check_indices(&self, indices: &[u32], level: usize, vertices: u32) -> Result<(), SculptRefused> {
        if indices.iter().all(|index| *index < vertices) {
            Ok(())
        } else {
            Err(SculptRefused::Level { piece: number(self.piece), level: number(level) })
        }
    }

    fn out_of_reach(&self) -> SculptRefused {
        SculptRefused::Reach { piece: number(self.piece) }
    }
}

/// `place` as a refusal says it. The contents count in 32 bits, so none is past them.
fn number(place: usize) -> u32 {
    u32::try_from(place).unwrap_or(u32::MAX)
}

fn write_places(places: &[[u16; 3]], out: &mut Vec<u8>) {
    for axis in 0..3 {
        write::<2>(places.iter().map(|at| u32::from(at[axis])), out);
    }
}

fn write_directions(directions: impl Iterator<Item = u32> + Clone, out: &mut Vec<u8>) {
    write::<2>(directions.clone().map(|direction| direction & 0xffff), out);
    write::<2>(directions.map(|direction| direction >> 16), out);
}

fn write_quarters(quarters: &(impl Iterator<Item = [u8; 4]> + Clone), out: &mut Vec<u8>) {
    for place in 0..4 {
        write::<1>(quarters.clone().map(|quarter| u32::from(quarter[place])), out);
    }
}

fn vertex_columns(vertices: &[SculptVertex], lattice: &Lattice) -> Option<Vec<u8>> {
    let places: Vec<_> = vertices.iter().map(|vertex| lattice.steps(vertex.position)).collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(vertices.len() * Rows::Vertices.bytes());
    write_places(&places, &mut out);
    write_directions(vertices.iter().map(|vertex| vertex.normal), &mut out);
    write_directions(vertices.iter().map(|vertex| vertex.mass_normal), &mut out);
    write_directions(vertices.iter().map(|vertex| vertex.flow), &mut out);
    write_quarters(&vertices.iter().map(|vertex| vertex.bones), &mut out);
    // The heaviest bone's is what the others leave of a whole.
    for place in 1..4 {
        write::<2>(vertices.iter().map(|vertex| u32::from(vertex.weights[place])), &mut out);
    }
    write_quarters(&vertices.iter().map(|vertex| vertex.paint), &mut out);
    write_quarters(&vertices.iter().map(|vertex| vertex.line), &mut out);
    write_quarters(&vertices.iter().map(|vertex| vertex.wash), &mut out);
    Some(out)
}

fn move_columns(moves: &[Moved], lattice: &Lattice) -> Option<Vec<u8>> {
    let places: Vec<_> = moves.iter().map(|moved| lattice.steps(moved.position)).collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(moves.len() * Rows::Moves.bytes());
    write_places(&places, &mut out);
    write_directions(moves.iter().map(|moved| moved.normal), &mut out);
    Some(out)
}

fn index_column(indices: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(indices.len() * 4);
    write::<4>(indices.iter().copied(), &mut out);
    out
}

/// The next `count` places, or nothing where one is farther than an `f32` holds.
fn read_places(columns: &mut &[u8], count: usize, lattice: &Lattice) -> Option<Vec<Vec3>> {
    let [x, y, z] = [read::<2>(columns, count)?, read::<2>(columns, count)?, read::<2>(columns, count)?];
    (0..count).map(|row| lattice.place([x[row], y[row], z[row]])).collect()
}

fn read_directions(columns: &mut &[u8], count: usize) -> Option<Vec<u32>> {
    let low = read::<2>(columns, count)?;
    let high = read::<2>(columns, count)?;
    Some(low.into_iter().zip(high).map(|(low, high)| low | high << 16).collect())
}

fn read_quarters(columns: &mut &[u8], count: usize) -> Option<Vec<[u8; 4]>> {
    let mut quarters = vec![[0; 4]; count];
    for place in 0..4 {
        for (quarter, value) in quarters.iter_mut().zip(read::<1>(columns, count)?) {
            quarter[place] = value.to_le_bytes()[0];
        }
    }
    Some(quarters)
}

/// The three lighter weights, and before them what they leave of a whole: none where they are more than one, which the
/// check of the vertices then refuses.
fn read_weights(columns: &mut &[u8], count: usize) -> Option<Vec<[u16; 4]>> {
    let lighter = [read::<2>(columns, count)?, read::<2>(columns, count)?, read::<2>(columns, count)?];
    let whole = |row: usize| {
        let [second, third, fourth] = [lighter[0][row], lighter[1][row], lighter[2][row]];
        let first = u32::from(u16::MAX).saturating_sub(second + third + fourth);
        let narrow = |weight: u32| u16::try_from(weight).ok();
        Some([narrow(first)?, narrow(second)?, narrow(third)?, narrow(fourth)?])
    };
    (0..count).map(whole).collect()
}

fn read_vertices(columns: &mut &[u8], count: usize, lattice: &Lattice) -> Option<Vec<SculptVertex>> {
    let positions = read_places(columns, count, lattice)?;
    let normals = read_directions(columns, count)?;
    let mass_normals = read_directions(columns, count)?;
    let flows = read_directions(columns, count)?;
    let bones = read_quarters(columns, count)?;
    let weights = read_weights(columns, count)?;
    let paints = read_quarters(columns, count)?;
    let lines = read_quarters(columns, count)?;
    let washes = read_quarters(columns, count)?;

    let vertex = |row: usize| SculptVertex {
        position: positions[row],
        normal: normals[row],
        mass_normal: mass_normals[row],
        flow: flows[row],
        bones: bones[row],
        weights: weights[row],
        paint: paints[row],
        line: lines[row],
        wash: washes[row],
    };
    Some((0..count).map(vertex).collect())
}

fn read_moves(columns: &mut &[u8], count: usize, lattice: &Lattice) -> Option<Vec<Moved>> {
    let positions = read_places(columns, count, lattice)?;
    let normals = read_directions(columns, count)?;
    Some(positions.into_iter().zip(normals).map(|(position, normal)| Moved { position, normal }).collect())
}
