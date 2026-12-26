//! Interactive zoom-and-pan picture canvas primitive rendered inside [`LightboxLayer`](super::LightboxLayer).
//!
//! Exposes its [`Pixels`] through [`Widget::picture`] so the screen's `screen/pictures` pipeline uploads and releases
//! the GPU texture automatically (ADR-0056), draws the zoomed and panned picture clipped cleanly to the stage box,
//! consumes pointer wheel turns for smooth zoom, and tracks bounded drag-to-pan in widget state.

use super::state::{
    LIGHTBOX_PAN_EPSILON_PIXELS, LIGHTBOX_ZOOM_EPSILON, LIGHTBOX_ZOOM_STEP_FACTOR, LightboxAction, LightboxFitMode,
    clamp_pan_to_stage, clamp_zoom, displayed_size, max_pan_extent,
};
use crate::fonts::Measuring;
use crate::input::{Event, Input, Pointing, Raised, Raises, Raising, Used, is_carry_tag};
use crate::pixels::Pixels;
use crate::style::Style;
use crate::widget::{Arrange, Draws, Laid, Offer, Offered, Quad, Sample, Slices, Widget};
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_window::{Button, Cursor};

/// Default fallback canvas width in logical pixels when layout offers no definite size.
const FALLBACK_WIDTH_PIXELS: f32 = 320.0;

/// Default fallback canvas height in logical pixels when layout offers no definite size.
const FALLBACK_HEIGHT_PIXELS: f32 = 200.0;

/// Logical wheel delta corresponding to one standard scroll notch (matching `aethereal-window`).
const WHEEL_LINE_PIXELS: f32 = 40.0;

/// Maximum wheel zoom steps applied by a single wheel event.
const MAX_WHEEL_STEPS: f32 = 4.0;

/// Drag phase of [`LightboxCanvas`], avoiding nullable state.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.ui.lightbox_canvas_drag")]
pub enum CanvasDrag {
    /// Resting; pointer drag is not active.
    #[default]
    Idle,
    /// Primary pointer button is dragging the canvas.
    Dragging { last_surface_pixels: Vec2, pan_logical_pixels: Vec2 },
}

/// Persistent interaction state kept by key for [`LightboxCanvas`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.ui.lightbox_canvas_state")]
pub struct LightboxCanvasState {
    pub drag: CanvasDrag,
}

/// Interactive picture viewport inside [`LightboxLayer`](super::LightboxLayer) supporting wheel zoom and bounded drag-to-pan.
#[derive(Debug, Clone, PartialEq)]
pub struct LightboxCanvas<E> {
    pub pixels: Pixels,
    pub zoom: f32,
    pub pan: Vec2,
    pub fit_mode: LightboxFitMode,
    pub action: Raises<E>,
}

impl<E: Event> LightboxCanvas<E> {
    fn natural_logical_pixels(&self) -> Vec2 {
        let (width, height) = self.pixels.size();
        // A picture's sides are bounded by MOST_SIDE (8192), which f32 represents exactly.
        #[allow(clippy::cast_precision_loss)]
        let size = Vec2::new(width as f32, height as f32);

        size
    }

    fn raise_action(&self, action: LightboxAction, input: &mut Input<'_, '_>) {
        if let Raises::Event(event) = self.action {
            input.raise(Raised::data(event, &action));
        }
    }
}

impl<E: Event> Raising for LightboxCanvas<E> {
    type Event = E;
}

impl<E: Event> Widget for LightboxCanvas<E> {
    type State = LightboxCanvasState;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, other: &Self) -> bool {
        self.pixels.size() == other.pixels.size()
    }

    fn picture(&self) -> Option<&Pixels> {
        Some(&self.pixels)
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let scale = measuring.scale();
        let width = match offer.width {
            Offered::Exactly(width) | Offered::AtMost(width) => width.max(0.0),
            Offered::MinContent | Offered::MaxContent => FALLBACK_WIDTH_PIXELS * scale,
        };
        let height = match offer.height {
            Offered::Exactly(height) | Offered::AtMost(height) => height.max(0.0),
            Offered::MinContent | Offered::MaxContent => FALLBACK_HEIGHT_PIXELS * scale,
        };

        Vec2::new(width, height)
    }

    fn draw(&self, _: &LightboxCanvasState, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let content = laid.content;
        let stage_pixels = content.size();
        let natural_surface_pixels = self.natural_logical_pixels() * laid.scale;
        let shown = displayed_size(natural_surface_pixels, stage_pixels, self.fit_mode, self.zoom);
        let pan_surface_pixels = self.pan * laid.scale;
        let clamped_pan = clamp_pan_to_stage(pan_surface_pixels, shown, stage_pixels);
        let origin = content.min + (stage_pixels - shown) * 0.5 + clamped_pan;

        draws.quad(Quad {
            rect: Rect2 { min: origin, max: origin + shown },
            clip: laid.clip,
            colour: Colour::WHITE,
            border_width: 0.0,
            border_colour: Colour::CLEAR,
            radius: style.radius * laid.scale,
            sample: Sample::Picture {
                picture: self.pixels.id(),
                uv: Rect2 { min: Vec2::ZERO, max: Vec2::new(1.0, 1.0) },
                slices: Slices::NONE,
            },
        });
    }

    fn pointer(&self, state: &LightboxCanvasState) -> Pointer {
        match state.drag {
            CanvasDrag::Dragging { .. } => Pointer::Blocks(Cursor::Grabbing),
            CanvasDrag::Idle => Pointer::Blocks(Cursor::Grab),
        }
    }

    fn wheel(&self, _: &mut LightboxCanvasState, delta: Vec2, input: &mut Input<'_, '_>) -> Used {
        let valid = delta.y.is_finite() && delta.y != 0.0;
        if !valid {
            return Used::Used;
        }
        let scale = input.laid().scale.max(f32::MIN_POSITIVE);
        let logical_delta_y = delta.y / scale;
        let steps = (-logical_delta_y / WHEEL_LINE_PIXELS).clamp(-MAX_WHEEL_STEPS, MAX_WHEEL_STEPS);
        let factor = LIGHTBOX_ZOOM_STEP_FACTOR.powf(steps);
        let next_zoom = clamp_zoom(self.zoom * factor);
        let changed = (next_zoom - self.zoom).abs() > LIGHTBOX_ZOOM_EPSILON;
        if changed {
            self.raise_action(LightboxAction::ZoomChanged(next_zoom), input);
        }

        Used::Used
    }

    fn pointed(&self, state: &mut LightboxCanvasState, pointing: Pointing, input: &mut Input<'_, '_>) {
        let laid = *input.laid();
        let scale = laid.scale.max(f32::MIN_POSITIVE);
        let stage_logical_pixels = laid.content.size() / scale;
        let shown_logical_pixels =
            displayed_size(self.natural_logical_pixels(), stage_logical_pixels, self.fit_mode, self.zoom);

        match pointing {
            Pointing::Down { at, button: Button::Main, .. } => {
                let start_pan = clamp_pan_to_stage(self.pan, shown_logical_pixels, stage_logical_pixels);
                state.drag = CanvasDrag::Dragging { last_surface_pixels: at, pan_logical_pixels: start_pan };
            }
            Pointing::Moved { at } => {
                let CanvasDrag::Dragging { last_surface_pixels, pan_logical_pixels } = state.drag else {
                    return;
                };
                let limit = max_pan_extent(shown_logical_pixels, stage_logical_pixels);
                let pannable = limit.x > 0.0 || limit.y > 0.0;
                if !pannable {
                    state.drag = CanvasDrag::Dragging { last_surface_pixels: at, pan_logical_pixels };
                    return;
                }
                let delta_logical = (at - last_surface_pixels) / scale;
                let next_pan =
                    clamp_pan_to_stage(pan_logical_pixels + delta_logical, shown_logical_pixels, stage_logical_pixels);
                state.drag = CanvasDrag::Dragging { last_surface_pixels: at, pan_logical_pixels: next_pan };
                let moved = (next_pan - pan_logical_pixels).length() > LIGHTBOX_PAN_EPSILON_PIXELS;
                if moved {
                    self.raise_action(LightboxAction::Panned(next_pan), input);
                }
            }
            Pointing::Up { button: Button::Main, .. } => {
                state.drag = CanvasDrag::Idle;
            }
            Pointing::Entered | Pointing::Left | Pointing::Down { .. } | Pointing::Up { .. } => {}
        }
    }
}
