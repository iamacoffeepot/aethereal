#![allow(clippy::suboptimal_flops, reason = "procedural canvas rendering prioritizes readability over FMA")]

//! Full-viewport transparent markup & introspection canvas for `Desk`: supports freehand `Pen`, crisp
//! `Arrow`, outline `Box`, spatial `Pick` pins (`:pin_N:`), and `Inspect` X-ray element/actor introspection (`Alt` or
//! toolbar button) showing live metadata tags and inserting structured `:actor/element:` references into the prompt.

use aethereal_data::ActorPath;
use aethereal_data::{Plain, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Wrap};
use aethereal_ui::Str;
use aethereal_ui::{
    Arrange, Axis, Capsule, Draws, Event, Input, Laid, Pointing, Quad, Raised, Raising, Sample, Style, TextDraw, Widget,
};
use aethereal_window::{Button as MouseButton, Cursor, ResizeDirection};

/// Four luminous Bloomery annotation ink colours (linear light): Sakura Rose, Iris Violet, Jade Mint, Warm Gold.
pub const INKS: [Colour; 4] = [
    Colour::opaque(0.672, 0.102, 0.274), // Sakura Rose (#d65a8f)
    Colour::opaque(0.386, 0.258, 0.955), // Iris Violet (#a78bfa)
    Colour::opaque(0.034, 0.651, 0.328), // Jade Mint (#34d399)
    Colour::opaque(0.955, 0.521, 0.019), // Warm Gold (#fbbf24)
];

/// Active interaction mode on the desk's markup & introspection canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.tool_mode")]
pub enum ToolMode {
    /// Normal pointer pass-through to the workspace board.
    #[default]
    None,
    /// Freehand ink pen.
    Pen,
    /// Directed annotation arrow.
    Arrow,
    /// Outline selection box.
    Box,
    /// Spatial pin: hover reticle + click drops a numbered `:pin_N:` marker and inserts its token into the prompt.
    Pick,
    /// X-ray introspection mode (`Alt` or toolbar button): highlights UI / actor layers with type & coordinate
    /// metadata and inserts a structured `:ref:` identifier on click.
    Inspect,
}

impl ToolMode {
    /// Whether this mode captures pointer events on the viewport canvas.
    #[must_use]
    pub const fn captures(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Whether this mode is one of the three paint tools (`Pen`, `Arrow`, `Box`).
    #[must_use]
    pub const fn is_paint(self) -> bool {
        matches!(self, Self::Pen | Self::Arrow | Self::Box)
    }
}

pub use aethereal_bloomery_views::{PickPin, PinTarget, Stroke};

/// Per-widget pointer tracking state for [`MarkupCanvas`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "bloomery.canvas_state")]
pub enum CanvasState {
    #[default]
    Idle,
    Drawing {
        last: Vec2,
    },
    Hovering {
        at: Vec2,
    },
}

/// Six flex-grid docking anchors where the composer bar & chat column can snap cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.dock_anchor")]
pub enum DockAnchor {
    #[default]
    BottomCenter,
    BottomLeft,
    BottomRight,
    TopCenter,
    LeftCenter,
    RightCenter,
}

impl DockAnchor {
    /// All six flex-grid slots in display order.
    pub const ALL: [Self; 6] =
        [Self::TopCenter, Self::LeftCenter, Self::RightCenter, Self::BottomLeft, Self::BottomCenter, Self::BottomRight];

    /// Human-readable slot name shown inside the magnetic snap target during drag.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::BottomCenter => "Bottom Center",
            Self::BottomLeft => "Bottom Left",
            Self::BottomRight => "Bottom Right",
            Self::TopCenter => "Top Center (chat below)",
            Self::LeftCenter => "Left Rail",
            Self::RightCenter => "Right Rail",
        }
    }

    /// Whether chat messages should flow BELOW the composer bar instead of rising above it.
    #[must_use]
    pub const fn chat_below(self) -> bool {
        matches!(self, Self::TopCenter)
    }

    /// Computes the nearest flex-grid anchor for logical pointer coordinate `pt` within viewport `(vw, vh)`.
    #[must_use]
    pub fn nearest(pt: Vec2, vw: f32, vh: f32) -> Self {
        let nx = (pt.x / vw.max(1.0)).clamp(0.0, 1.0);
        let ny = (pt.y / vh.max(1.0)).clamp(0.0, 1.0);
        if ny < 0.28 {
            Self::TopCenter
        } else if ny > 0.66 {
            if nx < 0.34 {
                Self::BottomLeft
            } else if nx > 0.66 {
                Self::BottomRight
            } else {
                Self::BottomCenter
            }
        } else if nx < 0.38 {
            Self::LeftCenter
        } else if nx > 0.62 {
            Self::RightCenter
        } else {
            Self::BottomCenter
        }
    }

    /// Target preview card rectangle in screen pixels for this anchor inside `viewport`.
    pub fn preview_rect(self, viewport: Rect2, scale: f32) -> Rect2 {
        let s = scale.max(0.001);
        let (gx, gt, gb) = dock_gutters(viewport.width() / s, viewport.height() / s);
        let pad_x = gx * scale;
        let pad_top = gt * scale;
        let pad_bottom = gb * scale;
        let usable_w = (viewport.width() - pad_x * 2.0).max(200.0);
        let slot_max_w = ((usable_w - 24.0 * scale) / 3.0).max(160.0 * scale);
        let card_w = (580.0 * scale).min(slot_max_w).min(usable_w);
        let card_h = 96.0 * scale;
        let cx = viewport.min.x + (viewport.width() - card_w) * 0.5;
        let cy = viewport.min.y + (viewport.height() - card_h) * 0.5;
        let x = match self {
            Self::BottomLeft | Self::LeftCenter => viewport.min.x + pad_x,
            Self::BottomRight | Self::RightCenter => viewport.max.x - pad_x - card_w,
            Self::BottomCenter | Self::TopCenter => cx,
        };
        let y = match self {
            Self::TopCenter => viewport.min.y + pad_top,
            Self::LeftCenter | Self::RightCenter => cy,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => viewport.max.y - pad_bottom - card_h,
        };
        Rect2 { min: Vec2::new(x, y), max: Vec2::new(x + card_w, y + card_h) }
    }
}

/// Generous outer breathing gutters `(horizontal, top, bottom)` in logical pixels so docked elements and magnetic
/// snap slots never crowd or suffocate against the window edges.
#[must_use]
pub fn dock_gutters(vw: f32, vh: f32) -> (f32, f32, f32) {
    let gx = if vw > 100.0 {
        (vw * 0.055).clamp(48.0, 112.0)
    } else {
        64.0
    };
    let gt = if vh > 100.0 {
        (vh * 0.04).clamp(32.0, 52.0)
    } else {
        36.0
    };
    let gb = if vh > 100.0 {
        (vh * 0.03).clamp(26.0, 40.0)
    } else {
        32.0
    };
    (gx, gt, gb)
}

/// Live GPU-picked X-ray target under the cursor, resolved via `Renderer::InspectPixel` and optional
/// `EntryDescriber` across UI screens, WASM guest screens, and 2D/3D game/scene actors.
#[derive(Debug, Clone, PartialEq)]
pub struct HoveredInspect {
    /// Short domain badge (`"UI"` or `"3D"`).
    pub glyph: Str,
    /// Compact chip summary label (e.g. `send_btn`, `pong#3`).
    pub chip: Str,
    /// Full owning actor path from GPU picking.
    pub actor: ActorPath,
    /// Zero-based index into `actor`'s draw list.
    pub entry: u32,
    /// Pass label that drew this entry (e.g. `"aether.render.interface"`, `"aether.render.main"`).
    pub pass_label: Str,
    /// Optional structural element path within the actor (e.g. UI `KeyPath`).
    pub element_path: Option<Str>,
    /// Detailed metadata summary for tooltips and prompt attachments.
    pub detail: Str,
    /// Highlight bounding box in window surface pixels, when reported by `EntryDescriber`.
    pub rect: Option<Rect2>,
    /// Number of GPU-picked layers underneath the cursor.
    pub layer_count: u32,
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
        draws.quad(Quad {
            rect: frame_rect,
            clip,
            colour: Colour { alpha: 0.02, ..mint },
            border_width: 1.5 * scale,
            border_colour: Colour { alpha: 0.55, ..mint },
            radius: 4.0 * scale,
            sample: Sample::Solid,
        });

        let w_log = (laid.content.width() / scale).round();
        let h_log = (laid.content.height() / scale).round();
        let hud = text!(
            "X-RAY  Click any element or actor to attach · Esc exits  |  Stage: {} ({w_log:.0}x{h_log:.0})",
            self.stage_id
        );
        #[allow(clippy::cast_precision_loss)]
        let hud_w = (hud.len() as f32).mul_add(6.6, 16.0) * scale;
        let hud_h = 22.0 * scale;
        let hx = laid.content.min.x + (self.left_inset + 12.0) * scale;
        let hy = laid.content.min.y + (self.top_inset + 38.0) * scale;
        draws.quad(Quad {
            rect: Rect2 { min: Vec2::new(hx, hy), max: Vec2::new(hx + hud_w, hy + hud_h) },
            clip,
            colour: Colour { alpha: 0.94, ..badge_bg },
            border_width: 1.0 * scale,
            border_colour: Colour { alpha: 0.78, ..mint },
            radius: 4.0 * scale,
            sample: Sample::Solid,
        });
        draws.text(TextDraw {
            at: Vec2::new(hx + 8.0 * scale, hy + 4.0 * scale),
            clip,
            font: Font::Mono,
            size: 11.0 * scale,
            wrap: Wrap::None,
            align: Align::Left,
            outline: Outline::None,
            runs: vec![Run::new(hud, ivory)],
        });

        if let CanvasState::Hovering { at } = *state {
            let p = at * scale;
            let (hl_rect, tip, anchor_above) = self.hovered.as_ref().map_or_else(
                || {
                    let r = 14.0 * scale;
                    let box_rect = Rect2 { min: Vec2::new(p.x - r, p.y - r), max: Vec2::new(p.x + r, p.y + r) };
                    let label = text!("probing ({:.0}, {:.0})...", at.x, at.y);
                    (box_rect, label, false)
                },
                |target| {
                    let layers_suffix = if target.layer_count > 1 {
                        format!(" · {} layers", target.layer_count)
                    } else {
                        String::new()
                    };
                    target.rect.map_or_else(
                        || {
                            let r = 16.0 * scale;
                            let box_rect = Rect2 { min: Vec2::new(p.x - r, p.y - r), max: Vec2::new(p.x + r, p.y + r) };
                            let label = text!(
                                "[{}] {}  ·  {}#{}  ({}){layers_suffix}",
                                target.glyph,
                                target.chip,
                                target.actor,
                                target.entry,
                                target.pass_label
                            );
                            (box_rect, label, false)
                        },
                        |rect| {
                            let target_w = (rect.width() / scale).round();
                            let target_h = (rect.height() / scale).round();
                            let pad = 2.0 * scale;
                            let expanded = Rect2 {
                                min: Vec2::new(rect.min.x - pad, rect.min.y - pad),
                                max: Vec2::new(rect.max.x + pad, rect.max.y + pad),
                            };
                            let label = text!(
                                "[{}] {}  ·  {}#{}  {:.0}x{:.0}{layers_suffix}",
                                target.glyph,
                                target.chip,
                                target.actor,
                                target.entry,
                                target_w,
                                target_h
                            );
                            (expanded, label, true)
                        },
                    )
                },
            );

            draws.quad(Quad {
                rect: hl_rect,
                clip,
                colour: Colour { alpha: 0.16, ..mint },
                border_width: 2.0 * scale,
                border_colour: mint,
                radius: 5.0 * scale,
                sample: Sample::Solid,
            });

            #[allow(clippy::cast_precision_loss)]
            let tw = (tip.len() as f32).mul_add(6.7, 14.0) * scale;
            let th = 22.0 * scale;
            let tx = if anchor_above {
                (hl_rect.min.x).min(laid.content.max.x - tw - 12.0 * scale).max(12.0 * scale)
            } else {
                (p.x + 22.0 * scale).min(laid.content.max.x - tw - 12.0 * scale).max(12.0 * scale)
            };
            let ty = if anchor_above {
                let above = hl_rect.min.y - th - 8.0 * scale;
                if above > hy + hud_h + 6.0 * scale {
                    above
                } else {
                    hl_rect.max.y + 8.0 * scale
                }
            } else {
                (p.y - 12.0 * scale).max(hy + hud_h + 8.0 * scale)
            };
            draws.quad(Quad {
                rect: Rect2 { min: Vec2::new(tx, ty), max: Vec2::new(tx + tw, ty + th) },
                clip,
                colour: Colour { alpha: 0.95, ..badge_bg },
                border_width: 1.0 * scale,
                border_colour: mint,
                radius: 6.0 * scale,
                sample: Sample::Solid,
            });
            draws.text(TextDraw {
                at: Vec2::new(tx + 7.0 * scale, ty + 4.0 * scale),
                clip,
                font: Font::Mono,
                size: 11.0 * scale,
                wrap: Wrap::None,
                align: Align::Left,
                outline: Outline::None,
                runs: vec![Run::new(tip, ivory)],
            });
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
        let laid = input.laid();
        let scale = laid.scale.max(0.001);
        match pointing {
            Pointing::Moved { at } => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Hovering { at: pt };
                input.raise(Raised::Text(self.action, format!("ih:{:.1},{:.1}", pt.x, pt.y)));
            }
            Pointing::Left => {
                *state = CanvasState::Idle;
                input.raise(Raised::Text(self.action, String::from("ix:0")));
            }
            Pointing::Down { at, button: MouseButton::Main, .. } => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Idle;
                input.raise(Raised::Text(self.action, format!("ip:{:.1},{:.1}", pt.x, pt.y)));
            }
            _ => {}
        }
    }
}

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
                input.raise(Raised::Text(self.action, String::from("stage_click")));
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
                    input.raise(Raised::Text(self.action, format!("p:{:.1},{:.1}", pt.x, pt.y)));
                }
                _ => {}
            }
            return;
        }

        match (pointing, *state) {
            (Pointing::Down { at, button: MouseButton::Main, .. }, _) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Drawing { last: pt };
                input.raise(Raised::Text(self.action, format!("d:{:.1},{:.1}", pt.x, pt.y)));
            }
            (Pointing::Moved { at }, CanvasState::Drawing { last }) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                let dx = pt.x - last.x;
                let dy = pt.y - last.y;
                if dx.mul_add(dx, dy * dy) >= 9.0 {
                    *state = CanvasState::Drawing { last: pt };
                    input.raise(Raised::Text(self.action, format!("m:{:.1},{:.1}", pt.x, pt.y)));
                }
            }
            (Pointing::Up { at, button: MouseButton::Main, .. }, CanvasState::Drawing { .. }) => {
                let pt = Vec2::new(at.x / scale, at.y / scale);
                *state = CanvasState::Idle;
                input.raise(Raised::Text(self.action, format!("u:{:.1},{:.1}", pt.x, pt.y)));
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

/// Invisible full-viewport click-outside catcher mounted beneath open floating popovers (such as the Stage Dropdown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClickDismiss<E> {
    pub dismiss: E,
}

impl<E: Event> Raising for ClickDismiss<E> {
    type Event = E;
}

impl<E: Event> Widget for ClickDismiss<E> {
    type State = aethereal_ui::Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &aethereal_ui::Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &aethereal_ui::Stateless) -> Pointer {
        Pointer::Blocks(Cursor::Default)
    }

    fn pointed(&self, _: &mut aethereal_ui::Stateless, pointing: Pointing, input: &mut Input<'_, '_>) {
        if matches!(pointing, Pointing::Down { button: MouseButton::Main, .. }) {
            input.raise(Raised::Event(self.dismiss));
        }
    }
}

/// Interactive hover/drag state for [`GripHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.grip_state")]
pub enum GripState {
    #[default]
    Idle,
    Hovered,
    Dragging,
}

/// Tactile 3-dot drag handle along the rim of the floating Void card: drag to magnetically snap across the six
/// flex-grid anchors, double-click to reset to the centered/default anchor.
#[derive(Debug, Clone, PartialEq)]
pub struct GripHandle<E> {
    pub colour: Colour,
    pub hover_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for GripHandle<E> {
    type Event = E;
}

impl<E: Event> Widget for GripHandle<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &GripState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let col = match state {
            GripState::Idle => self.colour,
            GripState::Hovered | GripState::Dragging => self.hover_colour,
        };
        let cx = (laid.rect.min.x + laid.rect.max.x) * 0.5;
        let cy = (laid.rect.min.y + laid.rect.max.y) * 0.5;
        let dot = 1.25 * scale;
        let step_x = 6.5 * scale;
        for idx in [-1.0_f32, 0.0, 1.0] {
            let x = cx + idx * step_x;
            draws.quad(Quad {
                rect: Rect2 { min: Vec2::new(x - dot, cy - dot), max: Vec2::new(x + dot, cy + dot) },
                clip,
                colour: col,
                border_width: 0.0,
                border_colour: col,
                radius: dot,
                sample: Sample::Solid,
            });
        }
    }

    fn pointer(&self, _state: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::EwResize)
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
            }
            Pointing::Down { at, button: MouseButton::Main, presses } => {
                if presses >= 2 {
                    *state = GripState::Hovered;
                    input.raise(Raised::Text(self.action, String::from("g:reset")));
                    return;
                }
                let pt = input.screen_logical(at);
                *state = GripState::Dragging;
                input.raise(Raised::Text(self.action, format!("g:d:{:.1},{:.1}", pt.x, pt.y)));
            }
            Pointing::Moved { at } => {
                if *state == GripState::Dragging {
                    let pt = input.screen_logical(at);
                    input.raise(Raised::Text(self.action, format!("g:m:{:.1},{:.1}", pt.x, pt.y)));
                }
            }
            Pointing::Up { at, button: MouseButton::Main, over } if *state == GripState::Dragging => {
                let pt = input.screen_logical(at);
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                input.raise(Raised::Text(self.action, format!("g:u:{:.1},{:.1}", pt.x, pt.y)));
            }
            _ => {}
        }
    }
}

/// Interactive vertical edge resize handle for the docked Studio rail: drag left/right to widen or narrow the rail
/// (clamped to a minimum of `SIDEBAR_WIDTH_PIXELS`), or double-click to reset to default width.
#[derive(Debug, Clone, PartialEq)]
pub struct ResizeHandle<E> {
    pub tag: char,
    pub colour: Colour,
    pub hover_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for ResizeHandle<E> {
    type Event = E;
}

impl<E: Event> Widget for ResizeHandle<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &GripState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let active = matches!(state, GripState::Hovered | GripState::Dragging);
        let col = if active {
            self.hover_colour
        } else {
            self.colour
        };
        let cx = (laid.rect.min.x + laid.rect.max.x) * 0.5;
        let half_w = if active {
            1.25 * scale
        } else {
            0.5 * scale
        };
        draws.quad(Quad {
            rect: Rect2 { min: Vec2::new(cx - half_w, laid.rect.min.y), max: Vec2::new(cx + half_w, laid.rect.max.y) },
            clip,
            colour: col,
            border_width: 0.0,
            border_colour: col,
            radius: 0.0,
            sample: Sample::Solid,
        });
    }

    fn pointer(&self, _state: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::EwResize)
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
            }
            Pointing::Down { at, button: MouseButton::Main, presses } => {
                if presses >= 2 {
                    *state = GripState::Hovered;
                    input.raise(Raised::Text(self.action, format!("{}:reset", self.tag)));
                    return;
                }
                let pt = input.screen_logical(at);
                *state = GripState::Dragging;
                input.raise(Raised::Text(self.action, format!("{}:d:{:.1}", self.tag, pt.x)));
            }
            Pointing::Moved { at } => {
                if *state == GripState::Dragging {
                    let pt = input.screen_logical(at);
                    input.raise(Raised::Text(self.action, format!("{}:m:{:.1}", self.tag, pt.x)));
                }
            }
            Pointing::Up { at, button: MouseButton::Main, over } if *state == GripState::Dragging => {
                let pt = input.screen_logical(at);
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                input.raise(Raised::Text(self.action, format!("{}:u:{:.1}", self.tag, pt.x)));
            }
            _ => {}
        }
    }
}

/// Empty widget state for stateless window chrome hit strips.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.no_state")]
pub struct NoState;

/// Transparent interactive drag strip for the custom Studio titlebar: single-press hands off to native window drag,
/// double-click toggles maximized/windowed mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitlebarDrag<E> {
    pub action: E,
}

impl<E: Event> Raising for TitlebarDrag<E> {
    type Event = E;
}

impl<E: Event> Widget for TitlebarDrag<E> {
    type State = NoState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &NoState, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &NoState) -> Pointer {
        Pointer::Blocks(Cursor::Default)
    }

    fn pointed(&self, _: &mut NoState, pointing: Pointing, input: &mut Input<'_, '_>) {
        if let Pointing::Down { button: MouseButton::Main, presses, .. } = pointing {
            if presses >= 2 {
                input.raise(Raised::Text(self.action, String::from("w:max")));
            } else {
                input.raise(Raised::Text(self.action, String::from("w:drag")));
            }
        }
    }
}

/// Perimeter hit zone for native border/corner resizing of the borderless Studio window, also painting its crisp
/// 1px architectural outer rim without placing a solid overlay across the window interior.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowResizeEdge<E> {
    pub direction: ResizeDirection,
    pub rim_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for WindowResizeEdge<E> {
    type Event = E;
}

impl<E: Event> Widget for WindowResizeEdge<E> {
    type State = NoState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &NoState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let rim = laid.scale.max(1.0);
        let r = laid.rect;
        let mut paint = |rect: Rect2| {
            draws.quad(Quad {
                rect,
                clip: laid.clip,
                colour: self.rim_colour,
                border_width: 0.0,
                border_colour: self.rim_colour,
                radius: 0.0,
                sample: Sample::Solid,
            });
        };
        match self.direction {
            ResizeDirection::North => paint(Rect2 { min: r.min, max: Vec2::new(r.max.x, r.min.y + rim) }),
            ResizeDirection::South => paint(Rect2 { min: Vec2::new(r.min.x, r.max.y - rim), max: r.max }),
            ResizeDirection::West => paint(Rect2 { min: r.min, max: Vec2::new(r.min.x + rim, r.max.y) }),
            ResizeDirection::East => paint(Rect2 { min: Vec2::new(r.max.x - rim, r.min.y), max: r.max }),
            ResizeDirection::NorthWest => {
                paint(Rect2 { min: r.min, max: Vec2::new(r.max.x, r.min.y + rim) });
                paint(Rect2 { min: r.min, max: Vec2::new(r.min.x + rim, r.max.y) });
            }
            ResizeDirection::NorthEast => {
                paint(Rect2 { min: r.min, max: Vec2::new(r.max.x, r.min.y + rim) });
                paint(Rect2 { min: Vec2::new(r.max.x - rim, r.min.y), max: r.max });
            }
            ResizeDirection::SouthWest => {
                paint(Rect2 { min: Vec2::new(r.min.x, r.max.y - rim), max: r.max });
                paint(Rect2 { min: r.min, max: Vec2::new(r.min.x + rim, r.max.y) });
            }
            ResizeDirection::SouthEast => {
                paint(Rect2 { min: Vec2::new(r.min.x, r.max.y - rim), max: r.max });
                paint(Rect2 { min: Vec2::new(r.max.x - rim, r.min.y), max: r.max });
            }
        }
    }

    fn pointer(&self, _: &NoState) -> Pointer {
        let cursor = match self.direction {
            ResizeDirection::North | ResizeDirection::South => Cursor::NsResize,
            ResizeDirection::East | ResizeDirection::West => Cursor::EwResize,
            ResizeDirection::NorthWest | ResizeDirection::SouthEast => Cursor::NwseResize,
            ResizeDirection::NorthEast | ResizeDirection::SouthWest => Cursor::NeswResize,
        };
        Pointer::Blocks(cursor)
    }

    fn pointed(&self, _: &mut NoState, pointing: Pointing, input: &mut Input<'_, '_>) {
        if let Pointing::Down { button: MouseButton::Main, .. } = pointing {
            let code = match self.direction {
                ResizeDirection::North => "w:rs:n",
                ResizeDirection::South => "w:rs:s",
                ResizeDirection::East => "w:rs:e",
                ResizeDirection::West => "w:rs:w",
                ResizeDirection::NorthEast => "w:rs:ne",
                ResizeDirection::NorthWest => "w:rs:nw",
                ResizeDirection::SouthEast => "w:rs:se",
                ResizeDirection::SouthWest => "w:rs:sw",
            };
            input.raise(Raised::Text(self.action, String::from(code)));
        }
    }
}

/// Hover-aware button widget whose background shifts to a bespoke `hover_bg` / `press_bg` colour on interaction
/// (used for the window close button: neutral when idle, red fill with white glyph on hover).
#[derive(Debug, Clone, PartialEq)]
pub struct HoverButton<E> {
    pub hover_bg: Colour,
    pub press_bg: Colour,
    pub click: E,
}

impl<E: Event> Raising for HoverButton<E> {
    type Event = E;
}

impl<E: Event> Widget for HoverButton<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Stack
    }

    fn draw(&self, state: &GripState, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let bg = match state {
            GripState::Idle => style.background,
            GripState::Hovered => self.hover_bg,
            GripState::Dragging => self.press_bg,
        };
        if bg.alpha > 0.0 {
            draws.quad(Quad {
                rect: laid.rect,
                clip: laid.clip,
                colour: bg,
                border_width: 0.0,
                border_colour: Colour::CLEAR,
                radius: style.radius * laid.scale.max(0.001),
                sample: Sample::Solid,
            });
        }
    }

    fn pointer(&self, _: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn presses_within(&self) -> bool {
        true
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
            }
            Pointing::Down { button: MouseButton::Main, .. } => {
                *state = GripState::Dragging;
            }
            Pointing::Up { button: MouseButton::Main, over, .. } if *state == GripState::Dragging => {
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                if over {
                    input.raise(Raised::Event(self.click));
                }
            }
            _ => {}
        }
    }
}

/// Hover-tracking horizontal project row container that highlights its full rounded box as one cohesive row whenever
/// the pointer is over the row body or any nested [`HoverRowChildButton`], and triggers `click` on press-release.
#[derive(Debug, Clone, PartialEq)]
pub struct HoverRow<E> {
    pub row_id: u64,
    pub hover_bg: Colour,
    pub press_bg: Colour,
    pub hovered: bool,
    pub click: E,
    pub hover: E,
}

impl<E: Event> Raising for HoverRow<E> {
    type Event = E;
}

impl<E: Event> Widget for HoverRow<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Flex(Axis::Row)
    }

    fn draw(&self, state: &GripState, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let overlay = if *state == GripState::Dragging {
            self.press_bg
        } else if self.hovered || *state == GripState::Hovered {
            self.hover_bg
        } else {
            Colour::CLEAR
        };
        if overlay.alpha > 0.0 {
            draws.quad(Quad {
                rect: laid.rect,
                clip: laid.clip,
                colour: overlay,
                border_width: 0.0,
                border_colour: Colour::CLEAR,
                radius: style.radius * laid.scale.max(0.001),
                sample: Sample::Solid,
            });
        }
    }

    fn pointer(&self, _: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn presses_within(&self) -> bool {
        true
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
                input.raise(Raised::Text(self.hover, format!("ph:e:{}:0", self.row_id)));
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
                input.raise(Raised::Text(self.hover, format!("ph:l:{}:0", self.row_id)));
            }
            Pointing::Down { button: MouseButton::Main, .. } => {
                *state = GripState::Dragging;
            }
            Pointing::Up { button: MouseButton::Main, over, .. } if *state == GripState::Dragging => {
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                if over {
                    input.raise(Raised::Event(self.click));
                }
            }
            _ => {}
        }
    }
}

/// Secondary icon button nested inside a [`HoverRow`]: stays borderless at rest, propagates hover enter/leave events
/// so the parent row stays cohesively highlighted, and raises `click` on press-release.
#[derive(Debug, Clone, PartialEq)]
pub struct HoverRowChildButton<E> {
    pub row_id: u64,
    pub part: u8,
    pub hover_bg: Colour,
    pub press_bg: Colour,
    pub click: E,
    pub hover: E,
}

impl<E: Event> Raising for HoverRowChildButton<E> {
    type Event = E;
}

impl<E: Event> Widget for HoverRowChildButton<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Stack
    }

    fn draw(&self, state: &GripState, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let overlay = match state {
            GripState::Idle => Colour::CLEAR,
            GripState::Hovered => self.hover_bg,
            GripState::Dragging => self.press_bg,
        };
        if overlay.alpha > 0.0 {
            draws.quad(Quad {
                rect: laid.rect,
                clip: laid.clip,
                colour: overlay,
                border_width: 0.0,
                border_colour: Colour::CLEAR,
                radius: style.radius * laid.scale.max(0.001),
                sample: Sample::Solid,
            });
        }
    }

    fn pointer(&self, _: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn presses_within(&self) -> bool {
        true
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
                input.raise(Raised::Text(self.hover, format!("ph:e:{}:{}", self.row_id, self.part)));
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
                input.raise(Raised::Text(self.hover, format!("ph:l:{}:{}", self.row_id, self.part)));
            }
            Pointing::Down { button: MouseButton::Main, .. } => {
                *state = GripState::Dragging;
            }
            Pointing::Up { button: MouseButton::Main, over, .. } if *state == GripState::Dragging => {
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                if over {
                    input.raise(Raised::Event(self.click));
                }
            }
            _ => {}
        }
    }
}

/// Interactive drag-strip handle for repositioning the floating Void-mode Studio Drawer anywhere on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawerDragHandle<E> {
    pub colour: Colour,
    pub hover_colour: Colour,
    pub action: E,
}

impl<E: Event> Raising for DrawerDragHandle<E> {
    type Event = E;
}

impl<E: Event> Widget for DrawerDragHandle<E> {
    type State = GripState;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &GripState, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let scale = laid.scale.max(0.001);
        let clip = laid.clip;
        let col = match state {
            GripState::Idle => self.colour,
            GripState::Hovered | GripState::Dragging => self.hover_colour,
        };
        let cx = (laid.rect.min.x + laid.rect.max.x) * 0.5;
        let cy = (laid.rect.min.y + laid.rect.max.y) * 0.5;
        let dot = 1.2 * scale;
        let step_x = 5.5 * scale;
        for idx in [-1.0_f32, 0.0, 1.0] {
            let x = cx + idx * step_x;
            draws.quad(Quad {
                rect: Rect2 { min: Vec2::new(x - dot, cy - dot), max: Vec2::new(x + dot, cy + dot) },
                clip,
                colour: col,
                border_width: 0.0,
                border_colour: col,
                radius: dot,
                sample: Sample::Solid,
            });
        }
    }

    fn pointer(&self, _: &GripState) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn pointed(&self, state: &mut GripState, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => {
                if *state != GripState::Dragging {
                    *state = GripState::Hovered;
                }
            }
            Pointing::Left => {
                if *state != GripState::Dragging {
                    *state = GripState::Idle;
                }
            }
            Pointing::Down { at, button: MouseButton::Main, presses } => {
                if presses >= 2 {
                    *state = GripState::Hovered;
                    input.raise(Raised::Text(self.action, String::from("v:reset")));
                    return;
                }
                let pt = input.screen_logical(at);
                *state = GripState::Dragging;
                input.raise(Raised::Text(self.action, format!("v:d:{:.1},{:.1}", pt.x, pt.y)));
            }
            Pointing::Moved { at } => {
                if *state == GripState::Dragging {
                    let pt = input.screen_logical(at);
                    input.raise(Raised::Text(self.action, format!("v:m:{:.1},{:.1}", pt.x, pt.y)));
                }
            }
            Pointing::Up { at, button: MouseButton::Main, over } if *state == GripState::Dragging => {
                let pt = input.screen_logical(at);
                *state = if over {
                    GripState::Hovered
                } else {
                    GripState::Idle
                };
                input.raise(Raised::Text(self.action, format!("v:u:{:.1},{:.1}", pt.x, pt.y)));
            }
            _ => {}
        }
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
