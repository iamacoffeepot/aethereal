//! Host-side text rendering: glyph atlas, bundled faces, MSDF job generation, glyph shader program, placement, and
//! validation (ADR-0052).

pub mod atlas;
pub mod check;
pub mod faces;
pub mod generate;
pub mod glyph_program;
pub mod placement;
#[cfg(test)]
mod tests;
