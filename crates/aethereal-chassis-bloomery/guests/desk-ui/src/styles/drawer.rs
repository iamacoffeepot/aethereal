//! Slide-out drawer, worker and patch queue cards, X-ray readout, Sabi review cards, and file browser.

use super::theme::{TITLEBAR_HEIGHT_PIXELS, WorkbenchTheme, chrome, worker_phase_dot_colour};
use aethereal_bloomery_stage::WorkerPhase;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Horizontally expandable 320px Worker & Patch Queue Pane expanding outward beside the Chat Rail.
    pub queue_pane_shell(
        theme: WorkbenchTheme,
        left_pixels: f32,
        top_pixels: f32,
        width_pixels: f32,
        void_height_pixels: f32,
        is_void: bool,
    ) {
        width: Length::Pixels(width_pixels),
        height: if is_void { Length::Pixels(void_height_pixels) } else { Length::Share(1.0) },
        max_height: if is_void { Length::Pixels(640.0) } else { Length::Share(1.0) },
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: if is_void { Length::Pixels(top_pixels) } else { Length::Pixels(0.0) },
            bottom: if is_void { Length::Pixels(16.0) } else { Length::Pixels(0.0) },
        },
        align_self: if is_void { SelfAlign::Own(Alignment::Start) } else { SelfAlign::Auto },
        justify_self: SelfAlign::Own(Alignment::Start),
        radius: if is_void { 12.0_f32 } else { 0.0_f32 },
        background: chrome(theme).drawer_bg,
        border: if is_void {
            Border { width: 1.0, colour: chrome(theme).sidebar_rim }
        } else {
            Border { width: 0.0, colour: Colour::CLEAR }
        },
        align_items: Alignment::Stretch,
    }

    /// Inner column inside the expanded Queue Pane.
    pub queue_pane_body {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }
    /// Header row at the top of the expanded 320px Worker & Patch Queue side pane.
    pub queue_pane_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(TITLEBAR_HEIGHT_PIXELS),
        padding: pad(12.0, 10.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Title inside the Queue Pane header.
    pub queue_pane_title(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Virtualized full-height vertical scroll container inside the 320px Queue Pane.
    pub queue_pane_scroll(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels((width_pixels - 2.0).max(120.0)),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 10.0, 12.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
        colour: chrome(theme).scroll_thumb,
    }
    /// Section heading row (`WORKING · N`, `PATCH QUEUE · N`) inside the Queue Pane.
    pub queue_section_row {
        width: Length::Share(1.0),
        padding: pad(2.0, 2.0, 2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Section heading text inside the Queue Pane.
    pub queue_section_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Stack of worker or patch cards inside a Queue Pane section.
    pub queue_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Empty-state hint text inside a Queue Pane section.
    pub queue_empty_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        padding: pad(4.0, 4.0, 2.0, 4.0),
        text_flow: Flow::Wraps,
    }
    /// Elevated card representing one worker job or queued patch inside the Queue Pane.
    pub queue_card(theme: WorkbenchTheme, highlighted: bool) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(9.0, 9.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        background: chrome(theme).drawer_card_bg,
        border: Border {
            width: 1.0,
            colour: if highlighted { chrome(theme).accent_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Non-interactive header row of a queue card.
    pub queue_card_top_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Quiet chevron toggle button on the right of a patch card header.
    pub queue_expand_btn(theme: WorkbenchTheme, expanded: bool) {
        width: Length::Pixels(20.0),
        height: Length::Pixels(20.0),
        radius: 5.0,
        background: if expanded { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if expanded { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Action buttons row inside a worker or patch card.
    pub queue_card_actions_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Compact `[stage]` tag inside a queue card.
    pub stage_tag(theme: WorkbenchTheme) {
        height: Length::Pixels(18.0),
        radius: 4.0,
        padding: pad(5.0, 5.0, 0.0, 0.0),
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `stage_tag`.
    pub stage_tag_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Worker intent or patch title inside a queue card.
    pub queue_card_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }
    /// Monospace status label (`Clean`, `Overlaps`) beside its 6px dot inside a patch card.
    pub queue_status_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Compact 6px worker phase dot.
    pub worker_phase_dot(phase: WorkerPhase, theme: WorkbenchTheme) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: worker_phase_dot_colour(phase, theme),
        shrink: 0.0,
    }
    /// Compact 6px merge compatibility dot (`Clean` vs `Overlaps`).
    pub merge_status_dot(clean: bool, theme: WorkbenchTheme) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: if clean { chrome(theme).dot_ready } else { chrome(theme).dot_working },
        shrink: 0.0,
    }
    /// Elapsed runtime label inside a worker card.
    pub worker_elapsed_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Live stream preview tail line inside a worker card.
    pub worker_stream_box(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(7.0, 7.0, 4.0, 4.0),
        background: chrome(theme).xray_bg,
        border: Border { width: 1.0, colour: chrome(theme).xray_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Live agent/compiler output preview line inside `worker_stream_box`.
    pub worker_stream_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }
    /// Expandable diff summary box inside a patch card.
    pub xray_box(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(0.0, 4.0),
        background: chrome(theme).xray_bg,
        border: Border { width: 1.0, colour: chrome(theme).xray_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Read-only headline inside an expanded patch diff card.
    pub xray_headline(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }
    /// Summary body text inside an expanded patch diff card.
    pub xray_body(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }
    /// Monospace branch/file metadata inside an expanded patch diff card.
    pub xray_mono(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Wraps,
    }
    /// Primary or neutral action button inside the Queue Pane and Review/Demo surfaces.
    pub queue_action_btn(theme: WorkbenchTheme, primary: bool) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if primary { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if primary { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `queue_action_btn`.
    pub queue_action_text(theme: WorkbenchTheme, primary: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if primary { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Restrained destructive button inside the Queue Pane and Review surface (`Cancel`, `Discard`).
    pub queue_danger_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `queue_danger_btn`.
    pub queue_danger_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).dot_danger,
        text_flow: Flow::Unbroken,
    }
    /// Segmented tab strip (`Queue | Review | Files`) inside the generalized right-side Studio Drawer header.
    pub drawer_tab_strip(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        radius: 7.0,
        padding: pad(2.0, 2.0, 0.0, 0.0),
        gap: gap(2.0, 0.0),
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// One tab button inside `drawer_tab_strip`.
    pub drawer_tab_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(20.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { Colour::CLEAR },
        border: Border {
            width: if active { 1.0 } else { 0.0 },
            colour: if active { chrome(theme).accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `drawer_tab_btn`.
    pub drawer_tab_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Sabi Cost & Sabi Attention telemetry card inside the inline Drawer Patch Review view.
    pub sabi_telemetry_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 9.0, 9.0),
        gap: gap(0.0, 8.0),
        background: chrome(theme).sabi_banner_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Two-column row holding Sabi Cost and Sabi Attention gauge summaries side by side.
    pub sabi_telemetry_row {
        width: Length::Share(1.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Stretch,
    }
    /// Individual metric gauge panel inside `sabi_telemetry_card`.
    pub sabi_metric_box(theme: WorkbenchTheme) {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        radius: 7.0,
        padding: pad(8.0, 8.0, 7.0, 7.0),
        gap: gap(0.0, 5.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
    }
    /// Track bar for Sabi Cost / Attention visual meters.
    pub sabi_meter_track(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Start,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Filled portion of a Sabi telemetry meter bar.
    pub sabi_meter_fill(colour: Colour, share: f32) {
        width: Length::Share(share.clamp(0.06, 1.0)),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: colour,
        shrink: 0.0,
    }
    /// Segmented attention bar row showing added / removed / context proportions at a glance.
    pub sabi_dist_row {
        width: Length::Share(1.0),
        height: Length::Pixels(6.0),
        gap: gap(2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Breadcrumb bar inside the generalized Drawer File Viewer.
    pub file_breadcrumb_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 6.0, 6.0),
        gap: gap(10.0, 0.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Path text inside `file_breadcrumb_row`.
    pub file_breadcrumb_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }
    /// Clickable directory or file entry row inside the Drawer File Viewer.
    pub file_entry_btn(theme: WorkbenchTheme, is_dir: bool) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        background: if is_dir { chrome(theme).drawer_card_bg } else { chrome(theme).sidebar_bg },
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Inner row of a File Viewer entry.
    pub file_entry_row {
        width: Length::Share(1.0),
        gap: gap(7.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Monospace kind badge (`DIR` / `RS` / `TOML`) inside a File Viewer row.
    pub file_kind_badge(theme: WorkbenchTheme, is_dir: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if is_dir { chrome(theme).accent_border } else { chrome(theme).ink_muted },
        width: Length::Pixels(28.0),
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Entry name inside a File Viewer row.
    pub file_entry_name(theme: WorkbenchTheme, is_dir: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if is_dir { chrome(theme).ink_primary } else { chrome(theme).ink_secondary },
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Unbroken,
    }
    /// Framed monospace code preview card inside the Drawer File Viewer.
    pub file_code_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 8.0,
        padding: pad(0.0, 0.0, 6.0, 8.0),
        gap: gap(0.0, 1.0),
        background: chrome(theme).code_bg,
        border: Border { width: 1.0, colour: chrome(theme).code_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// One line row inside `file_code_card`.
    pub file_code_line {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 1.0, 1.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Start,
        shrink: 0.0,
    }
    /// Monospace line-number gutter inside `file_code_line`.
    pub file_code_gutter(theme: WorkbenchTheme) {
        width: Length::Pixels(30.0),
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Monospace source line text inside `file_code_line`.
    pub file_code_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }
    /// Concise single-line top review card in the PR-style Review drawer.
    pub review_top_bar(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(0.0, 7.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Markdown executive summary card in the Review drawer.
    pub review_md_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Structured Sabi Cost / Sabi Attention section card inside Review drawer.
    pub sabi_section_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        radius: 9.0,
        padding: pad(10.0, 10.0, 9.0, 9.0),
        gap: gap(0.0, 7.0),
        background: chrome(theme).sabi_banner_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Compact per-function cost row inside the Sabi Cost card.
    pub sabi_fn_row(theme: WorkbenchTheme, regressed: bool) {
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(6.0, 0.0),
        background: if regressed { chrome(theme).banner_bg } else { chrome(theme).drawer_card_bg },
        border: Border {
            width: 1.0,
            colour: if regressed { chrome(theme).banner_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Salience-ranked reviewer attention frame card inside the Sabi Attention card.
    pub sabi_frame_card(theme: WorkbenchTheme, is_defect: bool) {
        width: Length::Share(1.0),
        radius: 7.0,
        padding: pad(9.0, 9.0, 7.0, 7.0),
        gap: gap(0.0, 4.0),
        background: chrome(theme).drawer_card_bg,
        border: Border {
            width: 1.0,
            colour: if is_defect { chrome(theme).dot_danger } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Salience / role pill badge (`DEFECT 86` or `HOTSPOT 64`) on an attention frame.
    pub sabi_badge(colour: Colour) {
        height: Length::Pixels(18.0),
        radius: 5.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: Colour { alpha: 0.18, ..colour },
        border: Border { width: 1.0, colour: Colour { alpha: 0.55, ..colour } },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside a Sabi role/salience pill badge.
    pub sabi_badge_text(colour: Colour) {
        font: Font::Mono,
        font_size: 11.5,
        colour: colour,
        text_flow: Flow::Unbroken,
    }
    /// Clickable collapsible per-file header button inside the GitHub-PR diff viewer.
    pub review_file_header_btn(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 6.0, 6.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).header_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// File path heading inside a collapsible diff file header.
    pub review_file_header_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Subtle badge count text next to the Studio Drawer icon when workers/patches are active.
    pub queue_badge_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Fixed-width `Up` / `Back` navigation button in the Files tab so leaf and directory headers match size.
    pub file_nav_btn(theme: WorkbenchTheme) {
        min_width: Length::Pixels(48.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Icon-only refresh/reload button in the Files tab header.
    pub file_reload_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(24.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Rendered Markdown container card inside the Files tab when viewing a `.md` file in Rendered mode.
    pub file_markdown_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        radius: 8.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
}
