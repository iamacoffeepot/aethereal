//! Domain Review Card styles for visual contact-sheet comparisons, metric delta strips, critique disclosures, and
//! restrained audio A/B preview controls inside Desk's full-stage Review surface.

use super::sabi::SabiTone;
use super::theme::{WorkbenchTheme, chrome};
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

fn domain_tone_colour(theme: WorkbenchTheme, tone: SabiTone) -> Colour {
    let palette = chrome(theme);
    match tone {
        SabiTone::Muted => palette.ink_secondary,
        SabiTone::Clean => palette.dot_ready,
        SabiTone::Warn => palette.dot_working,
        SabiTone::Danger => palette.dot_danger,
    }
}

aethereal_ui::style! {
    /// Vertical stack of Domain Review Cards rendered at the top of `review_diff_scroll`.
    pub review_domain_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Outer card surface for one `DomainReviewCard`.
    pub review_domain_card(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: 8.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).drawer_card_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Header bar of one `DomainReviewCard` (`Domain` pill + title + compact summary counts).
    pub review_domain_card_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 8.0, 8.0),
        gap: gap(8.0, 4.0),
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    /// Padded vertical body of one `DomainReviewCard`.
    pub review_domain_card_body {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 10.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Vertical list of visual comparisons inside one `DomainReviewCard`.
    pub review_visual_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Container for one before/after (or standalone) visual comparison.
    pub review_visual_block(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        radius: 6.0,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).deck_rim },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Side-by-side container holding `Before` and `After` frame buttons.
    pub review_visual_frames_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(8.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Click-to-zoom frame button wrapping one `Before` or `After` preview image.
    pub review_visual_frame_btn(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        grow: 1.0,
        shrink: 1.0,
        padding: pad(6.0, 6.0, 6.0, 6.0),
        gap: gap(0.0, 4.0),
        radius: 6.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).deck_rim },
        align_items: Alignment::Stretch,
    }
    /// Header strip inside a visual frame button (`Before` / `After` + subtle zoom hint).
    pub review_visual_frame_header {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Fixed-height aspect-contained image slot inside `review_visual_frame_btn`.
    pub review_visual_picture {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(168.0),
        shrink: 0.0,
    }
    /// Quiet fixed-height placeholder shown while a Journal PNG blob is loading or unavailable.
    pub review_visual_placeholder(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(96.0),
        radius: 4.0,
        background: chrome(theme).header_bg,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Wrapping strip of compact quantitative metric delta pills.
    pub review_metric_strip {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(6.0, 6.0),
        wrap: true,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Compact metric pill pairing metric name, before -> after delta, and restrained semantic ink.
    pub review_metric_pill(theme: WorkbenchTheme) {
        padding: pad(8.0, 8.0, 5.0, 5.0),
        gap: gap(6.0, 0.0),
        radius: 6.0,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).deck_rim },
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Metric label text inside `review_metric_pill`.
    pub review_metric_name(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.0,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Monospace metric value and delta text inside `review_metric_pill`.
    pub review_metric_value(theme: WorkbenchTheme, tone: SabiTone) {
        font: Font::Mono,
        font_size: 11.5,
        colour: match tone {
            SabiTone::Muted => chrome(theme).ink_primary,
            other => domain_tone_colour(theme, other),
        },
        text_flow: Flow::Unbroken,
    }
    /// Vertical list of collapsible critic verdict rows (`Disclosure`s).
    pub review_critique_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Body column inside an expanded critique `Disclosure`.
    pub review_critique_body {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 5.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Individual bullet finding inside an expanded critique `Disclosure`.
    pub review_critique_finding(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
    }
    /// Horizontal A/B audio comparison bar (`Play A (Before)` / `Play B (After)` / `Stop`).
    pub review_audio_strip(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(10.0, 10.0, 8.0, 8.0),
        gap: gap(8.0, 6.0),
        radius: 6.0,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).deck_rim },
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    /// Quiet 1px neutral hairline audio transport button that fills cleanly on hover or active playback.
    pub review_audio_btn(theme: WorkbenchTheme, active: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        radius: 5.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: if active { palette.accent_bg } else { palette.btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.btn_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if active { palette.accent_border } else { palette.ink_muted },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `review_audio_btn`.
    pub review_audio_btn_text(theme: WorkbenchTheme, active: bool, disabled: bool) {
        font: Font::Sans,
        font_size: 11.5,
        colour: if disabled {
            chrome(theme).ink_muted
        } else if active {
            chrome(theme).accent_ink
        } else {
            chrome(theme).ink_primary
        },
        text_flow: Flow::Unbroken,
    }
    /// Quiet wrapping prose note inside visual comparisons or critique bodies.
    pub review_domain_note(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_secondary,
        text_flow: Flow::Wraps,
        min_width: Length::Pixels(0.0),
        shrink: 1.0,
    }
    /// Small quiet section caption inside a Domain Review Card.
    pub review_domain_sublabel(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 10.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Unbroken,
    }
    /// Inline status and action bar rendered inside an omitted or truncated diff file section.
    pub review_load_diff_row(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(34.0),
        padding: pad(12.0, 12.0, 6.0, 6.0),
        gap: gap(10.0, 6.0),
        background: chrome(theme).sidebar_bg,
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    /// Quiet 1px neutral hairline outline button for on-demand full-diff loading and retry actions.
    pub review_load_diff_btn(theme: WorkbenchTheme, disabled: bool) {
        let palette = chrome(theme);
        height: Length::Pixels(24.0),
        radius: 6.0,
        padding: pad(10.0, 10.0, 0.0, 0.0),
        background: if disabled { Colour::CLEAR } else { palette.btn_bg },
        border: Border {
            width: 1.0,
            colour: if disabled { palette.disabled_border } else { palette.btn_border },
        },
        hover_border: Border {
            width: 1.0,
            colour: if disabled { palette.disabled_border } else { palette.btn_hover_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `review_load_diff_btn`.
    pub review_load_diff_btn_text(theme: WorkbenchTheme, disabled: bool) {
        let palette = chrome(theme);
        font: Font::Sans,
        font_size: 11.5,
        colour: if disabled { palette.disabled_ink } else { palette.ink_primary },
        text_flow: Flow::Unbroken,
    }
}
