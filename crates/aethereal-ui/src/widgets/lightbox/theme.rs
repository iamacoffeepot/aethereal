//! Semantic surface, ink, border, and scrim tokens for [`Lightbox`](super::Lightbox).
//!
//! Screens built on `aethereal-lattice` populate [`LightboxTheme`] from their active `Palette` so zero raw colour
//! literals enter shared screen code; standalone `aethereal-ui` screens may use [`LightboxTheme::dark`] (the default)
//! or [`LightboxTheme::light`].

use crate::style::{rgb, rgba};
use aethereal_render::text::Colour;

/// Semantic visual tokens styling a [`Lightbox`](super::Lightbox) modal frame, stage, controls, and scrim.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightboxTheme {
    /// Full-viewport dimmed backdrop scrim behind the centered lightbox frame.
    pub scrim: Colour,
    /// Opaque elevated surface behind the top and bottom chrome bars.
    pub surface: Colour,
    /// Backing surface behind the zoomed/panned image viewport stage.
    pub stage_surface: Colour,
    /// Hairline border around the modal frame and bar dividers.
    pub border: Colour,
    /// Primary ink for captions and enabled control labels.
    pub ink_primary: Colour,
    /// Muted ink for secondary readouts (`1 / 3`, `100%`), metadata badges, and disabled controls.
    pub ink_muted: Colour,
    /// Chip fill behind the optional metadata badge in the top bar.
    pub badge_surface: Colour,
    /// Restrained fill highlighting the active `Fit` or `1:1` toggle button.
    pub active_surface: Colour,
    /// High-contrast label ink over `active_surface`.
    pub active_ink: Colour,
}

impl LightboxTheme {
    /// Restrained dark-ground lightbox palette tuned for studio/gallery viewing with >= 4.5:1 text contrast.
    #[must_use]
    pub fn dark() -> Self {
        Self {
            scrim: rgba(0, 0, 0, 148),
            surface: rgb(24, 27, 30),
            stage_surface: rgb(15, 17, 20),
            border: rgb(68, 75, 82),
            ink_primary: rgb(236, 240, 243),
            ink_muted: rgb(172, 180, 188),
            badge_surface: rgb(36, 41, 46),
            active_surface: rgb(48, 56, 64),
            active_ink: rgb(244, 247, 250),
        }
    }

    /// Restrained light-ground lightbox palette with >= 4.5:1 text contrast.
    #[must_use]
    pub fn light() -> Self {
        Self {
            scrim: rgba(0, 0, 0, 88),
            surface: rgb(246, 244, 240),
            stage_surface: rgb(232, 229, 224),
            border: rgb(168, 164, 158),
            ink_primary: rgb(28, 30, 34),
            ink_muted: rgb(88, 92, 98),
            badge_surface: rgb(232, 229, 224),
            active_surface: rgb(214, 210, 204),
            active_ink: rgb(20, 22, 26),
        }
    }
}

impl Default for LightboxTheme {
    fn default() -> Self {
        Self::dark()
    }
}
