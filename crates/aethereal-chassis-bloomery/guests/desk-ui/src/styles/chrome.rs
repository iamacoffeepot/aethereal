//! Window chrome, titlebar, perimeter resize handles, rail/void shells, dropdowns, popovers, and tooltips.

use super::theme::{
    EDGE_HANDLE_HEIGHT_PIXELS, EDGE_HANDLE_WIDTH_PIXELS, HANKO_VERMILION, HERO_STAMP, PREFS_POPOVER_WIDTH_PIXELS,
    STAGE_LENS_STRIP_HEIGHT_PIXELS, TITLEBAR_HEIGHT_PIXELS, VOID_CARD_WIDTH_PIXELS, VOID_HERO_STAMP,
    WINDOW_RESIZE_CORNER_PIXELS, WINDOW_RESIZE_EDGE_PIXELS, WorkbenchTheme, chrome, desk_popover_surface,
    void_row_alignment,
};
use crate::canvas::DockAnchor;
use crate::state::Placement;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

const fn is_light_theme(theme: WorkbenchTheme) -> bool {
    matches!(theme, WorkbenchTheme::Washi)
}

aethereal_ui::style! {
    /// Full-viewport transparent container.
    pub whole {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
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
    /// Quiet non-interactive status row in the Studio Titlebar shown while background stage rebuilds run.
    pub titlebar_rebuild_status {
        height: Length::Pixels(22.0),
        padding: pad(6.0, 4.0, 0.0, 0.0),
        gap: gap(5.0, 0.0),
        background: Colour::CLEAR,
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Muted monospace status text inside `titlebar_rebuild_status`.
    pub titlebar_rebuild_status_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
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
        width: Length::Pixels(width_pixels),
        height: Length::Share(1.0),
        margin: Edges {
            left: Length::Pixels(left_pixels),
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
    /// Compact horizontal row inside titlebar chip buttons (`[🌸]`, `[◧]`, `[◫]`).
    pub stage_picker_row {
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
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
    /// Square icon-only header button for Preferences, matching `topbar_panel_toggle_btn` on dark themes.
    pub header_icon_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        min_width: Length::Pixels(26.0),
        height: Length::Pixels(26.0),
        padding: pad(5.0, 5.0, 0.0, 0.0),
        radius: 6.0,
        background: if active {
            palette.accent_bg
        } else if is_light_theme(theme) {
            Colour::CLEAR
        } else {
            palette.btn_bg
        },
        border: Border {
            width: if active || !is_light_theme(theme) { 1.0 } else { 0.0 },
            colour: if active {
                palette.accent_border
            } else if is_light_theme(theme) {
                Colour::CLEAR
            } else {
                palette.btn_border
            },
        },
        hover_border: Border {
            width: if active || !is_light_theme(theme) { 1.0 } else { 0.0 },
            colour: if active {
                palette.accent_border
            } else if is_light_theme(theme) {
                Colour::CLEAR
            } else {
                palette.btn_hover_border
            },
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
    /// Tight auto-sized Workspace Preferences popover holding Theme (`Sumi Dark`/`Washi Light`) and Dock Side.
    pub prefs_popover_panel(theme: WorkbenchTheme): desk_popover_surface(theme) {
        width: Length::Pixels(PREFS_POPOVER_WIDTH_PIXELS),
        height: Length::Auto,
        padding: pad(9.0, 9.0, 9.0, 9.0),
        gap: gap(0.0, 6.0),
    }
    /// Recessed segmented control track inside `prefs_popover_panel` (also frames single-toggle rows with a quiet 1px hairline).
    pub prefs_option_row {
        width: Length::Share(1.0),
        padding: pad(2.0, 2.0, 2.0, 2.0),
        gap: gap(2.0, 0.0),
        radius: 6.0,
        background: Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.14 },
        border: Border { width: 1.0, colour: Colour { red: 0.12, green: 0.12, blue: 0.13, alpha: 0.28 } },
        align_items: Alignment::Center,
    }
    /// Segmented choice button inside `prefs_option_row`.
    pub prefs_option_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        radius: 4.5,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: if active { palette.accent_bg } else { Colour::CLEAR },
        hover_background: if active {
            palette.accent_bg
        } else {
            Colour { alpha: 0.06, ..palette.ink_primary }
        },
        press_background: if active {
            palette.accent_bg
        } else {
            Colour { alpha: 0.11, ..palette.ink_primary }
        },
        border: Border {
            width: if active { 1.0 } else { 0.0 },
            colour: if active { palette.accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }
    /// Label inside `prefs_option_btn` and menu rows, ellipsizing cleanly before crowding trailing chevrons.
    pub prefs_option_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Section caption inside dropdown and preferences popovers.
    pub dropdown_caption(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        padding: pad(4.0, 4.0, 0.0, 1.0),
        text_flow: Flow::Unbroken,
    }
    /// Vertical list of compact queued rows.
    pub dropdown_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
    }
    /// Docked collapsible, resizable left Projects Sidebar (`160px..=360px`, default `196px`, Push Stage mode)
    /// sitting flush along the left window edge.
    pub projects_sidebar_shell(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Share(1.0),
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Inner vertical column inside `projects_sidebar_shell`.
    pub projects_sidebar_body {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Share(1.0),
        align_items: Alignment::Stretch,
    }
    /// Titlebar toggle button for the left Projects Sidebar (calm neutral active fill on dark, accent on Washi Light).
    pub projects_sidebar_toggle_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if is_light_theme(theme) {
            if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg }
        } else if active {
            chrome(theme).btn_bg
        } else {
            chrome(theme).header_bg
        },
        border: Border {
            width: 1.0,
            colour: if is_light_theme(theme) {
                if active { chrome(theme).accent_border } else { chrome(theme).btn_border }
            } else if active {
                chrome(theme).input_border
            } else {
                chrome(theme).btn_border
            },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Top header bar inside the left Projects Sidebar aligned to `STAGE_LENS_STRIP_HEIGHT_PIXELS`.
    pub projects_sidebar_header {
        width: Length::Share(1.0),
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        padding: pad(6.0, 6.0, 0.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Full-width left-aligned `+ New Project` hairline button inside `projects_sidebar_header`.
    pub projects_new_btn(theme: WorkbenchTheme, width_pixels: f32) {
        let palette = chrome(theme);
        width: Length::Pixels((width_pixels - 18.0).max(0.0)),
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Label inside `projects_new_btn`.
    pub projects_new_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: if is_light_theme(theme) { chrome(theme).ink_secondary } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }
    /// Scrollable list region holding active projects and their nested workspaces.
    pub projects_sidebar_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        colour: chrome(theme).scroll_thumb,
    }
    /// Padded vertical stack of active project entries inside `projects_sidebar_scroll`.
    pub projects_sidebar_list {
        width: Length::Share(1.0),
        padding: pad(6.0, 6.0, 6.0, 6.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
    }
    /// Container holding one project row and its optional nested workspaces subtree.
    pub project_group {
        width: Length::Share(1.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// One active project row (`[▾] [● Name] [Archive]`); borderless soft tinted fill across all themes.
    pub project_row_shell(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        radius: 6.0,
        padding: pad(3.0, 4.0, 0.0, 0.0),
        gap: gap(2.0, 0.0),
        background: if !active {
            Colour::CLEAR
        } else if is_light_theme(theme) {
            chrome(theme).accent_bg
        } else {
            chrome(theme).btn_bg
        },
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Horizontal inner layout row inside the clickable `project_row_shell` button.
    pub project_row_content {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        gap: gap(2.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Expand/collapse chevron toggle button on a project row.
    pub project_chevron_btn {
        width: Length::Pixels(18.0),
        height: Length::Pixels(20.0),
        radius: 4.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Main clickable project label area filling the middle of `project_row_shell`.
    pub project_select_btn {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(24.0),
        radius: 4.0,
        padding: pad(4.0, 4.0, 0.0, 0.0),
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }
    /// Horizontal inner row inside sidebar buttons (`project_select_btn`, `projects_archived_toggle`).
    pub project_row_inner {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
    }
    /// Full readable project name inside `project_select_btn`.
    pub project_title_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if !active {
            if is_light_theme(theme) { chrome(theme).ink_primary } else { chrome(theme).ink_secondary }
        } else if is_light_theme(theme) {
            chrome(theme).accent_ink
        } else {
            chrome(theme).ink_primary
        },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Subtle status/activity counter on a project row (`Blank`, `1w`, `2p`).
    pub project_meta_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Subtle square action button (Archive) on the trailing edge of a project row.
    pub project_action_btn {
        width: Length::Pixels(20.0),
        height: Length::Pixels(20.0),
        radius: 4.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Indented subtree wrapper under an expanded project holding a 1px vertical guide and its workspace subtabs.
    pub project_subtabs_wrap {
        width: Length::Share(1.0),
        padding: pad(13.0, 4.0, 1.0, 3.0),
        gap: gap(7.0, 0.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Vertical 1px guide line alongside nested project workspace rows.
    pub project_subtab_guide(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }
    /// Vertical list of nested workspace rows (`Game`, open `Review` tab, etc.) beneath a project.
    pub project_subtabs_col {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
    }
    /// Clickable nested workspace row beneath an expanded project (borderless tinted selection).
    pub project_subtab_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Share(1.0),
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(7.0, 6.0, 0.0, 0.0),
        gap: gap(5.0, 0.0),
        background: if !active {
            Colour::CLEAR
        } else if is_light_theme(theme) {
            Colour { alpha: 0.62, ..chrome(theme).accent_bg }
        } else {
            Colour { alpha: 0.55, ..chrome(theme).btn_bg }
        },
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Label inside `project_subtab_btn`.
    pub project_subtab_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_muted },
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Collapsible bottom `Archived (N)` section inside the left Projects Sidebar.
    pub projects_archived_footer {
        width: Length::Share(1.0),
        padding: pad(6.0, 6.0, 6.0, 6.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Header toggle row for the collapsible `Archived (N)` section.
    pub projects_archived_toggle {
        width: Length::Share(1.0),
        height: Length::Pixels(24.0),
        radius: 5.0,
        padding: pad(4.0, 4.0, 0.0, 0.0),
        gap: gap(5.0, 0.0),
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Label inside `projects_archived_toggle` (`Archived (N)`), quieter when empty while staying WCAG-AA legible on Washi.
    pub projects_archived_label(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 11.0,
        colour: if enabled {
            palette.ink_muted
        } else if is_light_theme(theme) {
            palette.text_placeholder
        } else {
            Colour { alpha: 0.65, ..palette.ink_muted }
        },
        text_flow: Flow::Unbroken,
    }
    /// Bounded list of archived projects with bottom breathing room and one-click restore controls.
    pub projects_archived_list {
        width: Length::Share(1.0),
        max_height: Length::Pixels(128.0),
        padding: pad(0.0, 0.0, 2.0, 8.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
    }
    /// Single archived project row with muted title, spaced `Restore` pill, and remove button.
    pub archived_project_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        radius: 5.0,
        padding: pad(6.0, 4.0, 0.0, 0.0),
        gap: gap(8.0, 0.0),
        background: if is_light_theme(theme) {
            chrome(theme).btn_bg
        } else {
            Colour { alpha: 0.65, ..chrome(theme).btn_bg }
        },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Muted project title inside `archived_project_row`.
    pub archived_project_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }
    /// Compact `Restore` button inside `archived_project_row`.
    pub archived_restore_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(22.0),
        radius: 4.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if is_light_theme(theme) { palette.sidebar_bg } else { palette.btn_bg },
        border: Border {
            width: 1.0,
            colour: palette.btn_border,
        },
        hover_border: Border {
            width: 1.0,
            colour: palette.btn_hover_border,
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `archived_restore_btn`.
    pub archived_restore_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Compact 11x11 glyph slot for sidebar chevron and archive icons.
    pub tiny_glyph_slot(colour: Colour) {
        width: Length::Pixels(11.0),
        height: Length::Pixels(11.0),
        colour: colour,
        shrink: 0.0,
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
    /// Upward selector popover anchored above the composer model/effort chip.
    pub effort_popover_panel(theme: WorkbenchTheme): desk_popover_surface(theme) {
        width: Length::Pixels(256.0),
        height: Length::Auto,
        padding: pad(6.0, 6.0, 6.0, 6.0),
        gap: gap(0.0, 2.0),
    }
    /// Labeled topbar panel toggle (`Projects` on left, `Panel` on right), sharing a quiet 1px hairline on dark themes.
    pub topbar_panel_toggle_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(26.0),
        padding: pad(8.0, 9.0, 0.0, 0.0),
        gap: gap(5.0, 0.0),
        radius: 6.0,
        background: if is_light_theme(theme) {
            if active { palette.btn_bg } else { Colour::CLEAR }
        } else {
            palette.btn_bg
        },
        border: Border {
            width: if is_light_theme(theme) { 0.0 } else { 1.0 },
            colour: if is_light_theme(theme) {
                Colour::CLEAR
            } else if active {
                palette.input_border
            } else {
                palette.btn_border
            },
        },
        hover_border: Border {
            width: if is_light_theme(theme) { 0.0 } else { 1.0 },
            colour: if is_light_theme(theme) { Colour::CLEAR } else { palette.btn_hover_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside a topbar panel toggle button.
    pub topbar_panel_toggle_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { chrome(theme).ink_primary } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Full-width popup wrapper inside vertical lists (sidebar rows, model rows).
    pub full_width_popup {
        width: Length::Share(1.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Right-popout hover submenu panel listing reasoning effort choices for a hovered model row.
    pub effort_submenu_panel(theme: WorkbenchTheme): desk_popover_surface(theme) {
        width: Length::Pixels(172.0),
        height: Length::Auto,
        padding: pad(6.0, 6.0, 6.0, 6.0),
        gap: gap(0.0, 3.0),
    }
    /// Borderless menu choice row inside `effort_popover_panel` and effort submenus (subtle hover/selected fill only).
    pub effort_option_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        shrink: 0.0,
        radius: 5.0,
        padding: pad(8.0, 10.0, 0.0, 0.0),
        background: if active { palette.accent_bg } else { Colour::CLEAR },
        hover_background: if active {
            palette.accent_bg
        } else {
            Colour { alpha: 0.07, ..palette.ink_primary }
        },
        press_background: if active {
            palette.accent_bg
        } else {
            Colour { alpha: 0.12, ..palette.ink_primary }
        },
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::SpaceBetween,
    }
    /// Drag-grip handle inside the floating Void-mode Studio Drawer header.
    pub void_drawer_grip {
        width: Length::Pixels(28.0),
        height: Length::Pixels(22.0),
        shrink: 0.0,
    }
}
