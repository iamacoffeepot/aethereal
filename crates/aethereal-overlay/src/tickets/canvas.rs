//! Transparent full-viewport paint canvas widget supporting freehand brush strokes, outline boxes, and directed arrows,
//! plus export to normalized [`TicketMarkup`] coordinates and an aspect-preserving fit-to-box picture widget.

use aethereal_data::Plain;
use aethereal_link::TicketMarkup;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_ui::pixels::Pixels;
use aethereal_ui::{
    Arrange, Draws, Event, Input, Laid, Measuring, Offer, Offered, Pointing, Quad, Raised, Raising, Sample, Slices,
    Stateless, Style, Widget,
};
use aethereal_window::{Button as MouseButton, Cursor};

/// Five high-contrast annotation swatch colors.
pub const SWATCHES: [Colour; 5] = [
    Colour { red: 0.98, green: 0.30, blue: 0.30, alpha: 1.0 },
    Colour { red: 1.00, green: 0.72, blue: 0.16, alpha: 1.0 },
    Colour { red: 0.25, green: 0.85, blue: 0.56, alpha: 1.0 },
    Colour { red: 0.24, green: 0.74, blue: 0.98, alpha: 1.0 },
    Colour { red: 0.96, green: 0.97, blue: 0.99, alpha: 1.0 },
];

/// Human-readable color names matching [`SWATCHES`].
pub const SWATCH_NAMES: [&str; 5] = ["Red", "Amber", "Green", "Cyan", "White"];

/// Lowercase color names stored in [`TicketMarkup`].
const SWATCH_SLUGS: [&str; 5] = ["red", "amber", "green", "cyan", "white"];

/// Stroke widths in logical pixels (`S`, `M`, `L`).
pub const SIZES: [f32; 3] = [4.0, 8.0, 14.0];

/// Active tool on [`PaintCanvas`]: `Navigate` passes all pointer clicks through to underlying UI/scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_tool")]
pub enum DrawTool {
    Navigate,
    Brush,
    Box,
    Arrow,
}

impl DrawTool {
    /// Whether this tool captures pointer drags for painting.
    #[must_use]
    pub const fn paints(self) -> bool {
        !matches!(self, Self::Navigate)
    }
}

/// One vector stroke drawn on the viewport in logical pixels.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.overlay.ticket_stroke")]
pub enum Stroke {
    Freehand { colour: u8, width: f32, points: Vec<Vec2> },
    Rect { colour: u8, width: f32, start: Vec2, end: Vec2 },
    Arrow { colour: u8, width: f32, start: Vec2, end: Vec2 },
}

impl Stroke {
    /// Palette swatch index used by this stroke.
    #[must_use]
    pub const fn colour_idx(&self) -> u8 {
        match self {
            Self::Freehand { colour, .. } | Self::Rect { colour, .. } | Self::Arrow { colour, .. } => *colour,
        }
    }

    /// Converts this stroke into normalized `[0.0, 1.0]` [`TicketMarkup`] coordinates for agent consumption.
    #[must_use]
    pub fn to_markup(&self, logical_width: f32, logical_height: f32) -> Option<TicketMarkup> {
        let w = logical_width.max(1.0);
        let h = logical_height.max(1.0);
        let nx = |x: f32| (x / w).clamp(0.0, 1.0);
        let ny = |y: f32| (y / h).clamp(0.0, 1.0);
        match self {
            Self::Freehand { colour, points, .. } => {
                let first = *points.first()?;
                let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.x, first.y, first.x, first.y);
                for pt in points.iter().skip(1) {
                    min_x = min_x.min(pt.x);
                    min_y = min_y.min(pt.y);
                    max_x = max_x.max(pt.x);
                    max_y = max_y.max(pt.y);
                }
                Some(TicketMarkup::Freehand {
                    colour: swatch_slug(*colour),
                    min_x: nx(min_x),
                    min_y: ny(min_y),
                    max_x: nx(max_x),
                    max_y: ny(max_y),
                    points: u32::try_from(points.len()).unwrap_or(u32::MAX),
                })
            }
            Self::Rect { colour, start, end, .. } => Some(TicketMarkup::Box {
                colour: swatch_slug(*colour),
                min_x: nx(start.x.min(end.x)),
                min_y: ny(start.y.min(end.y)),
                max_x: nx(start.x.max(end.x)),
                max_y: ny(start.y.max(end.y)),
            }),
            Self::Arrow { colour, start, end, .. } => Some(TicketMarkup::Arrow {
                colour: swatch_slug(*colour),
                start_x: nx(start.x),
                start_y: ny(start.y),
                end_x: nx(end.x),
                end_y: ny(end.y),
            }),
        }
    }
}

fn swatch_slug(idx: u8) -> String {
    String::from(SWATCH_SLUGS[usize::from(idx).min(SWATCH_SLUGS.len() - 1)])
}

/// Scales an already-uploaded [`Pixels`] texture up or down to fill its content box while keeping aspect ratio.
/// Must be paired with a mounted [`aethereal_ui::widgets::Picture`] for the same [`Pixels`] so the screen uploads its
/// texture.
#[derive(Debug, Clone, PartialEq)]
pub struct FitPicture {
    pub pixels: Pixels,
}

impl Widget for FitPicture {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let scale = measuring.scale();
        let (pw, ph) = self.pixels.size();
        #[allow(clippy::cast_precision_loss)]
        let nat = Vec2::new((pw.max(1)) as f32 * scale, (ph.max(1)) as f32 * scale);
        let w = match offer.width {
            Offered::Exactly(v) | Offered::AtMost(v) => v.max(0.0),
            Offered::MinContent => nat.x.min(16.0 * scale),
            Offered::MaxContent => nat.x,
        };
        let h = match offer.height {
            Offered::Exactly(v) | Offered::AtMost(v) => v.max(0.0),
            Offered::MinContent => nat.y.min(16.0 * scale),
            Offered::MaxContent => nat.y,
        };

        Vec2::new(w, h)
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let content = laid.content;
        let room = content.size();
        if room.x <= 1.0 || room.y <= 1.0 {
            return;
        }
        let (pw, ph) = self.pixels.size();
        #[allow(clippy::cast_precision_loss)]
        let nat = Vec2::new((pw.max(1)) as f32, (ph.max(1)) as f32);
        let factor = (room.x / nat.x).min(room.y / nat.y).max(0.0);
        let shown = nat * factor;
        let at = content.min + (room - shown) * 0.5;
        draws.quad(Quad {
            rect: Rect2 { min: at, max: at + shown },
            clip: laid.clip,
            colour: style.colour,
            border_width: 0.0,
            border_colour: style.colour,
            radius: style.radius * laid.scale,
            sample: Sample::Picture {
                picture: self.pixels.id(),
                uv: Rect2 { min: Vec2::ZERO, max: Vec2::new(1.0, 1.0) },
                slices: Slices::NONE,
            },
        });
    }
}

/// Pointer drag tracking state kept per [`PaintCanvas`] widget instance.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.overlay.ticket_canvas_state")]
pub enum CanvasState {
    #[default]
    Idle,
    Drawing {
        last: Vec2,
    },
}

/// Full-viewport widget that draws vector strokes and raises `"d:x,y"`, `"m:x,y"`, `"u:x,y"` pointer events while
/// `active` is true (passing pointer straight through when `active` is false).
#[derive(Debug, Clone, PartialEq)]
pub struct PaintCanvas<E> {
    pub active: bool,
    pub strokes: Vec<Stroke>,
    pub preview: Option<Stroke>,
    pub draw: E,
}

impl<E: Event> Raising for PaintCanvas<E> {
    type Event = E;
}

impl<E: Event> Widget for PaintCanvas<E> {
    type State = CanvasState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &CanvasState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let origin = laid.rect.min;
        let scale = laid.scale;
        let clip = laid.clip;

        for stroke in self.strokes.iter().chain(self.preview.iter()) {
            match stroke {
                Stroke::Freehand { colour, width, points } => {
                    let col = SWATCHES[usize::from(*colour).min(SWATCHES.len() - 1)];
                    let half = (*width * scale * 0.5).max(1.5);
                    if points.len() == 1 {
                        dab(draws, origin + points[0] * scale, half, col, clip);
                    }
                    for pair in points.windows(2) {
                        line_dabs(draws, origin + pair[0] * scale, origin + pair[1] * scale, half, col, clip);
                    }
                }
                Stroke::Rect { colour, width, start, end } => {
                    let col = SWATCHES[usize::from(*colour).min(SWATCHES.len() - 1)];
                    let a = origin + *start * scale;
                    let b = origin + *end * scale;
                    let min = Vec2::new(a.x.min(b.x), a.y.min(b.y));
                    let max = Vec2::new(a.x.max(b.x), a.y.max(b.y));
                    if max.x - min.x >= 2.0 && max.y - min.y >= 2.0 {
                        draws.quad(Quad {
                            rect: Rect2 { min, max },
                            clip,
                            colour: Colour::CLEAR,
                            border_width: (*width * scale).max(2.0),
                            border_colour: col,
                            radius: 4.0 * scale,
                            sample: Sample::Solid,
                        });
                    }
                }
                Stroke::Arrow { colour, width, start, end } => {
                    let col = SWATCHES[usize::from(*colour).min(SWATCHES.len() - 1)];
                    let a = origin + *start * scale;
                    let b = origin + *end * scale;
                    let diameter = (*width * scale).max(2.0);
                    let half = diameter * 0.5;
                    line_dabs(draws, a, b, half, col, clip);
                    let delta = b - a;
                    let len = delta.x.hypot(delta.y);
                    if len >= 6.0 {
                        let ux = delta.x / len;
                        let uy = delta.y / len;
                        let head_len = (diameter * 3.0).min(len * 0.45).max(6.0);
                        let wing = head_len * 0.55;
                        let base = Vec2::new(ux.mul_add(-head_len, b.x), uy.mul_add(-head_len, b.y));
                        let left = Vec2::new(uy.mul_add(-wing, base.x), ux.mul_add(wing, base.y));
                        let right = Vec2::new(uy.mul_add(wing, base.x), ux.mul_add(-wing, base.y));
                        line_dabs(draws, b, left, half, col, clip);
                        line_dabs(draws, b, right, half, col, clip);
                    }
                }
            }
        }
    }

    fn pointer(&self, _: &CanvasState) -> Pointer {
        if self.active {
            Pointer::Blocks(Cursor::Default)
        } else {
            Pointer::Ignores
        }
    }

    fn pointed(&self, state: &mut CanvasState, pointing: Pointing, input: &mut Input<'_, '_>) {
        if !self.active {
            *state = CanvasState::Idle;
            return;
        }
        let scale = input.laid().scale.max(0.001);
        match (pointing, *state) {
            (Pointing::Down { at, button: MouseButton::Main, .. }, _) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Drawing { last: pt };
                input.raise(Raised::Text(self.draw, format!("d:{:.1},{:.1}", pt.x, pt.y)));
            }
            (Pointing::Moved { at }, CanvasState::Drawing { last }) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                let dx = pt.x - last.x;
                let dy = pt.y - last.y;
                if dx * dx + dy * dy >= 4.0 {
                    *state = CanvasState::Drawing { last: pt };
                    input.raise(Raised::Text(self.draw, format!("m:{:.1},{:.1}", pt.x, pt.y)));
                }
            }
            (Pointing::Up { at, button: MouseButton::Main, .. }, CanvasState::Drawing { .. }) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Idle;
                input.raise(Raised::Text(self.draw, format!("u:{:.1},{:.1}", pt.x, pt.y)));
            }
            _ => {}
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, clippy::cast_precision_loss)]
fn line_dabs(draws: &mut Draws<'_, '_>, a: Vec2, b: Vec2, half: f32, colour: Colour, clip: Rect2) {
    let step = (half * 0.7).max(1.5);
    let delta = b - a;
    let dist = delta.x.hypot(delta.y);
    let count = (dist / step).ceil().clamp(1.0, 2000.0) as u32;
    for i in 0..=count {
        let t = i as f32 / count as f32;
        dab(draws, Vec2::new(delta.x.mul_add(t, a.x), delta.y.mul_add(t, a.y)), half, colour, clip);
    }
}

fn dab(draws: &mut Draws<'_, '_>, center: Vec2, half: f32, colour: Colour, clip: Rect2) {
    draws.quad(Quad {
        rect: Rect2 {
            min: Vec2::new(center.x - half, center.y - half),
            max: Vec2::new(center.x + half, center.y + half),
        },
        clip,
        colour,
        border_width: 0.0,
        border_colour: colour,
        radius: half,
        sample: Sample::Solid,
    });
}
