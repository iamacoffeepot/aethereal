//! Stage well overlays, lens strip tabs, diff review overlay, and ephemeral lens panels.

use super::theme::{STAGE_LENS_STRIP_HEIGHT_PIXELS, WorkbenchTheme, chrome};
use crate::review::DiffLineKind;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Transparent Stage Well region for blank stages so the live themed GPU Sumi/Washi Void shines directly through.
    pub blank_stage_canvas(left_pixels: f32, top_pixels: f32, width_pixels: f32, height_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(height_pixels),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        padding: pad(16.0, 16.0, 16.0, 16.0),
        justify_content: Distribute::End,
        align_items: Alignment::Start,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        background: Colour::CLEAR,
    }
    /// Subtle quiet corner hint pill rendered inside an empty blank stage over the live themed GPU Void.
    pub blank_stage_hint_pill(theme: WorkbenchTheme) {
        radius: 7.0,
        padding: pad(10.0, 10.0, 5.0, 5.0),
        background: chrome(theme).blank_hint_bg,
        border: Border { width: 1.0, colour: chrome(theme).sidebar_rim },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Quiet corner hint label inside a blank stage.
    pub blank_stage_hint_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Contextual 32px Stage Well Lens Strip shown ONLY when a project has an open Code Review or Ephemeral Demo Lens.
    pub stage_lens_strip(theme: WorkbenchTheme, left_pixels: f32, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(0.0),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        background: chrome(theme).lens_strip_bg,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Horizontal row inside `stage_lens_strip` holding flush Zed/VS Code-style tabs.
    pub stage_lens_strip_row {
        width: Length::Share(1.0),
        grow: 1.0,
        padding: pad(0.0, 8.0, 0.0, 0.0),
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
    }
    /// Horizontal container for ephemeral demo lens tabs inside the Lens Strip.
    pub lens_tabs_row {
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Full-height flush tab cell inside `stage_lens_strip` with a 2px top accent bar on the active tab.
    pub lens_tab_shell(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        radius: 0.0,
        background: if active { chrome(theme).sidebar_bg } else { Colour::CLEAR },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Crisp 2px top accent bar across the active stage lens tab.
    pub lens_tab_top_bar(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(2.0),
        background: if active { chrome(theme).accent_border } else { Colour::CLEAR },
        shrink: 0.0,
    }
    /// Inner horizontal row inside a flush lens tab cell holding its label button and optional close icon.
    pub lens_tab_body {
        grow: 1.0,
        padding: pad(10.0, 8.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Subtle 1px full-height vertical hairline divider separating flush stage lens tabs.
    pub lens_tab_divider(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).header_rim,
        shrink: 0.0,
    }
    /// Flat borderless `+` icon button beside flush tabs to open or create an ephemeral stage lens.
    pub lens_add_btn {
        width: Length::Pixels(26.0),
        height: Length::Pixels(26.0),
        margin: Edges { left: Length::Pixels(4.0), right: Length::Pixels(0.0), top: Length::Pixels(2.0), bottom: Length::Pixels(2.0) },
        radius: 5.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Clickable tab label button inside `lens_tab_body`.
    pub lens_tab_btn {
        height: Length::Pixels(26.0),
        padding: pad(2.0, 2.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Tab label inside `stage_lens_strip`.
    pub lens_tab_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
    }
    /// Flat subtle close (`×`) button on Review or Ephemeral Demo Lens tabs.
    pub lens_tab_close_btn {
        width: Length::Pixels(18.0),
        height: Length::Pixels(18.0),
        radius: 4.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Segmented `Diff | Live Preview` toggle container inside the Lens Strip and Review header.
    pub lens_mode_cluster(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(2.0, 2.0, 0.0, 0.0),
        gap: gap(2.0, 0.0),
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// One segment (`Diff` or `Live Preview`) inside `lens_mode_cluster`.
    pub lens_mode_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(20.0),
        radius: 4.5,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { Colour::CLEAR },
        border: Border {
            width: if active { 1.0 } else { 0.0 },
            colour: if active { chrome(theme).accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `lens_mode_btn`.
    pub lens_mode_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Full-width Stage Well surface hosting either the Code Review Diff Viewer or an Ephemeral Project Demo Lens.
    pub stage_well_overlay(theme: WorkbenchTheme, left_pixels: f32, width_pixels: f32, height_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(height_pixels),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Header bar inside the Full-Width Stage Well Code Review surface.
    pub review_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 11.0, 11.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Patch title inside `review_header`.
    pub review_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Restrained graphite Sabi Cost & Sabi Attention summary strip inside the Code Review surface.
    pub review_sabi_banner(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 9.0, 9.0),
        gap: gap(20.0, 0.0),
        background: chrome(theme).sabi_banner_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// One metric column (`SABI COST` or `SABI ATTENTION`) inside `review_sabi_banner`.
    pub review_sabi_col {
        gap: gap(0.0, 2.0),
        align_items: Alignment::Start,
        shrink: 1.0,
    }
    /// Micro-caption inside `review_sabi_banner`.
    pub review_sabi_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Metric value inside `review_sabi_banner`.
    pub review_sabi_value(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }
    /// Body wrapper holding the unified Rust Diff card inside the Stage Well Code Review surface.
    pub review_body_wrap {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(16.0, 16.0, 12.0, 12.0),
        align_items: Alignment::Stretch,
    }
    /// Framed diff panel containing file metadata header and scrollable unified Rust diff lines.
    pub review_diff_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        radius: 9.0,
        background: chrome(theme).code_bg,
        border: Border { width: 1.0, colour: chrome(theme).code_border },
        align_items: Alignment::Stretch,
    }
    /// File path and branch header bar atop `review_diff_card`.
    pub review_diff_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 7.0, 7.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).drawer_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Scrollable vertical list of monospace unified diff lines.
    pub review_diff_scroll(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels((width_pixels - 34.0).max(200.0)),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(0.0, 0.0, 6.0, 8.0),
        gap: gap(0.0, 1.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }
    /// One unified diff line row with restrained muted semantic tinting.
    pub review_diff_line(theme: WorkbenchTheme, kind: DiffLineKind) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 2.0, 2.0),
        gap: gap(10.0, 0.0),
        background: match kind {
            DiffLineKind::Added => chrome(theme).diff_add_bg,
            DiffLineKind::Removed => chrome(theme).diff_del_bg,
            DiffLineKind::Hunk => chrome(theme).diff_hunk_bg,
            DiffLineKind::Context => Colour::CLEAR,
        },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Line number gutter inside `review_diff_line`.
    pub review_diff_gutter(theme: WorkbenchTheme) {
        width: Length::Pixels(28.0),
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Monospace diff line source text.
    pub review_diff_text(theme: WorkbenchTheme, kind: DiffLineKind) {
        font: Font::Mono,
        font_size: 11.5,
        colour: match kind {
            DiffLineKind::Added => chrome(theme).diff_add_ink,
            DiffLineKind::Removed => chrome(theme).diff_del_ink,
            DiffLineKind::Hunk => chrome(theme).diff_hunk_ink,
            DiffLineKind::Context => chrome(theme).ink_primary,
        },
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }
    /// Footer action bar inside the Code Review surface (`Ask Main to Merge` / `Discard`).
    pub review_footer(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 10.0, 10.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Centered interactive Ephemeral Project Demo Lens card inside the Stage Well.
    pub demo_lens_wrap {
        width: Length::Share(1.0),
        grow: 1.0,
        padding: pad(24.0, 24.0, 24.0, 24.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
    }
    /// Interactive Ephemeral Project Demo Lens panel (attached to the active stage without creating a separate project).
    pub demo_lens_card(theme: WorkbenchTheme) {
        width: Length::Pixels(500.0),
        max_width: Length::Share(1.0),
        radius: 12.0,
        padding: pad(18.0, 18.0, 16.0, 16.0),
        gap: gap(0.0, 12.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        align_items: Alignment::Stretch,
    }
    /// Interactive parameter row inside an Ephemeral Demo Lens.
    pub demo_param_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 8.0,
        padding: pad(12.0, 10.0, 9.0, 9.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).xray_bg,
        border: Border { width: 1.0, colour: chrome(theme).xray_border },
        align_items: Alignment::Center,
    }
    /// Live visual meter track inside an Ephemeral Demo Lens.
    pub demo_meter_track(theme: WorkbenchTheme) {
        width: Length::Pixels(120.0),
        height: Length::Pixels(7.0),
        radius: 3.5,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Start,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Filled progress bar inside `demo_meter_track`.
    pub demo_meter_fill(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(5.0),
        radius: 2.5,
        background: chrome(theme).accent_border,
        shrink: 0.0,
    }
}
