//! Layout and theme styles for Bloomery Desk's Center Swarm Topology Map, Right Swarm Inspector,
//! Projects Sidebar active-swarm badge, and Files Diff-vs-main switcher (Bloomery ADR-0006 Phase 2B).

use super::sabi::SabiTone;
use super::theme::{WorkbenchTheme, chrome, desk_popover_surface};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

fn swarm_tone_fill_colour(theme: WorkbenchTheme, tone: SabiTone) -> Colour {
    let palette = chrome(theme);
    match tone {
        SabiTone::Muted => palette.chip_bg,
        SabiTone::Clean => Colour { alpha: 0.14, ..palette.dot_ready },
        SabiTone::Warn => Colour { alpha: 0.14, ..palette.dot_working },
        SabiTone::Danger => Colour { alpha: 0.14, ..palette.dot_danger },
    }
}

fn swarm_tone_ink_colour(theme: WorkbenchTheme, tone: SabiTone) -> Colour {
    let palette = chrome(theme);
    if theme.is_dark() {
        match tone {
            SabiTone::Muted => palette.ink_secondary,
            SabiTone::Clean => palette.diff_add_ink,
            SabiTone::Warn => palette.banner_ink,
            SabiTone::Danger => palette.diff_del_ink,
        }
    } else {
        match tone {
            SabiTone::Muted => palette.ink_secondary,
            SabiTone::Clean => palette.dot_ready,
            SabiTone::Warn => palette.dot_working,
            SabiTone::Danger => palette.dot_danger,
        }
    }
}

aethereal_ui::style! {
    /// Top bar of the Center Swarm Topology canvas holding the compact overlay control pill.
    pub swarm_stage_top_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(16, 10),
        gap: xy(10, 6),
        background: palette.header_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Compact overlay control pill (`<Blueprint> · Turn N · Rework X/Y` + Pause/Resume + Stop).
    pub swarm_control_pill(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        padding: xy(10, 5),
        gap: xy(8, 4),
        radius: 8.0,
        background: palette.drawer_card_bg,
        border: border(1, palette.deck_rim),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Monospace run metadata inside [`swarm_control_pill`].
    pub swarm_control_meta(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 11.5,
        colour: palette.ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Quiet secondary caption beside the control pill (draft hint or pause reason).
    pub swarm_control_caption(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: palette.ink_secondary,
        text_flow: Flow::Ellipsis,
    }

    /// Inline action button with a quiet neutral hairline outline; softly recessed when disabled.
    pub swarm_action_btn(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        height: px(24),
        padding: xy(8, 0),
        radius: 5.0,
        background: Colour::CLEAR,
        border: border(1, if enabled { palette.btn_border } else { palette.disabled_border }),
        hover_border: border(1, if enabled { palette.btn_hover_border } else { palette.disabled_border }),
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }

    /// Label inside [`swarm_action_btn`], clearly quieter when disabled.
    pub swarm_action_btn_text(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if enabled { palette.ink_primary } else { palette.disabled_ink },
        text_flow: Flow::Unbroken,
    }

    /// Emphasized Launch / Send button with restrained tonal fill.
    pub swarm_primary_btn(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        height: px(28),
        padding: xy(12, 0),
        radius: 6.0,
        background: if enabled { palette.send_ready_bg } else { palette.send_idle_bg },
        border: border(1, if enabled { palette.send_ready_border } else { palette.send_idle_border }),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside [`swarm_primary_btn`].
    pub swarm_primary_btn_text(theme: WorkbenchTheme, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.0,
        colour: if enabled { palette.send_ready_ink } else { palette.send_idle_ink },
        text_flow: Flow::Unbroken,
    }

    /// Scrollable canvas area hosting the spatial multi-stage topology graph.
    pub swarm_canvas_scroll(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        grow: 1.0,
        shrink: 1.0,
        basis: px(0),
        min_width: px(0),
        min_height: px(0),
        background: palette.sidebar_bg,
        padding: xy(16, 16),
        gap: xy(0, 14),
        align_items: Alignment::Stretch,
    }

    /// Wrapping spatial flow row holding Stage containers separated by baton connectors.
    pub swarm_topology_flow {
        width: fill,
        min_width: px(0),
        gap: xy(12, 12),
        wrap: true,
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// One clickable Stage container column on the Topology Map (`Oracle`, `Workers`, `ExpertGates`, `Queue`).
    pub swarm_stage_card(theme: WorkbenchTheme, selected: bool) {
        let palette = chrome(theme);
        width: px(224),
        min_width: px(180),
        padding: xy(10, 10),
        gap: xy(0, 8),
        radius: 8.0,
        background: palette.drawer_card_bg,
        border: border(if selected { 2.0 } else { 1.0 }, if selected { palette.accent_border } else { palette.deck_rim }),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Clickable Stage header inside [`swarm_stage_card`].
    pub swarm_stage_header_btn {
        width: fill,
        min_width: px(0),
        padding: xy(4, 4),
        radius: 5.0,
        background: Colour::CLEAR,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Intrinsic-width wrapper pairing one Stage container with its trailing baton connector inside [`swarm_topology_flow`].
    pub swarm_stage_slot_row {
        gap: xy(10, 0),
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// Row layout inside [`swarm_stage_header_btn`].
    pub swarm_stage_header_row {
        width: fill,
        min_width: px(0),
        gap: xy(6, 0),
        align_items: Alignment::Center,
    }

    /// Stage title inside the Topology Map card.
    pub swarm_stage_title(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 12.5,
        colour: palette.ink_primary,
        text_flow: Flow::Ellipsis,
    }

    /// Vertical list of node cards inside a Stage container.
    pub swarm_node_list {
        width: fill,
        min_width: px(0),
        gap: xy(0, 6),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Interactive node card inside a Stage container on the Topology Map.
    pub swarm_node_card(theme: WorkbenchTheme, selected: bool) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(8, 7),
        gap: xy(0, 4),
        radius: 6.0,
        background: palette.sidebar_bg,
        border: border(if selected { 2.0 } else { 1.0 }, if selected { palette.accent_border } else { palette.card_border }),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Top metadata row inside a node card (`Kind` pill + spacer + `Phase` badge).
    pub swarm_node_top_row {
        width: fill,
        min_width: px(0),
        gap: xy(6, 2),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Primary node title inside a Topology Map node card.
    pub swarm_node_title(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        font: Font::Sans,
        font_size: 12.0,
        colour: palette.ink_primary,
        text_flow: Flow::Ellipsis,
    }

    /// Clickable header block inside a Topology Map node card (kept separate from inline thumbnail button).
    pub swarm_node_header_btn {
        width: fill,
        min_width: px(0),
        padding: xy(0, 0),
        gap: xy(0, 4),
        radius: 4.0,
        background: Colour::CLEAR,
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Secondary monospace metadata line inside a node card (model/effort or branch).
    pub swarm_node_meta(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        font: Font::Mono,
        font_size: 10.5,
        colour: palette.ink_secondary,
        text_flow: Flow::Ellipsis,
    }

    /// Quiet inline thumbnail button rendered directly on visual Worker, `VisualGate`, and Oracle nodes on the
    /// Topology Map (opens Desk's unified `#1161` Lightbox for multi-round scrubbing).
    pub swarm_node_thumb_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(4, 4),
        gap: xy(0, 4),
        radius: 5.0,
        background: palette.drawer_card_bg,
        border: border(1, palette.deck_rim),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Compact aspect-contained GPU-viewport-resident `Picture` slot inside [`swarm_node_thumb_btn`].
    pub swarm_node_thumb_picture {
        width: fill,
        min_width: px(0),
        height: px(68),
        shrink: 0.0,
    }

    /// Compact footer row beneath an inline Topology Map node thumbnail (`R2 · Rework` + `Lightbox`).
    pub swarm_node_thumb_footer {
        width: fill,
        min_width: px(0),
        gap: xy(4, 0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Quiet monospace round/verdict caption inside [`swarm_node_thumb_footer`].
    pub swarm_node_thumb_caption(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 10.0,
        colour: palette.ink_secondary,
        text_flow: Flow::Ellipsis,
    }

    /// Compact kind or status pill rendered on nodes, stages, and verdict badges.
    pub swarm_pill(theme: WorkbenchTheme, tone: SabiTone) {
        height: px(18),
        padding: xy(6, 0),
        radius: 4.0,
        background: swarm_tone_fill_colour(theme, tone),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Monospace label inside [`swarm_pill`], calibrated for WCAG AA contrast across light and dark themes.
    pub swarm_pill_text(theme: WorkbenchTheme, tone: SabiTone) {
        font: Font::Mono,
        font_size: 10.0,
        colour: swarm_tone_ink_colour(theme, tone),
        text_flow: Flow::Unbroken,
    }

    /// Visual baton connector (`→`) and inline `+` gate injection button between stages.
    pub swarm_edge_connector {
        padding: xy(2, 18),
        gap: xy(0, 6),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Baton arrow glyph (`→`) highlighted when upstream work is active or passed.
    pub swarm_edge_arrow(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 14.0,
        colour: if active { palette.dot_ready } else { palette.ink_muted },
        text_flow: Flow::Unbroken,
    }

    /// Inline `+` edge button triggering Critique Library `ExpertGate` injection.
    pub swarm_edge_plus_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: px(22),
        padding: xy(7, 0),
        radius: 11.0,
        background: palette.chip_bg,
        border: border(1, palette.chip_border),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`swarm_edge_plus_btn`].
    pub swarm_edge_plus_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 11.0,
        colour: palette.ink_primary,
        text_flow: Flow::Unbroken,
    }

    /// Critique Library popup panel anchored to an edge `+` button.
    pub swarm_gate_popup(theme: WorkbenchTheme) : desk_popover_surface(theme) {
        width: px(216),
        padding: xy(6, 6),
        gap: xy(0, 3),
        align_items: Alignment::Stretch,
    }

    /// Right Panel `Swarm` pane root container matching `FilesPane` and `QueuePane` sizing.
    pub swarm_drawer_pane(width_pixels: f32) {
        width: px((width_pixels - 6.0).max(120.0)),
        height: fill,
        min_width: px(0),
        min_height: px(0),
        grow: 1.0,
        shrink: 1.0,
        basis: px(0),
        align_items: Alignment::Stretch,
    }

    /// Row 2 Swarm Tab Strip — exact 32px parity with Chat's agent strip (`[● Swarm 1] [+]  Archived (0)`).
    pub swarm_tab_strip(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        height: px(32),
        padding: xy(8, 0),
        gap: xy(4, 0),
        background: palette.header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Horizontal row of active swarm tabs inside [`swarm_tab_strip`].
    pub swarm_tab_items_row {
        grow: 1.0,
        shrink: 1.0,
        basis: px(0),
        min_width: px(0),
        gap: xy(4, 0),
        align_items: Alignment::Center,
    }

    /// One swarm tab button inside Row 2 (`[● Swarm 1]`).
    pub swarm_tab_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: px(24),
        padding: xy(6, 0),
        radius: 5.0,
        background: if active { palette.drawer_card_bg } else { Colour::CLEAR },
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 1.0,
        min_width: px(0),
        max_width: px(156),
    }

    /// Inner row pairing status dot and swarm title inside [`swarm_tab_btn`].
    pub swarm_tab_inner {
        gap: xy(5, 0),
        align_items: Alignment::Center,
        shrink: 1.0,
        min_width: px(0),
    }

    /// Label inside [`swarm_tab_btn`].
    pub swarm_tab_label(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { palette.ink_primary } else { palette.ink_secondary },
        shrink: 1.0,
        min_width: px(0),
        text_flow: Flow::Ellipsis,
    }

    /// Scrollable body of the Right Swarm Inspector.
    pub swarm_body_scroll(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        grow: 1.0,
        shrink: 1.0,
        basis: px(0),
        min_width: px(0),
        min_height: px(0),
        background: palette.sidebar_bg,
        padding: xy(10, 10),
        gap: xy(0, 10),
        align_items: Alignment::Stretch,
    }

    /// Section card inside the Right Swarm Inspector (Draft form, Stage Outcome, Board post, Focused inspector).
    pub swarm_section_card(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(10, 8),
        gap: xy(0, 6),
        radius: 6.0,
        background: palette.drawer_card_bg,
        border: border(1, palette.drawer_card_border),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Standard vertical container inside Swarm cards and feeds.
    pub swarm_column {
        width: fill,
        min_width: px(0),
        gap: xy(0, 6),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Compact wrapping segmented control track that fits 4 starter blueprints cleanly inside a 360px Right Panel.
    pub swarm_segment_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(2, 2),
        gap: xy(2, 2),
        radius: 6.0,
        background: palette.sidebar_bg,
        border: border(1, palette.deck_rim),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Compact option button inside [`swarm_segment_bar`].
    pub swarm_segment_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: px(24),
        padding: xy(7, 0),
        radius: 4.5,
        background: if active { palette.drawer_card_bg } else { Colour::CLEAR },
        border: border(1, if active { palette.card_border } else { Colour::CLEAR }),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`swarm_segment_btn`].
    pub swarm_segment_btn_text(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if active { palette.ink_primary } else { palette.ink_secondary },
        text_flow: Flow::Unbroken,
    }

    /// Wrapping row for pills, actions, and metadata chips inside Swarm inspector cards.
    pub swarm_wrap_row {
        width: fill,
        min_width: px(0),
        gap: xy(6, 4),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }

    /// Wrapping body text inside Swarm cards, board entries, and critique findings.
    pub swarm_body_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        font: Font::Sans,
        font_size: 12.0,
        colour: palette.ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Muted wrapping secondary text inside Swarm inspector cards.
    pub swarm_muted_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        font: Font::Sans,
        font_size: 11.5,
        colour: palette.ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Clickable inline thumbnail button inside Stage Outcome cards and Board posts (opens unified Lightbox).
    pub swarm_thumb_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(4, 4),
        gap: xy(0, 4),
        radius: 6.0,
        background: palette.sidebar_bg,
        border: border(1, palette.deck_rim),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Fixed-height aspect-contained `Picture` slot inside [`swarm_thumb_btn`].
    pub swarm_thumb_picture {
        width: fill,
        min_width: px(0),
        height: px(112),
        shrink: 0.0,
    }

    /// Bottom Steering Composer container docked at the foot of the Right Swarm Tab.
    pub swarm_composer_bar(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: fill,
        min_width: px(0),
        padding: xy(8, 8),
        gap: xy(6, 0),
        background: palette.header_bg,
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Steering directive `TextInput` inside [`swarm_composer_bar`].
    pub swarm_composer_input(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        grow: 1.0,
        shrink: 1.0,
        basis: px(0),
        min_width: px(0),
        height: px(28),
        padding: xy(8, 5),
        radius: 6.0,
        background: palette.input_bg,
        border: border(1, palette.input_border),
        font: Font::Sans,
        font_size: 12.0,
        colour: palette.ink_primary,
    }

    /// Quiet active-swarm indicator pill rendered next to projects in the left Projects Sidebar (`● N`).
    pub project_swarm_badge(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: px(16),
        padding: xy(5, 0),
        radius: 8.0,
        background: palette.diff_add_bg,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Text inside [`project_swarm_badge`].
    pub project_swarm_badge_text(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 10.0,
        colour: palette.diff_add_ink,
        text_flow: Flow::Unbroken,
    }

    /// Quiet `Diff vs. main` toggle button placed inside `FilesPane`'s existing header controls row.
    pub file_diff_toggle_btn(theme: WorkbenchTheme, active: bool, enabled: bool) {
        let palette = chrome(theme);
        height: px(24),
        padding: xy(7, 0),
        radius: 5.0,
        background: if active { palette.drawer_card_bg } else { Colour::CLEAR },
        border: border(
            1,
            if !enabled {
                palette.disabled_border
            } else if active {
                palette.accent_border
            } else {
                palette.btn_border
            },
        ),
        hover_border: border(1, if enabled { palette.btn_hover_border } else { palette.disabled_border }),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside [`file_diff_toggle_btn`], clearly quieter when disabled on `engine/main`.
    pub file_diff_toggle_text(theme: WorkbenchTheme, active: bool, enabled: bool) {
        let palette = chrome(theme);
        font: Font::Mono,
        font_size: 10.5,
        colour: if !enabled {
            palette.disabled_ink
        } else if active {
            palette.ink_primary
        } else {
            palette.ink_secondary
        },
        text_flow: Flow::Unbroken,
    }

    /// Compact diff-file row inside `FilesPane` when `Diff vs. main` is active.
    pub file_diff_entry_row {
        width: fill,
        min_width: px(0),
        gap: xy(6, 0),
        align_items: Alignment::Center,
    }
}
