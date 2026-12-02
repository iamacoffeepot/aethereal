//! The layouts specific to [`TicketBar`](super::TicketBar), each panel's colours taken from the design system's
//! styles it starts from (ADR-0060), so its markup names a panel and never repeats its surface and edge.
//!
//! Shared text, buttons, chips, inputs, grips, rules, and rows are the design system's (`aethereal_lattice`).

use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{gap, mono_small, pad, surfaced};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    pub whole { width: Length::Share(1.0), height: Length::Share(1.0) }
    /// A label on one line that may shrink, as a ticket's number and its comments' authors do.
    pub mono_accent(p: &Palette, ink: Ink): mono_small(p, ink) { shrink: 1.0 }

    pub dock_anchor {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        align_items: Alignment::Center,
        padding: pad(16.0, 16.0, 12.0, 12.0),
        gap: gap(0.0, 22.0),
    }

    pub collapsed_pill(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        radius: 14.0,
        padding: pad(14.0, 14.0, 5.0, 5.0),
        align_items: Alignment::Center,
    }

    pub preview_shell(p: &Palette): surfaced(p, Surface::Sheet, Ink::Lichen) {
        radius: 6.0,
        gap: gap(0.0, 0.0),
    }
    pub preview_card {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(14.0, 0.0),
        align_items: Alignment::Stretch,
    }
    pub preview_img_col {
        gap: gap(0.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub preview_image_btn(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        radius: 4.0,
        padding: pad(4.0, 4.0, 4.0, 4.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub preview_picture {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
    }
    pub preview_side {
        gap: gap(0.0, 7.0),
        shrink: 0.0,
    }
    pub comments_box(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        width: Length::Share(1.0),
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(0.0, 4.0),
    }

    pub tray_shell(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        radius: 6.0,
        gap: gap(0.0, 0.0),
    }
    pub tray_body {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 9.0, 9.0),
        gap: gap(0.0, 8.0),
    }

    pub label_col {
        width: Length::Pixels(86.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    pub swatch {
        width: Length::Pixels(20.0),
        height: Length::Pixels(20.0),
        radius: 10.0,
        shrink: 0.0,
    }
    pub color_dot {
        width: Length::Pixels(10.0),
        height: Length::Pixels(10.0),
        radius: 5.0,
        shrink: 0.0,
    }
    pub list_scroll {
        width: Length::Share(1.0),
        gap: gap(0.0, 5.0),
    }
    pub empty_list_box {
        width: Length::Share(1.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
    }
    pub list_row_card(p: &Palette, surface: Surface, edge: Ink): surfaced(p, surface, edge) {
        width: Length::Share(1.0),
        radius: 4.0,
        padding: pad(10.0, 10.0, 6.0, 6.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
    }
    pub row_body_col {
        width: Length::Share(1.0),
        gap: gap(0.0, 2.0),
    }
    pub log_text_col {
        grow: 1.0,
        gap: gap(0.0, 2.0),
    }
    pub paint_strip(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        width: Length::Share(1.0),
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        justify_content: Distribute::SpaceBetween,
        align_items: Alignment::Center,
        gap: gap(8.0, 0.0),
    }
    pub color_notes_col {
        width: Length::Share(1.0),
        gap: gap(0.0, 6.0),
    }
}
