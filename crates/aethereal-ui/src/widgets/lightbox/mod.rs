//! Theme-free modal image lightbox primitives (ADR-0056): controlled modal popup layer (`LightboxLayer`),
//! pointer-opaque modal frame (`LightboxFrame`), zoom-and-pan picture viewport (`LightboxCanvas`), action button
//! primitive (`LightboxButton`), and pure deterministic deck/zoom/pan state (`LightboxState`).
//!
//! Styled lightbox composites live in higher design-system crates such as `aethereal-lattice` (ADR-0060).

mod canvas;
mod layer;
mod state;
#[cfg(test)]
mod tests;

pub use canvas::{CanvasDrag, LightboxCanvas, LightboxCanvasState};
pub use layer::{LIGHTBOX_MODAL_KEYS, LightboxButton, LightboxFrame, LightboxLayer};
pub use state::{
    LIGHTBOX_MAX_PAN_PIXELS, LIGHTBOX_MAX_ZOOM, LIGHTBOX_MIN_ZOOM, LIGHTBOX_PAN_EPSILON_PIXELS, LIGHTBOX_ZOOM_EPSILON,
    LIGHTBOX_ZOOM_STEP_FACTOR, LightboxAction, LightboxFitMode, LightboxItem, LightboxState, clamp_pan_to_stage,
    clamp_zoom, displayed_size, max_pan_extent, sanitize_pan,
};
