//! The overlay's own primitives and parts, beside the design system's controls (ADR-0060) it builds on: [`Hint`], the
//! completion ahead of the console's line, drawn only where it fits on one; and [`TabButton`], a session tab. Three are
//! parts, with state of their own: [`TagEditor`], a list of tags with its suggestions and an inline input;
//! [`Lightbox`], a picture magnified over the whole screen; and [`ConfirmButton`], a danger button that asks before it
//! acts. Each is laid out by the library and draws into the box it was given; the charts' primitives stand beside their
//! own drawing (`chart`, `gpu`, `lines`, `meters`). Text in pieces of their own colours is the library's: `Rich`,
//! unbroken for the gutters, the figures, and the tags, and `Selectable` for the rows the owner reads and copies;
//! [`runs_of`] paints a piece's ink of the palette as its run.

mod confirm;
mod hint;
mod lightbox;
mod tab;
mod tag_editor;

pub use confirm::{ConfirmButton, ConfirmButtonProps, Confirmed};
pub use hint::Hint;
pub use lightbox::{Lightbox, LightboxProps};
pub use tab::TabButton;
pub use tag_editor::{TagEditor, TagEditorOut, TagEditorProps, TagSuggestion, tag_key};

use crate::console::Piece;
use aethereal_lattice::palette::{Ink, Palette};
use aethereal_render::text::Run;

/// `pieces` as a text's runs, each piece in its ink of `palette`, opaque: a piece of no text left out, and a space for
/// none at all, as a text holds something.
pub fn runs_of(palette: &Palette, pieces: impl IntoIterator<Item = Piece>) -> Vec<Run> {
    let mut runs: Vec<Run> = pieces
        .into_iter()
        .filter(|piece| !piece.text.is_empty())
        .map(|piece| palette.run(&piece.text, piece.ink))
        .collect();
    if runs.is_empty() {
        runs.push(palette.run(" ", Ink::Text));
    }

    runs
}
