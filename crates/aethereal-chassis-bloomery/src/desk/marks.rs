#![allow(clippy::suboptimal_flops, reason = "procedural stamp drawing prioritizes readability over FMA")]

//! Marks for [`Desk`](super::Desk): a Japanese hanko ink-stamp cherry blossom emblem whose strokes swirl smoothly
//! around and wind back into their original stamp form while Bloomery works on a request, plus crisp pixel glyphs for
//! Submit (`→`) and Fold (`v`).

use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::{Arrange, Draws, Laid, Measuring, Offer, Quad, Sample, Stateless, Widget};
use core::f32::consts::{PI, TAU};

/// Rich plum-iron ink for the hanko stamp border and stems (`#6e3f5a` in linear light).
const STAMP_PLUM: Colour = Colour::opaque(0.155, 0.049, 0.102);

/// Sakura rose ink for the notched line-art blossom petals and stamens (`#d65a8f` in linear light).
const SAKURA_ROSE: Colour = Colour::opaque(0.672, 0.102, 0.274);

/// 11×11 pixel-art crisp right-pointing send arrow (`#` = foreground).
const SUBMIT_ARROW_11: [&str; 11] = [
    "...........",
    "...........",
    ".....##....",
    "......##...",
    ".......##..",
    ".#########.",
    ".......##..",
    "......##...",
    ".....##....",
    "...........",
    "...........",
];

/// 11×11 pixel-art ink pen nib (`#` = foreground).
const PEN_11: [&str; 11] = [
    "...........",
    ".......##..",
    "......####.",
    ".....###.#.",
    "....###....",
    "...###.....",
    "..###......",
    ".###.......",
    ".##........",
    ".#.........",
    "...........",
];

/// 11×11 pixel-art diagonal annotation arrow (`#` = foreground).
const DIAG_ARROW_11: [&str; 11] = [
    "...........",
    ".....#####.",
    ".......###.",
    "......####.",
    ".....##..#.",
    "....##.....",
    "...##......",
    "..##.......",
    ".##........",
    "...........",
    "...........",
];

/// 11×11 pixel-art box outline (`#` = foreground).
const BOX_11: [&str; 11] = [
    "...........",
    "...........",
    "..#######..",
    "..#.....#..",
    "..#.....#..",
    "..#.....#..",
    "..#.....#..",
    "..#.....#..",
    "..#######..",
    "...........",
    "...........",
];

/// 11×11 pixel-art target reticle for widget/point picker (`#` = foreground).
const PICK_11: [&str; 11] = [
    ".....#.....",
    ".....#.....",
    "..###.###..",
    "..#.....#..",
    "..#..#..#..",
    "##..###..##",
    "..#..#..#..",
    "..#.....#..",
    "..###.###..",
    ".....#.....",
    ".....#.....",
];

/// 11×11 pixel-art subtle clear cross (`#` = foreground).
const CLEAR_11: [&str; 11] = [
    "...........",
    "...........",
    "..#.....#..",
    "...#...#...",
    "....#.#....",
    ".....#.....",
    "....#.#....",
    "...#...#...",
    "..#.....#..",
    "...........",
    "...........",
];

/// 11×11 pixel-art UI / actor introspection tag (`<>`, `#` = foreground).
const INSPECT_11: [&str; 11] = [
    "...........",
    "...........",
    "...#...#...",
    "..#.....#..",
    ".#...#...#.",
    "#...###...#",
    ".#...#...#.",
    "..#.....#..",
    "...#...#...",
    "...........",
    "...........",
];

/// Japanese hanko-style cherry blossom stamp drawn with fine rounded stroke dots.
///
/// When `swirl` is `0.0` (idle), the stamp rests crisply in its original form: a rounded-square plum-iron seal frame
/// broken at the top by notched line-art sakura blossom(s) with radiating stamens. While waiting, `swirl` advances
/// smoothly over `[0, 1)`, unspooling every stroke into a gentle vortex swirl and winding it cleanly back into the
/// stamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SakuraMark {
    /// Logical width & height of the stamp (`56.0` for hero centered stamp, `24.0` for bar & pill).
    pub size: f32,
    /// Whether to draw the twin-blossom stemmed hero seal (`true`) or the compact single-blossom seal (`false`).
    pub twin: bool,
    /// Periodic swirl cycle in `[0.0, 1.0)`: `0.0` is crisp rest; rises to peak vortex at `0.5` and resolves back to
    /// exact original form at `1.0`.
    pub swirl: f32,
}

impl SakuraMark {
    /// Plots one stroke bead at normalized stamp coordinates `(nx, ny)` in `[-1, 1] × [-1, 1]`, applying the smooth
    /// vortex swirl around the stamp center that returns seamlessly to `(nx, ny)` at `swirl = 0` and `1`.
    #[allow(clippy::too_many_arguments, reason = "internal stamp bead plotting helper")]
    fn plot(
        nx: f32,
        ny: f32,
        thickness: f32,
        colour: Colour,
        swirl: f32,
        center: Vec2,
        half: f32,
        clip: Rect2,
        draws: &mut Draws<'_, '_>,
    ) {
        let (x, y) = if swirl > 0.0001 {
            // Smooth bell envelope: 0 at rest -> 1 at mid-cycle -> 0 back in exact original stamp form.
            let env = (PI * swirl).sin().powi(2);
            let r = nx.hypot(ny);
            let angle = ny.atan2(nx);
            // Gentle outward-flowing orbital swirl so inner petals never pinch together.
            let twist = env * (TAU * 0.28 * (0.85 + 0.35 * r));
            let radial = 1.0 + 0.09 * env;
            let a = angle + twist;
            let (sa, ca) = a.sin_cos();
            (r * radial * ca, r * radial * sa)
        } else {
            (nx, ny)
        };

        let px = x.mul_add(half, center.x);
        let py = y.mul_add(half, center.y);
        let r = thickness * 0.5;
        draws.quad(Quad {
            rect: Rect2 { min: Vec2::new(px - r, py - r), max: Vec2::new(px + r, py + r) },
            clip,
            colour,
            border_width: 0.0,
            border_colour: colour,
            radius: r,
            sample: Sample::Solid,
        });
    }

    /// Draws one 5-petal notched sakura blossom outline + radiating stamens centered at `(cx, cy)` with radius `rad`.
    #[allow(clippy::too_many_arguments)]
    fn draw_blossom(
        cx: f32,
        cy: f32,
        rad: f32,
        rot: f32,
        stroke: f32,
        swirl: f32,
        center: Vec2,
        half: f32,
        clip: Rect2,
        draws: &mut Draws<'_, '_>,
    ) {
        // 5 notched sakura petals traced cleanly as open linework.
        let steps = if rad > 0.45 {
            96
        } else {
            72
        };
        #[allow(clippy::cast_precision_loss)]
        let steps_f = steps as f32;
        for i in 0..steps {
            #[allow(clippy::cast_precision_loss)]
            let theta = (i as f32 / steps_f) * TAU;
            let sector = TAU / 5.0;
            let local = ((theta + sector * 0.5).rem_euclid(sector)) - sector * 0.5;
            let u = local.abs() / (sector * 0.5);
            // Rounded sakura petal with signature V-notch at u = 0 and crisp pinched valley at u = 1.
            let lobe = 0.28 + 0.72 * (u * PI * 0.49).cos().max(0.0).powf(0.62);
            let notch = 0.18 * (-((u / 0.20).powi(2))).exp();
            let r = rad * (lobe - notch);
            let a = theta - PI * 0.5 + rot;
            let (sa, ca) = a.sin_cos();
            Self::plot(cx + r * ca, cy + r * sa, stroke, SAKURA_ROSE, swirl, center, half, clip, draws);
        }

        // 5 delicate radiating stamens with tiny anther dots at their tips.
        for petal in 0..5 {
            #[allow(clippy::cast_precision_loss)]
            let a = (petal as f32) * (TAU / 5.0) - PI * 0.5 + rot;
            let (sa, ca) = a.sin_cos();
            for s in 1..=3 {
                #[allow(clippy::cast_precision_loss)]
                let r = rad * (s as f32 * 0.14);
                Self::plot(cx + r * ca, cy + r * sa, stroke * 0.78, SAKURA_ROSE, swirl, center, half, clip, draws);
            }
            let tip_r = rad * 0.48;
            Self::plot(cx + tip_r * ca, cy + tip_r * sa, stroke * 1.35, SAKURA_ROSE, swirl, center, half, clip, draws);
        }
    }

    /// Draws the rounded-square hanko stamp frame with a clean negative-space gap where the blossom breaks the top rim.
    #[allow(clippy::too_many_arguments)]
    fn draw_frame(
        gap_min_x: f32,
        gap_max_x: f32,
        stroke: f32,
        swirl: f32,
        center: Vec2,
        half: f32,
        clip: Rect2,
        draws: &mut Draws<'_, '_>,
    ) {
        let half_box = 0.86_f32;
        let corner = 0.24_f32;
        let inner = half_box - corner;
        let samples_per_side = 24;
        let samples_per_arc = 10;

        let mut emit = |x: f32, y: f32| {
            // Leave an airy stamp-cutout break along the top rim where the blossom overlaps.
            if y < -half_box + 0.08 && x > gap_min_x && x < gap_max_x {
                return;
            }
            Self::plot(x, y, stroke, STAMP_PLUM, swirl, center, half, clip, draws);
        };

        // Four straight sides
        for i in 0..=samples_per_side {
            #[allow(clippy::cast_precision_loss)]
            let t = -inner + (i as f32 / samples_per_side as f32) * (2.0 * inner);
            emit(t, -half_box);
            emit(t, half_box);
            emit(-half_box, t);
            emit(half_box, t);
        }

        // Four rounded corners
        let corners = [
            (inner, -inner, -PI * 0.5, 0.0),
            (inner, inner, 0.0, PI * 0.5),
            (-inner, inner, PI * 0.5, PI),
            (-inner, -inner, PI, PI * 1.5),
        ];
        for (cx, cy, a0, a1) in corners {
            for i in 1..samples_per_arc {
                #[allow(clippy::cast_precision_loss)]
                let a = a0 + (i as f32 / samples_per_arc as f32) * (a1 - a0);
                let (sa, ca) = a.sin_cos();
                emit(cx + corner * ca, cy + corner * sa);
            }
        }
    }
}

impl Widget for SakuraMark {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, _: Offer) -> Vec2 {
        let side = self.size * measuring.scale();

        Vec2::new(side, side)
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let side = laid.content.width().min(laid.content.height());
        if side <= 0.0 {
            return;
        }
        let center = laid.content.min + laid.content.size() * 0.5;
        let half = side * 0.48;
        let stroke = (side * 0.044).max(1.35 * laid.scale);

        if self.twin {
            // Hero Japanese hanko seal: rounded frame + delicate twin blossoms on a graceful curving stem.
            Self::draw_frame(-0.58, -0.02, stroke * 1.15, self.swirl, center, half, laid.clip, draws);
            // Curving plum-iron stem rising from the bottom-left edge of the stamp to both blossoms.
            for i in 0..=16 {
                #[allow(clippy::cast_precision_loss)]
                let t = i as f32 / 16.0;
                let sx = -0.52 + 0.16 * (t * PI * 0.7).sin() + 0.14 * t;
                let sy = 0.84 - 0.92 * t;
                Self::plot(sx, sy, stroke * 0.95, STAMP_PLUM, self.swirl, center, half, laid.clip, draws);
            }
            for i in 0..=10 {
                #[allow(clippy::cast_precision_loss)]
                let t = i as f32 / 10.0;
                let bx = -0.34 + 0.34 * t;
                let by = 0.50 - 0.24 * t;
                Self::plot(bx, by, stroke * 0.85, STAMP_PLUM, self.swirl, center, half, laid.clip, draws);
            }
            Self::draw_blossom(-0.28, -0.42, 0.44, -0.10, stroke, self.swirl, center, half, laid.clip, draws);
            Self::draw_blossom(0.24, 0.24, 0.48, 0.16, stroke, self.swirl, center, half, laid.clip, draws);
        } else {
            // Compact bar & pill hanko seal: crisp rounded frame + single notched cherry blossom breaking the top rim.
            Self::draw_frame(-0.28, 0.28, stroke * 1.15, self.swirl, center, half, laid.clip, draws);
            Self::draw_blossom(0.0, -0.02, 0.58, 0.0, stroke * 1.05, self.swirl, center, half, laid.clip, draws);
        }
    }
}

/// Which crisp monochrome pixel glyph [`GlyphMark`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// Right-pointing send arrow (`→`).
    Submit,
    /// Ink pen tool.
    Pen,
    /// Diagonal arrow tool.
    Arrow,
    /// Outline box tool.
    Box,
    /// Crosshair reference picker tool.
    Pick,
    /// Clear markup cross.
    Clear,
    /// Inspect UI element / actor introspection tag.
    Inspect,
}

/// A crisp 11×11 monochrome pixel icon drawn in `colour`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphMark {
    pub glyph: Glyph,
    pub colour: Colour,
}

impl Widget for GlyphMark {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, _: Offer) -> Vec2 {
        let side = 11.0 * measuring.scale();

        Vec2::new(side, side)
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let grid = match self.glyph {
            Glyph::Submit => &SUBMIT_ARROW_11,
            Glyph::Pen => &PEN_11,
            Glyph::Arrow => &DIAG_ARROW_11,
            Glyph::Box => &BOX_11,
            Glyph::Pick => &PICK_11,
            Glyph::Clear => &CLEAR_11,
            Glyph::Inspect => &INSPECT_11,
        };
        let cell = (laid.content.width().min(laid.content.height()) / 11.0).max(1.0);
        let side = 11.0 * cell;
        let origin = laid.content.min + (laid.content.size() - Vec2::new(side, side)) * 0.5;

        for (row_idx, row) in grid.iter().enumerate() {
            let bytes = row.as_bytes();
            let mut col = 0;
            while col < bytes.len() {
                if bytes[col] != b'#' {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < bytes.len() && bytes[col] == b'#' {
                    col += 1;
                }
                #[allow(clippy::cast_precision_loss)]
                let x0 = (start as f32).mul_add(cell, origin.x);
                #[allow(clippy::cast_precision_loss)]
                let x1 = (col as f32).mul_add(cell, origin.x);
                #[allow(clippy::cast_precision_loss)]
                let y0 = (row_idx as f32).mul_add(cell, origin.y);
                draws.quad(Quad {
                    rect: Rect2 { min: Vec2::new(x0, y0), max: Vec2::new(x1, y0 + cell) },
                    clip: laid.clip,
                    colour: self.colour,
                    border_width: 0.0,
                    border_colour: self.colour,
                    radius: 0.0,
                    sample: Sample::Solid,
                });
            }
        }
    }
}
