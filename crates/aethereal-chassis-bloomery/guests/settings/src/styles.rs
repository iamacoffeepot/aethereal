//! Centered Studio Settings modal (`Appearance | Agents | Git Remotes | File Viewers | Daemons | Storage`) and storage/Git/daemon styles.

use aethereal_bloomery_desk_ui::styles::{WorkbenchTheme, chrome, desk_modal_surface, hover_tint, press_tint, rgb};
use aethereal_data::Plain;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Align, Colour, Font};
use aethereal_ui::prelude::*;

/// Fixed logical width of the Settings modal left navigation rail.
pub const SETTINGS_NAV_RAIL_WIDTH_PIXELS: f32 = 172.0;

/// Semantic badge tone for daemon lifecycle state and code-freshness indicators in `Settings -> Daemons`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk_ui.daemon_badge_tone")]
pub enum DaemonBadgeTone {
    Running,
    Starting,
    Warning,
    Danger,
    #[default]
    Neutral,
}

fn daemon_badge_colours(theme: WorkbenchTheme, tone: DaemonBadgeTone) -> (Colour, Colour, Colour) {
    let palette = chrome(theme);
    match tone {
        DaemonBadgeTone::Running => (palette.diff_add_bg, palette.btn_border, palette.diff_add_ink),
        DaemonBadgeTone::Starting => (palette.diff_hunk_bg, palette.btn_border, palette.diff_hunk_ink),
        DaemonBadgeTone::Warning => (palette.banner_bg, palette.banner_border, palette.banner_ink),
        DaemonBadgeTone::Danger => (palette.alert_bg, palette.alert_border, palette.alert_ink),
        DaemonBadgeTone::Neutral => (palette.header_bg, palette.btn_border, palette.ink_secondary),
    }
}

/// Visual segment tone for one bucket in the `Settings -> Storage` proportional disk usage bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk_ui.storage_bar_tone")]
pub enum StorageBarTone {
    JournalSqlite,
    Blobs,
    WasiCache,
    ReactorsCache,
    SabiAssets,
}

fn storage_tone_colour(theme: WorkbenchTheme, tone: StorageBarTone) -> Colour {
    if matches!(theme, WorkbenchTheme::Washi) {
        match tone {
            StorageBarTone::JournalSqlite => rgb(56, 102, 204),
            StorageBarTone::Blobs => rgb(28, 138, 118),
            StorageBarTone::WasiCache => rgb(196, 124, 34),
            StorageBarTone::ReactorsCache => rgb(132, 82, 186),
            StorageBarTone::SabiAssets => rgb(196, 86, 68),
        }
    } else {
        match tone {
            StorageBarTone::JournalSqlite => rgb(104, 148, 240),
            StorageBarTone::Blobs => rgb(72, 188, 164),
            StorageBarTone::WasiCache => rgb(228, 166, 74),
            StorageBarTone::ReactorsCache => rgb(172, 122, 232),
            StorageBarTone::SabiAssets => rgb(226, 116, 98),
        }
    }
}

aethereal_ui::style! {
    /// Elevated centered Settings dialog surface sharing `aethereal-lattice` modal radius, border, and shadow,
    /// filling the `child` slot assigned by `Desk` (or an isolated panel harness viewport).
    pub settings_modal_card(theme: WorkbenchTheme): desk_modal_surface(theme) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        padding: pad(0.0, 0.0, 0.0, 0.0),
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }

    /// Top modal header bar pairing title, quiet subtitle, and the close button.
    pub settings_modal_header {
        width: Length::Share(1.0),
        padding: pad(20.0, 16.0, 12.0, 12.0),
        gap: gap(12.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Stacked title and subtitle column on the left side of [`settings_modal_header`].
    pub settings_modal_title_group {
        gap: gap(0.0, 2.0),
        align_items: Alignment::Start,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }

    /// Primary heading inside [`settings_modal_header`].
    pub settings_modal_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 15.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Quiet subtitle beneath [`settings_modal_title`].
    pub settings_modal_subtitle(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
    }

    /// 28x28px close button on the top-right corner of the Settings modal.
    pub settings_close_btn(theme: WorkbenchTheme) {
        width: Length::Pixels(28.0),
        height: Length::Pixels(28.0),
        radius: 5.0,
        background: Colour::CLEAR,
        hover_background: hover_tint(theme),
        press_background: press_tint(theme),
        border: Border { width: 0.0, colour: Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Two-column modal body splitting the left navigation rail and scrollable right content pane.
    pub settings_modal_body {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_height: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }

    /// Left navigation rail holding the three Settings sections (`Appearance`, `Agents`, `Git Remotes`).
    pub settings_nav_rail {
        width: Length::Pixels(SETTINGS_NAV_RAIL_WIDTH_PIXELS),
        height: Length::Share(1.0),
        padding: pad(10.0, 10.0, 12.0, 12.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Borderless navigation rail item with a calm active fill.
    pub settings_nav_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        height: Length::Pixels(30.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        radius: 6.0,
        background: if active { palette.accent_bg } else { Colour::CLEAR },
        hover_background: if active { palette.accent_bg } else { hover_tint(theme) },
        press_background: if active { palette.accent_bg } else { press_tint(theme) },
        border: Border {
            width: if active { 1.0 } else { 0.0 },
            colour: if active { palette.accent_border } else { Colour::CLEAR },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// Inner row inside [`settings_nav_btn`] aligning the tab label and optional count.
    pub settings_nav_btn_inner {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Label inside [`settings_nav_btn`].
    pub settings_nav_btn_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.5,
        colour: if active { palette.accent_ink } else { palette.ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Quiet trailing count inside [`settings_nav_btn`] for `Git Remotes`.
    pub settings_nav_count_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 10.5,
        colour: if active { palette.accent_ink } else { palette.ink_muted },
        text_flow: Flow::Unbroken,
    }

    /// 1px vertical separator dividing the navigation rail from the right content pane.
    pub settings_rail_rim(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Share(1.0),
        background: chrome(theme).header_rim,
        shrink: 0.0,
    }

    /// Scrollable right content pane inside the Settings modal.
    pub settings_content_scroll(theme: WorkbenchTheme) {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        height: Length::Share(1.0),
        colour: chrome(theme).scroll_thumb,
    }

    /// Padded vertical stack inside [`settings_content_scroll`].
    pub settings_content_body {
        width: Length::Share(1.0),
        padding: pad(20.0, 20.0, 12.0, 12.0),
        gap: gap(0.0, 12.0),
        align_items: Alignment::Stretch,
    }

    /// One active tab pane inside [`settings_content_body`].
    pub settings_tab_pane {
        width: Length::Share(1.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
    }

    /// One preference group pairing caption, controls, and plain-English helper copy.
    pub settings_section {
        width: Length::Share(1.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Header row for a Settings section with an optional trailing action button.
    pub settings_section_header_row {
        width: Length::Share(1.0),
        gap: gap(8.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Primary section title inside the Settings content pane.
    pub settings_section_heading(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 13.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Plain-English helper copy explaining one setting or section.
    pub settings_helper_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
    }

    /// Compact inline row pairing a theme color swatch dot with its label.
    pub settings_theme_option_inner {
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
    }

    /// 9px circular preview swatch showing a theme surface color inside Appearance settings.
    pub settings_theme_swatch_dot(theme: WorkbenchTheme) {
        width: Length::Pixels(9.0),
        height: Length::Pixels(9.0),
        radius: 4.5,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).ink_muted },
        shrink: 0.0,
    }

    /// Quiet 1px neutral hairline outline button used for inline Settings and Git actions.
    pub settings_outline_btn(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(26.0),
        padding: pad(10.0, 10.0, 0.0, 0.0),
        radius: 5.0,
        background: Colour::CLEAR,
        hover_background: if enabled { hover_tint(theme) } else { Colour::CLEAR },
        press_background: if enabled { press_tint(theme) } else { Colour::CLEAR },
        border: Border {
            width: 1.0,
            colour: if enabled { palette.btn_border } else { palette.disabled_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if enabled { palette.btn_hover_border } else { palette.disabled_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`settings_outline_btn`].
    pub settings_outline_btn_text(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if enabled { palette.ink_primary } else { palette.disabled_ink },
        text_flow: Flow::Unbroken,
    }

    /// Crisp 1px hairline toggle button for boolean agent preferences such as auto-compact on hibernate.
    pub settings_outline_toggle_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(28.0),
        padding: pad(12.0, 12.0, 0.0, 0.0),
        radius: 5.0,
        background: if active { palette.accent_bg } else { Colour::CLEAR },
        hover_background: if active { palette.accent_bg } else { hover_tint(theme) },
        press_background: if active { palette.accent_bg } else { press_tint(theme) },
        border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.btn_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.btn_hover_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        align_self: SelfAlign::Own(Alignment::Start),
        shrink: 0.0,
    }

    /// Label inside [`settings_outline_toggle_btn`].
    pub settings_outline_toggle_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.0,
        colour: if active { palette.accent_ink } else { palette.ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Primary confirmation button inside Settings forms (e.g. `Save Remote`).
    pub settings_primary_btn(theme: WorkbenchTheme, enabled: bool) {
        height: Length::Pixels(28.0),
        padding: pad(14.0, 14.0, 0.0, 0.0),
        radius: 5.0,
        background: if enabled { chrome(theme).send_ready_bg } else { chrome(theme).send_idle_bg },
        border: Border {
            width: 1.0,
            colour: if enabled { chrome(theme).send_ready_border } else { chrome(theme).send_idle_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`settings_primary_btn`].
    pub settings_primary_btn_text(theme: WorkbenchTheme, enabled: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if enabled { chrome(theme).send_ready_ink } else { chrome(theme).send_idle_ink },
        text_flow: Flow::Unbroken,
    }

    /// Calm empty-state card shown in `Settings -> Git Remotes` before any remote is configured.
    pub settings_empty_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 16.0, 16.0),
        gap: gap(0.0, 10.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// Vertical list of configured Git remote cards.
    pub settings_git_list {
        width: Length::Share(1.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
    }

    /// One configured Git remote card showing its project/head identity, target, status, and actions.
    pub settings_git_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 6.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Top metadata row inside [`settings_git_card`] pairing project name, head badge, and link policy badge.
    pub settings_git_card_top_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Human-friendly project or workspace title inside [`settings_git_card`].
    pub settings_git_card_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.5,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Spacious Add / Edit Git remote form card inside `Settings -> Git Remotes`.
    pub settings_git_form_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 10.0, 12.0),
        gap: gap(0.0, 7.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Side-by-side 2-column field row inside [`settings_git_form_card`].
    pub settings_git_two_col_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// Equal-width half column inside [`settings_git_two_col_row`].
    pub settings_git_half_col {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 3.0),
        align_items: Alignment::Stretch,
    }

    /// Wrapping row of selectable target head chips inside the Add Remote form.
    pub settings_git_head_picker_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 6.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Selectable target head pill (`Void (Studio) · engine/main`, `Pong · project/1`, `Custom head…`).
    pub settings_git_head_chip(theme: WorkbenchTheme, selected: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        radius: 5.0,
        background: if selected { palette.accent_bg } else { Colour::CLEAR },
        hover_background: if selected { palette.accent_bg } else { hover_tint(theme) },
        press_background: if selected { palette.accent_bg } else { press_tint(theme) },
        border: Border {
            width: 1.0,
            colour: if selected { palette.accent_border } else { palette.btn_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if selected { palette.accent_border } else { palette.btn_hover_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`settings_git_head_chip`].
    pub settings_git_head_chip_text(theme: WorkbenchTheme, selected: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 10.5,
        colour: if selected { palette.accent_ink } else { palette.ink_primary },
        text_flow: Flow::Unbroken,
    }

    /// Footer button row inside [`settings_git_form_card`] holding `Save Remote` and `Cancel`.
    pub settings_git_form_footer {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 4.0, 0.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::End,
        shrink: 0.0,
    }

    /// Content card inside `Settings -> Storage` (footprint summary, journal snapshot, blob breakdown, folders).
    pub settings_storage_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(12.0, 12.0, 11.0, 11.0),
        gap: gap(0.0, 9.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Top summary row pairing total disk footprint headline with active-location count.
    pub settings_storage_summary_top_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::End,
        shrink: 0.0,
    }

    /// Left stacked label + big footprint number inside [`settings_storage_summary_top_row`].
    pub settings_storage_summary_left {
        gap: gap(0.0, 3.0),
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// Large crisp mono readout for the total Bloomery disk footprint.
    pub settings_storage_total_value(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 20.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Right-aligned summary caption inside [`settings_storage_summary_top_row`].
    pub settings_storage_summary_meta(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Horizontal rounded container track for the proportional disk-usage stacked bar.
    pub settings_storage_bar_track(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(10.0),
        radius: 5.0,
        gap: gap(1.0, 0.0),
        background: chrome(theme).input_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        overflow: Overflow::Clip,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// One proportional filled slice inside [`settings_storage_bar_track`].
    pub settings_storage_bar_segment(theme: WorkbenchTheme, tone: StorageBarTone, weight: f32) {
        grow: weight,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(4.0),
        height: Length::Share(1.0),
        background: storage_tone_colour(theme, tone),
    }

    /// Wrapping legend row underneath [`settings_storage_bar_track`].
    pub settings_storage_legend_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(12.0, 5.0),
        wrap: true,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// One color-coded legend item pairing a swatch dot with its label, size, and percentage.
    pub settings_storage_legend_item {
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Swatch dot inside [`settings_storage_legend_item`].
    pub settings_storage_legend_dot(theme: WorkbenchTheme, tone: StorageBarTone) {
        width: Length::Pixels(8.0),
        height: Length::Pixels(8.0),
        radius: 4.0,
        background: storage_tone_colour(theme, tone),
        shrink: 0.0,
    }

    /// Legend text (`Journal SQLite · 18.2 MB · 4%`) inside [`settings_storage_legend_item`].
    pub settings_storage_legend_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }

    /// 4-column metric strip inside the Journal Snapshot card.
    pub settings_storage_metric_strip {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// One equal-width metric tile (`Entries`, `Heads`, `Schemas`, `Blobs`) inside [`settings_storage_metric_strip`].
    pub settings_storage_metric_tile(theme: WorkbenchTheme) {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        padding: pad(9.0, 9.0, 8.0, 8.0),
        gap: gap(0.0, 2.0),
        radius: 6.0,
        background: chrome(theme).input_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Start,
    }

    /// Uppercase metric tile caption (`ENTRIES`, `HEADS`, `SCHEMAS`, `BLOBS`).
    pub settings_storage_metric_label(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 9.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Ellipsis,
    }

    /// Prominent mono metric tile number.
    pub settings_storage_metric_value(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Mono,
        font_size: 15.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Ellipsis,
    }

    /// Quiet sub-caption inside [`settings_storage_metric_tile`] (`seq #1,482`, `branches`, `186.4 MB`).
    pub settings_storage_metric_sub(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Ellipsis,
    }

    /// Vertical list of blob category or folder rows inside a storage card.
    pub settings_storage_rows {
        width: Length::Share(1.0),
        gap: gap(0.0, 9.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// One blob category row (header + mini proportion bar).
    pub settings_storage_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Top horizontal line of one blob category or folder row.
    pub settings_storage_row_header {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Primary row title (`Compiled Wasm Builds`, `Journal Root`).
    pub settings_storage_row_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Right-aligned mono count and byte summary (`24 items · 142.8 MB · 77%`).
    pub settings_storage_row_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        shrink: 0.0,
        text_flow: Flow::Unbroken,
    }

    /// Mini horizontal proportion bar track beneath each blob category row.
    pub settings_storage_mini_bar_track(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(5.0),
        radius: 3.0,
        background: chrome(theme).input_bg,
        overflow: Overflow::Clip,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Filled portion of [`settings_storage_mini_bar_track`].
    pub settings_storage_mini_bar_fill(theme: WorkbenchTheme, weight: f32) {
        grow: weight,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(4.0),
        height: Length::Share(1.0),
        radius: 3.0,
        background: storage_tone_colour(theme, StorageBarTone::Blobs),
    }

    /// Unfilled trailing spacer inside [`settings_storage_mini_bar_track`].
    pub settings_storage_mini_bar_rest(weight: f32) {
        grow: weight,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        height: Length::Share(1.0),
    }

    /// One Bloomery folder row inside the Bloomery Folders card.
    pub settings_storage_folder_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Monospace path line beneath each Bloomery folder row.
    pub settings_storage_folder_path(theme: WorkbenchTheme, configured: bool) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Mono,
        font_size: 10.5,
        colour: if configured { chrome(theme).ink_muted } else { chrome(theme).ink_secondary },
        text_flow: Flow::Ellipsis,
    }

    /// Quiet trailing summary readout in the `Settings -> Daemons` header row.
    pub settings_daemon_summary_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// One supervised daemon card inside `Settings -> Daemons`.
    pub settings_daemon_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 6.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
        shrink: 0.0,
    }

    /// Top row inside [`settings_daemon_card`] pairing daemon identity on the left with fixed action buttons on the right.
    pub settings_daemon_top_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Left flexible identity column inside [`settings_daemon_top_row`].
    pub settings_daemon_identity_col {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
    }

    /// Inline row pairing the daemon actor kind name and its key (or `(singleton)` label).
    pub settings_daemon_title_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Monospace actor kind name inside [`settings_daemon_title_row`].
    pub settings_daemon_title(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 12.0,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Quiet instance key or `(singleton)` suffix inside [`settings_daemon_title_row`].
    pub settings_daemon_key(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        shrink: 0.0,
        text_flow: Flow::Unbroken,
    }

    /// Fixed-position trailing action buttons (`Restart`, `Stop`) inside [`settings_daemon_top_row`].
    pub settings_daemon_actions_row {
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Wrapping badge strip showing daemon lifecycle state and code-freshness badges.
    pub settings_daemon_badges_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 4.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Semantic status or code-freshness badge pill inside [`settings_daemon_badges_row`].
    pub settings_daemon_badge(theme: WorkbenchTheme, tone: DaemonBadgeTone) {
        let (bg, border, _) = daemon_badge_colours(theme, tone);
        padding: pad(7.0, 7.0, 2.0, 2.0),
        radius: 5.0,
        background: bg,
        border: Border { width: 1.0, colour: border },
        shrink: 0.0,
    }

    /// Label inside [`settings_daemon_badge`].
    pub settings_daemon_badge_text(theme: WorkbenchTheme, tone: DaemonBadgeTone) {
        let (_, _, ink) = daemon_badge_colours(theme, tone);
        font: Font::Mono,
        font_size: 10.5,
        colour: ink,
        text_flow: Flow::Unbroken,
    }

    /// Wrapped monospace supervision metadata line (generation, restart policy, crashes, holders).
    pub settings_daemon_meta_text(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::BreakWord,
    }

    /// Wrapped secondary detail line (holder paths, dependencies, or stale blob digest mismatch).
    pub settings_daemon_detail_text(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::BreakWord,
    }

    /// Grouped settings card inside `Settings -> Audio`.
    pub settings_audio_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 8.0),
        radius: 7.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
        shrink: 0.0,
    }

    /// Top action group (`Refresh`, `Reconnect`) in the `Settings -> Audio` header row.
    pub settings_audio_header_actions {
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Status summary row pairing the live badge, active device name, and sample-rate/channel readout.
    pub settings_audio_status_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 4.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Primary device name or inactive reason text inside the audio status strip.
    pub settings_audio_status_name(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 12.5,
        colour: chrome(theme).ink_primary,
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Ellipsis,
    }

    /// Monospace format readout (`48 kHz · 2 ch`) on the trailing edge of the audio status strip.
    pub settings_audio_status_meta(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_secondary,
        shrink: 0.0,
        text_flow: Flow::Unbroken,
    }

    /// Master output control row pairing the fixed Mute/Unmute button, volume slider, and percentage readout.
    pub settings_audio_master_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Master output volume slider track style inside `Settings -> Audio`.
    pub settings_audio_volume_slider(theme: WorkbenchTheme, enabled: bool) {
        let p = chrome(theme);
        font_size: 8.0,
        padding: pad(0.0, 0.0, 6.0, 6.0),
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(80.0),
        colour: if enabled { p.accent_ink } else { p.disabled_ink },
    }

    /// Fixed-width right-aligned master volume percentage label (`0%`–`100%`) preventing horizontal jitter.
    pub settings_audio_volume_readout(theme: WorkbenchTheme, muted: bool) {
        let p = chrome(theme);
        width: Length::Pixels(44.0),
        font: Font::Mono,
        font_size: 11.5,
        colour: if muted { p.ink_muted } else { p.ink_primary },
        text_align: Align::Right,
        shrink: 0.0,
        text_flow: Flow::Unbroken,
    }

    /// Selectable list container for output devices inside `Settings -> Audio`.
    pub settings_audio_device_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Clickable output device row (`System Default` or an enumerated OS device) with quiet selection highlight.
    pub settings_audio_device_row(theme: WorkbenchTheme, selected: bool, enabled: bool) {
        let p = chrome(theme);
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 7.0, 7.0),
        gap: gap(10.0, 0.0),
        radius: 6.0,
        background: if selected { p.row_selected } else { Colour::CLEAR },
        border: Border { width: 1.0, colour: if selected { p.btn_border } else { Colour::CLEAR } },
        align_items: Alignment::Center,
        shrink: 0.0,
        hover_background: if !enabled {
            if selected { p.row_selected } else { Colour::CLEAR }
        } else if selected {
            p.row_selected_hover
        } else {
            p.row_hover
        },
        transition: Transition::fast(),
    }

    /// Horizontal row inside an audio output device `Button` separating the radio dot from labels.
    pub settings_audio_device_row_inner {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Outer circular radio indicator for an output device row.
    pub settings_audio_radio_outer(theme: WorkbenchTheme, selected: bool) {
        let p = chrome(theme);
        width: Length::Pixels(14.0),
        height: Length::Pixels(14.0),
        radius: 7.0,
        border: Border { width: 1.5, colour: if selected { p.accent_ink } else { p.btn_border } },
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Filled inner dot inside [`settings_audio_radio_outer`] when selected.
    pub settings_audio_radio_inner(theme: WorkbenchTheme, selected: bool) {
        let p = chrome(theme);
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: if selected { p.accent_ink } else { Colour::CLEAR },
        shrink: 0.0,
    }

    /// Flexible column holding device name and optional subtitle inside an output device row.
    pub settings_audio_device_text_col {
        grow: 1.0,
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 1.0),
        align_items: Alignment::Stretch,
    }

    /// Output device display name inside [`settings_audio_device_row`].
    pub settings_audio_device_title(theme: WorkbenchTheme, selected: bool, enabled: bool) {
        let p = chrome(theme);
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 12.0,
        colour: if !enabled {
            p.disabled_ink
        } else if selected {
            p.ink_primary
        } else {
            p.ink_secondary
        },
        text_flow: Flow::Ellipsis,
    }

    /// Quiet secondary hint below `System Default` naming the current OS default device.
    pub settings_audio_device_sub(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Ellipsis,
    }

    /// Quiet `"OS Default"` trailing pill on the device currently chosen as system default.
    pub settings_audio_default_badge(theme: WorkbenchTheme) {
        let p = chrome(theme);
        padding: pad(6.0, 6.0, 2.0, 2.0),
        radius: 4.0,
        background: p.pill_bg,
        border: Border { width: 1.0, colour: p.pill_border },
        shrink: 0.0,
    }

    /// Label inside [`settings_audio_default_badge`].
    pub settings_audio_default_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }

    /// Compact per-`(provider, model)` TTL row inside Settings -> Agents.
    pub settings_ttl_row(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Share(1.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(8.0, 6.0),
        radius: 6.0,
        background: palette.drawer_card_bg,
        border: Border { width: 1.0, colour: palette.drawer_card_border },
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Monospace `(provider · model)` identifier label inside `settings_ttl_row`.
    pub settings_ttl_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.0,
        colour: chrome(theme).ink_primary,
        shrink: 1.0,
        min_width: Length::Pixels(120.0),
        text_flow: Flow::Ellipsis,
    }

    /// Quiet neutral badge row inside `Settings -> File Viewers`.
    pub settings_viewer_meta_row {
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Subtle hairline pill badge inside `Settings -> File Viewers`.
    pub settings_viewer_badge(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        padding: pad(7.0, 7.0, 2.0, 2.0),
        border: Border { width: 1.0, colour: palette.btn_border },
        radius: 5.0,
        background: palette.header_bg,
        shrink: 0.0,
    }
    /// Text inside [`settings_viewer_badge`].
    pub settings_viewer_badge_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
}

#[cfg(test)]
mod tests {
    use super::settings_modal_card;
    use aethereal_bloomery_desk_ui::styles::{WorkbenchTheme, chrome, desk_popup_shadow};
    use aethereal_lattice::styles::RADIUS_MODAL_PIXELS;

    #[test]
    fn settings_modal_card_shares_lattice_radius_and_theme_shadow() {
        for theme in [WorkbenchTheme::Sumi, WorkbenchTheme::Obsidian, WorkbenchTheme::Kuro, WorkbenchTheme::Washi] {
            let p = chrome(theme);
            let card = settings_modal_card(theme);
            assert_eq!(card.background, p.popup_bg, "{theme:?}: must use popup_bg");
            assert_eq!(card.radius, RADIUS_MODAL_PIXELS, "{theme:?}: must use RADIUS_MODAL_PIXELS");
            assert_eq!(card.shadow, Some(desk_popup_shadow(theme)), "{theme:?}: must carry theme popup shadow");
        }
    }
}
