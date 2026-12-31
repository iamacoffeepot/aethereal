//! [`SegmentedControl`]: compact horizontal mutually-exclusive selector (ADR-0060).
//!
//! Designed for compact studio mode switches (`Union | Subtract | Intersect`, `Translate | Rotate | Scale`,
//! `Roll | Score`) with a restrained active pill surface, quiet borderless hover, disabled item support, and keyboard
//! navigation (`Tab` + `Enter`/`Space` on items, plus `ArrowLeft`/`ArrowRight`/`Home`/`End` across enabled items).

use crate::icons::Icon;
use crate::palette::{Ink, Palette, Surface, Theme};
use crate::styles::{RADIUS_CONTROL_PIXELS, mono_small};
use aethereal_render::text::Colour;
use aethereal_ui::__private::CarryTag;
use aethereal_ui::prelude::*;
use aethereal_ui::{
    Arrange, Axis, Draws, Event, Hears, Input, Key, KeyCode, Laid, Raised, Raising, Stateless, Style, Used, Widget,
};
use core::any::TypeId;
use core::cmp::Ordering;

/// Minimum interactive height of each segment option in logical pixels.
const SEGMENT_MIN_HEIGHT_PIXELS: f32 = 24.0;

/// Icon size rendered beside a segment label, in logical pixels.
const SEGMENT_ICON_PIXELS: f32 = 12.0;

/// One option inside a [`SegmentedControl`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentItem {
    pub id: u32,
    pub label: Str,
    pub icon: Option<Icon>,
    pub disabled: bool,
}

impl SegmentItem {
    /// Creates an enabled segment option with `id` and `label`.
    #[must_use]
    pub const fn new(id: u32, label: Str) -> Self {
        Self { id, label, icon: None, disabled: false }
    }

    /// Attaches a leading [`Icon`] to this segment option.
    #[must_use]
    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Marks this segment option disabled or enabled.
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Returns the SVG source for this segment icon (falling back to a hidden placeholder when unset).
    #[must_use]
    pub fn icon_source(&self) -> SvgSource {
        self.icon.unwrap_or(Icon::Check).source()
    }
}

/// Ordered collection of [`SegmentItem`]s shown in a [`SegmentedControl`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SegmentItems(Vec<SegmentItem>);

impl SegmentItems {
    /// Returns the items slice.
    #[must_use]
    pub fn as_slice(&self) -> &[SegmentItem] {
        &self.0
    }

    /// Returns the number of items.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are no items.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Steps from `selected` by `delta` (`-1` or `+1`) across enabled items, wrapping cleanly.
    #[must_use]
    pub fn step_enabled(&self, selected: u32, delta: i32) -> Option<u32> {
        let enabled: Vec<u32> = self.0.iter().filter(|item| !item.disabled).map(|item| item.id).collect();
        if enabled.is_empty() {
            return None;
        }
        let current = enabled.iter().position(|id| *id == selected);
        let next = match (current, delta.cmp(&0)) {
            (Some(index), Ordering::Greater) => (index + 1) % enabled.len(),
            (Some(index), Ordering::Less) => (index + enabled.len() - 1) % enabled.len(),
            (Some(index), Ordering::Equal) => index,
            (None, Ordering::Less) => enabled.len() - 1,
            (None, _) => 0,
        };
        enabled.get(next).copied()
    }

    /// First enabled item identifier, if any.
    #[must_use]
    pub fn first_enabled(&self) -> Option<u32> {
        self.0.iter().find(|item| !item.disabled).map(|item| item.id)
    }

    /// Last enabled item identifier, if any.
    #[must_use]
    pub fn last_enabled(&self) -> Option<u32> {
        self.0.iter().rev().find(|item| !item.disabled).map(|item| item.id)
    }

    /// Returns owned items for markup iteration.
    #[must_use]
    pub fn cloned(&self) -> Vec<SegmentItem> {
        self.0.clone()
    }
}

impl From<Vec<SegmentItem>> for SegmentItems {
    fn from(items: Vec<SegmentItem>) -> Self {
        Self(items)
    }
}

impl FromIterator<SegmentItem> for SegmentItems {
    fn from_iter<I: IntoIterator<Item = SegmentItem>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl FromIterator<&'static str> for SegmentItems {
    fn from_iter<I: IntoIterator<Item = &'static str>>(iter: I) -> Self {
        Self(
            iter.into_iter()
                .enumerate()
                .map(|(index, label)| {
                    SegmentItem::new(u32::try_from(index).unwrap_or(u32::MAX), Str::from_static(label))
                })
                .collect(),
        )
    }
}

/// Keys handled by [`SegmentTrack`] when a segment button inside it has keyboard focus.
const SEGMENT_KEYS: &[&str] =
    &[KeyCode::ArrowLeft.as_str(), KeyCode::ArrowRight.as_str(), KeyCode::Home.as_str(), KeyCode::End.as_str()];

/// Flex-row container for [`SegmentedControl`] that intercepts `ArrowLeft`/`ArrowRight`/`Home`/`End` bubbling from a
/// focused segment button and raises `choose` with the next enabled item's id.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SegmentTrack<E> {
    options: SegmentItems,
    selected: u32,
    disabled: bool,
    choose: E,
}

impl<E: Event> Raising for SegmentTrack<E> {
    type Event = E;
}

impl<E: Event> Widget for SegmentTrack<E> {
    type State = Stateless;

    fn carries_tag(&self) -> bool {
        TypeId::of::<E>() == TypeId::of::<CarryTag>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Flex(Axis::Row)
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn hears(&self) -> Hears {
        if self.disabled {
            Hears::Keys(&[])
        } else {
            Hears::Keys(SEGMENT_KEYS)
        }
    }

    fn key(&self, _: &mut Stateless, key: &Key, input: &mut Input<'_, '_>) -> Used {
        if self.disabled {
            return Used::Passed;
        }
        let next = match key.key_code() {
            Some(KeyCode::ArrowLeft) => self.options.step_enabled(self.selected, -1),
            Some(KeyCode::ArrowRight) => self.options.step_enabled(self.selected, 1),
            Some(KeyCode::Home) => self.options.first_enabled(),
            Some(KeyCode::End) => self.options.last_enabled(),
            _ => return Used::Passed,
        };
        if let Some(id) = next {
            if id != self.selected {
                input.raise(Raised::Index(self.choose, id));
            }
            return Used::Used;
        }
        Used::Passed
    }
}

aethereal_ui::style! {
    track(p: &Palette) {
        let track_bg = if matches!(p.theme(), Theme::Bloom) {
            p.surface(Surface::Sheet)
        } else {
            p.surface(Surface::Deepest)
        };
        background: track_bg,
        border: border(1.0, p.ink(Ink::Divider)),
        radius: RADIUS_CONTROL_PIXELS,
        padding: xy(2.0, 2.0),
        gap: xy(2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    segment_button(p: &Palette, active: bool, disabled: bool) {
        let bg = if active { p.surface(Surface::Raised) } else { Colour::CLEAR };
        let hover_bg = if active || disabled { None } else { Some(p.surface(Surface::Hover)) };
        let press_bg = if active || disabled { None } else { Some(p.surface(Surface::Inset)) };
        let edge = if active { Border { width: 1.0, colour: p.ink(Ink::Faint) } } else { Border { width: 1.0, colour: Colour::CLEAR } };
        let fg = if active && !disabled { p.ink(Ink::Text) } else { p.ink(Ink::Dim) };
        let hover_fg = if active || disabled { None } else { Some(p.ink(Ink::Text)) };
        background: bg,
        hover_background: hover_bg,
        press_background: press_bg,
        border: edge,
        colour: fg,
        hover_colour: hover_fg,
        radius: RADIUS_CONTROL_PIXELS - 1.0,
        padding: xy(10.0, 3.0),
        min_height: px(SEGMENT_MIN_HEIGHT_PIXELS),
        gap: xy(5.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    segment_icon(p: &Palette, active: bool, disabled: bool) {
        let fg = if active && !disabled { p.ink(Ink::Text) } else { p.ink(Ink::Dim) };
        width: px(SEGMENT_ICON_PIXELS),
        height: px(SEGMENT_ICON_PIXELS),
        colour: fg,
        shrink: 0.0,
    }

    segment_label(p: &Palette, active: bool, disabled: bool): mono_small(p, Ink::Text) {
        let fg = if active && !disabled { p.ink(Ink::Text) } else { p.ink(Ink::Dim) };
        colour: fg,
    }
}

aethereal_ui::widget! {
    /// Compact horizontal mutually-exclusive selector raising `choose(u32)` with the selected option's `id`.
    pub struct SegmentedControl {
        palette: Palette,
        options: SegmentItems,
        selected: u32 = 0,
        disabled: bool = false,
    }
    raises choose(u32);

    SegmentTrack {
        style: track(&palette),
        options: options.clone(),
        selected: selected,
        disabled: disabled,
        choose => choose,
        items: options.cloned() as item key item.id,
        Button {
            style: segment_button(&palette, item.id == selected, disabled || item.disabled),
            disabled: disabled || item.disabled,
            click => choose(item.id),
            Svg {
                ..,
                show: item.icon.is_some(),
                style: segment_icon(&palette, item.id == selected, disabled || item.disabled),
                source: item.icon_source(),
                fit: PictureFit::Contain
            }
            Text {
                style: segment_label(&palette, item.id == selected, disabled || item.disabled),
                text: item.label
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SegmentItem, SegmentItems};
    use aethereal_data::text;

    #[test]
    fn step_enabled_skips_disabled_segments_and_wraps_cleanly() {
        // Catches arrow navigation landing on disabled items or failing to wrap at the ends.
        let items: SegmentItems = [
            SegmentItem::new(10, text!("Union")),
            SegmentItem::new(20, text!("Subtract")).disabled(true),
            SegmentItem::new(30, text!("Intersect")),
        ]
        .into_iter()
        .collect();

        assert_eq!(items.step_enabled(10, 1), Some(30));
        assert_eq!(items.step_enabled(30, 1), Some(10));
        assert_eq!(items.step_enabled(10, -1), Some(30));
        assert_eq!(items.first_enabled(), Some(10));
        assert_eq!(items.last_enabled(), Some(30));
    }
}
