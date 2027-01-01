mod heights;

pub use heights::{Cell, Facet, Heights, TerrainRefused};

use crate::Paint;
use aethereal_data::{Migrate, Plain};
use aethereal_math::Vec3;
use alloc::vec::Vec;

/// The ground, as heights on a square grid: one at each corner of its cells, row by row along `+Z`.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "ichor.sdf.terrain")]
pub struct Terrain {
    /// Where the first height stands, and what the heights are above.
    pub corner: Vec3,
    /// How long a cell's side is, in metres.
    pub cell_meters: f32,
    /// How many heights a row has, along `+X`.
    pub columns: u32,
    /// The heights, a row after a row.
    pub heights_meters: Vec<f32>,
    /// How many materials its paints name.
    pub materials: u16,
    /// What each cell is made of, a row of cells after a row.
    #[migrate(nested)]
    pub paints: Vec<Paint>,
}
