//! Topmost GPU-picked X-ray introspection overlay and magnetic Void dock-snap preview.

use super::{CanvasState, DockAnchor, INKS, InspectAction, dock_gutters};
use aethereal_data::{ActorPath, text};
use aethereal_math::{Rect2, Vec2, Vec3};
use aethereal_render::draw_list::Pointer;
use aethereal_render::inspect::{ElementKind, InspectProperty, SourceLocation};
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Wrap};
use aethereal_ui::Str;
use aethereal_ui::{
    Arrange, Draws, Event, Input, Laid, Pointing, Quad, Raised, Raising, Sample, Style, TextDraw, Widget,
};
use aethereal_window::{Button as MouseButton, Cursor};
use core::fmt::Write as _;

/// Minimum logical cursor move before updating `CanvasState::Hovering` while anchored to a resolved element rect.
const HOVER_STATE_DEADBAND_PIXELS: f32 = 2.5;

/// Live GPU-picked X-ray target under the cursor, resolved via `Renderer::InspectPixel` and optional
/// `EntryDescriber` across UI screens, WASM guest screens, and 2D/3D game/scene actors.
#[derive(Debug, Clone, PartialEq)]
pub struct HoveredInspect {
    /// Semantic kind of the picked widget or 2D/3D scene object.
    pub kind: ElementKind,
    /// Human-readable title displayed in the inspector header.
    pub title: Str,
    /// Compact chip token label (e.g. `send_btn`, `pong#3`).
    pub chip: Str,
    /// Full owning actor path from GPU picking.
    pub actor: ActorPath,
    /// Zero-based index into `actor`'s draw list.
    pub entry: u32,
    /// Pass label that drew this entry (e.g. `"aether.render.interface"`, `"aether.render.main"`).
    pub pass_label: Str,
    /// Optional structural element path within the actor (e.g. UI `KeyPath` or scene entity id).
    pub element_path: Option<Str>,
    /// Optional world-space 3D position reported by a scene actor.
    pub world_position: Option<Vec3>,
    /// Typed key-value properties displayed as structured rows inside [`InspectOverlay`].
    pub properties: Vec<InspectProperty>,
    /// Highlight bounding box in window surface pixels, when reported by `EntryDescriber`.
    pub rect: Option<Rect2>,
    /// Corner radius in window surface pixels (`0.0` for sharp rectangles or non-UI targets).
    pub radius: f32,
    /// Number of GPU-picked layers underneath the cursor.
    pub layer_count: u32,
    /// Optional compile-time source span recorded by `view!`.
    pub source: Option<SourceLocation>,
}

impl HoveredInspect {
    /// Formats a structured summary string for prompt pin attachments and tooltips.
    #[must_use]
    pub fn format_summary(&self) -> Str {
        let mut out = format!("[{}] {} · actor={} entry=#{}", self.kind.badge(), self.title, self.actor, self.entry);
        if let Some(path) = self.element_path.as_deref() {
            out.push_str(" path=");
            out.push_str(path);
        }
        if let Some(pos) = self.world_position {
            let _ = write!(out, " world=({:.2},{:.2},{:.2})", pos.x, pos.y, pos.z);
        }
        for prop in self.properties.iter().take(4) {
            let _ = write!(out, " {}={}", prop.key, prop.value.format_display());
        }
        Str::from_owned(out)
    }
}

fn kind_badge_colour(kind: ElementKind) -> Colour {
    match kind {
        ElementKind::Control | ElementKind::Widget | ElementKind::Text => INKS[2],
        ElementKind::Scene3d | ElementKind::Mesh | ElementKind::Scene2d => INKS[1],
        ElementKind::Light | ElementKind::Effect | ElementKind::Camera => INKS[3],
        ElementKind::Container | ElementKind::Slot | ElementKind::Unknown => INKS[0],
    }
}

/// Precomputed geometry and text runs for the X-ray hover highlight and callout card.
#[derive(Debug, Clone, PartialEq)]
struct HoverCallout {
    highlight_rect: Rect2,
    highlight_radius: f32,
    badge_colour: Colour,
    card_rect: Rect2,
    badge_rect: Rect2,
    badge_at: Vec2,
    badge_runs: Vec<Run>,
    title_at: Vec2,
    title_runs: Vec<Run>,
    rows_at: Vec2,
    rows_runs: Vec<Run>,
}

impl HoverCallout {
    #[allow(clippy::too_many_lines, reason = "computes highlight box, card placement, and styled runs together")]
    fn build(
        at: Vec2,
        hovered: Option<&HoveredInspect>,
        content: Rect2,
        hud_bottom: f32,
        scale: f32,
        ivory: Colour,
    ) -> Self {
        let mint = INKS[2];
        let muted = Colour::opaque(0.56, 0.61, 0.72);
        let p = at * scale;

        let (highlight_rect, highlight_radius, badge_text, badge_colour, title_text, rows, anchor_above) = hovered
            .map_or_else(
                || {
                    let r = 14.0 * scale;
                    let box_rect = Rect2 { min: Vec2::new(p.x - r, p.y - r), max: Vec2::new(p.x + r, p.y + r) };
                    let title = text!("probing ({:.0}, {:.0})…", at.x, at.y);
                    (box_rect, 5.0 * scale, "PROBE", mint, title, Vec::new(), false)
                },
                |target| {
                    let colour = kind_badge_colour(target.kind);
                    let mut rows: Vec<(Str, Str)> = Vec::new();
                    rows.push((Str::from_static("actor"), text!("{}#{}", target.actor, target.entry)));
                    if let Some(rect) = target.rect {
                        let w = (rect.width() / scale).round();
                        let h = (rect.height() / scale).round();
                        rows.push((Str::from_static("bounds"), text!("{w:.0}x{h:.0} px")));
                    }
                    if let Some(pos) = target.world_position {
                        rows.push((Str::from_static("world"), text!("({:.2}, {:.2}, {:.2})", pos.x, pos.y, pos.z)));
                    }
                    for prop in target.properties.iter().take(4) {
                        rows.push((prop.key.clone(), Str::from_owned(prop.value.format_display())));
                    }
                    if target.layer_count > 1 {
                        rows.push((Str::from_static("layers"), text!("{} stacked", target.layer_count)));
                    }
                    let pad = 2.0 * scale;
                    let (box_rect, box_radius, above) = target.rect.map_or_else(
                        || {
                            let r = 16.0 * scale;
                            (
                                Rect2 { min: Vec2::new(p.x - r, p.y - r), max: Vec2::new(p.x + r, p.y + r) },
                                5.0 * scale,
                                false,
                            )
                        },
                        |rect| {
                            let expanded = Rect2 {
                                min: Vec2::new(rect.min.x - pad, rect.min.y - pad),
                                max: Vec2::new(rect.max.x + pad, rect.max.y + pad),
                            };
                            let radius = if target.radius > 0.0 {
                                target.radius + pad
                            } else {
                                3.0 * scale
                            };
                            (expanded, radius, true)
                        },
                    );
                    (box_rect, box_radius, target.kind.badge(), colour, target.title.clone(), rows, above)
                },
            );

        #[allow(clippy::cast_precision_loss)]
        let badge_w = (badge_text.len() as f32).mul_add(6.8, 12.0) * scale;
        let badge_h = 17.0 * scale;
        #[allow(clippy::cast_precision_loss)]
        let header_w = (title_text.len() as f32).mul_add(6.8 * scale, 8.0_f32.mul_add(scale, badge_w));
        let mut max_row_chars = 0_usize;
        for (k, v) in &rows {
            max_row_chars = max_row_chars.max(k.len() + 2 + v.len());
        }
        #[allow(clippy::cast_precision_loss)]
        let rows_w = (max_row_chars as f32) * 6.4 * scale;
        let card_pad = 8.0 * scale;
        let row_h = 16.0 * scale;
        let card_w = card_pad.mul_add(2.0, header_w.max(rows_w).clamp(160.0 * scale, 420.0 * scale));
        #[allow(clippy::cast_precision_loss)]
        let card_h = if rows.is_empty() {
            card_pad.mul_add(1.5, badge_h)
        } else {
            (rows.len() as f32).mul_add(row_h, card_pad.mul_add(1.8, 6.0_f32.mul_add(scale, badge_h)))
        };

        let tx = if anchor_above {
            highlight_rect.min.x.min(content.max.x - card_w - 12.0 * scale).max(12.0 * scale)
        } else {
            (p.x + 22.0 * scale).min(content.max.x - card_w - 12.0 * scale).max(12.0 * scale)
        };
        let min_y = hud_bottom + 6.0 * scale;
        let max_y = (content.max.y - card_h - 8.0 * scale).max(min_y);
        let ty = if anchor_above {
            let above = highlight_rect.min.y - card_h - 8.0 * scale;
            if above >= min_y {
                above
            } else {
                (highlight_rect.max.y + 8.0 * scale).clamp(min_y, max_y)
            }
        } else {
            (p.y - 12.0 * scale).clamp(min_y, max_y)
        };

        let bx = tx + card_pad;
        let by = card_pad.mul_add(0.75, ty);
        let mut rows_runs = Vec::with_capacity(rows.len() * 3);
        for (index, (key, value)) in rows.into_iter().enumerate() {
            if index > 0 {
                rows_runs.push(Run::new(Str::from_static("\n"), muted));
            }
            rows_runs.push(Run::new(text!("{key}: "), muted));
            rows_runs.push(Run::new(value, ivory));
        }

        Self {
            highlight_rect,
            highlight_radius,
            badge_colour,
            card_rect: Rect2 { min: Vec2::new(tx, ty), max: Vec2::new(tx + card_w, ty + card_h) },
            badge_rect: Rect2 { min: Vec2::new(bx, by), max: Vec2::new(bx + badge_w, by + badge_h) },
            badge_at: Vec2::new(6.0_f32.mul_add(scale, bx), 2.5_f32.mul_add(scale, by)),
            badge_runs: vec![Run::new(Str::from_static(badge_text), badge_colour)],
            title_at: Vec2::new(8.0_f32.mul_add(scale, bx + badge_w), 2.0_f32.mul_add(scale, by)),
            title_runs: vec![Run::new(title_text, ivory)],
            rows_at: Vec2::new(bx, 6.0_f32.mul_add(scale, by + badge_h)),
            rows_runs,
        }
    }
}

/// Topmost universal GPU-picking X-ray overlay: transparent and click-through when inactive, and streams cursor
/// coordinates to `Desk` for `Renderer::InspectPixel` probing whenever `active` is true.
#[derive(Debug, Clone, PartialEq)]
pub struct InspectOverlay<E> {
    pub active: bool,
    pub stage_id: Str,
    pub left_inset: f32,
    pub top_inset: f32,
    pub hovered: Option<HoveredInspect>,
    pub drag_pos: Option<Vec2>,
    pub drag_target: Option<DockAnchor>,
    pub action: E,
}

impl<E: Event> Raising for InspectOverlay<E> {
    type Event = E;
}

impl<E: Event> Widget for InspectOverlay<E> {
    type State = CanvasState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    #[allow(clippy::too_many_lines, reason = "inspect overlay draws snap slots, hover callout, and HUD in one pass")]
    fn draw(&self, state: &CanvasState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let accent = INKS[1];
        let rose = INKS[0];
        let badge_bg = Colour::opaque(0.018, 0.022, 0.036);
        let ivory = Colour::opaque(0.955, 0.900, 0.840);
        let void_rect = Rect2 {
            min: Vec2::new(laid.content.min.x + self.left_inset * scale, laid.content.min.y + self.top_inset * scale),
            max: laid.content.max,
        };

        // Weighted magnetic flex-grid snap preview while dragging the composer's grip dimples.
        if let (Some(pt_log), Some(snapped)) = (self.drag_pos, self.drag_target) {
            let p = pt_log * scale;
            // Draw all 6 subtle snap-grid slots inside the unobstructed Void area (clear of Projects Sidebar & Titlebar).
            let (gx, _, _) = dock_gutters(void_rect.width() / scale, void_rect.height() / scale);
            let rail = Colour { alpha: 0.16, ..accent };
            for rx in [void_rect.min.x + gx * scale, void_rect.max.x - gx * scale] {
                draws.quad(Quad {
                    rect: Rect2 { min: Vec2::new(rx, void_rect.min.y), max: Vec2::new(rx + scale, void_rect.max.y) },
                    clip,
                    colour: rail,
                    border_width: 0.0,
                    border_colour: Colour::CLEAR,
                    radius: 0.0,
                    sample: Sample::Solid,
                });
            }
            for slot in DockAnchor::ALL {
                let rect = slot.preview_rect(void_rect, scale);
                let is_target = slot == snapped;
                draws.quad(Quad {
                    rect,
                    clip,
                    colour: if is_target {
                        Colour { alpha: 0.16, ..rose }
                    } else {
                        Colour { alpha: 0.05, ..accent }
                    },
                    border_width: if is_target {
                        2.0 * scale
                    } else {
                        1.0 * scale
                    },
                    border_colour: if is_target {
                        rose
                    } else {
                        Colour { alpha: 0.35, ..accent }
                    },
                    radius: 14.0 * scale,
                    sample: Sample::Solid,
                });
                let label = slot.label();
                #[allow(clippy::cast_precision_loss)]
                let lw = (label.len() as f32).mul_add(6.6, 16.0) * scale;
                let lh = 22.0 * scale;
                let lx = rect.min.x + (rect.width() - lw) * 0.5;
                let ly = rect.min.y + (rect.height() - lh) * 0.5;
                if is_target {
                    draws.quad(Quad {
                        rect: Rect2 { min: Vec2::new(lx, ly), max: Vec2::new(lx + lw, ly + lh) },
                        clip,
                        colour: Colour { alpha: 0.96, ..badge_bg },
                        border_width: 1.0 * scale,
                        border_colour: rose,
                        radius: 6.0 * scale,
                        sample: Sample::Solid,
                    });
                    draws.text(TextDraw {
                        at: Vec2::new(lx + 8.0 * scale, ly + 4.0 * scale),
                        clip,
                        font: Font::Mono,
                        size: 11.0 * scale,
                        wrap: Wrap::None,
                        align: Align::Left,
                        outline: Outline::None,
                        runs: vec![Run::new(Str::from_static(label), ivory)],
                    });
                }
            }
            // Grounded ghost card following the pointer 1:1 with gentle magnetic pull only near a slot's well.
            let slot_rect = snapped.preview_rect(void_rect, scale);
            let card_w = slot_rect.width();
            let card_h = slot_rect.height();
            let raw_min = Vec2::new(p.x - card_w * 0.5, p.y - 12.0 * scale);
            let dx = slot_rect.min.x - raw_min.x;
            let dy = slot_rect.min.y - raw_min.y;
            let dist = dx.hypot(dy);
            let pull = (1.0 - (dist / (180.0 * scale)).clamp(0.0, 1.0)).powi(2) * 0.45;
            let ghost_min = Vec2::new(raw_min.x + dx * pull, raw_min.y + dy * pull);
            draws.quad(Quad {
                rect: Rect2 { min: ghost_min, max: Vec2::new(ghost_min.x + card_w, ghost_min.y + card_h) },
                clip,
                colour: Colour { alpha: 0.25, ..ivory },
                border_width: 1.5 * scale,
                border_colour: rose,
                radius: 14.0 * scale,
                sample: Sample::Solid,
            });
            return;
        }

        if !self.active {
            return;
        }
        let mint = INKS[2];

        let inset = 6.0 * scale;
        let frame_rect = Rect2 {
            min: Vec2::new(laid.content.min.x + inset, laid.content.min.y + inset),
            max: Vec2::new(laid.content.max.x - inset, laid.content.max.y - inset),
        };
        let w_log = (laid.content.width() / scale).round();
        let h_log = (laid.content.height() / scale).round();
        let hud = text!(
            "X-RAY  Click any element or actor to attach · Esc exits  |  Stage: {} ({w_log:.0}x{h_log:.0})",
            self.stage_id
        );
        #[allow(clippy::cast_precision_loss)]
        let hud_w = (hud.len() as f32).mul_add(6.6, 18.0) * scale;
        let hud_h = 24.0 * scale;
        let hx = laid.content.min.x + (self.left_inset + 12.0) * scale;
        let hy = laid.content.min.y + (self.top_inset + 38.0) * scale;
        let hud_rect = Rect2 { min: Vec2::new(hx, hy), max: Vec2::new(hx + hud_w, hy + hud_h) };
        let shadow_colour = Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.42 };

        let callout = match *state {
            CanvasState::Hovering { at } => {
                Some(HoverCallout::build(at, self.hovered.as_ref(), laid.content, hy + hud_h, scale, ivory))
            }
            CanvasState::Idle | CanvasState::Drawing { .. } => None,
        };

        // Emit all solid quads in one contiguous run followed by a fixed set of 4 text layers so the overlay's
        // draw-layer count (and therefore its `Slot::Hit` entry index) never changes across hover transitions.
        draws.quad(Quad {
            rect: frame_rect,
            clip,
            colour: Colour { alpha: 0.02, ..mint },
            border_width: 1.5 * scale,
            border_colour: Colour { alpha: 0.55, ..mint },
            radius: 4.0 * scale,
            sample: Sample::Solid,
        });
        draws.quad(Quad {
            rect: Rect2 {
                min: Vec2::new(hud_rect.min.x - 1.0 * scale, hud_rect.min.y + 2.0 * scale),
                max: Vec2::new(hud_rect.max.x + 1.0 * scale, hud_rect.max.y + 4.0 * scale),
            },
            clip,
            colour: shadow_colour,
            border_width: 0.0,
            border_colour: Colour::CLEAR,
            radius: 6.0 * scale,
            sample: Sample::Solid,
        });
        draws.quad(Quad {
            rect: hud_rect,
            clip,
            colour: badge_bg,
            border_width: 1.0 * scale,
            border_colour: Colour { alpha: 0.85, ..mint },
            radius: 5.0 * scale,
            sample: Sample::Solid,
        });
        if let Some(callout) = &callout {
            draws.quad(Quad {
                rect: callout.highlight_rect,
                clip,
                colour: Colour { alpha: 0.16, ..callout.badge_colour },
                border_width: 2.0 * scale,
                border_colour: callout.badge_colour,
                radius: callout.highlight_radius,
                sample: Sample::Solid,
            });
            draws.quad(Quad {
                rect: callout.card_rect,
                clip,
                colour: badge_bg,
                border_width: 1.0 * scale,
                border_colour: callout.badge_colour,
                radius: 7.0 * scale,
                sample: Sample::Solid,
            });
            draws.quad(Quad {
                rect: callout.badge_rect,
                clip,
                colour: Colour { alpha: 0.22, ..callout.badge_colour },
                border_width: 1.0 * scale,
                border_colour: Colour { alpha: 0.75, ..callout.badge_colour },
                radius: 4.0 * scale,
                sample: Sample::Solid,
            });
        }

        draws.text(TextDraw {
            at: Vec2::new(hx + 9.0 * scale, hy + 5.0 * scale),
            clip,
            font: Font::Mono,
            size: 11.0 * scale,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
            runs: vec![Run::new(hud, ivory)],
        });

        let (badge_at, badge_runs, title_at, title_runs, rows_at, rows_runs) = if let Some(callout) = callout {
            (
                callout.badge_at,
                callout.badge_runs,
                callout.title_at,
                callout.title_runs,
                callout.rows_at,
                callout.rows_runs,
            )
        } else {
            let anchor = Vec2::new(hx, hy);
            (anchor, Vec::new(), anchor, Vec::new(), anchor, Vec::new())
        };
        draws.text(TextDraw {
            at: badge_at,
            clip,
            font: Font::Mono,
            size: 10.0 * scale,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
            runs: badge_runs,
        });
        draws.text(TextDraw {
            at: title_at,
            clip,
            font: Font::Mono,
            size: 11.0 * scale,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
            runs: title_runs,
        });
        draws.text(TextDraw {
            at: rows_at,
            clip,
            font: Font::Mono,
            size: 10.5 * scale,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
            runs: rows_runs,
        });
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
        let laid = input.laid();
        let scale = laid.scale.max(0.001);
        match pointing {
            Pointing::Moved { at } => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                let anchored = self.hovered.as_ref().is_some_and(|hovered| hovered.rect.is_some());
                let should_update = match *state {
                    CanvasState::Hovering { at: prev } if anchored => {
                        (prev - pt).length() >= HOVER_STATE_DEADBAND_PIXELS
                    }
                    CanvasState::Hovering { .. } | CanvasState::Idle | CanvasState::Drawing { .. } => true,
                };
                if should_update {
                    *state = CanvasState::Hovering { at: pt };
                }
                input.raise(Raised::data(self.action, &InspectAction::Hover(pt)));
            }
            Pointing::Left => {
                *state = CanvasState::Idle;
                input.raise(Raised::data(self.action, &InspectAction::Leave));
            }
            Pointing::Down { at, button: MouseButton::Main, .. } => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Idle;
                input.raise(Raised::data(self.action, &InspectAction::Pick(pt)));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_hovered_widget(rect: Rect2) -> HoveredInspect {
        HoveredInspect {
            kind: ElementKind::Control,
            title: Str::from_static("send_btn"),
            chip: Str::from_static("send_btn"),
            actor: ActorPath::new("aether.ui.cork_board/sabi.cost_card:0"),
            entry: 12,
            pass_label: Str::from_static("aether.render.interface"),
            element_path: Some(Str::from_static("0/2/1")),
            world_position: None,
            properties: vec![
                InspectProperty::text("path", Str::from_static("0/2/1")),
                InspectProperty::bool("interactive", true),
            ],
            rect: Some(rect),
            radius: 8.0,
            layer_count: 3,
            source: None,
        }
    }

    #[test]
    fn anchored_callout_is_invariant_to_cursor_position_inside_element() {
        let content = Rect2 { min: Vec2::ZERO, max: Vec2::new(1440.0, 900.0) };
        let widget_rect = Rect2 { min: Vec2::new(400.0, 260.0), max: Vec2::new(560.0, 310.0) };
        let hovered = sample_hovered_widget(widget_rect);
        let ivory = Colour::opaque(0.955, 0.900, 0.840);

        let first = HoverCallout::build(Vec2::new(405.0, 265.0), Some(&hovered), content, 96.0, 1.0, ivory);
        let second = HoverCallout::build(Vec2::new(555.0, 305.0), Some(&hovered), content, 96.0, 1.0, ivory);

        assert_eq!(first, second);
        assert!(first.card_rect.max.y < first.highlight_rect.min.y);
        assert!(first.card_rect.min.y >= 96.0 + 6.0);
        assert!(first.rows_runs.iter().any(|run| run.text.as_str() == "\n"));
    }

    #[test]
    fn anchored_callout_flips_below_highlight_when_near_hud_bar() {
        let content = Rect2 { min: Vec2::ZERO, max: Vec2::new(1440.0, 900.0) };
        let widget_rect = Rect2 { min: Vec2::new(200.0, 108.0), max: Vec2::new(360.0, 144.0) };
        let hovered = sample_hovered_widget(widget_rect);
        let ivory = Colour::opaque(0.955, 0.900, 0.840);

        let callout = HoverCallout::build(Vec2::new(240.0, 120.0), Some(&hovered), content, 96.0, 1.0, ivory);

        assert!(callout.card_rect.min.y > callout.highlight_rect.max.y);
        assert!(callout.card_rect.min.y >= 96.0 + 6.0);
    }
}
