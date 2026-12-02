//! Layout and visual styles for [`TicketBar`](super::TicketBar).

use aethereal_render::text::Font;
use aethereal_ui::prelude::*;

fn pad(l: f32, r: f32, t: f32, b: f32) -> Edges<Space> {
    Edges { left: Space::Pixels(l), right: Space::Pixels(r), top: Space::Pixels(t), bottom: Space::Pixels(b) }
}

fn mrg(l: f32, r: f32, t: f32, b: f32) -> Edges<Length> {
    Edges { left: Length::Pixels(l), right: Length::Pixels(r), top: Length::Pixels(t), bottom: Length::Pixels(b) }
}

pub(super) fn gap(c: f32, r: f32) -> Gap {
    Gap { rows: Space::Pixels(r), columns: Space::Pixels(c) }
}

aethereal_ui::style! {
    pub whole { width: Length::Share(1.0), height: Length::Share(1.0) }
    pub mono { font: Font::Mono, font_size: 13.0, shrink: 0.0, text_flow: Flow::Unbroken }
    pub mono_small { font: Font::Mono, font_size: 12.0, shrink: 0.0, text_flow: Flow::Unbroken }
    pub mono_input { font: Font::Mono, font_size: 13.0, width: Length::Share(1.0), grow: 1.0 }
    pub mono_input_small { font: Font::Mono, font_size: 12.0, width: Length::Share(1.0), grow: 1.0 }
    pub mono_wrap { font: Font::Mono, font_size: 13.0 }
    pub mono_wrap_small { font: Font::Mono, font_size: 12.0 }
    pub mono_accent { font: Font::Mono, font_size: 12.0, text_flow: Flow::Unbroken }

    pub dock_anchor {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        align_items: Alignment::Center,
        padding: pad(16.0, 16.0, 12.0, 12.0),
        gap: gap(0.0, 22.0),
    }

    pub lightbox_overlay {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        padding: pad(28.0, 28.0, 20.0, 20.0),
        gap: gap(0.0, 10.0),
    }
    pub lightbox_frame {
        radius: 6.0,
        padding: pad(8.0, 8.0, 8.0, 8.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub lightbox_bar {
        justify_content: Distribute::SpaceBetween,
        align_items: Alignment::Center,
        gap: gap(12.0, 0.0),
        shrink: 0.0,
    }

    pub collapsed_pill {
        radius: 14.0,
        padding: pad(14.0, 14.0, 5.0, 5.0),
        align_items: Alignment::Center,
    }

    pub grip_bar {
        width: Length::Share(1.0),
        height: Length::Pixels(10.0),
        shrink: 0.0,
    }

    pub preview_shell {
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
    pub preview_image_btn {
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
    pub comments_box {
        width: Length::Share(1.0),
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(0.0, 4.0),
    }

    pub tray_shell {
        radius: 6.0,
        gap: gap(0.0, 0.0),
    }
    pub tray_body {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 9.0, 9.0),
        gap: gap(0.0, 8.0),
    }

    pub row_bar { gap: gap(6.0, 0.0), align_items: Alignment::Center }
    pub row_wrap { gap: gap(6.0, 4.0), align_items: Alignment::Center, wrap: true }
    pub row_between {
        width: Length::Share(1.0),
        justify_content: Distribute::SpaceBetween,
        align_items: Alignment::Center,
        gap: gap(10.0, 0.0),
    }
    pub label_col {
        width: Length::Pixels(86.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub sep_v {
        width: Length::Pixels(1.0),
        height: Length::Pixels(18.0),
        margin: mrg(3.0, 3.0, 0.0, 0.0),
        shrink: 0.0,
    }
    pub sep_h {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
    }
    pub sep_h_spaced {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
        margin: mrg(0.0, 0.0, 3.0, 3.0),
    }

    pub btn {
        radius: 4.0,
        padding: pad(9.0, 9.0, 4.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub chip_btn {
        radius: 10.0,
        padding: pad(8.0, 8.0, 2.0, 2.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub pill_btn {
        radius: 10.0,
        padding: pad(8.0, 8.0, 2.0, 2.0),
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
    pub input_note_box {
        grow: 1.0,
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        align_items: Alignment::Stretch,
    }
    pub input_full {
        width: Length::Share(1.0),
        radius: 4.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        align_items: Alignment::Stretch,
    }
    pub save_btn {
        radius: 4.0,
        padding: pad(14.0, 14.0, 5.0, 5.0),
        align_items: Alignment::Center,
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
    pub chip_group {
        radius: 10.0,
        padding: pad(4.0, 4.0, 1.0, 1.0),
        gap: gap(1.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub chip_inner_btn {
        radius: 8.0,
        padding: pad(4.0, 4.0, 1.0, 1.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub chip_add_btn {
        radius: 10.0,
        padding: pad(9.0, 9.0, 2.0, 2.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub chip_input_pill {
        radius: 10.0,
        padding: pad(8.0, 4.0, 1.0, 1.0),
        gap: gap(3.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub chip_input_field {
        width: Length::Pixels(96.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    pub row_tag_pill {
        radius: 9.0,
        padding: pad(7.0, 7.0, 1.0, 1.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub min_btn {
        radius: 4.0,
        padding: pad(11.0, 11.0, 4.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    pub list_row_card {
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
    pub paint_strip {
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
