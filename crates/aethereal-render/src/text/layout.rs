//! Laying a text out (ADR-0052): each run shaped in its face, its text's font or the one it names in its weight and
//! slant, each character a face lacks looked for in that face's fallbacks in turn and drawn as the face's missing
//! glyph when none has it, its lines broken at `\n` and, when it wraps, at spaces, and each line set as it is aligned.
//! Two neighbours are kerned only when one face set both. Lines are spaced by the text's own font, regular and
//! upright, whatever faces its runs are set in. Positions are in the pixels of the frame it is drawn in, from the first
//! line's top left, `y` down. It reads only the faces' metrics, so the render root lays a text out to draw it and an
//! actor lays it out to measure it with the one function.

use super::faces::{Face, Faces, Unheld};
use super::measure::Measured;
use super::{Align, Colour, Font, Run, Wrap};
use crate::font::shape::selects_variation;
use crate::font::{GlyphId, Metrics};
use aethereal_math::Vec2;
use core::iter;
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

/// The ellipsis glyph resolved in a text's regular face at its em size, cached once during [`shape`].
#[derive(Debug, Clone, Copy)]
pub(super) struct EllipsisGlyph {
    pub(super) face: Face,
    pub(super) font: Which,
    pub(super) glyph: GlyphId,
    pub(super) advance: f32,
}

/// A single-line truncation result shared by [`Shaped::measure`], [`Shaped::lay_out`], and [`carets`](super::carets).
#[derive(Debug, Clone)]
pub(super) enum TruncatedLine {
    /// Fits whole on one line without inserting an ellipsis.
    Whole { glyphs: Range<usize>, offset: f32, width: f32 },
    /// Truncated to fit within the offered width, optionally placing `…` between `prefix` and `suffix`.
    Ellipsized {
        prefix: Range<usize>,
        prefix_offset: f32,
        prefix_width: f32,
        suffix: Range<usize>,
        suffix_offset: f32,
        show_ellipsis: bool,
        width: f32,
    },
}

/// A text's runs shaped glyph by glyph, independent of wrap width, alignment, and run colour (ADR-0052).
///
/// Shaping runs once per `(font, size, text/face)` change and can then be measured or laid out at any [`Wrap`] and
/// [`Align`] without repeating font `cmap` or kerning lookups, and without allocating [`LaidGlyph`] during
/// measurement.
#[derive(Debug, Clone)]
pub struct Shaped {
    pub(super) sets: Vec<Set>,
    pub(super) lines: Vec<Range<usize>>,
    pub(super) starts: Vec<f32>,
    pub(super) missing: Vec<char>,
    pub(super) ascender: f32,
    pub(super) line_height: f32,
    pub(super) ellipsis: EllipsisGlyph,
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

/// Shapes `runs` at `size` pixels to the em, each in its face of the text's font `font`, with the metrics `faces`
/// holds, producing a reusable [`Shaped`] independent of wrap width, alignment, and run colours.
///
/// # Errors
///
/// [`Unheld`], naming the first face, the text's own or a run's, whose metrics `faces` does not hold.
pub fn shape<F: Faces>(faces: &F, font: Font, size: f32, runs: &[Run]) -> Result<Shaped, Unheld> {
    setting(faces, font, size, runs)
}

impl Default for Shaped {
    fn default() -> Self {
        Self {
            sets: Vec::new(),
            lines: iter::once(0..0).collect(),
            starts: Vec::new(),
            missing: Vec::new(),
            ascender: 0.0,
            line_height: 0.0,
            ellipsis: EllipsisGlyph {
                face: Face::regular(Font::Sans),
                font: Which::Own,
                glyph: GlyphId::MISSING,
                advance: 0.0,
            },
        }
    }
}

impl Shaped {
    /// Measures the box this shaped text occupies under `wrap` without allocating any [`LaidGlyph`]s or repeating
    /// font/kerning lookups.
    #[must_use]
    pub fn measure(&self, wrap: Wrap) -> Measured {
        match wrap {
            Wrap::Ellipsis { width } | Wrap::MiddleEllipsis { width } => {
                let middle = matches!(wrap, Wrap::MiddleEllipsis { .. });
                let truncated = self.truncate_line(width, middle);
                let line_width = match truncated {
                    TruncatedLine::Whole { width, .. } | TruncatedLine::Ellipsized { width, .. } => width,
                };
                Measured { width: line_width, height: self.line_height, lines: 1 }
            }
            Wrap::None => {
                let mut widest = 0.0_f32;
                for line in &self.lines {
                    let offset = self.starts.get(line.start).copied().unwrap_or(0.0);
                    let width = line_visual_width(&self.starts, &self.sets, line.clone(), offset);
                    widest = widest.max(width);
                }
                let lines = u32::try_from(self.lines.len()).unwrap_or(u32::MAX);
                #[allow(clippy::cast_precision_loss)]
                let height = self.line_height * lines as f32;
                Measured { width: widest, height, lines }
            }
            Wrap::At { .. } | Wrap::BreakWord { .. } => {
                let mut widest = 0.0_f32;
                let mut line_count = 0_usize;
                for line in &self.lines {
                    for piece in broken(&self.starts, &self.sets, line.clone(), wrap) {
                        widest = widest.max(piece.width);
                        line_count += 1;
                    }
                }
                let lines = u32::try_from(line_count).unwrap_or(u32::MAX);
                #[allow(clippy::cast_precision_loss)]
                let height = self.line_height * lines as f32;
                Measured { width: widest, height, lines }
            }
        }
    }

    /// Lays out positioned [`LaidGlyph`]s from this pre-shaped text using `runs`' colours under `wrap` and `align`.
    #[must_use]
    pub fn lay_out(&self, runs: &[Run], wrap: Wrap, align: Align) -> Laid {
        match wrap {
            Wrap::Ellipsis { width } | Wrap::MiddleEllipsis { width } => {
                let middle = matches!(wrap, Wrap::MiddleEllipsis { .. });
                let truncated = self.truncate_line(width, middle);
                self.lay_out_truncated(runs, truncated, width, align)
            }
            Wrap::None | Wrap::At { .. } | Wrap::BreakWord { .. } => {
                let broken: Vec<Broken> =
                    self.lines.iter().flat_map(|line| broken(&self.starts, &self.sets, line.clone(), wrap)).collect();

                let widest = broken.iter().map(|line| line.width).fold(0.0, f32::max);
                let within = wrap.width().unwrap_or(widest);

                let mut glyphs = Vec::with_capacity(self.sets.len());
                for (line, at) in broken.iter().zip(0_u16..) {
                    let shift = align_shift(align, within, line.width);
                    let baseline = f32::from(at).mul_add(self.line_height, self.ascender);
                    for index in line.glyphs.clone() {
                        let drawn = &self.sets[index];
                        if drawn.character.is_whitespace() {
                            continue;
                        }
                        let origin = Vec2::new(shift + self.starts[index] - line.offset, baseline);
                        let colour = runs.get(drawn.run).map_or(Colour::WHITE, |run| run.colour);
                        glyphs.push(LaidGlyph {
                            face: drawn.face,
                            font: drawn.font,
                            glyph: drawn.glyph,
                            origin,
                            colour,
                        });
                    }
                }
                let lines = u32::try_from(broken.len()).unwrap_or(u32::MAX);

                Laid { glyphs, missing: self.missing.clone(), lines, width: widest }
            }
        }
    }

    /// Computes single-line truncation ranges and widths for [`Wrap::Ellipsis`] or [`Wrap::MiddleEllipsis`].
    pub(super) fn truncate_line(&self, max_width: f32, middle: bool) -> TruncatedLine {
        let line = self.lines.first().cloned().unwrap_or(0..0);
        let offset = self.starts.get(line.start).copied().unwrap_or(0.0);
        let full_width = line_visual_width(&self.starts, &self.sets, line.clone(), offset);
        let multi_line = self.lines.len() > 1;
        if !multi_line && full_width <= max_width {
            return TruncatedLine::Whole { glyphs: line, offset, width: full_width };
        }
        let ellipsis_advance = self.ellipsis.advance;
        if max_width < ellipsis_advance {
            return TruncatedLine::Ellipsized {
                prefix: line.start..line.start,
                prefix_offset: offset,
                prefix_width: 0.0,
                suffix: line.end..line.end,
                suffix_offset: offset,
                show_ellipsis: false,
                width: 0.0,
            };
        }
        let budget = (max_width - ellipsis_advance).max(0.0);
        if !middle || multi_line {
            let cut = fit_prefix_end(&self.starts, &self.sets, line.clone(), offset, budget);
            let trimmed_end = trim_trailing_ws(&self.sets, line.start..cut);
            let prefix = line.start..trimmed_end;
            let prefix_width = line_visual_width(&self.starts, &self.sets, prefix.clone(), offset);
            return TruncatedLine::Ellipsized {
                prefix,
                prefix_offset: offset,
                prefix_width,
                suffix: line.end..line.end,
                suffix_offset: offset,
                show_ellipsis: true,
                width: prefix_width + ellipsis_advance,
            };
        }

        // Middle ellipsis: split budget across prefix and suffix, giving unused slack from either side to the other.
        let half = budget * 0.5;
        let p_end_initial = fit_prefix_end(&self.starts, &self.sets, line.clone(), offset, half);
        let p_trimmed_initial = trim_trailing_ws(&self.sets, line.start..p_end_initial);
        let p_width_initial = line_visual_width(&self.starts, &self.sets, line.start..p_trimmed_initial, offset);

        let suffix_budget = (budget - p_width_initial).max(0.0);
        let s_start = fit_suffix_start(&self.starts, &self.sets, p_end_initial..line.end, suffix_budget);
        let s_trimmed = trim_leading_ws(&self.sets, s_start..line.end);
        let s_offset = self.starts.get(s_trimmed).copied().unwrap_or(offset);
        let s_width = line_visual_width(&self.starts, &self.sets, s_trimmed..line.end, s_offset);

        // If suffix left spare pixels, let prefix use them up to `s_trimmed`.
        let final_prefix_budget = (budget - s_width).max(0.0);
        let p_end = fit_prefix_end(&self.starts, &self.sets, line.start..s_trimmed, offset, final_prefix_budget);
        let p_trimmed = trim_trailing_ws(&self.sets, line.start..p_end);
        let p_width = line_visual_width(&self.starts, &self.sets, line.start..p_trimmed, offset);

        TruncatedLine::Ellipsized {
            prefix: line.start..p_trimmed,
            prefix_offset: offset,
            prefix_width: p_width,
            suffix: s_trimmed..line.end,
            suffix_offset: s_offset,
            show_ellipsis: true,
            width: p_width + ellipsis_advance + s_width,
        }
    }

    fn lay_out_truncated(&self, runs: &[Run], truncated: TruncatedLine, max_width: f32, align: Align) -> Laid {
        let baseline = self.ascender;
        match truncated {
            TruncatedLine::Whole { glyphs: range, offset, width } => {
                let shift = align_shift(align, max_width, width);
                let mut glyphs = Vec::with_capacity(range.len());
                for index in range {
                    let drawn = &self.sets[index];
                    if drawn.character.is_whitespace() {
                        continue;
                    }
                    let origin = Vec2::new(shift + self.starts[index] - offset, baseline);
                    let colour = runs.get(drawn.run).map_or(Colour::WHITE, |run| run.colour);
                    glyphs.push(LaidGlyph { face: drawn.face, font: drawn.font, glyph: drawn.glyph, origin, colour });
                }
                Laid { glyphs, missing: self.missing.clone(), lines: 1, width }
            }
            TruncatedLine::Ellipsized {
                prefix,
                prefix_offset,
                prefix_width,
                suffix,
                suffix_offset,
                show_ellipsis,
                width,
            } => {
                let shift = align_shift(align, max_width, width);
                let mut glyphs = Vec::with_capacity(prefix.len() + suffix.len() + usize::from(show_ellipsis));
                let mut last_colour = runs.first().map_or(Colour::WHITE, |run| run.colour);
                for index in prefix {
                    let drawn = &self.sets[index];
                    let colour = runs.get(drawn.run).map_or(Colour::WHITE, |run| run.colour);
                    last_colour = colour;
                    if drawn.character.is_whitespace() {
                        continue;
                    }
                    let origin = Vec2::new(shift + self.starts[index] - prefix_offset, baseline);
                    glyphs.push(LaidGlyph { face: drawn.face, font: drawn.font, glyph: drawn.glyph, origin, colour });
                }
                if show_ellipsis {
                    let ellipsis_colour = suffix
                        .start
                        .checked_sub(0)
                        .filter(|_| glyphs.is_empty() && !suffix.is_empty())
                        .and_then(|start| self.sets.get(start))
                        .and_then(|drawn| runs.get(drawn.run))
                        .map_or(last_colour, |run| run.colour);
                    glyphs.push(LaidGlyph {
                        face: self.ellipsis.face,
                        font: self.ellipsis.font,
                        glyph: self.ellipsis.glyph,
                        origin: Vec2::new(shift + prefix_width, baseline),
                        colour: ellipsis_colour,
                    });
                }
                let suffix_base = shift
                    + prefix_width
                    + if show_ellipsis {
                        self.ellipsis.advance
                    } else {
                        0.0
                    };
                for index in suffix {
                    let drawn = &self.sets[index];
                    if drawn.character.is_whitespace() {
                        continue;
                    }
                    let origin = Vec2::new(suffix_base + self.starts[index] - suffix_offset, baseline);
                    let colour = runs.get(drawn.run).map_or(Colour::WHITE, |run| run.colour);
                    glyphs.push(LaidGlyph { face: drawn.face, font: drawn.font, glyph: drawn.glyph, origin, colour });
                }
                Laid { glyphs, missing: self.missing.clone(), lines: 1, width }
            }
        }
    }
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
    Ok(shape(faces, font, size, runs)?.lay_out(runs, wrap, align))
}

const fn align_shift(align: Align, within: f32, line_width: f32) -> f32 {
    match align {
        Align::Left => 0.0,
        Align::Centre => (within - line_width) / 2.0,
        Align::Right => within - line_width,
    }
}

fn line_visual_width(starts: &[f32], sets: &[Set], range: Range<usize>, offset: f32) -> f32 {
    range
        .filter(|index| !sets[*index].character.is_whitespace())
        .map(|index| starts[index] + sets[index].advance - offset)
        .fold(0.0, f32::max)
}

fn fit_prefix_end(starts: &[f32], sets: &[Set], range: Range<usize>, offset: f32, budget: f32) -> usize {
    let mut end = range.start;
    for index in range {
        let right = starts[index] + sets[index].advance - offset;
        if !sets[index].character.is_whitespace() && right > budget {
            break;
        }
        end = index + 1;
    }
    end
}

fn fit_suffix_start(starts: &[f32], sets: &[Set], range: Range<usize>, budget: f32) -> usize {
    if range.is_empty() {
        return range.end;
    }
    let line_end_x = sets[range.end - 1].advance + starts[range.end - 1];
    let mut start = range.end;
    for index in range.rev() {
        let span = line_end_x - starts[index];
        if !sets[index].character.is_whitespace() && span > budget {
            break;
        }
        start = index;
    }
    start
}

fn trim_trailing_ws(sets: &[Set], range: Range<usize>) -> usize {
    let mut end = range.end;
    while end > range.start && sets[end - 1].character.is_whitespace() {
        end -= 1;
    }
    end
}

fn trim_leading_ws(sets: &[Set], range: Range<usize>) -> usize {
    let mut start = range.start;
    while start < range.end && sets[start].character.is_whitespace() {
        start += 1;
    }
    start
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
pub(super) fn setting<F: Faces>(faces: &F, font: Font, size: f32, runs: &[Run]) -> Result<Shaped, Unheld> {
    let (ascender, line_height) = spacing(faces, font, size)?;
    // A character is at least a byte, so the runs' bytes bound the glyphs set: each list is allocated once.
    let bytes = runs.iter().map(|run| run.text.len()).sum();
    let mut sets: Vec<Set> = Vec::with_capacity(bytes);
    let mut moves: Vec<f32> = Vec::with_capacity(bytes);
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

    let ellipsis = resolve_ellipsis(faces, font, size)?;

    Ok(Shaped { sets, lines, starts, missing, ascender, line_height, ellipsis })
}

/// Resolves the horizontal ellipsis glyph (`…`, U+2026) in `font`'s regular face or its fallbacks, falling back to `.`
/// or the missing glyph for minimal test fonts that omit U+2026.
fn resolve_ellipsis<F: Faces>(faces: &F, font: Font, size: f32) -> Result<EllipsisGlyph, Unheld> {
    let face = Face::regular(font);
    let (own, fallbacks) = faces.metrics(face).ok_or(Unheld(face))?;
    let try_char = |ch: char| -> Option<(Which, GlyphId, f32)> {
        if let Some(glyph) = own.glyph(ch) {
            let units = own.advance(glyph).unwrap_or(0);
            return Some((Which::Own, glyph, f32::from(units) * own.pixels_per_unit(size)));
        }
        fallbacks.iter().map(AsRef::as_ref).enumerate().find_map(|(at, fallback)| {
            let glyph = fallback.glyph(ch)?;
            let units = fallback.advance(glyph).unwrap_or(0);
            Some((Which::Fallback(at), glyph, f32::from(units) * fallback.pixels_per_unit(size)))
        })
    };
    let (which, glyph, advance) = try_char('\u{2026}').or_else(|| try_char('.')).unwrap_or_else(|| {
        let units = own.advance(GlyphId::MISSING).unwrap_or(0);
        (Which::Own, GlyphId::MISSING, f32::from(units) * own.pixels_per_unit(size))
    });
    Ok(EllipsisGlyph { face, font: which, glyph, advance })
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
