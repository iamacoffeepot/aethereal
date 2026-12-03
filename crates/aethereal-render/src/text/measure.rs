//! Measuring a text without placing it (ADR-0052): the box the renderer lays a text out in, from the metrics of the
//! faces its runs are set in and their fallbacks', by the same function the renderer lays it out with. Pure, so an
//! actor that holds the metrics measures in its own turn, with no mail.

use super::faces::{Faces, Unheld};
use super::layout::{lay_out, spacing};
use super::{Align, Font, Run, Wrap};

/// The box a text is laid out in, in the pixels of the frames it is drawn in, from the first line's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    /// How wide its widest line is, trailing spaces left out, wrapped or not: never the wrap width it was not filled
    /// to.
    pub width: f32,
    /// How tall its lines are: their count times its own font's line height, regular and upright, ascender to
    /// descender and the gap after, which neither its runs' faces nor its fallbacks change.
    pub height: f32,
    /// How many lines it has, of which there is always at least one.
    pub lines: u32,
}

/// Measures `runs` laid out as the renderer lays out a text of them (see [`CreateText`](super::CreateText)): at `size`
/// pixels to the em, each in its face of the text's font `font`, by the metrics `faces` holds, its lines broken as
/// `wrap` says. Alignment sets each line within the box and does not change it, so it is not asked for. A text's
/// outline does not change the box either: a rim draws up to its width outside it.
///
/// To draw a text in exactly the measured box, measure it with the wrap width it is offered, make it with
/// `Wrap::At { width: measured.width }`, and align it as it is to be drawn, within that width. Every line fits the
/// measured width, so its lines break at the same places they were measured at. A word wider than the offered width
/// is left whole and measured wider than the offer, and wrapping at that may set together lines the offer broke apart:
/// such a text does not fit what it was offered.
///
/// # Errors
///
/// [`Unheld`], naming the first face, the text's own or a run's, whose metrics `faces` does not hold.
pub fn measure<F: Faces>(faces: &F, font: Font, size: f32, runs: &[Run], wrap: Wrap) -> Result<Measured, Unheld> {
    let laid = lay_out(faces, font, size, runs, (wrap, Align::Left))?;
    let (_, line_height) = spacing(faces, font, size)?;
    // A text's lines are at most some tens of thousands, which an f32 holds exactly.
    #[allow(clippy::cast_precision_loss)]
    let height = line_height * laid.lines as f32;

    Ok(Measured { width: laid.width, height, lines: laid.lines })
}
