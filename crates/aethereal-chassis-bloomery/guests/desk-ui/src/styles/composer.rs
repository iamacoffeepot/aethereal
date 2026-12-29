//! Composer dock, input well, markdown preview, attachment chips, paint drawer, and submit controls.

use super::theme::{HANKO_VERMILION, WorkbenchTheme, chrome};
use crate::canvas::INKS;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Flush bottom composer dock on Project Stages (single 1px top hairline, zero outer double-box)
    /// and transparent wrapper on Void around the concentric floating card.
    pub composer_dock(theme: WorkbenchTheme, is_void: bool) {
        width: Length::Share(1.0),
        background: if is_void { Colour::CLEAR } else { chrome(theme).composer_bg },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Inner padded wrapper inside `composer_dock`.
    pub composer_dock_inner(is_void: bool) {
        width: Length::Share(1.0),
        padding: if is_void { pad(0.0, 0.0, 0.0, 0.0) } else { pad(10.0, 10.0, 9.0, 10.0) },
        gap: gap(0.0, 7.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Concentric rim/halo around the floating Bloomery composer card on Void; completely flush (zero box) in Sidebar.
    pub card_halo(theme: WorkbenchTheme, is_void: bool) {
        width: Length::Share(1.0),
        radius: if is_void { 20.0_f32 } else { 0.0_f32 },
        padding: if is_void { pad(3.0, 3.0, 3.0, 3.0) } else { pad(0.0, 0.0, 0.0, 0.0) },
        background: if is_void { chrome(theme).card_halo } else { Colour::CLEAR },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Floating 2-tier Bloomery card on Void (with drag rim) vs flush embedded composer column inside Sidebar.
    pub composer_card(theme: WorkbenchTheme, is_void: bool) {
        width: Length::Share(1.0),
        radius: if is_void { 17.0_f32 } else { 0.0_f32 },
        padding: if is_void { pad(12.0, 12.0, 4.0, 9.0) } else { pad(0.0, 0.0, 0.0, 0.0) },
        gap: gap(0.0, 7.0),
        background: if is_void { chrome(theme).card_bg } else { Colour::CLEAR },
        border: if is_void {
            Border { width: 1.0, colour: chrome(theme).card_border }
        } else {
            Border { width: 0.0, colour: Colour::CLEAR }
        },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Top rim row inside the floating Void card holding the restored 3-dot `GripHandle`.
    pub card_rim {
        width: Length::Share(1.0),
        height: Length::Pixels(14.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Tactile 3-dot drag handle filling `card_rim` on Void.
    pub grip_slot {
        grow: 1.0,
        height: Length::Pixels(14.0),
    }
    /// Icon-only Play / Pause transport button inside Stage Deck.
    pub transport_icon_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(25.0),
        height: Length::Pixels(23.0),
        radius: 5.0,
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Compact mono stepper button (`+1`, `+5`, `+30`) inside Stage Deck.
    pub transport_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(6.0, 6.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `transport_btn`.
    pub transport_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }
    /// Compact live tick readout (`T:42`) inside the single-row Stage Deck.
    pub tick_readout_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        padding: pad(3.0, 2.0, 0.0, 0.0),
        text_flow: Flow::Unbroken,
    }
    /// Interactive Start / Stop `Rec` button inside Stage Deck.
    pub rec_btn(theme: WorkbenchTheme, recording: bool) {
        height: Length::Pixels(23.0),
        radius: 5.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        background: if recording { chrome(theme).stop_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if recording { chrome(theme).stop_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Inner row of `rec_btn`: 6px crimson dot + `Rec` / `Stop Rec (Nf)` label.
    pub rec_btn_row {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Label inside `rec_btn`.
    pub rec_btn_text(theme: WorkbenchTheme, recording: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if recording { chrome(theme).stop_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Wrapped row of per-item dismissible markup & recording chips (`:pin_7: [x]`, `Pen 1 [x]`, `Rec 4f [x]`).
    pub markup_chips_row {
        width: Length::Share(1.0),
        gap: gap(5.0, 5.0),
        wrap: true,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Individual dismissible markup/pin/recording chip bounded cleanly inside the rail width.
    pub markup_chip(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        max_width: Length::Pixels(176.0),
        radius: 6.0,
        padding: pad(7.0, 2.0, 0.0, 0.0),
        gap: gap(4.0, 0.0),
        background: chrome(theme).chip_bg,
        border: Border { width: 1.0, colour: chrome(theme).chip_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Compact monospace label inside a dismissible markup chip.
    /// Compact 11x11 glyph inside a composer attachment/X-ray chip.
    pub chip_glyph_slot(theme: WorkbenchTheme) {
        width: Length::Pixels(11.0),
        height: Length::Pixels(11.0),
        colour: chrome(theme).ink_muted,
    }
    pub markup_chip_label(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Inline remove (`x`) button inside one dismissible markup chip (`22x22px` hit target).
    pub markup_chip_remove_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        width: Length::Pixels(22.0),
        height: Length::Pixels(22.0),
        radius: 4.0,
        background: Colour::CLEAR,
        hover_background: Colour { alpha: 0.09, ..palette.ink_primary },
        press_background: Colour { alpha: 0.14, ..palette.ink_primary },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Composer action row: icon-only Paint (+ inline drawer), Pin, X-Ray, Undo, Clear, Model/Effort chip, and Send/Stop.
    pub composer_bar {
        width: Length::Share(1.0),
        padding: pad(0.0, 2.0, 0.0, 0.0),
        align_items: Alignment::Center,
        gap: gap(4.0, 0.0),
        shrink: 0.0,
    }
    /// Subtle inline Model / Effort chip (`Gemini · Med`) cycling Low / Med / High reasoning effort.
    pub effort_chip_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(5.0, 5.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Provider selector hairline chip (`Antigravity`), unified with `model_effort_btn` at rest and quietly muted when locked.
    pub provider_chip_btn(theme: WorkbenchTheme, locked: bool) {
        let palette = chrome(theme);
        let resting_border = if locked && !theme.is_dark() {
            palette.disabled_border
        } else {
            palette.btn_border
        };
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        gap: gap(4.0, 0.0),
        background: if locked {
            Colour { alpha: 0.78, ..palette.btn_bg }
        } else {
            palette.btn_bg
        },
        hover_background: if locked {
            Colour { alpha: 0.78, ..palette.btn_bg }
        } else {
            palette.btn_bg
        },
        border: Border {
            width: 1.0,
            colour: resting_border,
        },
        hover_border: Border {
            width: 1.0,
            colour: if locked { resting_border } else { palette.btn_hover_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
        colour: if locked { palette.ink_muted } else { palette.ink_secondary },
    }
    /// Text inside `provider_chip_btn`.
    pub provider_chip_text(theme: WorkbenchTheme, locked: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if locked { chrome(theme).ink_muted } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Horizontal row inside a provider dropdown option holding icon, friendly name, and muted vendor subtitle.
    pub provider_option_row {
        width: Length::Share(1.0),
        gap: gap(7.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Muted vendor subtitle (e.g. `Google`, `Anthropic`, `OpenAI`) aligned on the trailing side of a provider option.
    pub provider_option_subtitle(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 10.5,
        colour: if active { chrome(theme).ink_secondary } else { chrome(theme).ink_muted },
        text_flow: Flow::Unbroken,
        shrink: 0.0,
    }
    /// Model + effort hairline picker trigger (`Model · High ▾` or `Loading…`).
    pub model_effort_btn(theme: WorkbenchTheme) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(7.0, 7.0, 0.0, 0.0),
        gap: gap(5.0, 0.0),
        background: palette.btn_bg,
        border: Border { width: 1.0, colour: palette.btn_border },
        hover_border: Border { width: 1.0, colour: palette.btn_hover_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Primary ink label for the model name inside `model_effort_btn`.
    pub model_primary_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Unbroken,
    }
    /// Muted gray label for the reasoning effort beside the model name.
    pub effort_muted_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Quiet loading row inside the model picker popover while awaiting the live ACP catalog.
    pub model_loading_row {
        width: Length::Share(1.0),
        height: Length::Pixels(28.0),
        padding: pad(8.0, 8.0, 0.0, 0.0),
        gap: gap(7.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Start,
        shrink: 0.0,
    }
    /// Label inside `model_loading_row`.
    pub model_loading_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Label inside `effort_chip_btn`.
    pub effort_chip_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Unbroken,
    }
    /// Inline pop-out paint drawer holding Pen/Arrow/Box icon buttons, separator, and 4 circular ink swatches.
    pub paint_drawer(theme: WorkbenchTheme) {
        radius: 9.0,
        padding: pad(3.0, 4.0, 2.0, 2.0),
        gap: gap(2.0, 0.0),
        background: chrome(theme).paint_drawer_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Square icon-only toolbar button (`Pen`, `Arrow`, `Box`, `Pin`, `X-Ray`, `Undo`, `Clear`).
    pub tool_style(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(25.0),
        height: Length::Pixels(25.0),
        radius: 7.0,
        background: if active { chrome(theme).tool_active_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).tool_active_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Compact square icon button inside the inline `paint_drawer` so the full drawer fits cleanly inside 368px.
    pub drawer_tool_style(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(23.0),
        height: Length::Pixels(23.0),
        radius: 6.0,
        background: if active { chrome(theme).tool_active_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).tool_active_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Slim 1px vertical separator inside the inline paint drawer.
    pub drawer_sep(theme: WorkbenchTheme) {
        width: Length::Pixels(1.0),
        height: Length::Pixels(13.0),
        background: chrome(theme).sidebar_rim,
        shrink: 0.0,
    }
    /// Circular ink colour swatch button with a `22x22px` hit target framing a centered `14px` colour dot.
    pub swatch_btn(theme: WorkbenchTheme, ink: u8, active: bool) {
        let palette = chrome(theme);
        width: Length::Pixels(22.0),
        height: Length::Pixels(22.0),
        radius: 11.0,
        background: INKS[usize::from(ink).min(INKS.len() - 1)],
        border: Border {
            width: if active { 2.5 } else { 4.0 },
            colour: if active { palette.swatch_ring } else { palette.paint_drawer_bg },
        },
        hover_border: Border {
            width: if active { 2.5 } else { 3.0 },
            colour: if active { palette.swatch_ring } else { palette.btn_hover_border },
        },
        shrink: 0.0,
    }
    /// Sleek embedded `MD` edit/render pill cleanly vertically aligned inside `input_well`.
    pub md_style(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(28.0),
        height: Length::Pixels(22.0),
        radius: 5.5,
        align_self: SelfAlign::Own(Alignment::Center),
        background: if active { chrome(theme).md_active_bg } else { chrome(theme).card_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).md_active_border } else { chrome(theme).input_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside the embedded `MD` pill.
    pub md_label(theme: WorkbenchTheme, active: bool) {
        font: Font::Mono,
        font_size: 11.5,
        colour: if active { chrome(theme).md_active_ink } else { chrome(theme).ink_secondary },
        text_flow: Flow::Unbroken,
    }
    /// Flexible spacer pushing trailing controls to the opposite edge.
    pub spacer {
        grow: 1.0,
    }
    /// Unified high-contrast input well: typed input text is left/top aligned and inline `MD` sits vertically aligned.
    pub input_well(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(36.0),
        radius: 10.0,
        padding: pad(10.0, 7.0, 6.0, 6.0),
        gap: gap(8.0, 0.0),
        background: chrome(theme).input_bg,
        border: Border { width: 1.0, colour: chrome(theme).input_border },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Growing column wrapping the prompt `TextInput` or rendered Markdown preview inside `input_well`.
    pub well_body {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(22.0),
        justify_content: Distribute::Start,
        align_items: Alignment::Stretch,
    }
    /// Stack holding the left/top aligned prompt `TextInput` and its placeholder text.
    pub field {
        width: Length::Share(1.0),
        align_items: Alignment::Stretch,
    }
    /// Bare borderless prompt `TextInput` sitting flush inside `well_body`.
    pub prompt_input(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        max_height: Length::Pixels(120.0),
        padding: pad(0.0, 0.0, 3.0, 3.0),
        align_self: SelfAlign::Own(Alignment::Start),
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
    }
    /// Left/top aligned placeholder text matching `prompt_input`'s inner text origin.
    pub placeholder(theme: WorkbenchTheme) {
        padding: pad(0.0, 0.0, 3.0, 3.0),
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(theme).text_placeholder,
        text_flow: Flow::Wraps,
    }
    /// Scrollable rendered Markdown preview box bounded to match `prompt_input`'s 6-line cap.
    pub md_preview_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        max_height: Length::Pixels(140.0),
        colour: chrome(theme).scroll_thumb,
    }
    /// Clickable rendered Markdown preview surface inside `md_preview_scroll`.
    pub md_preview {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        align_items: Alignment::Stretch,
    }
    /// Full-width wrapper around rendered Markdown blocks inside the composer.
    pub md_body {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 2.0, 2.0),
        align_items: Alignment::Stretch,
    }
    /// Circular 30x30px Send / Queue / Stop button vertically centered on the trailing edge of `composer_bar`.
    pub submit_style(theme: WorkbenchTheme, ready: bool, stop_mode: bool) {
        width: Length::Pixels(30.0),
        height: Length::Pixels(30.0),
        radius: 15.0,
        align_self: SelfAlign::Own(Alignment::Center),
        background: if stop_mode {
            chrome(theme).stop_bg
        } else if ready {
            chrome(theme).send_ready_bg
        } else {
            chrome(theme).send_idle_bg
        },
        border: Border {
            width: 1.0,
            colour: if stop_mode {
                chrome(theme).stop_border
            } else if ready {
                chrome(theme).send_ready_border
            } else {
                chrome(theme).send_idle_border
            },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Crisp 10x10px rounded-2px vector stop square rendered centered inside `submit_btn` when stopping a turn.
    pub stop_square_icon(theme: WorkbenchTheme) {
        width: Length::Pixels(10.0),
        height: Length::Pixels(10.0),
        radius: 2.0,
        background: chrome(theme).stop_ink,
        shrink: 0.0,
    }
    /// Slim top utility strip inside the composer card holding Stage Transport on the left and Markup tools on the right.
    pub composer_utility_bar {
        width: Length::Share(1.0),
        padding: pad(0.0, 2.0, 0.0, 0.0),
        align_items: Alignment::Center,
        gap: gap(6.0, 0.0),
        shrink: 0.0,
    }
    /// Left cluster inside `composer_bar` holding the model reasoning effort toggle.
    pub composer_config_cluster {
        align_items: Alignment::Center,
        gap: gap(6.0, 0.0),
        shrink: 0.0,
    }
    /// Tight horizontal row for Play/Rec/+1/+5/+30 inside `composer_utility_bar`.
    pub composer_transport_row {
        align_items: Alignment::Center,
        gap: gap(4.0, 0.0),
        shrink: 0.0,
    }
    /// Horizontal row for Paint/Pin/X-Ray/Undo/Clear markup triggers on the left side of `composer_utility_bar`.
    pub composer_markup_row {
        align_items: Alignment::Center,
        gap: gap(4.0, 0.0),
        shrink: 0.0,
    }
    /// Compact dot-only step-recording button placed next to Play/Pause in the composer toolbar.
    pub composer_rec_dot_btn(theme: WorkbenchTheme, active: bool) {
        width: Length::Pixels(25.0),
        height: Length::Pixels(25.0),
        radius: 6.0,
        background: if active {
            Colour { alpha: 0.22, ..HANKO_VERMILION }
        } else {
            chrome(theme).btn_bg
        },
        border: Border {
            width: 1.0,
            colour: if active { HANKO_VERMILION } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Compact `+1` / `+5` / `+30` step button inside the composer toolbar.
    pub composer_step_btn(theme: WorkbenchTheme) {
        height: Length::Pixels(25.0),
        radius: 6.0,
        padding: pad(3.0, 3.0, 0.0, 0.0),
        background: chrome(theme).btn_bg,
        border: Border { width: 1.0, colour: chrome(theme).btn_border },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
}
