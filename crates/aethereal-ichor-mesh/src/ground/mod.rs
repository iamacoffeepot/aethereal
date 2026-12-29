//! The ground as a mesh: the triangles its feet stand on, and no others (ICDR-0002).

use crate::coat::{Coat, Strand};
use crate::grain::laid;
use crate::pack::{Skin, fraction8, pack_direction};
use crate::work::Work;
use crate::{BakeRefused, Layer, MeshPart, Progress, RestVertex};
use aethereal_ichor_sdf::{BoneId, Cell, Heights, Paint, Terrain};
use aethereal_math::Vec3;
use core::mem;

/// The most cells of ground one bake takes.
const MOST_CELLS: usize = 1 << 22;

/// The ground on its way to being a mesh.
///
/// It is made with [`GroundBake::new`], and moved on by [`GroundBake::advance`] until that says it is done. Its
/// triangles are the ones [`Heights`] cuts, so what is drawn is what is stood on. It is moved by bone 0 alone.
#[derive(Debug)]
pub struct GroundBake {
    heights: Heights,
    paints: Vec<Paint>,
    /// Corners in a row, and rows of them.
    columns: usize,
    rows: usize,
    /// Every corner of the ground, with the slopes of the triangles about it summed as far as they have been read.
    corners: Vec<Corner>,
    pass: Pass,
    part: MeshPart,
}

#[derive(Debug, Clone, Copy)]
struct Corner {
    at: Vec3,
    /// Square to the ground there, and as long as the triangles about it are large.
    slope: Vec3,
}

#[derive(Debug)]
enum Pass {
    /// Reading the slopes of the cell `cell`.
    Reading {
        cell: usize,
    },
    /// Joining the cell `cell`. `made` has the vertex at each corner of those before it.
    Joining {
        cell: usize,
        made: Vec<[u32; 4]>,
    },
    Made,
}

impl GroundBake {
    /// The ground of `terrain`, or what is wrong with it.
    pub fn new(terrain: Terrain) -> Result<Self, BakeRefused> {
        let heights = Heights::new(&terrain)?;
        let columns = terrain.columns as usize;
        let rows = terrain.heights_meters.len() / columns;
        if terrain.paints.len() > MOST_CELLS {
            return Err(BakeRefused::Detail);
        }
        Ok(Self {
            heights,
            corners: vec![Corner { at: Vec3::ZERO, slope: Vec3::ZERO }; terrain.heights_meters.len()],
            paints: terrain.paints,
            columns,
            rows,
            pass: Pass::Reading { cell: 0 },
            part: MeshPart::new(Layer::Solid),
        })
    }

    /// Goes on for `cells` more cells, and says whether that was the last of it.
    pub fn advance(&mut self, cells: u32) -> Progress {
        let mut work = Work::slab(cells);
        loop {
            let progress = match mem::replace(&mut self.pass, Pass::Made) {
                Pass::Reading { cell } => self.read(cell, &mut work),
                Pass::Joining { cell, made } => self.join(cell, made, &mut work),
                Pass::Made => return Progress::Done,
            };
            if progress == Progress::More {
                return Progress::More;
            }
        }
    }

    /// The mesh, leaving none.
    pub fn finish(&mut self) -> Vec<MeshPart> {
        vec![mem::replace(&mut self.part, MeshPart::new(Layer::Solid))]
    }

    fn read(&mut self, mut cell: usize, work: &mut Work) -> Progress {
        while let Some(found) = self.cell(cell) {
            if work.is_spent() {
                self.pass = Pass::Reading { cell };
                return Progress::More;
            }
            for triangle in found.triangles {
                let slope = (triangle[1] - triangle[0]).cross(triangle[2] - triangle[0]);
                for at in triangle {
                    let place = self.corners_of(cell)[quarter(&found, at)];
                    let corner = &mut self.corners[place];
                    corner.at = at;
                    corner.slope += slope;
                }
            }
            cell += 1;
            work.spend(1);
        }
        self.pass = Pass::Joining { cell: 0, made: Vec::with_capacity(self.paints.len()) };
        Progress::Done
    }

    fn join(&mut self, mut cell: usize, mut made: Vec<[u32; 4]>, work: &mut Work) -> Progress {
        while let Some(found) = self.cell(cell) {
            if work.is_spent() {
                self.pass = Pass::Joining { cell, made };
                return Progress::More;
            }
            let corners = self.corners_of(cell);
            let mut vertices = [0; 4];
            for (quarter, vertex) in vertices.iter_mut().enumerate() {
                *vertex = match self.shared(cell, quarter) {
                    Some((earlier, opposite)) => made[earlier][opposite],
                    None => self.push(corners[quarter], self.mixed(cell, quarter)),
                };
            }
            for triangle in found.triangles {
                self.part.indices.extend(triangle.map(|at| vertices[quarter(&found, at)]));
            }
            made.push(vertices);
            cell += 1;
            work.spend(1);
        }
        Progress::Done
    }

    fn cell(&self, cell: usize) -> Option<Cell> {
        let across = self.columns - 1;
        let number = |place: usize| u32::try_from(place).ok();
        number(cell % across).zip(number(cell / across)).and_then(|(column, row)| self.heights.cell(column, row))
    }

    /// The corners of `cell`, in the order of its quarters: the least, the one across, the one down, and the greatest.
    fn corners_of(&self, cell: usize) -> [usize; 4] {
        let across = self.columns - 1;
        let least = cell / across * self.columns + cell % across;
        [least, least + 1, least + self.columns, least + self.columns + 1]
    }

    /// The first cell before `cell` of the same material that has the corner at `quarter` too, and which quarter it is
    /// there. A corner is one vertex to all of one material.
    fn shared(&self, cell: usize, quarter: usize) -> Option<(usize, usize)> {
        self.about(cell, quarter).find(|(other, _)| *other < cell)
    }

    /// The cells of `cell`'s material that have the corner at its `quarter`, itself among them, in their order, and which
    /// quarter that corner is in each.
    fn about(&self, cell: usize, quarter: usize) -> impl Iterator<Item = (usize, usize)> {
        let (across, down) = (self.columns - 1, self.rows - 1);
        let column = cell % across + quarter % 2;
        let row = cell / across + quarter / 2;
        let neighbours = [(1, 1), (0, 1), (1, 0), (0, 0)].into_iter().filter_map(move |(left, up)| {
            let column = column.checked_sub(left).filter(|column| *column < across)?;
            let row = row.checked_sub(up).filter(|row| *row < down)?;
            Some((row * across + column, left + 2 * up))
        });
        neighbours.filter(move |(other, _)| self.paints[*other].material == self.paints[cell].material)
    }

    /// The paint at the corner at `quarter` of `cell`: its pigment and its ink are the mean of those of the cells of its
    /// material about it, each colour weighed by its cover, so that a wash thins evenly from cell to cell.
    fn mixed(&self, cell: usize, quarter: usize) -> Paint {
        let own = self.paints[cell];
        let (mut colour, mut cover, mut ink, mut cells) = ([0.0_f32; 3], 0.0, 0.0, 0.0);
        for (other, _) in self.about(cell, quarter) {
            let Paint { pigment: [red, green, blue, covered], ink: lined, .. } = self.paints[other];
            for (sum, channel) in colour.iter_mut().zip([red, green, blue]) {
                *sum += f32::from(channel) * f32::from(covered);
            }
            cover += f32::from(covered);
            ink += lined;
            cells += 1.0;
        }
        let ink = ink / cells;
        if cover <= 0.0 {
            return Paint { ink, ..own };
        }

        let [red, green, blue] = colour.map(|sum| fraction8(sum / cover / 255.0));
        Paint { pigment: [red, green, blue, fraction8(cover / cells / 255.0)], ink, ..own }
    }

    fn push(&mut self, corner: usize, paint: Paint) -> u32 {
        #[expect(clippy::cast_possible_truncation, reason = "four at the most for each of 2^22 cells")]
        let vertex = self.part.vertices.len() as u32;
        let Corner { at, slope } = self.corners[corner];
        let normal = slope.normalize();
        let (column, row) = (corner % self.columns, corner / self.columns);
        let about = |place: usize, end: usize| place.max(1) - 1..=(place + 1).min(end - 1);
        let near = about(row, self.rows).flat_map(|row| about(column, self.columns).map(move |column| (row, column)));
        let mass = near.map(|(row, column)| self.corners[row * self.columns + column].slope);
        let mass_normal = mass.fold(Vec3::ZERO, |sum, slope| sum + slope).normalize();

        let skin = Skin::whole(BoneId(0));
        let stands = self.stands(column, row);
        let coat = Coat { paint, crest: stands, crevice: -stands, strand: Strand::Nowhere };
        self.part.vertices.push(RestVertex {
            position: at,
            normal: pack_direction(normal),
            mass_normal: pack_direction(mass_normal),
            flow: pack_direction(laid(Vec3::Z, normal)),
            bones: skin.bones,
            weights: skin.weights,
            material: paint.material.0,
            crest: coat.crest(),
            cover: coat.cover(),
            paint: coat.paint(),
            line: coat.line(),
            wash: coat.wash(),
        });
        vertex
    }

    /// How far the corner stands above the middle of those to each side of it, of a cell: below 0 in a hollow.
    fn stands(&self, column: usize, row: usize) -> f32 {
        let height = |column: usize, row: usize| self.corners[row * self.columns + column].at.y;
        let here = height(column, row);
        let cell = self.corners[1].at.x - self.corners[0].at.x;
        let inside = |place: usize, end: usize| place > 0 && place + 1 < end;
        let across = if inside(column, self.columns) {
            here - (height(column - 1, row) + height(column + 1, row)) * 0.5
        } else {
            0.0
        };
        let down = if inside(row, self.rows) {
            here - (height(column, row - 1) + height(column, row + 1)) * 0.5
        } else {
            0.0
        };
        (across + down) / cell
    }
}

/// Which corner of `cell` is at `at`: 1 more when it is the farther along `X`, and 2 more along `Z`.
fn quarter(cell: &Cell, at: Vec3) -> usize {
    let farther = |along: fn(Vec3) -> f32| cell.triangles.iter().flatten().any(|other| along(*other) < along(at));
    usize::from(farther(|at| at.x)) + 2 * usize::from(farther(|at| at.z))
}
