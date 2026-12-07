//! Laying a text out (ADR-0052): each run shaped in its face, its text's font or the one it names in its weight and
//! slant, each character a face lacks looked for in that face's fallbacks in turn and drawn as the face's missing
//! glyph when none has it, its lines broken at `\n` and, when it wraps, at spaces, and each line set as it is aligned.
//! Two neighbours are kerned only when one face set both. Lines are spaced by the text's own font, regular and
//! upright, whatever faces its runs are set in. Positions are in the pixels of the frame it is drawn in, from the first
//! line's top left, `y` down. It reads only the faces' metrics, so the render root lays a text out to draw it and an
//! actor lays it out to measure it with the one function.

use super::faces::{Face, Faces, Unheld};
use super::{Align, Colour, Font, Run, Wrap};
use crate::font::shape::selects_variation;
use crate::font::{GlyphId, Metrics};
use aethereal_math::Vec2;
use core::ops::Range;

/// A text laid out: each glyph it draws, where, and in what colour, the characters no font had, and how many lines it
/// has and how wide the widest is. The default lays out nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Laid {
    pub glyphs: Vec<LaidGlyph>,
    /// Each character no font had, once, in the order first met: each is drawn as its face's missing glyph.
    pub missing: Vec<char>,
    /// How many lines it has, of which there is always at least one.
    pub lines: u32,
    /// How wide its widest line is, trailing spaces left out, wrapped or not: its lines are set within the wrap width
    /// when it wraps, which may be wider.
    pub width: f32,
}

/// One glyph of a laid text: the face its run is set in, which of that face's fonts draws it, which glyph of that
/// font, its origin on its baseline, and its run's colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LaidGlyph {
    pub face: Face,
    pub font: Which,
    pub glyph: GlyphId,
    pub origin: Vec2,
    pub colour: Colour,
}

/// Which of a face's fonts draws a glyph: the face's own, or the fallback at an index of its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Which {
    Own,
    Fallback(usize),
}

/// One glyph as it is set: the face of its run, the font and glyph that draw it, how far it moves the pen in pixels
/// unkerned, the character it draws, where that is in the text, in bytes, and which run it is of.
#[derive(Debug, Clone, Copy)]
pub(super) struct Set {
    face: Face,
    font: Which,
    glyph: GlyphId,
    pub(super) advance: f32,
    character: char,
    pub(super) source: usize,
    run: usize,
}

/// A text's runs set glyph by glyph: each glyph, the glyphs of each hard line, where each glyph's pen is along its
/// hard line, kerned, each character no font had, and how its lines are spaced, in pixels.
pub(super) struct Setting {
    pub(super) sets: Vec<Set>,
    pub(super) lines: Vec<Range<usize>>,
    pub(super) starts: Vec<f32>,
    pub(super) missing: Vec<char>,
    pub(super) ascender: f32,
    pub(super) line_height: f32,
}

/// What a line's next glyph is set after: the start of the line, or a glyph, in a face's own font or not, at a place
/// among the set glyphs, which its kerning against the next moves.
#[derive(Debug, Clone, Copy)]
enum After {
    LineStart,
    Glyph { at: usize, face: Face, kerns: Kerns },
}

/// Whether a set glyph kerns against its neighbour: a glyph of its face's own font, which kerns, its advance in that
/// font's units, or one of a fallback, which does not.
#[derive(Debug, Clone, Copy)]
enum Kerns {
    Own { units: u16 },
    Not,
}

/// Where a wrapped line may break: after the last space met on it, or nowhere yet.
#[derive(Debug, Clone, Copy)]
enum Break {
    Unseen,
    After(usize),
}

/// A line as it is drawn: which of the set glyphs are on it, how far along its hard line it starts, and how wide its
/// glyphs are, trailing spaces left out.
#[derive(Debug, Clone)]
pub(super) struct Broken {
    pub(super) glyphs: Range<usize>,
    pub(super) offset: f32,
    pub(super) width: f32,
}

/// Lays `runs` out at `size` pixels to the em, each in its face of the text's font `font` (see [`Run::face`]), with
/// the metrics `faces` holds, its lines broken as `wrap` says and set as `align` says.
///
/// # Errors
///
/// [`Unheld`], naming the first face, the text's own or a run's, whose metrics `faces` does not hold.
pub fn lay_out<F: Faces>(
    faces: &F,
    font: Font,
    size: f32,
    runs: &[Run],
    (wrap, align): (Wrap, Align),
) -> Result<Laid, Unheld> {
    let Setting { sets, lines, starts, missing, ascender, line_height } = setting(faces, font, size, runs)?;
    let broken: Vec<Broken> = lines.iter().flat_map(|line| broken(&starts, &sets, line.clone(), wrap)).collect();

    let widest = broken.iter().map(|line| line.width).fold(0.0, f32::max);
    let within = match wrap {
        Wrap::None => widest,
        Wrap::At { width } | Wrap::BreakWord { width } => width,
    };

    let mut glyphs = Vec::with_capacity(sets.len());
    for (line, at) in broken.iter().zip(0_u16..) {
        let shift = match align {
            Align::Left => 0.0,
            Align::Centre => (within - line.width) / 2.0,
            Align::Right => within - line.width,
        };
        let baseline = f32::from(at).mul_add(line_height, ascender);
        for index in line.glyphs.clone() {
            let drawn = &sets[index];
            if drawn.character.is_whitespace() {
                continue;
            }
            let origin = Vec2::new(shift + starts[index] - line.offset, baseline);
            let colour = runs.get(drawn.run).map_or(Colour::WHITE, |run| run.colour);
            glyphs.push(LaidGlyph { face: drawn.face, font: drawn.font, glyph: drawn.glyph, origin, colour });
        }
    }
    let lines = u32::try_from(broken.len()).unwrap_or(u32::MAX);

    Ok(Laid { glyphs, missing, lines, width: widest })
}

/// How tall each line of a text in `font` at `size` pixels to the em is, and how far its first baseline is below its
/// top, in pixels: by `font`, regular and upright, as `faces` holds its metrics.
///
/// # Errors
///
/// [`Unheld`] when `faces` does not hold that face's metrics.
pub(super) fn spacing<F: Faces>(faces: &F, font: Font, size: f32) -> Result<(f32, f32), Unheld> {
    let face = Face::regular(font);
    let (own, _) = faces.metrics(face).ok_or(Unheld(face))?;
    let scale = own.pixels_per_unit(size);
    let lines = own.line_metrics();
    // A line's height is some thousands of font units, which an f32 holds exactly.
    #[allow(clippy::cast_precision_loss)]
    let line_height = lines.line_height() as f32 * scale;

    Ok((f32::from(lines.ascender) * scale, line_height))
}

/// `runs` set glyph by glyph at `size` pixels to the em, each in its face of the text's font `font`, as [`set`] says,
/// `\n` breaking a line, and other control characters and variation selectors not drawn.
///
/// # Errors
///
/// [`Unheld`], naming the first face whose metrics `faces` does not hold.
pub(super) fn setting<F: Faces>(faces: &F, font: Font, size: f32, runs: &[Run]) -> Result<Setting, Unheld> {
    let (ascender, line_height) = spacing(faces, font, size)?;
    let mut sets: Vec<Set> = Vec::new();
    let mut moves: Vec<f32> = Vec::new();
    let mut lines = Vec::new();
    let mut missing = Vec::new();
    let mut line_start = 0;
    let mut after = After::LineStart;
    let mut source = 0;

    for (run, at) in runs.iter().zip(0..) {
        let face = run.face(font);
        let (own, fallbacks) = faces.metrics(face).ok_or(Unheld(face))?;
        let scale = own.pixels_per_unit(size);
        for (offset, character) in run.text.char_indices() {
            if character == '\n' {
                lines.push(line_start..sets.len());
                line_start = sets.len();
                after = After::LineStart;
                continue;
            }
            let control = character.is_control();
            let selector = selects_variation(character);
            let unseen = control || selector;
            if unseen {
                continue;
            }

            let (font, glyph, units, scaled) = set(own, fallbacks, character, size, &mut missing);
            let kerns = match font {
                Which::Own => Kerns::Own { units },
                Which::Fallback(_) => Kerns::Not,
            };
            // Two neighbours are kerned only when one face's own font set both: no font kerns against another's glyph.
            if let After::Glyph { at: left, face: left_face, kerns: Kerns::Own { units: left_units } } = after
                && let Kerns::Own { .. } = kerns
                && left_face == face
            {
                let kerned = i32::from(left_units) + own.kerning(sets[left].glyph, glyph);
                // A pen is exact to the font unit for lines up to 2^24 units, far longer than any drawn.
                #[allow(clippy::cast_precision_loss)]
                let step = kerned as f32 * scale;
                moves[left] = step;
            }
            after = After::Glyph { at: sets.len(), face, kerns };
            sets.push(Set { face, font, glyph, advance: scaled, character, source: source + offset, run: at });
            moves.push(scaled);
        }
        source += run.text.len();
    }
    lines.push(line_start..sets.len());
    let starts = pens(&lines, &moves);

    Ok(Setting { sets, lines, starts, missing, ascender, line_height })
}

/// How `character` is set in the face whose own metrics are `own`: in `own` when it has the character; else in the
/// first of `fallbacks` that has it; else as `own`'s missing glyph, noted in `missing` the first time. Answers the
/// font, the glyph, and its advance, in that font's units and in pixels at `size`.
fn set<M: AsRef<Metrics>>(
    own: &Metrics,
    fallbacks: &[M],
    character: char,
    size: f32,
    missing: &mut Vec<char>,
) -> (Which, GlyphId, u16, f32) {
    let advance = |font: &Metrics, glyph: GlyphId| {
        let units = font.advance(glyph).unwrap_or(0);
        (units, f32::from(units) * font.pixels_per_unit(size))
    };
    if let Some(glyph) = own.glyph(character) {
        let (units, pixels) = advance(own, glyph);
        return (Which::Own, glyph, units, pixels);
    }
    let fallen = fallbacks.iter().map(AsRef::as_ref).enumerate().find_map(|(at, font)| {
        let glyph = font.glyph(character)?;
        let (units, pixels) = advance(font, glyph);
        Some((Which::Fallback(at), glyph, units, pixels))
    });
    if let Some(fallen) = fallen {
        return fallen;
    }
    if !missing.contains(&character) {
        missing.push(character);
    }
    let (units, pixels) = advance(own, GlyphId::MISSING);

    (Which::Own, GlyphId::MISSING, units, pixels)
}

/// Where each glyph's pen is along its hard line, in pixels, each of `lines` from zero, each glyph moving it by its
/// move in `moves`: its advance, kerned against the next where one face set both.
fn pens(lines: &[Range<usize>], moves: &[f32]) -> Vec<f32> {
    let mut starts = vec![0.0; moves.len()];
    for line in lines {
        let mut pen = 0.0;
        for index in line.clone() {
            starts[index] = pen;
            pen += moves[index];
        }
    }

    starts
}

/// The lines the hard line of the set glyphs `glyphs` is drawn as: itself, or, when it wraps at `wrap`, broken after
/// the last space before each glyph that would end past the width. Under [`Wrap::At`], a word wider than the width is
/// left whole; under [`Wrap::BreakWord`], an overflowing word with no preceding space is broken before the glyph that
/// would exceed `width`, always keeping at least one glyph per line.
pub(super) fn broken(starts: &[f32], sets: &[Set], glyphs: Range<usize>, wrap: Wrap) -> Vec<Broken> {
    let mut lines = Vec::new();
    let mut first = glyphs.start;
    if let Wrap::At { width } | Wrap::BreakWord { width } = wrap {
        let break_word = matches!(wrap, Wrap::BreakWord { .. });
        let mut after = Break::Unseen;
        for index in glyphs.clone() {
            if sets[index].character == ' ' {
                after = Break::After(index);
                continue;
            }
            let right = starts[index] + sets[index].advance - starts.get(first).copied().unwrap_or(0.0);
            if right <= width {
                continue;
            }
            if let Break::After(space) = after {
                lines.push(first..space + 1);
                first = space + 1;
                after = Break::Unseen;
                let still_over =
                    break_word && index > first && starts[index] + sets[index].advance - starts[first] > width;
                if still_over {
                    lines.push(first..index);
                    first = index;
                }
            } else if break_word && index > first {
                lines.push(first..index);
                first = index;
            }
        }
    }
    lines.push(first..glyphs.end);

    lines
        .into_iter()
        .map(|line| {
            let offset = starts.get(line.start).copied().unwrap_or(0.0);
            let width = line
                .clone()
                .filter(|index| !sets[*index].character.is_whitespace())
                .map(|index| starts[index] + sets[index].advance - offset)
                .fold(0.0, f32::max);
            Broken { glyphs: line, offset, width }
        })
        .collect()
}
