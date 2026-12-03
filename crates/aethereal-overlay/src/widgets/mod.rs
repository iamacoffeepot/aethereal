//! The overlay's own primitive and helper, beside the design system's controls (ADR-0060) it builds on: [`Hint`], the
//! completion ahead of the console's line, drawn only where it fits on one; and [`runs_of`], which paints a piece's ink
//! of the palette as its run. It is laid out by the library and draws into the box it was given; the charts'
//! primitives stand beside their own drawing (`chart`, `gpu`, `lines`, `meters`). Text in pieces of their own colours
//! is the library's: `Rich`, unbroken for the gutters, the figures, and the tags, and `Selectable` for the rows the
//! owner reads and copies.

mod hint;

pub use hint::Hint;

use crate::console::Piece;
use aethereal_lattice::palette::{Ink, Palette};
use aethereal_render::text::Run;
use aethereal_ui::Str;

/// `pieces` as a text's runs, each piece in its ink of `palette`, opaque: a piece of no text left out, and a space for
/// none at all, as a text holds something.
pub fn runs_of(palette: &Palette, pieces: impl IntoIterator<Item = Piece>) -> Vec<Run> {
    let mut runs: Vec<Run> = pieces
        .into_iter()
        .filter(|piece| !piece.text.is_empty())
        .map(|piece| palette.run(piece.text, piece.ink))
        .collect();
    if runs.is_empty() {
        runs.push(palette.run(Str::from_static(" "), Ink::Text));
    }

    runs
}
