//! Full-viewport markup canvas rendering freehand Bezier strokes, arrows, outline boxes, and spatial pins.

use super::{CanvasState, INKS, PickPin, PinTarget, StageCanvasAction, Stroke, ToolMode};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Wrap};
use aethereal_ui::{
    Arrange, Capsule, Draws, Event, Input, Laid, Pointing, Quad, Raised, Raising, Sample, Style, TextDraw, Widget,
};
use aethereal_window::{Button as MouseButton, Cursor};

/// Full-viewport overlay widget rendering strokes, pins, and spatial picker reticle.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkupCanvas<E> {
    pub mode: ToolMode,
    pub listen_stage_click: bool,
    pub strokes: Vec<Stroke>,
    pub preview: Option<Stroke>,
    pub pins: Vec<PickPin>,
    pub action: E,
}

impl<E: Event> Raising for MarkupCanvas<E> {
    type Event = E;
}

impl<E: Event> Widget for MarkupCanvas<E> {
    type State = CanvasState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &CanvasState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let stroke_half = 2.0 * scale;

        for stroke in self.strokes.iter().chain(self.preview.iter()) {
            draw_stroke(draws, stroke, scale, stroke_half, clip);
        }

        let plum = INKS[1];
        let rose = INKS[0];
        let ivory = Colour::opaque(0.955, 0.900, 0.840);

        // Draw committed spatial pins & backdrop reference badges: an inspected element is marked by its highlight.
        for pin in &self.pins {
            if matches!(pin.target, PinTarget::Element(_)) {
                continue;
            }
            let p = pin.at * scale;
            let outer = 10.0 * scale;
            draws.quad(Quad {
                rect: Rect2 { min: Vec2::new(p.x - outer, p.y - outer), max: Vec2::new(p.x + outer, p.y + outer) },
                clip,
                colour: Colour { alpha: 0.20, ..rose },
                border_width: 1.5 * scale,
                border_colour: rose,
                radius: outer,
                sample: Sample::Solid,
            });
            let badge_x = p.x + 12.0 * scale;
            let badge_y = p.y - 10.0 * scale;
            #[allow(clippy::cast_precision_loss)]
            let badge_w = (pin.label.len() as f32).mul_add(6.8, 12.0) * scale;
            let badge_h = 19.0 * scale;
            draws.quad(Quad {
                rect: Rect2 { min: Vec2::new(badge_x, badge_y), max: Vec2::new(badge_x + badge_w, badge_y + badge_h) },
                clip,
                colour: plum,
                border_width: 0.0,
                border_colour: plum,
                radius: 6.0 * scale,
                sample: Sample::Solid,
            });
            draws.text(TextDraw {
                at: Vec2::new(badge_x + 6.0 * scale, badge_y + 2.5 * scale),
                clip,
                font: Font::Mono,
                size: 11.0 * scale,
                wrap: Wrap::None,
                align: Align::Left,
                outline: Outline::None,
                runs: vec![Run::new(pin.label.clone(), ivory)],
            });
        }

        if self.mode == ToolMode::Pick {
            if let CanvasState::Hovering { at } = *state {
                let p = at * scale;
                let r = 14.0 * scale;
                draws.quad(Quad {
                    rect: Rect2 { min: Vec2::new(p.x - r, p.y - r), max: Vec2::new(p.x + r, p.y + r) },
                    clip,
                    colour: Colour { alpha: 0.10, ..rose },
                    border_width: 1.5 * scale,
                    border_colour: plum,
                    radius: 5.0 * scale,
                    sample: Sample::Solid,
                });
                let dot = 2.5 * scale;
                draws.quad(Quad {
                    rect: Rect2 { min: Vec2::new(p.x - dot, p.y - dot), max: Vec2::new(p.x + dot, p.y + dot) },
                    clip,
                    colour: rose,
                    border_width: 0.0,
                    border_colour: rose,
                    radius: dot,
                    sample: Sample::Solid,
                });
            }
        }
    }

    fn pointer(&self, _: &CanvasState) -> Pointer {
        if self.mode.captures() && self.mode != ToolMode::Inspect {
            Pointer::Blocks(Cursor::Default)
        } else if self.mode == ToolMode::None && self.listen_stage_click {
            Pointer::Presses
        } else {
            Pointer::Ignores
        }
    }

    fn pointed(&self, state: &mut CanvasState, pointing: Pointing, input: &mut Input<'_, '_>) {
        if !self.mode.captures() {
            *state = CanvasState::Idle;
            if self.listen_stage_click && matches!(pointing, Pointing::Down { button: MouseButton::Main, .. }) {
                input.raise(Raised::data(self.action, &StageCanvasAction::StageClick));
            }
            return;
        }
        let laid = input.laid();
        let scale = laid.scale.max(0.001);

        if self.mode == ToolMode::Pick {
            match pointing {
                Pointing::Moved { at } => {
                    *state = CanvasState::Hovering { at: Vec2::new(at.x / scale, at.y / scale) };
                }
                Pointing::Down { at, button: MouseButton::Main, .. } => {
                    let pt = Vec2::new(at.x / scale, at.y / scale);
                    *state = CanvasState::Idle;
                    input.raise(Raised::data(self.action, &StageCanvasAction::Pin(pt)));
                }
                _ => {}
            }
            return;
        }

        match (pointing, *state) {
            (Pointing::Down { at, button: MouseButton::Main, .. }, _) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Drawing { last: pt };
                input.raise(Raised::data(self.action, &StageCanvasAction::StrokeDown(pt)));
            }
            (Pointing::Moved { at }, CanvasState::Drawing { last }) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                let dx = pt.x - last.x;
                let dy = pt.y - last.y;
                if dx.mul_add(dx, dy * dy) >= 9.0 {
                    *state = CanvasState::Drawing { last: pt };
                    input.raise(Raised::data(self.action, &StageCanvasAction::StrokeMove(pt)));
                }
            }
            (Pointing::Up { at, button: MouseButton::Main, .. }, CanvasState::Drawing { .. }) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Idle;
                input.raise(Raised::data(self.action, &StageCanvasAction::StrokeUp(pt)));
            }
            _ => {}
        }
    }
}

fn ink_colour(idx: u8) -> Colour {
    INKS[usize::from(idx).min(INKS.len() - 1)]
}

/// Maximum midpoint sagitta error (in screen pixels) allowed when subdividing a quadratic Bezier span into
/// analytical GPU capsule segments.
const MAX_BEZIER_ERROR_PIXELS: f32 = 0.35;

/// Maximum capsule subdivisions emitted for any single quadratic Bezier span.
const MAX_BEZIER_SUBDIVISIONS: f32 = 16.0;

fn draw_stroke(draws: &mut Draws<'_, '_>, stroke: &Stroke, scale: f32, half: f32, clip: Rect2) {
    match stroke {
        Stroke::Pen { ink, points } => {
            let col = ink_colour(*ink);
            match points.as_slice() {
                [] => {}
                [only] => {
                    let pt = *only * scale;
                    draws.capsule(Capsule { start: pt, end: pt, radius: half, colour: col, clip });
                }
                [a, b] => {
                    draws.capsule(Capsule { start: *a * scale, end: *b * scale, radius: half, colour: col, clip });
                }
                pts => {
                    // Quadratic midpoint Bezier smoothing tessellated adaptively into analytical GPU capsules.
                    let p0 = pts[0] * scale;
                    let p1 = pts[1] * scale;
                    draws.capsule(Capsule { start: p0, end: (p0 + p1) * 0.5, radius: half, colour: col, clip });
                    for i in 1..(pts.len() - 1) {
                        let prev = pts[i - 1] * scale;
                        let ctrl = pts[i] * scale;
                        let next = pts[i + 1] * scale;
                        quad_bezier_capsules(draws, (prev + ctrl) * 0.5, ctrl, (ctrl + next) * 0.5, half, col, clip);
                    }
                    let pn_2 = pts[pts.len() - 2] * scale;
                    let pn_1 = pts[pts.len() - 1] * scale;
                    draws.capsule(Capsule { start: (pn_2 + pn_1) * 0.5, end: pn_1, radius: half, colour: col, clip });
                }
            }
        }
        Stroke::Box { ink, start, end } => {
            let col = ink_colour(*ink);
            let a = *start * scale;
            let b = *end * scale;
            let rect = Rect2 { min: Vec2::new(a.x.min(b.x), a.y.min(b.y)), max: Vec2::new(a.x.max(b.x), a.y.max(b.y)) };
            draws.quad(Quad {
                rect,
                clip,
                colour: Colour { alpha: 0.06, ..col },
                border_width: (half * 1.6).max(2.0),
                border_colour: col,
                radius: 6.0 * scale,
                sample: Sample::Solid,
            });
        }
        Stroke::Arrow { ink, start, end } => {
            let col = ink_colour(*ink);
            let a = *start * scale;
            let b = *end * scale;
            draws.capsule(Capsule { start: a, end: b, radius: half, colour: col, clip });
            let delta = b - a;
            let len = delta.x.hypot(delta.y);
            if len > 4.0 * scale {
                let ux = delta.x / len;
                let uy = delta.y / len;
                let head = (14.0 * scale).min(len * 0.45);
                let wing = head * 0.55;
                let base = Vec2::new(ux.mul_add(-head, b.x), uy.mul_add(-head, b.y));
                let left = Vec2::new(uy.mul_add(-wing, base.x), ux.mul_add(wing, base.y));
                let right = Vec2::new(uy.mul_add(wing, base.x), ux.mul_add(-wing, base.y));
                draws.capsule(Capsule { start: b, end: left, radius: half, colour: col, clip });
                draws.capsule(Capsule { start: b, end: right, radius: half, colour: col, clip });
            }
        }
    }
}

/// Computes how many capsule segments a quadratic Bezier span `(p0, ctrl, p2)` needs to stay within
/// [`MAX_BEZIER_ERROR_PIXELS`] of the true curve.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn bezier_subdivisions(p0: Vec2, ctrl: Vec2, p2: Vec2) -> u32 {
    let mid = (p0 + p2) * 0.5;
    let flatness = 0.5 * (ctrl - mid).x.hypot((ctrl - mid).y);
    (flatness / MAX_BEZIER_ERROR_PIXELS).sqrt().ceil().clamp(1.0, MAX_BEZIER_SUBDIVISIONS) as u32
}

#[allow(clippy::cast_precision_loss)]
fn quad_bezier_capsules(
    draws: &mut Draws<'_, '_>,
    p0: Vec2,
    ctrl: Vec2,
    p2: Vec2,
    half: f32,
    colour: Colour,
    clip: Rect2,
) {
    let count = bezier_subdivisions(p0, ctrl, p2);
    let mut prev = p0;
    for i in 1..=count {
        let t = i as f32 / count as f32;
        let inv = 1.0 - t;
        let pt = p0 * (inv * inv) + ctrl * (2.0 * inv * t) + p2 * (t * t);
        draws.capsule(Capsule { start: prev, end: pt, radius: half, colour, clip });
        prev = pt;
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_BEZIER_SUBDIVISIONS, bezier_subdivisions};
    use aethereal_math::Vec2;

    #[test]
    fn bezier_subdivision_is_one_for_nearly_linear_spans_and_bounded_on_sharp_curves() {
        // Catches regressions back to dense sub-pixel dab storms on straight or gently curved pen segments, or
        // unbounded subdivision counts on sharp hairpins.
        let straight = bezier_subdivisions(Vec2::new(0.0, 0.0), Vec2::new(50.0, 0.2), Vec2::new(100.0, 0.0));
        assert_eq!(straight, 1, "nearly straight span should emit a single capsule segment");

        let gentle = bezier_subdivisions(Vec2::new(0.0, 0.0), Vec2::new(10.0, 3.0), Vec2::new(20.0, 0.0));
        assert!(gentle <= 4, "gentle curve should emit only a few capsule segments, got {gentle}");

        let hairpin = bezier_subdivisions(Vec2::new(0.0, 0.0), Vec2::new(0.0, 500.0), Vec2::new(1.0, 0.0));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let cap = MAX_BEZIER_SUBDIVISIONS as u32;
        assert_eq!(hairpin, cap, "extreme hairpin must clamp to MAX_BEZIER_SUBDIVISIONS");
    }
}
