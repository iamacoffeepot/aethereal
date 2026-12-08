//! Two-dimensional TeX box layout over `aethereal-ui`'s font measurement and draw primitives.
//!
//! Each [`MathNode`] lays out into a [`MathBox`] carrying its exact width, ascent above the baseline, descent below
//! the baseline, and positioned text/rule draw operations relative to `(0, 0)` at the top-left of the box.

use super::ast::{AccentKind, AtomStyle, Delimiter, MathNode, MatrixKind};
use super::symbols::{delimiter_str, matrix_delimiters};
use crate::fonts::Measuring;
use crate::widget::{Draws, Quad, Sample, TextDraw};
use aethereal_data::Str;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Slant, Weight, Wrap};

/// Scale factor for superscripts, subscripts, and inline fraction terms.
const SCRIPT_SCALE: f32 = 0.72;
/// Scale factor for display fraction numerator and denominator.
const DISPLAY_FRAC_SCALE: f32 = 0.88;
/// Scale factor for display-mode big operators (`∑`, `∏`, `∫`).
const BIG_OP_SCALE: f32 = 1.45;
/// Minimum font size in physical pixels so deeply nested scripts stay legible.
const MIN_FONT_PIXELS: f32 = 8.0;

/// One laid-out drawing operation inside a [`MathBox`], positioned relative to the box's top-left `(0, 0)`.
#[derive(Debug, Clone, PartialEq)]
pub enum MathOp {
    Text { at: Vec2, size: f32, text: Str, weight: Weight, slant: Slant },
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

    /// Emits every laid-out text run and geometric rule into `draws`, anchored at `origin` and clipped to `clip`.
    pub fn paint(&self, origin: Vec2, clip: Rect2, font: Font, colour: Colour, draws: &mut Draws<'_, '_>) {
        for op in &self.ops {
            match op {
                MathOp::Text { at, size, text, weight, slant } => {
                    let run = Run::new(text.clone(), colour).weighted(*weight).slanted(*slant);
                    draws.text(TextDraw {
                        at: origin + *at,
                        clip,
                        font,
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

/// Lays out `node` in `font` at physical pixel height `size` (display or inline style).
#[must_use]
pub fn layout(node: &MathNode, font: Font, size: f32, display: bool, measuring: &mut Measuring<'_>) -> MathBox {
    let size = size.max(MIN_FONT_PIXELS);
    match node {
        MathNode::Row(items) => layout_row(items, font, size, display, measuring),
        MathNode::Atom { text, style } => layout_atom(text, *style, font, size, measuring),
        MathNode::Frac { numerator, denominator, ruled } => {
            layout_frac(numerator, denominator, *ruled, font, size, display, measuring)
        }
        MathNode::Sqrt { index, radicand } => layout_sqrt(index.as_deref(), radicand, font, size, display, measuring),
        MathNode::Script { base, sub, sup } => {
            layout_script(base, sub.as_deref(), sup.as_deref(), font, size, display, measuring)
        }
        MathNode::BigOp { symbol, sub, sup } => {
            layout_big_op(symbol, sub.as_deref(), sup.as_deref(), font, size, display, measuring)
        }
        MathNode::Delimited { left, right, inner } => {
            layout_delimited(*left, *right, inner, font, size, display, measuring)
        }
        MathNode::Accent { kind, base } => layout_accent(*kind, base, font, size, display, measuring),
        MathNode::Matrix { kind, rows } => layout_matrix(*kind, rows, font, size, display, measuring),
        MathNode::Space(ems) => {
            MathBox { width: (size * *ems).max(0.0), ascent: size * 0.72, descent: size * 0.28, ops: Vec::new() }
        }
    }
}

fn measure_run(
    text: &str,
    font: Font,
    size: f32,
    weight: Weight,
    slant: Slant,
    measuring: &mut Measuring<'_>,
) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, size * 1.2);
    }
    let run = Run::new(Str::copy_str(text), Colour::WHITE).weighted(weight).slanted(slant);
    measuring.text(font, size, &[run], Wrap::None).map_or_else(
        |_| {
            let count = f32::from(u16::try_from(text.chars().count()).unwrap_or(u16::MAX));
            (size * 0.55 * count, size * 1.2)
        },
        |measured| (measured.width, measured.height.max(size)),
    )
}

fn layout_atom(text: &Str, style: AtomStyle, font: Font, size: f32, measuring: &mut Measuring<'_>) -> MathBox {
    let (weight, slant, lead, trail) = match style {
        AtomStyle::Variable => (Weight::Regular, Slant::Italic, 0.0, size * 0.04),
        AtomStyle::Number | AtomStyle::Text => (Weight::Regular, Slant::Upright, 0.0, 0.0),
        AtomStyle::Bold => (Weight::Bold, Slant::Upright, 0.0, 0.0),
        AtomStyle::Operator => (Weight::Regular, Slant::Upright, size * 0.22, size * 0.22),
        AtomStyle::Punctuation => (Weight::Regular, Slant::Upright, 0.0, size * 0.18),
    };
    let (w, h) = measure_run(text.as_str(), font, size, weight, slant, measuring);
    let ascent = h * 0.76;
    let descent = h - ascent;
    let ops = if text.is_empty() {
        Vec::new()
    } else {
        vec![MathOp::Text { at: Vec2::new(lead, 0.0), size, text: text.clone(), weight, slant }]
    };

    MathBox { width: lead + w + trail, ascent, descent, ops }
}

fn layout_row(items: &[MathNode], font: Font, size: f32, display: bool, measuring: &mut Measuring<'_>) -> MathBox {
    if items.is_empty() {
        return MathBox { width: 0.0, ascent: size * 0.76, descent: size * 0.24, ops: Vec::new() };
    }
    let mut children: Vec<MathBox> = items.iter().map(|item| layout(item, font, size, display, measuring)).collect();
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

    MathBox { width: x, ascent, descent, ops }
}

fn layout_frac(
    numerator: &MathNode,
    denominator: &MathNode,
    ruled: bool,
    font: Font,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let term_size = (size
        * if display {
            DISPLAY_FRAC_SCALE
        } else {
            SCRIPT_SCALE
        })
    .max(MIN_FONT_PIXELS);
    let mut num = layout(numerator, font, term_size, false, measuring);
    let mut den = layout(denominator, font, term_size, false, measuring);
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
    font: Font,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut base_box = layout(base, font, size, display, measuring);
    let script_size = (size * SCRIPT_SCALE).max(MIN_FONT_PIXELS);
    let mut lower_box = sub.map(|node| layout(node, font, script_size, false, measuring));
    let mut upper_box = sup.map(|node| layout(node, font, script_size, false, measuring));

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
    ascent = ascent.max(size * 0.76);

    MathBox { width: script_x + extra_w, ascent, descent, ops }
}

fn layout_big_op(
    symbol: &Str,
    sub: Option<&MathNode>,
    sup: Option<&MathNode>,
    font: Font,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    if !display {
        let base = MathNode::Atom { text: symbol.clone(), style: AtomStyle::Text };
        return layout_script(&base, sub, sup, font, size, false, measuring);
    }

    let op_size = if symbol.chars().all(|ch| ch.is_ascii_alphabetic() || ch == ' ') {
        size
    } else {
        size * BIG_OP_SCALE
    };
    let mut op_box = layout_atom(symbol, AtomStyle::Text, font, op_size, measuring);
    let lim_size = (size * SCRIPT_SCALE).max(MIN_FONT_PIXELS);
    let mut upper_box = sup.map(|node| layout(node, font, lim_size, false, measuring));
    let mut lower_box = sub.map(|node| layout(node, font, lim_size, false, measuring));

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
    font: Font,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut body = layout(radicand, font, size, display, measuring);
    let bar_h = (size * 0.065).max(1.0);
    let top_gap = size * 0.12;
    let rad_size = (body.height() * 0.92).max(size);
    let (rad_w, rad_h) = measure_run("\u{221a}", font, rad_size, Weight::Regular, Slant::Upright, measuring);

    let idx_size = (size * 0.58).max(MIN_FONT_PIXELS);
    let mut idx_box = index.map(|node| layout(node, font, idx_size, false, measuring));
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
    ops.push(MathOp::Text {
        at: Vec2::new(idx_offset, (total_h - rad_h).max(0.0)),
        size: rad_size,
        text: Str::from_static("\u{221a}"),
        weight: Weight::Regular,
        slant: Slant::Upright,
    });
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
    font: Font,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let inner_box = layout(inner, font, size, display, measuring);
    wrap_delimiters(left, right, inner_box, font, size, measuring)
}

fn wrap_delimiters(
    left: Delimiter,
    right: Delimiter,
    mut inner: MathBox,
    font: Font,
    size: f32,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let height = inner.height().max(size);
    let left_box = build_delimiter(left, true, height, inner.ascent, font, size, measuring);
    let mut right_box = build_delimiter(right, false, height, inner.ascent, font, size, measuring);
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
    font: Font,
    size: f32,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let descent = (height - ascent).max(0.0);
    if delimiter == Delimiter::None {
        return MathBox { width: 0.0, ascent, descent, ops: Vec::new() };
    }
    let stroke = (size * 0.075).max(1.2);
    match delimiter {
        Delimiter::Bracket => {
            let cap = size * 0.28;
            let x = if left {
                0.0
            } else {
                cap - stroke
            };
            let ops = vec![
                MathOp::Rule { rect: Rect2 { min: Vec2::new(x, 0.0), max: Vec2::new(x + stroke, height) } },
                MathOp::Rule { rect: Rect2 { min: Vec2::new(0.0, 0.0), max: Vec2::new(cap, stroke) } },
                MathOp::Rule { rect: Rect2 { min: Vec2::new(0.0, height - stroke), max: Vec2::new(cap, height) } },
            ];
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
            let glyph = delimiter_str(delimiter, left);
            let scaled = (height * 0.88).clamp(size, size * 3.2);
            let (w, h) = measure_run(glyph, font, scaled, Weight::Regular, Slant::Upright, measuring);
            let y = (height - h) * 0.5;
            MathBox {
                width: w,
                ascent,
                descent,
                ops: vec![MathOp::Text {
                    at: Vec2::new(0.0, y),
                    size: scaled,
                    text: Str::from_static(glyph),
                    weight: Weight::Regular,
                    slant: Slant::Upright,
                }],
            }
        }
    }
}

fn layout_accent(
    kind: AccentKind,
    base: &MathNode,
    font: Font,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut body = layout(base, font, size, display, measuring);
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
                AccentKind::Hat => "^",
                AccentKind::Tilde => "~",
                AccentKind::Vec => "\u{2192}",
                AccentKind::Dot => "\u{02d9}",
                AccentKind::Ddot => "\u{02d9}\u{02d9}",
                AccentKind::Bar | AccentKind::Overline | AccentKind::Underline => unreachable!(),
            };
            let mark_size = (size * 0.72).max(MIN_FONT_PIXELS);
            let (mw, mh) = measure_run(glyph, font, mark_size, Weight::Regular, Slant::Upright, measuring);
            let dy = mh * 0.45;
            body.shift(0.0, dy);
            let width = body.width.max(mw);
            let mut ops = vec![MathOp::Text {
                at: Vec2::new((width - mw) * 0.5, 0.0),
                size: mark_size,
                text: Str::from_static(glyph),
                weight: Weight::Regular,
                slant: Slant::Upright,
            }];
            ops.extend(body.ops);
            MathBox { width, ascent: body.ascent + dy, descent: body.descent, ops }
        }
    }
}

fn layout_matrix(
    kind: MatrixKind,
    rows: &[Vec<MathNode>],
    font: Font,
    size: f32,
    display: bool,
    measuring: &mut Measuring<'_>,
) -> MathBox {
    let mut laid_rows: Vec<Vec<MathBox>> =
        rows.iter().map(|row| row.iter().map(|cell| layout(cell, font, size, display, measuring)).collect()).collect();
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
        let row_ascent = row.iter().map(|c| c.ascent).fold(size * 0.76, f32::max);
        let row_descent = row.iter().map(|c| c.descent).fold(size * 0.24, f32::max);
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
    wrap_delimiters(left, right, inner, font, size, measuring)
}
