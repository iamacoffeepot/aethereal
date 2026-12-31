//! Sumi dark studio styles for [`BootSplash`](super::BootSplash).

use super::state::{PROGRESS_RUNNER_WIDTH_PIXELS, PROGRESS_TRACK_WIDTH_PIXELS};
use aethereal_bloomery_desk::styles::{WorkbenchTheme, chrome, stamp_layer};
use aethereal_lattice::styles::{gap, pad};
use aethereal_math::Vec2;
use aethereal_render::text::{Align, Colour, Font};
use aethereal_ui::prelude::*;

/// Side length of the centered Bloomery hanko emblem on the boot splash in logical pixels.
pub const SPLASH_EMBLEM_PIXELS: f32 = 44.0;

/// Fixed width of the centered status lockup so status copy updates never shift layout.
const SPLASH_LOCKUP_WIDTH_PIXELS: f32 = 400.0;

/// Hairline height of the progress bar track in logical pixels.
const SPLASH_BAR_HEIGHT_PIXELS: f32 = 2.0;

/// Sumi dark ground (`#0e0f12`) drawn from frame zero to prevent OS white flash.
#[must_use]
pub fn sumi_ground() -> Colour {
    rgb(14, 15, 18)
}

/// Restrained hairline track (`#22252c`) for the splash progress bar.
#[must_use]
pub fn bar_track_colour() -> Colour {
    rgb(34, 37, 44)
}

/// Soft muted fill for the splash progress bar (zero loud neon).
#[must_use]
pub fn bar_fill_colour() -> Colour {
    rgb(144, 158, 190)
}

/// Layer style for one silhouette of the Bloomery hanko seal on the splash.
#[must_use]
pub fn emblem_layer(colour: Colour) -> Style {
    stamp_layer(SPLASH_EMBLEM_PIXELS, colour)
}

aethereal_ui::style! {
    /// Full-viewport opaque Sumi dark canvas blocking stray clicks while Studio initializes.
    pub splash_ground {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: sumi_ground(),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
    }

    /// Fixed-width centered lockup revealed after the anti-flicker delay.
    pub splash_lockup(opacity: f32) {
        width: Length::Pixels(SPLASH_LOCKUP_WIDTH_PIXELS),
        gap: gap(0.0, 14.0),
        align_items: Alignment::Center,
        opacity: opacity,
    }

    /// Emblem and wordmark header stack.
    pub splash_brand {
        gap: gap(0.0, 10.0),
        align_items: Alignment::Center,
    }

    /// Fixed-size box holding the three-layer Bloomery hanko cherry blossom seal.
    pub splash_emblem_box {
        width: Length::Pixels(SPLASH_EMBLEM_PIXELS),
        height: Length::Pixels(SPLASH_EMBLEM_PIXELS),
        shrink: 0.0,
    }

    /// Subtle Bloomery Studio wordmark below the hanko emblem.
    pub splash_wordmark {
        width: Length::Share(1.0),
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(WorkbenchTheme::Sumi).ink_secondary,
        text_align: Align::Centre,
    }

    /// Fixed-width status copy block keeping headline and detail steady across transitions.
    pub splash_copy {
        width: Length::Share(1.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Center,
    }

    /// Crisp primary phase headline.
    pub splash_phase_text {
        width: Length::Share(1.0),
        min_height: Length::Pixels(20.0),
        font: Font::Sans,
        font_size: 15.0,
        colour: chrome(WorkbenchTheme::Sumi).ink_primary,
        text_align: Align::Centre,
    }

    /// Muted secondary phase detail line.
    pub splash_detail_text {
        width: Length::Share(1.0),
        min_height: Length::Pixels(18.0),
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(WorkbenchTheme::Sumi).ink_muted,
        text_align: Align::Centre,
    }

    /// Fixed-size slot keeping progress bar geometry identical between determinate and indeterminate modes.
    pub splash_progress_slot {
        width: Length::Pixels(PROGRESS_TRACK_WIDTH_PIXELS),
        height: Length::Pixels(SPLASH_BAR_HEIGHT_PIXELS),
        shrink: 0.0,
    }

    /// Determinate hairline progress bar.
    pub splash_bar_determinate {
        width: Length::Pixels(PROGRESS_TRACK_WIDTH_PIXELS),
        height: Length::Pixels(SPLASH_BAR_HEIGHT_PIXELS),
        background: bar_track_colour(),
        colour: bar_fill_colour(),
        radius: 1.0,
    }

    /// Clipped hairline track for the indeterminate progress runner.
    pub splash_bar_track {
        width: Length::Pixels(PROGRESS_TRACK_WIDTH_PIXELS),
        height: Length::Pixels(SPLASH_BAR_HEIGHT_PIXELS),
        background: bar_track_colour(),
        radius: 1.0,
        overflow: Overflow::Clip,
    }

    /// Soft sliding segment translated inside the clipped hairline track without triggering layout.
    pub splash_bar_runner(offset_pixels: f32) {
        width: Length::Pixels(PROGRESS_RUNNER_WIDTH_PIXELS),
        height: Length::Pixels(SPLASH_BAR_HEIGHT_PIXELS),
        background: bar_fill_colour(),
        radius: 1.0,
        shrink: 0.0,
        translate: Vec2::new(offset_pixels, 0.0),
    }

    /// Calm fatal boot error card replacing the progress bar when Studio cannot start.
    pub splash_error_card {
        width: Length::Share(1.0),
        padding: pad(16.0, 16.0, 14.0, 14.0),
        gap: gap(0.0, 8.0),
        radius: 8.0,
        background: chrome(WorkbenchTheme::Sumi).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(WorkbenchTheme::Sumi).alert_border },
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Heading row inside the fatal error card pairing a quiet danger indicator with the headline.
    pub splash_error_heading {
        width: Length::Share(1.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Small 8px danger status dot beside the fatal boot headline.
    pub splash_error_dot {
        width: Length::Pixels(8.0),
        height: Length::Pixels(8.0),
        radius: 4.0,
        background: chrome(WorkbenchTheme::Sumi).dot_danger,
        shrink: 0.0,
    }

    /// Plain-language fatal startup headline.
    pub splash_error_title {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(WorkbenchTheme::Sumi).ink_primary,
        text_flow: Flow::Wraps,
    }

    /// Concrete diagnostic summary explaining what failed during boot.
    pub splash_error_detail {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Mono,
        font_size: 11.5,
        colour: chrome(WorkbenchTheme::Sumi).ink_secondary,
        text_flow: Flow::Wraps,
    }

    /// Actionable recovery guidance shown below the diagnostic summary.
    pub splash_error_recovery {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        font: Font::Sans,
        font_size: 12.0,
        colour: chrome(WorkbenchTheme::Sumi).ink_primary,
        text_flow: Flow::Wraps,
    }
}
