use super::Terrain;
use crate::number::{count, is_coordinate, is_place, is_size};
use crate::{MaterialId, Paint};
use aethereal_data::Plain;
use aethereal_math::{Vec2, Vec3};

/// The least part a cell may be of how far the ground reaches from the origin along `X` or `Z`. An `f32` that far out has
/// at least 128 places across such a cell, so no two of its corners fall together.
const LEAST_CELL: f32 = 1.0 / 65_536.0;

/// A terrain, checked: the one place that says which two triangles a cell is cut into.
///
/// It is plain so that an actor's state can hold it. One read from bytes that no `Heights` wrote is not checked again,
/// and answers [`Facet::Outside`] where it lacks something.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Heights {
    terrain: Terrain,
}

/// The ground straight above or below a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Facet {
    /// The point is off the ground's edge.
    Outside,
    /// The triangle there.
    On {
        /// Its corners, counter-clockwise seen from above.
        corners: [Vec3; 3],
        /// Its cell's paint.
        paint: Paint,
    },
}

/// One cell of the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    /// Its two triangles, each counter-clockwise seen from above.
    pub triangles: [[Vec3; 3]; 2],
    /// What it is made of.
    pub paint: Paint,
}

/// The first thing found wrong with a terrain, and where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum TerrainRefused {
    /// The size of a cell or the place of a corner, the first or the last, is out of range, or the cell is under 1/65536
    /// of the farther corner's distance along `X` or `Z`.
    Cell,
    /// The heights are not whole rows, or are under two rows or two columns.
    Heights {
        /// How many heights there are.
        given: u32,
        /// How many each row is to have.
        columns: u32,
    },
    /// There is not one paint for each cell.
    Paints {
        /// How many paints there are.
        given: u32,
        /// How many cells there are.
        cells: u32,
    },
    /// A height is out of range.
    Number {
        /// Its place in the terrain's heights.
        height: u32,
    },
    /// A cell's paint has an ink that is not from 0 to 1.
    Paint {
        /// Its place in the terrain's paints.
        cell: u32,
    },
    /// A material is named that is not there.
    Material {
        /// The material named.
        material: MaterialId,
    },
}

impl Heights {
    /// Reads `terrain`, or says the first thing wrong with it.
    pub fn new(terrain: &Terrain) -> Result<Self, TerrainRefused> {
        let corner = terrain.corner;
        let sized = is_size(terrain.cell_meters);
        let placed = is_place(corner);
        if !(sized && placed) {
            return Err(TerrainRefused::Cell);
        }

        let given = terrain.heights_meters.len();
        let columns = terrain.columns as usize;
        // No columns make no rows.
        let rows = given.checked_div(columns).unwrap_or(0);
        let whole = rows * columns == given;
        let wide = columns >= 2;
        let deep = rows >= 2;
        if !(whole && wide && deep) {
            return Err(TerrainRefused::Heights { given: count(given), columns: terrain.columns });
        }

        let first = Vec2::new(corner.x, corner.z);
        let last = first + Vec2::new(along(columns - 1), along(rows - 1)) * terrain.cell_meters;
        let farthest = [first.x, first.y, last.x, last.y].map(f32::abs).into_iter().fold(0.0, f32::max);
        let held = is_coordinate(farthest);
        let apart = terrain.cell_meters >= farthest * LEAST_CELL;
        if !(held && apart) {
            return Err(TerrainRefused::Cell);
        }

        let cells = (columns - 1) * (rows - 1);
        if terrain.paints.len() != cells {
            return Err(TerrainRefused::Paints { given: count(terrain.paints.len()), cells: count(cells) });
        }
        if let Some(height) = terrain.heights_meters.iter().position(|height| !is_coordinate(*height)) {
            return Err(TerrainRefused::Number { height: count(height) });
        }
        for (cell, paint) in (0..).zip(&terrain.paints) {
            if !paint.is_sound() {
                return Err(TerrainRefused::Paint { cell });
            }
            if paint.material.0 >= terrain.materials {
                return Err(TerrainRefused::Material { material: paint.material });
            }
        }
        Ok(Self { terrain: terrain.clone() })
    }

    /// The cell `column` cells along `+X` and `row` along `+Z`, or `None` past the last.
    ///
    /// It is cut between the two opposite corners whose heights are nearer each other, so that a ridge or a gully that
    /// crosses it stays level. On a tie, as where the two sides of a ridge fall alike, it is cut from its least corner to
    /// its greatest.
    #[must_use]
    pub fn cell(&self, column: u32, row: u32) -> Option<Cell> {
        let (column, row) = (column as usize, row as usize);
        let columns = self.terrain.columns as usize;
        let paint = *self.terrain.paints.get(row.checked_mul(columns.checked_sub(1)?)?.checked_add(column)?)?;
        let least = self.corner(column, row)?;
        let across = self.corner(column + 1, row)?;
        let down = self.corner(column, row + 1)?;
        let greatest = self.corner(column + 1, row + 1)?;

        let triangles = if (least.y - greatest.y).abs() <= (across.y - down.y).abs() {
            [[least, greatest, across], [least, down, greatest]]
        } else {
            [[least, down, across], [across, down, greatest]]
        };
        Some(Cell { triangles, paint })
    }

    /// The triangle straight above or below `at`. A point on the ground's edge is on it.
    #[must_use]
    pub fn facet(&self, at: Vec3) -> Facet {
        let from = (at - self.terrain.corner) / self.terrain.cell_meters;
        let rows = self.terrain.heights_meters.len() / self.terrain.columns.max(1) as usize;
        let placed = cell_along(from.x, self.terrain.columns as usize).zip(cell_along(from.z, rows));
        let Some(cell) = placed.and_then(|(column, row)| self.cell(column, row)) else {
            return Facet::Outside;
        };

        let [first, second] = cell.triangles;
        let corners = if holds(first, at) {
            first
        } else {
            second
        };
        Facet::On { corners, paint: cell.paint }
    }

    /// A height's place in space, or `None` past the end of its row or the last row.
    fn corner(&self, column: usize, row: usize) -> Option<Vec3> {
        let columns = self.terrain.columns as usize;
        if column >= columns {
            return None;
        }

        let height = *self.terrain.heights_meters.get(row.checked_mul(columns)?.checked_add(column)?)?;
        let offset = Vec3::new(along(column) * self.terrain.cell_meters, height, along(row) * self.terrain.cell_meters);
        Some(self.terrain.corner + offset)
    }
}

/// How many cells along `cells` is.
#[expect(clippy::cast_precision_loss, reason = "past 2^24 cells a corner's place in metres is rounded as much")]
fn along(cells: usize) -> f32 {
    cells as f32
}

/// Which cell of a row of `corners` corners holds a point that many cells along it: the last for the row's end.
fn cell_along(from: f32, corners: usize) -> Option<u32> {
    let last = corners.checked_sub(1)?;
    if !(0.0..=along(last)).contains(&from) {
        return None;
    }

    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "from 0 to a count of columns or rows")]
    let cell = libm::floorf(from) as u32;
    Some(cell.min(count(last.saturating_sub(1))))
}

/// Whether `at` is straight above or below a triangle that is half of its cell, by the one side the halves share. The
/// other two sides are the cell's own, and `at` is known to be in it.
fn holds(half: [Vec3; 3], at: Vec3) -> bool {
    let flat = |point: Vec3| Vec2::new(point.x, point.z);
    (0..3).all(|side| {
        let (from, to) = (half[side], half[(side + 1) % 3]);
        let shared = from.x != to.x && from.z != to.z;
        // Counter-clockwise from above is clockwise in the plane of `x` and `z`.
        !shared || (flat(to) - flat(from)).perp_dot(flat(at) - flat(from)) <= 0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn paint(material: u16) -> Paint {
        Paint { material: MaterialId(material), pigment: [0; 4], ink: 0.0 }
    }

    /// Three columns by three rows of heights, half a metre apart.
    fn ground(heights_meters: [f32; 9]) -> Terrain {
        Terrain {
            corner: Vec3::new(-0.5, 2.0, 1.0),
            cell_meters: 0.5,
            columns: 3,
            heights_meters: heights_meters.to_vec(),
            materials: 4,
            paints: (0..4).map(paint).collect(),
        }
    }

    const BUMPS: [f32; 9] = [0.0, 0.1, 0.3, 0.2, 0.5, 0.0, 0.1, 0.0, 0.4];

    fn read(terrain: &Terrain) -> Heights {
        Heights::new(terrain).unwrap_or_else(|refused| panic!("a sound terrain: {refused:?}"))
    }

    /// The height of a triangle's plane at `at`.
    fn height([first, second, third]: [Vec3; 3], at: Vec3) -> f32 {
        let normal = (second - first).cross(third - first);
        first.y - ((at.x - first.x) * normal.x + (at.z - first.z) * normal.z) / normal.y
    }

    #[test]
    fn a_facet_holds_the_point_it_is_asked_for() {
        // Catches the wrong half of a cell, rows read as columns, and a triangle wound to face down: under each point
        // is a triangle that faces up, holds it seen from above, and is one of its own cell's.
        let heights = read(&ground(BUMPS));
        for step in 0_u16..32 * 32 {
            let (across, down) = (f32::from(step % 32) + 0.4, f32::from(step / 32) + 0.7);
            let at = Vec3::new(across / 32.0 - 0.5, 9.0, down / 32.0 + 1.0);
            let Facet::On { corners, paint } = heights.facet(at) else {
                panic!("{at:?} is on the ground");
            };
            let inside = (0..3).all(|side| {
                let (from, to) = (corners[side], corners[(side + 1) % 3]);
                (to - from).cross(at - from).y >= 0.0
            });

            assert!((corners[1] - corners[0]).cross(corners[2] - corners[0]).y > 0.0, "{corners:?} faces down");
            assert!(inside, "{at:?} is not over {corners:?}");
            assert_eq!(paint.material.0, u16::from(at.x >= 0.0) + 2 * u16::from(at.z >= 1.5));
        }
    }

    #[test]
    fn the_ground_has_no_step_in_it() {
        // Catches two neighbouring cells or halves that do not share their edge: from one point to one a tenth of a
        // millimetre on, the height changes by no more than the steepest triangle allows.
        let heights = read(&ground(BUMPS));
        let level = |along: f32| {
            let at = Vec3::new(along - 0.5, 0.0, 1.0 + along * 0.77);
            match heights.facet(at) {
                Facet::On { corners, .. } => height(corners, at),
                Facet::Outside => panic!("{at:?} is on the ground"),
            }
        };
        let levels: Vec<f32> = (0_u16..=10_000).map(|step| level(f32::from(step) / 10_000.0)).collect();

        assert!(levels.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 3e-4));
    }

    #[test]
    fn a_cell_is_cut_along_its_ridge() {
        // Catches a cut across a ridge, which would notch it at every cell.
        let ridge_heights = [0.0, 0.5, 1.0, 0.5, 1.0, 0.2, 1.0, 0.2, 0.0];
        let heights = read(&ground(ridge_heights));
        for (column, row, along) in [(1, 0, Vec3::new(0.25, 0.0, 1.25)), (0, 1, Vec3::new(-0.25, 0.0, 1.75))] {
            let Some(cell) = heights.cell(column, row) else {
                panic!("the ground has two cells by two");
            };

            assert!(cell.triangles.iter().all(|corners| (height(*corners, along) - 3.0).abs() < 1e-6), "{cell:?}");
        }
    }

    #[test]
    fn the_ground_ends_at_its_edge() {
        // Catches the last row and column given to a cell that is not there, a point past an edge folded back into the
        // row beside it, and a place that is no number.
        let heights = read(&ground(BUMPS));
        let on = |x: f32, z: f32| heights.facet(Vec3::new(x, 0.0, z)) != Facet::Outside;

        assert!([(-0.5, 1.0), (0.5, 1.0), (-0.5, 2.0), (0.5, 2.0)].into_iter().all(|(x, z)| on(x, z)));
        assert!([(-0.6, 1.5), (0.6, 1.5), (0.0, 0.9), (0.0, 2.1), (f32::NAN, 1.5)].into_iter().all(|(x, z)| !on(x, z)));
        assert_eq!(heights.cell(2, 0), None);
        assert_eq!(heights.cell(0, 2), None);
        assert_eq!(heights.cell(u32::MAX, u32::MAX), None);
    }

    #[test]
    fn ground_read_from_bytes_that_are_none_is_outside() {
        // Catches a panic on a `Heights` that was decoded and never checked: no columns, or a list cut short.
        let empty = Terrain { columns: 0, heights_meters: vec![], paints: vec![], ..ground(BUMPS) };
        let bare = Terrain { paints: vec![], ..ground(BUMPS) };
        let at = Vec3::new(0.0, 0.0, 1.5);

        assert_eq!(Heights { terrain: empty }.facet(at), Facet::Outside);
        assert_eq!(Heights { terrain: bare }.facet(at), Facet::Outside);
    }

    #[test]
    fn a_cell_far_from_the_origin_keeps_its_corners_apart() {
        // Catches cells so small where they stand that their corners round to one place, whose triangles face nowhere:
        // along each axis, on each side, at the first corner and the last.
        let at = |x: f32, z: f32, cell_meters: f32| {
            Heights::new(&Terrain { corner: Vec3::new(x, 0.0, z), cell_meters, ..ground(BUMPS) })
        };
        for (x, z) in [(4000.0, 0.0), (0.0, 4000.0), (-4000.0, 0.0), (0.0, -4000.0)] {
            assert_eq!(at(x, z, 1e-4), Err(TerrainRefused::Cell));

            let heights = at(x, z, 0.0625).unwrap_or_else(|refused| panic!("a fine cell at {x}, {z}: {refused:?}"));
            for (column, row) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let Some(cell) = heights.cell(column, row) else {
                    panic!("the ground has two cells by two");
                };
                let upward = |[first, second, third]: [Vec3; 3]| (second - first).cross(third - first).y;

                assert!(cell.triangles.into_iter().all(|corners| upward(corners) == 0.0625 * 0.0625), "{cell:?}");
            }
        }
    }

    #[test]
    fn a_terrain_with_a_fault_is_refused_at_its_place() {
        // Catches a fault that no check reads, which a foot or the ground's mesh would then be placed by.
        let refused = |spoil: fn(&mut Terrain)| {
            let mut terrain = ground(BUMPS);
            spoil(&mut terrain);
            Heights::new(&terrain).err()
        };
        let material = MaterialId(3);

        assert_eq!(refused(|terrain| terrain.cell_meters = 0.0), Some(TerrainRefused::Cell));
        assert_eq!(refused(|terrain| terrain.corner.x = f32::NAN), Some(TerrainRefused::Cell));
        assert_eq!(refused(|terrain| terrain.cell_meters = 3000.0), Some(TerrainRefused::Cell));
        assert_eq!(refused(|terrain| terrain.corner.x = 4096.0), Some(TerrainRefused::Cell));
        assert_eq!(refused(|terrain| terrain.columns = 0), Some(TerrainRefused::Heights { given: 9, columns: 0 }));
        assert_eq!(refused(|terrain| terrain.columns = 9), Some(TerrainRefused::Heights { given: 9, columns: 9 }));
        assert_eq!(refused(|terrain| terrain.columns = 4), Some(TerrainRefused::Heights { given: 9, columns: 4 }));
        assert_eq!(refused(|terrain| terrain.paints.truncate(3)), Some(TerrainRefused::Paints { given: 3, cells: 4 }));
        assert_eq!(
            refused(|terrain| terrain.heights_meters[5] = f32::INFINITY),
            Some(TerrainRefused::Number { height: 5 })
        );
        assert_eq!(refused(|terrain| terrain.paints[2].ink = 1.5), Some(TerrainRefused::Paint { cell: 2 }));
        assert_eq!(refused(|terrain| terrain.materials = 3), Some(TerrainRefused::Material { material }));
    }
}
