//! Window chrome, titlebar, perimeter resize handles, rail/void shells, dropdowns, popovers, and tooltips.

use super::theme::{
    EDGE_HANDLE_HEIGHT_PIXELS, EDGE_HANDLE_WIDTH_PIXELS, HANKO_VERMILION, HERO_STAMP, PREFS_POPOVER_WIDTH_PIXELS,
    STAGE_DROPDOWN_WIDTH_PIXELS, TITLEBAR_HEIGHT_PIXELS, VOID_CARD_WIDTH_PIXELS, VOID_HERO_STAMP,
    WINDOW_RESIZE_CORNER_PIXELS, WINDOW_RESIZE_EDGE_PIXELS, WorkbenchTheme, chrome, void_row_alignment,
};
use crate::canvas::DockAnchor;
use crate::state::Placement;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Full-viewport transparent container.
    pub whole {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
    }
    /// Hidden 1x1 preload image keeping the cached soft anti-aliased brush disc resident.
    pub brush_preload {
        width: Length::Pixels(1.0),
        height: Length::Pixels(1.0),
    }
    /// Full-viewport stack hosting the Studio Dock, optional Expanded Queue Pane, Void Floating Desk, and Popovers.
    pub workspace_frame {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        min_height: Length::Pixels(0.0),
        columns: vec![Track::Share(1.0)],
        rows: vec![Track::Share(1.0)],
    }
    /// Flexible workspace region directly below the 36px Studio Titlebar.
    pub workspace_body {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        columns: vec![Track::Share(1.0)],
        rows: vec![Track::Share(1.0)],
    }
    /// Outer 36px unified Studio window titlebar shell with 1px bottom hairline.
    pub studio_titlebar_shell(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(TITLEBAR_HEIGHT_PIXELS),
        background: chrome(theme).header_bg,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Inner row of the 36px Studio Titlebar holding left stage controls, center drag/status zone, and right window chrome.
    pub studio_titlebar_row {
        width: Length::Share(1.0),
        height: Length::Pixels(TITLEBAR_HEIGHT_PIXELS - 1.0),
        padding: pad(10.0, 6.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Left cluster inside the Studio Titlebar (`✿ Bloomery` + Stage Picker + New Stage).
    pub titlebar_left_cluster {
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Expandable center drag zone inside the Studio Titlebar (drag to move, double-click to maximize/restore).
    pub titlebar_drag_slot {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(24.0),
        height: Length::Share(1.0),
    }
    /// Quiet centered status capsule inside the titlebar drag zone (pointer-transparent so the whole center drags).
    pub titlebar_status_pill(_theme: WorkbenchTheme, recording: bool, _waiting: bool) {
        height: Length::Pixels(22.0),
        radius: 6.0,
        padding: pad(9.0, 9.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        background: if recording {
            Colour { alpha: 0.14, ..HANKO_VERMILION }
        } else {
            Colour::CLEAR
        },
        border: Border {
            width: if recording { 1.0 } else { 0.0 },
            colour: if recording {
                HANKO_VERMILION
            } else {
                Colour::CLEAR
            },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        align_self: SelfAlign::Own(Alignment::Center),
        justify_self: SelfAlign::Own(Alignment::Center),
        shrink: 0.0,
    }
    /// Monospace status text inside `titlebar_status_pill`.
    pub titlebar_status_text(theme: WorkbenchTheme, recording: bool, focused: bool) {
        font: Font::Mono,
        font_size: 12.0,
        colour: if recording {
            HANKO_VERMILION
        } else if focused {
            chrome(theme).ink_secondary
        } else {
            chrome(theme).ink_muted
        },
        text_flow: Flow::Unbroken,
    }
    /// Subtle 1px vertical hairline separating Studio tools from OS window buttons in the titlebar.
    pub titlebar_sep(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Pixels(16.0),
        margin: Edges { left: Length::Pixels(3.0), right: Length::Pixels(3.0), top: Length::Pixels(0.0), bottom: Length::Pixels(0.0) },
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }
    /// Window controls cluster (`Minimize`, `Maximize/Restore`, `Close`) at the far right of the Studio Titlebar.
    pub titlebar_win_cluster {
        gap: gap(2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Clean borderless window control glyph (`—`, `□`, `×`) with zero resting box outline.
    pub win_ctrl_btn(_close: bool) {
        width: Length::Pixels(28.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        background: Colour::CLEAR,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Horizontal top/bottom borderless resize strip row (`6px` tall across full window width).
    pub win_perimeter_cap_row {
        width: Length::Share(1.0),
        height: Length::Pixels(WINDOW_RESIZE_EDGE_PIXELS),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Middle flexible borderless resize row hosting West/East strips with a pointer-transparent interior spacer.
    pub win_perimeter_mid_row {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }
    /// Corner hit strip inside `win_perimeter_cap_row` (`14×6px`).
    pub win_corner_cap {
        width: Length::Pixels(WINDOW_RESIZE_CORNER_PIXELS),
        height: Length::Share(1.0),
        shrink: 0.0,
    }
    /// Horizontal North/South resize strip filling between corners.
    pub win_edge_horiz {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Share(1.0),
    }
    /// Vertical West/East resize strip (`6px` wide across middle row height).
    pub win_edge_vert {
        width: Length::Pixels(WINDOW_RESIZE_EDGE_PIXELS),
        height: Length::Share(1.0),
        shrink: 0.0,
    }
    /// Crisp 1px vertical separator rim along the edge of the Studio Dock or Queue Pane.
    pub vertical_rim(colour: Colour) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: colour,
        shrink: 0.0,
    }
    /// Crisp 1px horizontal divider between functional zones.
    pub horizontal_rim(colour: Colour) {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
        background: colour,
        shrink: 0.0,
    }
    /// Interactive 6px edge resize strip along the stage-facing rim of the docked Studio Rail.
    pub rail_resize_handle {
        width: Length::Pixels(6.0),
        height: Length::Share(1.0),
        shrink: 0.0,
    }
    /// Primary shell: full-height resizable docked Studio Rail on project stages, or full-viewport floating Void canvas
    /// supporting centered opening and 6-anchor drag snapping via `GripHandle`.
    pub rail_or_void_shell(
        theme: WorkbenchTheme,
        left_pixels: f32,
        width_pixels: f32,
        is_void: bool,
        placement: Placement,
        anchor: DockAnchor,
        void_has_chat: bool,
    ) {
        width: if is_void { Length::Share(1.0) } else { Length::Pixels(width_pixels) },
        height: Length::Share(1.0),
        margin: Edges {
            left: if is_void { Length::Pixels(0.0) } else { Length::Pixels(left_pixels) },
            right: Length::Pixels(0.0),
            top: Length::Pixels(0.0),
            bottom: Length::Pixels(0.0),
        },
        background: if is_void { Colour::CLEAR } else { chrome(theme).sidebar_bg },
        justify_content: if is_void {
            void_row_alignment(placement, anchor, void_has_chat).0
        } else {
            Distribute::Start
        },
        align_items: if is_void {
            void_row_alignment(placement, anchor, void_has_chat).1
        } else {
            Alignment::Stretch
        },
        padding: if !is_void {
            pad(0.0, 0.0, 0.0, 0.0)
        } else if void_has_chat || matches!(placement, Placement::Docked) {
            pad(24.0, 24.0, 56.0, 18.0)
        } else {
            pad(24.0, 24.0, 24.0, 84.0)
        },
    }

    /// Inner body of the Chat Rail (fills 100% on docked stages, or centered 580px column on Void).
    pub rail_or_void_body(is_void: bool) {
        width: if is_void { Length::Pixels(VOID_CARD_WIDTH_PIXELS) } else { Length::Share(1.0) },
        max_width: Length::Share(1.0),
        height: if is_void { Length::Auto } else { Length::Share(1.0) },
        grow: if is_void { 0.0_f32 } else { 1.0_f32 },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        gap: if is_void { gap(0.0, 10.0) } else { gap(0.0, 0.0) },
        align_items: if is_void { Alignment::Center } else { Alignment::Stretch },
    }
    pub stage_deck_summary_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Iconic centered Void Hanko blossom floating above the composer card when idle on Void.
    pub void_hero_blossom {
        width: Length::Pixels(VOID_HERO_STAMP),
        height: Length::Pixels(VOID_HERO_STAMP),
        margin: Edges {
            left: Length::Pixels(0.0),
            right: Length::Pixels(0.0),
            top: Length::Pixels(0.0),
            bottom: Length::Pixels(6.0),
        },
        shrink: 0.0,
    }
    /// Compact swirling Hanko blossom inside the docked rail header.
    pub hero_blossom {
        width: Length::Pixels(HERO_STAMP),
        height: Length::Pixels(HERO_STAMP),
        shrink: 0.0,
    }
    /// Stage Selector dropdown trigger button (`Pong [ChevronDown]`).
    pub stage_picker_btn(theme: WorkbenchTheme, open: bool) {
        height: Length::Pixels(26.0),
        radius: 7.0,
        padding: pad(8.0, 7.0, 0.0, 0.0),
        background: if open { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if open { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Row inside `stage_picker_btn`: title + `ChevronDown` SVG + optional 6px cross-stage activity dot.
    pub stage_picker_row {
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Active stage title inside `stage_picker_btn`.
    pub stage_picker_text(theme: WorkbenchTheme, open: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if open { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }
    /// Subtle 6px circular semantic status dot.
    pub status_dot(colour: Colour) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: colour,
        shrink: 0.0,
    }
    /// Subtle 5px circular indicator dot inside the slim 20px edge pull-tab.
    pub edge_dot(colour: Colour) {
        width: Length::Pixels(5.0),
        height: Length::Pixels(5.0),
        radius: 2.5,
        background: colour,
        shrink: 0.0,
    }
    /// Right-aligned compact rail chrome controls (`Prefs`, `Collapse`, `[Q]` on far right).
    pub rail_chrome_cluster {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Compact header pill button (`Q` / `Q · N`).
    pub header_chip_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Square icon-only header button for Preferences and Collapse Rail.
    pub header_icon_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(24.0),
        height: Length::Pixels(24.0),
        radius: 6.0,
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `header_chip_btn`.
    pub header_chip_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Tight auto-sized Stage Selector dropdown menu (`height: Auto`, `align_self: Start`) hugging its rows.
    pub stage_dropdown_panel(theme: WorkbenchTheme, left_pixels: f32, top_pixels: f32) {
        width: Length::Pixels(STAGE_DROPDOWN_WIDTH_PIXELS),
        height: Length::Auto,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        padding: pad(7.0, 7.0, 7.0, 7.0),
        gap: gap(0.0, 4.0),
        radius: 10.0,
        background: chrome(theme).drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Tight auto-sized Workspace Preferences popover holding Theme (`Sumi Dark`/`Washi Light`) and Dock Side.
    pub prefs_popover_panel(theme: WorkbenchTheme, left_pixels: f32, top_pixels: f32) {
        width: Length::Pixels(PREFS_POPOVER_WIDTH_PIXELS),
        height: Length::Auto,
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        padding: pad(9.0, 9.0, 9.0, 9.0),
        gap: gap(0.0, 6.0),
        radius: 10.0,
        background: chrome(theme).drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Two-column segmented option row inside `prefs_popover_panel`.
    pub prefs_option_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Segmented choice button inside `prefs_popover_panel`.
    pub prefs_option_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(26.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        radius: 6.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }
    /// Label inside `prefs_option_btn`.
    pub prefs_option_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }
    /// Section caption inside dropdown and preferences popovers.
    pub dropdown_caption(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        padding: pad(4.0, 4.0, 0.0, 1.0),
        text_flow: Flow::Unbroken,
    }
    /// Vertical list of stages or queued rows.
    pub dropdown_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
    }
    /// One row in the Stage Selector dropdown.
    pub dropdown_item_row {
        width: Length::Share(1.0),
        align_items: Alignment::Center,
    }
    /// Strictly left-aligned stage row button inside the Stage Selector dropdown.
    pub dropdown_stage_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(28.0),
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(7.0, 8.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).drawer_card_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }
    /// Strictly left-aligned inner row: fixed 14px leading slot + title + spacer + optional right-side meta.
    pub dropdown_stage_inner {
        width: Length::Share(1.0),
        grow: 1.0,
        gap: gap(6.0, 0.0),
        justify_content: Distribute::Start,
        align_items: Alignment::Center,
    }
    /// Fixed-width 14px leading slot ensuring every Stage Dropdown label aligns on one exact vertical X axis.
    pub dropdown_leading_slot {
        width: Length::Pixels(14.0),
        height: Length::Pixels(14.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Stage title inside the Stage Selector dropdown.
    pub dropdown_stage_title(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }
    /// Subtle right-side tag (`Home`, `Blank`, or activity count) inside a dropdown stage row.
    pub dropdown_stage_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Clean action row button (`+ New Stage`, `+ Demo Lens`) aligned to the exact same vertical axis as stage names.
    pub dropdown_action_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(28.0),
        width: Length::Share(1.0),
        radius: 6.0,
        padding: pad(7.0, 8.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }
    /// Subtle banner displayed at the top of the rail while a queued patch is being previewed.
    pub preview_banner(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(10.0, 8.0, 6.0, 6.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).banner_bg,
        align_items: Alignment::Center,
        justify_content: Distribute::SpaceBetween,
        shrink: 0.0,
    }
    /// Text inside `preview_banner`.
    pub preview_banner_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).banner_ink,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }
    /// Stop-preview button inside `preview_banner`.
    pub preview_stop_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(22.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).banner_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `preview_stop_btn`.
    pub preview_stop_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).banner_ink,
        text_flow: Flow::Unbroken,
    }
    /// Icon glyph slot inside toolbar and submit buttons.
    pub glyph_slot(colour: Colour) {
        width: Length::Pixels(14.0),
        height: Length::Pixels(14.0),
        colour: colour,
        shrink: 0.0,
    }
    /// Compact 12px icon glyph slot for transport, prefs, collapse, and queued-send buttons.
    pub compact_glyph_slot(colour: Colour) {
        width: Length::Pixels(12.0),
        height: Length::Pixels(12.0),
        colour: colour,
        shrink: 0.0,
    }
    /// One SVG silhouette layer of a Hanko blossom stamp.
    pub stamp_layer(side_pixels: f32, colour: Colour) {
        width: Length::Pixels(side_pixels),
        height: Length::Pixels(side_pixels),
        colour: colour,
    }
    /// Full-viewport edge anchor for the sleek floating 24×58px Play-mode collapse handle.
    pub edge_handle_dock(left_side: bool) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        justify_content: Distribute::Center,
        align_items: if left_side { Alignment::Start } else { Alignment::End },
    }
    /// Floating 24×58px rounded vertical pill handle (uniform hover highlight, no overlapping outer cap).
    pub edge_handle_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(EDGE_HANDLE_WIDTH_PIXELS),
        height: Length::Pixels(EDGE_HANDLE_HEIGHT_PIXELS),
        radius: 10.0,
        background: chrome(theme).pill_bg,
        border: Border { width: 1.0, colour: chrome(theme).pill_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Centered vertical column holding the `<` / `>` chevron SVG and optional 5px ready-patch dot.
    pub edge_handle_content {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        gap: gap(0.0, 5.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }
    /// Opaque high-contrast hover tooltip box.
    pub tip_box(theme: WorkbenchTheme) {
        radius: 6.0,
        padding: pad(8.0, 8.0, 4.0, 4.0),
        background: chrome(theme).tip_bg,
        border: Border { width: 1.0, colour: chrome(theme).tip_border },
        shrink: 0.0,
    }
    /// Hover tooltip text.
    pub tip_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Wider tooltip box for tool call and markup chip hover previews.
    pub tool_tip(theme: WorkbenchTheme) {
        radius: 6.0,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(0.0, 3.0),
        background: chrome(theme).tip_bg,
        border: Border { width: 1.0, colour: chrome(theme).tip_border },
        max_width: Length::Pixels(340.0),
    }
    /// Secondary detail text inside a tool call or markup chip hover preview tooltip.
    pub tip_detail(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
    }
    /// Clickable `Bloomery` brand button in the titlebar that navigates back to the Home / Void screen.
    pub titlebar_brand_btn {
        width: Length::Pixels(28.0),
        height: Length::Pixels(26.0),
        radius: 6.0,
        padding: pad(0.0, 0.0, 0.0, 0.0),
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Upward selector popover anchored above the composer Effort chip (`Low / Med / High`).
    pub effort_popover_panel(theme: WorkbenchTheme, left_pixels: f32, top_pixels: f32) {
        width: Length::Pixels(210.0),
        height: Length::Auto,
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(top_pixels),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        padding: pad(8.0, 8.0, 8.0, 8.0),
        gap: gap(0.0, 4.0),
        radius: 10.0,
        background: chrome(theme).drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).sidebar_rim },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Full-width vertical choice button inside `effort_popover_panel` (no `basis: 0` collapse in Column).
    pub effort_option_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        shrink: 0.0,
        radius: 6.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).sidebar_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }
    /// Bounded scrollable list inside `+` Project and `+` Lens dropdowns.
    pub dropdown_scroll_list {
        width: Length::Share(1.0),
        max_height: Length::Pixels(220.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
    }
    /// Drag-grip handle inside the floating Void-mode Studio Drawer header.
    pub void_drawer_grip {
        width: Length::Pixels(28.0),
        height: Length::Pixels(22.0),
        shrink: 0.0,
    }
}
