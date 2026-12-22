//! Reusable elevated surface wrappers ([`PopoverSurface`] and [`ModalSurface`]) so custom popovers and dialogs
//! across every screen share the exact same [`Surface::Popover`](crate::palette::Surface::Popover) elevation, border
//! contrast, shadow, and corner radius.

use crate::palette::Palette;
use crate::styles::{modal_surface, popover_surface};
use aethereal_ui::prelude::*;

aethereal_ui::widget! {
    /// Elevated opaque popover container (`Surface::Popover`, crisp border, `Shadow::POPUP`, standard radius).
    pub struct PopoverSurface {
        palette: Palette,
    }

    Column { style: popover_surface(&palette) }
}

aethereal_ui::widget! {
    /// Elevated opaque modal dialog card container (`Surface::Popover`, crisp border, `Shadow::POPUP`, modal radius).
    pub struct ModalSurface {
        palette: Palette,
    }

    Column { style: modal_surface(&palette) }
}
