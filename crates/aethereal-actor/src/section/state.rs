//! The schema of a type's state as a section holds it: the plain bytes of its [`SchemaNodes`], written in a constant
//! from the type's shape by `aethereal-data`'s constant writer (ADR-0003, ADR-0054).
//!
//! The room the writer keeps the shapes given nodes so far in is the one the section's writer sizes for its largest
//! state.
//!
//! [`SchemaNodes`]: aethereal_data::SchemaNodes

use aethereal_data::Shape;
use aethereal_data::constant::schema;

/// How many shapes the tree of `shape` holds, itself included: the room [`write`] needs for it.
pub(super) const fn shapes(shape: &Shape) -> usize {
    schema::shapes(shape)
}

/// Writes the flat schema of `shape` at `at`, as far as `out` has room, and answers with where what follows it goes.
///
/// # Panics
///
/// Panics, stopping the build, when `ROOM` is less than [`shapes`] of `shape`.
pub(super) const fn write<const ROOM: usize>(out: &mut [u8], at: usize, shape: &'static Shape) -> usize {
    schema::write::<ROOM>(out, at, shape)
}
