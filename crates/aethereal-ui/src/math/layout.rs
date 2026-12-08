//! Two-dimensional TeX box layout over `aethereal-ui`'s font measurement and draw primitives, every glyph set in
//! `Font::Math`, whose one face draws each letter style as characters of its own.
//!
//! Each [`MathNode`] lays out into a [`MathBox`] carrying its exact width, ascent above the baseline, descent below
//! the baseline, and positioned text/rule draw operations relative to `(0, 0)` at the top-left of the box.

use super::ast::{AccentKind, AtomStyle, Delimiter, FracStyle, MathNode, MatrixKind};
use super::symbols::{delimiter_str, matrix_delimiters};
use crate::fonts::Measuring;
use crate::widget::{Draws, Quad, Sample, TextDraw};
use aethereal_data::Str;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Wrap};

/// Scale factor for superscripts, subscripts, and inline fraction terms.
const SCRIPT_SCALE: f32 = 0.72;
/// Scale factor for display fraction numerator and denominator.
const DISPLAY_FRAC_SCALE: f32 = 0.88;
/// Scale factor for display-mode big operators (`∑`, `∏`, `∫`).
const BIG_OP_SCALE: f32 = 1.45;
/// Minimum font size in physical pixels so deeply nested scripts stay legible.
const MIN_FONT_PIXELS: f32 = 8.0;
/// The share of a line of `Font::Math` above its baseline: Libertinus Math's ascender, 894 units, over its line,
/// 894 above and 246 below.
const ASCENT_SHARE: f32 = 894.0 / 1140.0;

/// One laid-out drawing operation inside a [`MathBox`], positioned relative to the box's top-left `(0, 0)`.
#[derive(Debug, Clone, PartialEq)]
pub enum MathOp {
    Text { at: Vec2, size: f32, text: Str },
    Rule { rect: Rect2 },
}

/// Measured and positioned 2D math box.
#[derive(Debug, Clone, PartialEq)]
pub struct MathBox {
    pub width: f32,
    /// Height above the baseline, in physical pixels.
    pub ascent: f32,
    /// Depth below the baseline, in physical pixels.
    pub descent: f32,
    pub ops: Vec<MathOp>,
}

impl MathBox {
    /// Total box height (`ascent + descent`).
    #[must_use]
    pub fn height(&self) -> f32 {
        self.ascent + self.descent
    }

    fn shift(&mut self, dx: f32, dy: f32) {
        for op in &mut self.ops {
            match op {
                MathOp::Text { at, .. } => {
                    at.x += dx;
                    at.y += dy;
                }
                MathOp::Rule { rect } => {
                    rect.min.x += dx;
                    rect.min.y += dy;
                    rect.max.x += dx;
                    rect.max.y += dy;
                }
            }
        }
    }

    /// Emits every laid-out text run, in `Font::Math`, and geometric rule into `draws`, anchored at `origin` and
    /// clipped to `clip`.
    pub fn paint(&self, origin: Vec2, clip: Rect2, colour: Colour, draws: &mut Draws<'_, '_>) {
        for op in &self.ops {
            match op {
                MathOp::Text { at, size, text } => {
                    let run = Run::new(text.clone(), colour);
                    draws.text(TextDraw {
                        at: origin + *at,
                        clip,
                        font: Font::Math,
                        size: *size,
                        wrap: Wrap::None,
                        align: Align::Left,
                        outline: Outline::None,
                        runs: vec![run],
                    });
                }
                MathOp::Rule { rect } => {
                    let placed = Rect2 { min: origin + rect.min, max: origin + rect.max };
                    let cut = placed.intersection(clip);
                    if cut.width() > 0.0 && cut.height() > 0.0 {
                        draws.quad(Quad {
                            rect: placed,
                            clip,
                            colour,
                            border_width: 0.0,
                            border_colour: Colour::CLEAR,
                            radius: 0.0,
                            sample: Sample::Solid,
                        });
                    }
                }
            }
        }
    }
}

/// Lays out `node` in `Font::Math` at physical pixel height `size` (display or inline style).
#[must_use]
pub fn layout(node: &MathNode, size: f32, display: bool, measuring: &mut Measuring<'_>) -> MathBox {
    let size = size.max(MIN_FONT_PIXELS);
    match node {
        MathNode::Row(items) => layout_row(items, size, display, measuring),
        MathNode::Atom { text, style } => layout_atom(text, *style, size, measuring),
        MathNode::Frac { numerator, denominator, ruled, style } => {
            layout_frac(numerator, denominator, (*ruled, *style), size, display, measuring)
        }
        MathNode::Sqrt { index, radicand } => layout_sqrt(index.as_deref(), radicand, size, display, measuring),
        MathNode::Script { base, sub, sup } => {
            layout_script(base, sub.as_deref(), sup.as_deref(), size, display, measuring)
        }
        MathNode::BigOp { symbol, sub, sup } => {
            layout_big_op(symbol, sub.as_deref(), sup.as_deref(), size, display, measuring)
        }
        MathNode::Delimited { left, right, inner } => layout_delimited(*left, *right, inner, size, display, measuring),
        MathNode::Accent { kind, base } => layout_accent(*kind, base, size, display, measuring),
        MathNode::Matrix { kind, rows } => layout_matrix(*kind, rows, size, display, measuring),
        // A negative space, `\!`, is a negative width, so the row sets what follows it that much to the left.
        MathNode::Space(ems) => MathBox {
            width: size * *ems,
            ascent: size * ASCENT_SHARE,
            descent: size * (1.0 - ASCENT_SHARE),
            ops: Vec::new(),
        },
    }
}

fn measure_run(text: &Str, size: f32, measuring: &mut Measuring<'_>) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, size * 1.2);
    }
    let run = Run::new(text.clone(), Colour::WHITE);
    measuring.text(Font::Math, size, &[run], Wrap::None).map_or_else(
        |_| {
            let count = f32::from(u16::try_from(text.chars().count()).unwrap_or(u16::MAX));
            (size * 0.55 * count, size * 1.2)
        },
        |measured| (measured.width, measured.height.max(size)),
    )
}

fn layout_atom(text: &Str, style: AtomStyle, size: f32, measuring: &mut Measuring<'_>) -> MathBox {
    let (lead, trail) = match style {
        AtomStyle::Variable => (0.0, size * 0.04),
        AtomStyle::Number | AtomStyle::Text | AtomStyle::Unrecognised => (0.0, 0.0),
        AtomStyle::Operator => (size * 0.22, size * 0.22),
        AtomStyle::Punctuation => (0.0, size * 0.18),
    };
    let (w, h) = measure_run(text, size, measuring);
    let ascent = h * ASCENT_SHARE;
    let descent = h - ascent;
    let ops = if text.is_empty() {
        Vec::new()
    } else {
        vec![MathOp::Text { at: Vec2::new(lead, 0.0), size, text: text.clone() }]
    };

    MathBox { width: lead + w + trail, ascent, descent, ops }
}

fn layout_row(items: &[MathNode], size: f32, display: bool, measuring: &mut Measuring<'_>) -> MathBox {
    if items.is_empty() {
        return MathBox {
            width: 0.0,
            ascent: size * ASCENT_SHARE,
            descent: size * (1.0 - ASCENT_SHARE),
            ops: Vec::new(),
        };
    }
    let mut children: Vec<MathBox> = items.iter().map(|item| layout(item, size, display, measuring)).collect();
    let ascent = children.iter().map(|b| b.ascent).fold(0.0_f32, f32::max);
    let descent = children.iter().map(|b| b.descent).fold(0.0_f32, f32::max);
    let mut x = 0.0_f32;
    let mut ops = Vec::new();
    for child in &mut children {
        let dy = ascent - child.ascent;
        child.shift(x, dy);
        x += child.width;
        ops.append(&mut child.ops);
    }

    MathBox { width: x.max(0.0), ascent, descent, ops }
}

fn layout_frac(
    numerator: &MathNode,
    denominator: &MathNode,
    (ruled, style): (bool, FracStyle),
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    // Each term's scale, and whether its own fractions are display-sized: a continued fraction keeps both at every
    // level, so the fractions nested in its denominator stand as large as it does.
    let (scale, terms_display) = match (style, display) {
        (FracStyle::Continued, _) => (1.0, true),
        (FracStyle::Display, _) | (FracStyle::Auto, true) => (DISPLAY_FRAC_SCALE, false),
        (FracStyle::Text, _) | (FracStyle::Auto, false) => (SCRIPT_SCALE, false),
    };
    let term_size = (size * scale).max(MIN_FONT_PIXELS);
    let mut num = layout(numerator, term_size, terms_display, measuring);
    let mut den = layout(denominator, term_size, terms_display, measuring);
    let pad_x = size * 0.14;
    let bar_h = (size * 0.065).max(1.0);
    let gap = size * 0.14;
    let inner_w = num.width.max(den.width);
    let width = inner_w + pad_x * 2.0;

    let num_x = (inner_w - num.width).mul_add(0.5, pad_x);
    let den_x = (inner_w - den.width).mul_add(0.5, pad_x);
    let bar_y = num.height() + gap;
    let den_y = bar_y + bar_h + gap;

    num.shift(num_x, 0.0);
    den.shift(den_x, den_y);

    let axis_from_baseline = size * 0.28;
    let ascent = bar_y + bar_h * 0.5 + axis_from_baseline;
    let total_h = den_y + den.height();
    let descent = (total_h - ascent).max(0.0);

    let mut ops = num.ops;
    if ruled {
        ops.push(MathOp::Rule {
            rect: Rect2 { min: Vec2::new(pad_x * 0.4, bar_y), max: Vec2::new(width - pad_x * 0.4, bar_y + bar_h) },
        });
    }
    ops.extend(den.ops);

    MathBox { width, ascent, descent, ops }
}

fn layout_script(
    base: &MathNode,
    sub: Option<&MathNode>,
    sup: Option<&MathNode>,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut base_box = layout(base, size, display, measuring);
    let script_size = (size * SCRIPT_SCALE).max(MIN_FONT_PIXELS);
    let mut lower_box = sub.map(|node| layout(node, script_size, false, measuring));
    let mut upper_box = sup.map(|node| layout(node, script_size, false, measuring));

    let gap_x = size * 0.05;
    let script_x = base_box.width + gap_x;
    let upper_shift = base_box.ascent * 0.42;
    let lower_shift = script_size.mul_add(0.25, base_box.descent);

    let sup_top = upper_box.as_ref().map_or(0.0, |b| (base_box.ascent - upper_shift - b.ascent).min(0.0));
    let shift_down = -sup_top;

    let mut ascent = base_box.ascent + shift_down;
    let mut descent = base_box.descent;
    let mut extra_w = 0.0_f32;

    base_box.shift(0.0, shift_down);
    let mut ops = base_box.ops;

    if let Some(mut sup_b) = upper_box.take() {
        let y = (ascent - upper_shift - sup_b.ascent).max(0.0);
        extra_w = extra_w.max(sup_b.width);
        sup_b.shift(script_x, y);
        ops.extend(sup_b.ops);
    }
    if let Some(mut sub_b) = lower_box.take() {
        let y = ascent + lower_shift - sub_b.ascent;
        let bottom = y + sub_b.height();
        descent = descent.max(bottom - ascent);
        extra_w = extra_w.max(sub_b.width);
        sub_b.shift(script_x, y);
        ops.extend(sub_b.ops);
    }
    ascent = ascent.max(size * ASCENT_SHARE);

    MathBox { width: script_x + extra_w, ascent, descent, ops }
}

fn layout_big_op(
    symbol: &Str,
    sub: Option<&MathNode>,
    sup: Option<&MathNode>,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    if !display {
        let base = MathNode::Atom { text: symbol.clone(), style: AtomStyle::Text };
        return layout_script(&base, sub, sup, size, false, measuring);
    }

    let op_size = if symbol.chars().all(|ch| ch.is_ascii_alphabetic() || ch == ' ') {
        size
    } else {
        size * BIG_OP_SCALE
    };
    let mut op_box = layout_atom(symbol, AtomStyle::Text, op_size, measuring);
    let lim_size = (size * SCRIPT_SCALE).max(MIN_FONT_PIXELS);
    let mut upper_box = sup.map(|node| layout(node, lim_size, false, measuring));
    let mut lower_box = sub.map(|node| layout(node, lim_size, false, measuring));

    let width =
        op_box.width.max(upper_box.as_ref().map_or(0.0, |b| b.width)).max(lower_box.as_ref().map_or(0.0, |b| b.width));
    let gap = size * 0.08;
    let pad_right = size * 0.22;

    let mut y = 0.0_f32;
    let mut ops = Vec::new();
    if let Some(mut sup_b) = upper_box.take() {
        sup_b.shift((width - sup_b.width) * 0.5, y);
        y += sup_b.height() + gap;
        ops.extend(sup_b.ops);
    }
    let op_y = y;
    op_box.shift((width - op_box.width) * 0.5, op_y);
    let ascent = op_y + op_box.ascent;
    y += op_box.height();
    ops.extend(op_box.ops);
    if let Some(mut sub_b) = lower_box.take() {
        y += gap;
        sub_b.shift((width - sub_b.width) * 0.5, y);
        y += sub_b.height();
        ops.extend(sub_b.ops);
    }
    let descent = (y - ascent).max(0.0);

    MathBox { width: width + pad_right, ascent, descent, ops }
}

fn layout_sqrt(
    index: Option<&MathNode>,
    radicand: &MathNode,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut body = layout(radicand, size, display, measuring);
    let bar_h = (size * 0.065).max(1.0);
    let top_gap = size * 0.12;
    let rad_size = (body.height() * 0.92).max(size);
    let radical = Str::from_static("\u{221a}");
    let (rad_w, rad_h) = measure_run(&radical, rad_size, measuring);

    let idx_size = (size * 0.58).max(MIN_FONT_PIXELS);
    let mut idx_box = index.map(|node| layout(node, idx_size, false, measuring));
    let idx_offset = idx_box.as_ref().map_or(0.0, |b| rad_w.mul_add(-0.35, b.width).max(0.0));

    let body_x = size.mul_add(0.06, idx_offset + rad_w);
    let body_y = bar_h + top_gap;
    let bar_end = size.mul_add(0.08, body_x + body.width);

    body.shift(body_x, body_y);
    let ascent = body_y + body.ascent;
    let total_h = (body_y + body.height()).max(rad_h);
    let descent = (total_h - ascent).max(0.0);

    let mut ops = Vec::new();
    if let Some(mut idx_b) = idx_box.take() {
        idx_b.shift(0.0, (body.ascent.mul_add(0.15, body_y) - idx_b.height()).max(0.0));
        ops.extend(idx_b.ops);
    }
    ops.push(MathOp::Text { at: Vec2::new(idx_offset, (total_h - rad_h).max(0.0)), size: rad_size, text: radical });
    ops.push(MathOp::Rule {
        rect: Rect2 { min: Vec2::new(rad_w.mul_add(0.78, idx_offset), 0.0), max: Vec2::new(bar_end, bar_h) },
    });
    ops.extend(body.ops);

    MathBox { width: bar_end, ascent, descent, ops }
}

fn layout_delimited(
    left: Delimiter,
    right: Delimiter,
    inner: &MathNode,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let inner_box = layout(inner, size, display, measuring);
    wrap_delimiters(left, right, inner_box, size, measuring)
}

fn wrap_delimiters(
    left: Delimiter,
    right: Delimiter,
    mut inner: MathBox,
    size: f32,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let height = inner.height().max(size);
    let left_box = build_delimiter(left, true, height, inner.ascent, size, measuring);
    let mut right_box = build_delimiter(right, false, height, inner.ascent, size, measuring);
    let pad = size * 0.08;
    let left_w = if left == Delimiter::None {
        0.0
    } else {
        left_box.width + pad
    };
    let right_pad = if right == Delimiter::None {
        0.0
    } else {
        pad
    };

    inner.shift(left_w, 0.0);
    right_box.shift(left_w + inner.width + right_pad, 0.0);

    let width = left_w + inner.width + right_pad + right_box.width;
    let mut ops = left_box.ops;
    ops.extend(inner.ops);
    ops.extend(right_box.ops);

    MathBox { width, ascent: inner.ascent, descent: inner.descent, ops }
}

fn build_delimiter(
    delimiter: Delimiter,
    left: bool,
    height: f32,
    ascent: f32,
    size: f32,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let descent = (height - ascent).max(0.0);
    if delimiter == Delimiter::None {
        return MathBox { width: 0.0, ascent, descent, ops: Vec::new() };
    }
    let stroke = (size * 0.075).max(1.2);
    match delimiter {
        // A bracket is its stem and both caps; a ceiling keeps only the top cap, a floor only the bottom.
        Delimiter::Bracket | Delimiter::Ceil | Delimiter::Floor => {
            let cap = size * 0.28;
            let x = if left {
                0.0
            } else {
                cap - stroke
            };
            let mut ops =
                vec![MathOp::Rule { rect: Rect2 { min: Vec2::new(x, 0.0), max: Vec2::new(x + stroke, height) } }];
            if delimiter != Delimiter::Floor {
                ops.push(MathOp::Rule { rect: Rect2 { min: Vec2::new(0.0, 0.0), max: Vec2::new(cap, stroke) } });
            }
            if delimiter != Delimiter::Ceil {
                ops.push(MathOp::Rule {
                    rect: Rect2 { min: Vec2::new(0.0, height - stroke), max: Vec2::new(cap, height) },
                });
            }
            MathBox { width: cap, ascent, descent, ops }
        }
        Delimiter::Bar => {
            let ops = vec![MathOp::Rule { rect: Rect2 { min: Vec2::new(0.0, 0.0), max: Vec2::new(stroke, height) } }];
            MathBox { width: stroke, ascent, descent, ops }
        }
        Delimiter::DoubleBar => {
            let gap = stroke * 1.4;
            let ops = vec![
                MathOp::Rule { rect: Rect2 { min: Vec2::new(0.0, 0.0), max: Vec2::new(stroke, height) } },
                MathOp::Rule {
                    rect: Rect2 { min: Vec2::new(stroke + gap, 0.0), max: Vec2::new(stroke * 2.0 + gap, height) },
                },
            ];
            MathBox { width: stroke * 2.0 + gap, ascent, descent, ops }
        }
        Delimiter::Paren | Delimiter::Brace | Delimiter::Angle | Delimiter::None => {
            let glyph = Str::from_static(delimiter_str(delimiter, left));
            let scaled = (height * 0.88).clamp(size, size * 3.2);
            let (w, h) = measure_run(&glyph, scaled, measuring);
            let y = (height - h) * 0.5;
            MathBox {
                width: w,
                ascent,
                descent,
                ops: vec![MathOp::Text { at: Vec2::new(0.0, y), size: scaled, text: glyph }],
            }
        }
    }
}

fn layout_accent(
    kind: AccentKind,
    base: &MathNode,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut body = layout(base, size, display, measuring);
    let rule_h = (size * 0.065).max(1.0);
    let gap = size * 0.08;

    match kind {
        AccentKind::Bar | AccentKind::Overline => {
            let dy = rule_h + gap;
            body.shift(0.0, dy);
            let mut ops =
                vec![MathOp::Rule { rect: Rect2 { min: Vec2::new(0.0, 0.0), max: Vec2::new(body.width, rule_h) } }];
            ops.extend(body.ops);
            MathBox { width: body.width, ascent: body.ascent + dy, descent: body.descent, ops }
        }
        AccentKind::Underline => {
            let y = body.height() + gap;
            let mut ops = body.ops;
            ops.push(MathOp::Rule { rect: Rect2 { min: Vec2::new(0.0, y), max: Vec2::new(body.width, y + rule_h) } });
            MathBox { width: body.width, ascent: body.ascent, descent: body.descent + gap + rule_h, ops }
        }
        AccentKind::Hat | AccentKind::Tilde | AccentKind::Vec | AccentKind::Dot | AccentKind::Ddot => {
            let glyph = match kind {
                AccentKind::Hat => "\u{02c6}",
                AccentKind::Tilde => "\u{02dc}",
                AccentKind::Vec => "\u{2192}",
                AccentKind::Dot => "\u{02d9}",
                AccentKind::Ddot => "\u{00a8}",
                AccentKind::Bar | AccentKind::Overline | AccentKind::Underline => unreachable!(),
            };
            let mark_size = (size * 0.72).max(MIN_FONT_PIXELS);
            let glyph = Str::from_static(glyph);
            let (mw, mh) = measure_run(&glyph, mark_size, measuring);
            let dy = mh * 0.45;
            body.shift(0.0, dy);
            let width = body.width.max(mw);
            let mut ops = vec![MathOp::Text { at: Vec2::new((width - mw) * 0.5, 0.0), size: mark_size, text: glyph }];
            ops.extend(body.ops);
            MathBox { width, ascent: body.ascent + dy, descent: body.descent, ops }
        }
    }
}

fn layout_matrix(
    kind: MatrixKind,
    rows: &[Vec<MathNode>],
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut laid_rows: Vec<Vec<MathBox>> =
        rows.iter().map(|row| row.iter().map(|cell| layout(cell, size, display, measuring)).collect()).collect();
    let cols = laid_rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut col_widths = vec![0.0_f32; cols];
    for row in &laid_rows {
        for (col_idx, cell) in row.iter().enumerate() {
            col_widths[col_idx] = col_widths[col_idx].max(cell.width);
        }
    }

    let col_gap = if matches!(kind, MatrixKind::Aligned) {
        size * 0.35
    } else {
        size * 0.75
    };
    let row_gap = size * 0.32;
    let gap_count = f32::from(u16::try_from(cols.saturating_sub(1)).unwrap_or(u16::MAX));
    let total_w = col_gap.mul_add(gap_count, col_widths.iter().sum::<f32>());

    let mut y = 0.0_f32;
    let mut ops = Vec::new();
    for (row_idx, row) in laid_rows.iter_mut().enumerate() {
        if row_idx > 0 {
            y += row_gap;
        }
        let row_ascent = row.iter().map(|c| c.ascent).fold(size * ASCENT_SHARE, f32::max);
        let row_descent = row.iter().map(|c| c.descent).fold(size * (1.0 - ASCENT_SHARE), f32::max);
        let mut x = 0.0_f32;
        for (col_idx, cell) in row.iter_mut().enumerate() {
            let cell_w = col_widths[col_idx];
            let dx = match kind {
                MatrixKind::Aligned if col_idx % 2 == 0 => cell_w - cell.width,
                MatrixKind::Cases | MatrixKind::Aligned => 0.0,
                _ => (cell_w - cell.width) * 0.5,
            };
            cell.shift(x + dx, y + (row_ascent - cell.ascent));
            ops.append(&mut cell.ops);
            x += cell_w + col_gap;
        }
        y += row_ascent + row_descent;
    }

    let axis = size * 0.28;
    let ascent = y.mul_add(0.5, axis);
    let descent = (y - ascent).max(0.0);
    let inner = MathBox { width: total_w, ascent, descent, ops };
    let (left, right) = matrix_delimiters(kind);
    wrap_delimiters(left, right, inner, size, measuring)
}
