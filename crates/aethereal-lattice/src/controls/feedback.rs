//! Communication and contextual feedback controls ([`InlineAlert`] and [`HoverCard`]).
//!
//! [`InlineAlert`] pairs a semantic [`AlertTone`] icon and accent border with high-contrast copy on [`Surface::Raised`]
//! and an optional dismiss [`IconButton`]. [`HoverCard`] wraps caller-provided trigger children in a hover-triggered
//! [`Popup`] whose lifted card always renders on the opaque elevated [`popover_surface`] so it never clips or blends
//! into the background beneath it.

use super::{ActionRole, ActionState, IconButton};
use crate::icons::Icon;
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{RADIUS_PANEL_PIXELS, Spacing, body, body_small, gap, popover_surface, surfaced};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow, PictureFit};

/// Icon size inside an [`InlineAlert`], in logical pixels.
const ALERT_ICON_PIXELS: f32 = 16.0;

/// Minimum anchor target dimension for a [`HoverCard`], in logical pixels.
const HOVER_ANCHOR_MIN_PIXELS: f32 = 24.0;

/// Minimum width of a lifted [`HoverCard`] surface, in logical pixels.
const HOVER_CARD_MIN_WIDTH_PIXELS: f32 = 180.0;

/// Maximum width of a lifted [`HoverCard`] surface, in logical pixels.
const HOVER_CARD_MAX_WIDTH_PIXELS: f32 = 300.0;

/// Semantic severity tone for an [`InlineAlert`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlertTone {
    /// Informational notice.
    #[default]
    Info,
    /// Positive confirmation or healthy status.
    Success,
    /// Caution or recoverable warning.
    Warn,
    /// Failure or blocking error.
    Error,
}

impl AlertTone {
    /// The leading semantic [`Icon`] for this alert tone.
    #[must_use]
    pub const fn icon(self) -> Icon {
        match self {
            Self::Info => Icon::Info,
            Self::Success => Icon::Check,
            Self::Warn => Icon::Warning,
            Self::Error => Icon::Error,
        }
    }

    /// The accent [`Ink`] colouring this alert's icon and border.
    #[must_use]
    pub const fn accent(self) -> Ink {
        match self {
            Self::Info => Ink::Link,
            Self::Success => Ink::Lichen,
            Self::Warn => Ink::Warn,
            Self::Error => Ink::Error,
        }
    }
}

aethereal_ui::style! {
    alert_surface(p: &Palette, tone: AlertTone): surfaced(p, Surface::Raised, tone.accent()) {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        radius: RADIUS_PANEL_PIXELS,
        padding: Spacing::pad_xy(Spacing::Md, Spacing::Sm),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
        overflow: Overflow::Clip,
    }
    alert_icon(p: &Palette, tone: AlertTone) {
        width: Length::Pixels(ALERT_ICON_PIXELS),
        height: Length::Pixels(ALERT_ICON_PIXELS),
        colour: p.ink(tone.accent()),
        shrink: 0.0,
    }
    alert_copy {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
        overflow: Overflow::Clip,
    }
    alert_title(p: &Palette): body(p, Ink::Text) {
        min_width: Length::Pixels(0.0),
        text_flow: Flow::BreakWord,
    }
    alert_detail(p: &Palette): body_small(p, Ink::Dim) {
        min_width: Length::Pixels(0.0),
        text_flow: Flow::BreakWord,
    }
    hover_card_anchor {
        min_width: Length::Pixels(HOVER_ANCHOR_MIN_PIXELS),
        min_height: Length::Pixels(HOVER_ANCHOR_MIN_PIXELS),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    hover_card_trigger {
        min_height: Length::Pixels(HOVER_ANCHOR_MIN_PIXELS),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    hover_card_surface(p: &Palette): popover_surface(p) {
        padding: Spacing::Md.pad_all(),
        gap: Spacing::Xs.gap_rows(),
        min_width: Length::Pixels(HOVER_CARD_MIN_WIDTH_PIXELS),
        max_width: Length::Pixels(HOVER_CARD_MAX_WIDTH_PIXELS),
    }
}

aethereal_ui::widget! {
    /// Standardized inline feedback banner with a semantic icon, accent border, high-contrast title and optional wrapped
    /// detail, and an optional dismiss button raising `dismiss`.
    pub struct InlineAlert {
        palette: Palette,
        tone: AlertTone = AlertTone::Info,
        title: Str,
        detail: Str = Str::empty(),
        dismissible: bool = false,
    }
    raises dismiss;

    Row { style: alert_surface(&palette, tone),
        Svg { .., style: alert_icon(&palette, tone), source: tone.icon().source(), fit: PictureFit::Contain }
        Column { style: alert_copy,
            Text { style: alert_title(&palette), text: title }
            Text { show: !detail.is_empty(), style: alert_detail(&palette), text: detail }
        }
        IconButton {
            show: dismissible,
            palette: palette,
            role: ActionRole::Ghost,
            icon: Icon::Clear,
            label: "Dismiss",
            state: ActionState::Ready,
            click => dismiss,
        }
    }
}

aethereal_ui::widget! {
    /// Hover-triggered elevated card that reveals structured context (`title` and `detail`) on [`Surface::Popover`]
    /// when the pointer enters its trigger children, closing on pointer leave or `Escape` without clipping or stealing
    /// clicks.
    #[derive(Debug, Clone, PartialEq)]
    pub struct HoverCard {
        palette: Palette,
        side: Side = Side::Below,
        title: Str,
        detail: Str = Str::empty(),
    }

    Popup { .., style: hover_card_anchor, side: side, modal: false, inside: Inside::Stays, trigger: Trigger::Hover,
        Row { style: hover_card_trigger, children }
        Column { show: !title.is_empty() || !detail.is_empty(), style: hover_card_surface(&palette),
            Text { show: !title.is_empty(), style: body(&palette, Ink::Text), text: title }
            Text { show: !detail.is_empty(), style: body_small(&palette, Ink::Dim), text: detail }
        }
    }
}
