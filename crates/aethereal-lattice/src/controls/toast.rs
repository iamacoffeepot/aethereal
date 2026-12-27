//! Non-blocking corner toast notifications: data model ([`ToastItem`], [`ToastTone`]), deterministic pause-on-hover
//! queue ([`ToastQueue`]), and restrained Lattice stack widget ([`ToastStack`]) (ADR-0060).

use super::{Tint, Tone};
use crate::icons::Icon;
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{
    RADIUS_CONTROL_PIXELS, RADIUS_PANEL_PIXELS, Spacing, body_small, button, gap, mono_small, pad, surfaced,
};
use aethereal_data::{Plain, Str};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::PictureFit;

/// Default auto-dismiss lifetime for a toast notification, in milliseconds.
pub const DEFAULT_TOAST_DURATION_MILLIS: u64 = 4_000;

/// Default maximum number of visible toast cards rendered simultaneously in a [`ToastStack`].
pub const DEFAULT_MAX_VISIBLE_TOASTS: usize = 4;

/// Default hard cap on total queued toasts retained in a [`ToastQueue`] before evicting oldest overflow entries.
pub const DEFAULT_MAX_QUEUED_TOASTS: usize = 32;

/// Nanoseconds per millisecond for converting `duration_millis` against `now_nanos`.
const NANOS_PER_MILLI: u64 = 1_000_000;

/// Width of each toast card in logical pixels.
const TOAST_CARD_WIDTH_PIXELS: f32 = 340.0;

/// Width of the left semantic accent bar on each toast card in logical pixels.
const TOAST_ACCENT_WIDTH_PIXELS: f32 = 3.0;

/// Leading semantic icon side in logical pixels.
const TOAST_ICON_PIXELS: f32 = 16.0;

/// Minimum side of the quiet dismiss `×` button in logical pixels (exceeds the 16px hit-target threshold).
const TOAST_DISMISS_MIN_PIXELS: f32 = 24.0;

/// Semantic severity tone for a [`ToastItem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "lattice.toast_tone")]
pub enum ToastTone {
    /// Informational notification.
    #[default]
    Info,
    /// Positive completion confirmation.
    Success,
    /// Recoverable caution or warning.
    Warning,
    /// Destructive action or error notice.
    Danger,
}

impl ToastTone {
    /// The semantic [`Icon`] drawn beside this toast's title.
    #[must_use]
    pub const fn icon(self) -> Icon {
        match self {
            Self::Info => Icon::Info,
            Self::Success => Icon::Check,
            Self::Warning => Icon::Warning,
            Self::Danger => Icon::Error,
        }
    }

    /// The [`Ink`] colouring this toast's left accent bar and leading icon.
    #[must_use]
    pub const fn accent(self) -> Ink {
        match self {
            Self::Info => Ink::Link,
            Self::Success => Ink::Lichen,
            Self::Warning => Ink::Warn,
            Self::Danger => Ink::Error,
        }
    }
}

/// One toast notification entry rendered by [`ToastStack`] and managed by [`ToastQueue`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "lattice.toast_item")]
pub struct ToastItem {
    pub id: u64,
    pub tone: ToastTone,
    pub title: Str,
    pub detail: Str,
    pub action_label: Str,
    pub duration_millis: u64,
    pub created_nanos: u64,
}

impl ToastItem {
    /// Creates a new toast item with default duration and empty detail/action strings.
    #[must_use]
    pub const fn new(id: u64, tone: ToastTone, title: Str, created_nanos: u64) -> Self {
        Self {
            id,
            tone,
            title,
            detail: Str::from_static(""),
            action_label: Str::from_static(""),
            duration_millis: DEFAULT_TOAST_DURATION_MILLIS,
            created_nanos,
        }
    }

    /// Attaches secondary wrapped body copy to this toast.
    #[must_use]
    pub fn with_detail(mut self, detail: Str) -> Self {
        self.detail = detail;
        self
    }

    /// Attaches an inline action button label (e.g. `"Undo"`) to this toast.
    #[must_use]
    pub fn with_action(mut self, action_label: Str) -> Self {
        self.action_label = action_label;
        self
    }

    /// Overrides the auto-dismiss duration in milliseconds (`0` disables auto-dismiss).
    #[must_use]
    pub const fn with_duration_millis(mut self, duration_millis: u64) -> Self {
        self.duration_millis = duration_millis;
        self
    }
}

/// Whether a queued toast's auto-dismiss countdown is actively ticking or paused (e.g. while hovered).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "lattice.toast_pause_state")]
enum ToastPauseState {
    #[default]
    Running,
    Paused,
}

/// Internal entry tracked by [`ToastQueue`] alongside remaining lifetime and pause state.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "lattice.toast_entry")]
struct ToastEntry {
    item: ToastItem,
    remaining_nanos: u64,
    last_tick_nanos: u64,
    pause_state: ToastPauseState,
}

/// Deterministic queue managing active [`ToastItem`] lifetimes, pause-on-hover freezes, manual dismissals, and
/// bounded stack visibility.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "lattice.toast_queue")]
pub struct ToastQueue {
    entries: Vec<ToastEntry>,
    max_visible: u32,
    next_id: u64,
}

impl Default for ToastQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl ToastQueue {
    /// Creates an empty queue with [`DEFAULT_MAX_VISIBLE_TOASTS`] visible capacity.
    #[must_use]
    pub const fn new() -> Self {
        #[allow(clippy::cast_possible_truncation)]
        let max_visible = DEFAULT_MAX_VISIBLE_TOASTS as u32;
        Self { entries: Vec::new(), max_visible, next_id: 1 }
    }

    /// Sets the maximum number of visible toast cards returned by [`ToastQueue::visible`] (at least 1).
    #[must_use]
    pub fn with_max_visible(mut self, max_visible: usize) -> Self {
        let clamped = max_visible.max(1);
        self.max_visible = u32::try_from(clamped).unwrap_or(u32::MAX);
        self.evict_overflow();
        self
    }

    /// Maximum number of simultaneously visible toast cards.
    #[must_use]
    pub const fn max_visible(&self) -> usize {
        self.max_visible as usize
    }

    /// Hard cap on total queued toasts retained before oldest entries are evicted.
    #[must_use]
    pub const fn max_queued(&self) -> usize {
        let scaled = (self.max_visible as usize).saturating_mul(4);
        if scaled > DEFAULT_MAX_QUEUED_TOASTS {
            scaled
        } else {
            DEFAULT_MAX_QUEUED_TOASTS
        }
    }

    /// Evicts oldest queued entries past [`ToastQueue::max_queued`] so sticky or paused toasts cannot accumulate
    /// unboundedly behind [`ToastQueue::max_visible`].
    fn evict_overflow(&mut self) {
        let cap = self.max_queued();
        if self.entries.len() > cap {
            let excess = self.entries.len() - cap;
            self.entries.drain(..excess);
        }
    }

    /// Pushes `item` into the queue, replacing any existing item with the same `id`, and returns its `id`.
    ///
    /// If `item.id == 0`, assigns the next monotonically increasing identifier automatically.
    pub fn push(&mut self, mut item: ToastItem) -> u64 {
        if item.id == 0 {
            item.id = self.next_id;
            self.next_id = self.next_id.saturating_add(1);
        } else if item.id >= self.next_id {
            self.next_id = item.id.saturating_add(1);
        }
        let id = item.id;
        let remaining_nanos = item.duration_millis.saturating_mul(NANOS_PER_MILLI);
        let last_tick_nanos = item.created_nanos;
        self.entries.retain(|entry| entry.item.id != id);
        self.entries.push(ToastEntry { item, remaining_nanos, last_tick_nanos, pause_state: ToastPauseState::Running });
        self.evict_overflow();

        id
    }

    /// Dismisses the toast with `id`, returning `true` when it was present.
    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.item.id != id);

        self.entries.len() != before
    }

    /// Freezes auto-dismiss countdown for toast `id` (e.g. while hovered), returning `true` if found.
    pub fn pause(&mut self, id: u64) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.item.id == id) else {
            return false;
        };
        entry.pause_state = ToastPauseState::Paused;

        true
    }

    /// Resumes auto-dismiss countdown for toast `id`, returning `true` if found.
    pub fn resume(&mut self, id: u64) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.item.id == id) else {
            return false;
        };
        entry.pause_state = ToastPauseState::Running;

        true
    }

    /// Whether toast `id` is currently paused.
    #[must_use]
    pub fn is_paused(&self, id: u64) -> bool {
        self.entries.iter().any(|entry| entry.item.id == id && entry.pause_state == ToastPauseState::Paused)
    }

    /// Advances all running toast timers to `now_nanos`, dismissing expired non-paused items and returning their IDs.
    pub fn tick(&mut self, now_nanos: u64) -> Vec<u64> {
        let mut expired = Vec::new();
        for entry in &mut self.entries {
            let delta = now_nanos.saturating_sub(entry.last_tick_nanos);
            if now_nanos > entry.last_tick_nanos {
                entry.last_tick_nanos = now_nanos;
            }
            let running = entry.pause_state == ToastPauseState::Running;
            let has_timeout = entry.item.duration_millis > 0;
            if running && has_timeout {
                entry.remaining_nanos = entry.remaining_nanos.saturating_sub(delta);
                if entry.remaining_nanos == 0 {
                    expired.push(entry.item.id);
                }
            }
        }
        if !expired.is_empty() {
            self.entries.retain(|entry| !expired.contains(&entry.item.id));
        }

        expired
    }

    /// Returns up to [`ToastQueue::max_visible`] most recent active toasts ready for [`ToastStack`].
    #[must_use]
    pub fn visible(&self) -> Vec<ToastItem> {
        let limit = self.max_visible();
        let start = self.entries.len().saturating_sub(limit);

        self.entries[start..].iter().map(|entry| entry.item.clone()).collect()
    }

    /// Total number of active (non-dismissed) toasts in the queue.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no active toasts remain.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

aethereal_ui::style! {
    toast_stack_column {
        width: Length::Pixels(TOAST_CARD_WIDTH_PIXELS),
        gap: Spacing::Sm.gap_rows(),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    toast_card(p: &Palette): surfaced(p, Surface::Popover, Ink::Faint) {
        width: Length::Share(1.0),
        radius: RADIUS_PANEL_PIXELS,
        shadow: Shadow::POPUP,
        padding: pad(0.0, 8.0, 0.0, 0.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    toast_accent(p: &Palette, tone: ToastTone) {
        width: Length::Pixels(TOAST_ACCENT_WIDTH_PIXELS),
        colour: p.ink(tone.accent()),
        shrink: 0.0,
    }
    toast_body_row {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        padding: pad(2.0, 0.0, 8.0, 8.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
    }
    toast_icon(p: &Palette, tone: ToastTone) {
        width: Length::Pixels(TOAST_ICON_PIXELS),
        height: Length::Pixels(TOAST_ICON_PIXELS),
        colour: p.ink(tone.accent()),
        shrink: 0.0,
    }
    toast_copy {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Start,
    }
    toast_action_button(p: &Palette): button(p, Tone::Ghost) {
        min_height: Length::Pixels(TOAST_DISMISS_MIN_PIXELS),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 3.0, 3.0),
        shrink: 0.0,
    }
    toast_dismiss_button(p: &Palette): button(p, Tone::Ghost) {
        min_width: Length::Pixels(TOAST_DISMISS_MIN_PIXELS),
        min_height: Length::Pixels(TOAST_DISMISS_MIN_PIXELS),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(4.0, 4.0, 2.0, 2.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
}

aethereal_ui::widget! {
    /// Non-blocking stack of restrained toast cards, each with a tone accent bar, optional inline action button
    /// raising `action(u64)`, and quiet dismiss button raising `dismiss(u64)`.
    pub struct ToastStack {
        palette: Palette,
        toasts: Vec<ToastItem>,
    }
    raises action(u64), dismiss(u64);

    Column { style: toast_stack_column, items: toasts as item key item.id,
        Row { style: toast_card(&palette),
            Tint { style: toast_accent(&palette, item.tone) }
            Row { style: toast_body_row,
                Svg { .., style: toast_icon(&palette, item.tone), source: item.tone.icon().source(), fit: PictureFit::Contain }
                Column { style: toast_copy,
                    Text { style: body_small(&palette, Ink::Text), text: item.title }
                    Text { show: !item.detail.is_empty(), style: body_small(&palette, Ink::Dim), text: item.detail }
                }
                Button {
                    show: !item.action_label.is_empty(),
                    style: toast_action_button(&palette),
                    click => action(item.id),
                    Text { style: mono_small(&palette, Ink::Lichen), text: item.action_label }
                }
                Button { style: toast_dismiss_button(&palette), click => dismiss(item.id),
                    Text { style: mono_small(&palette, Ink::Dim), "×" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_MAX_VISIBLE_TOASTS, ToastItem, ToastQueue, ToastTone};
    use aethereal_data::text;

    const MILLI: u64 = 1_000_000;

    #[test]
    fn toast_queue_auto_dismisses_expired_items_and_respects_pause_on_hover() {
        // Catches toasts expiring while paused, losing remaining lifetime after resume, or failing to expire after resume.
        let mut queue = ToastQueue::new();
        let id = queue.push(
            ToastItem::new(0, ToastTone::Success, text!("Saved scene"), 1_000 * MILLI)
                .with_action(text!("Undo"))
                .with_duration_millis(3_000),
        );
        assert_eq!(id, 1);

        // 1.5s elapsed -> still active with 1.5s remaining.
        assert!(queue.tick(2_500 * MILLI).is_empty());
        assert_eq!(queue.len(), 1);

        // Hover pauses countdown across a long 10s span.
        assert!(queue.pause(id));
        assert!(queue.is_paused(id));
        assert!(queue.tick(12_500 * MILLI).is_empty());
        assert_eq!(queue.len(), 1);

        // Resume: 1.0s later still alive (0.5s remaining), 1.6s later expires cleanly.
        assert!(queue.resume(id));
        assert!(!queue.is_paused(id));
        assert!(queue.tick(13_500 * MILLI).is_empty());
        assert_eq!(queue.len(), 1);

        let expired = queue.tick(14_100 * MILLI);
        assert_eq!(expired, vec![id]);
        assert!(queue.is_empty());
    }

    #[test]
    fn toast_queue_bounds_visible_stack_and_keeps_persistent_toasts() {
        // Catches unbounded visible stacks overflowing the screen or zero-duration persistent toasts expiring early.
        let mut queue = ToastQueue::new();
        assert_eq!(queue.max_visible(), DEFAULT_MAX_VISIBLE_TOASTS);
        let persistent =
            queue.push(ToastItem::new(0, ToastTone::Danger, text!("GPU device lost"), 0).with_duration_millis(0));
        for index in 1..=5_u64 {
            queue.push(ToastItem::new(0, ToastTone::Info, text!("Notice {index}"), index * MILLI));
        }
        assert_eq!(queue.len(), 6);

        let visible = queue.visible();
        assert_eq!(visible.len(), DEFAULT_MAX_VISIBLE_TOASTS);
        assert_eq!(visible[0].title, "Notice 2");
        assert_eq!(visible[3].title, "Notice 5");

        let expired = queue.tick(10_000 * MILLI);
        assert_eq!(expired.len(), 5);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.visible()[0].id, persistent);
        assert!(queue.dismiss(persistent));
        assert!(queue.is_empty());
    }

    #[test]
    fn toast_queue_caps_sticky_and_paused_overflow_toasts() {
        // Catches sticky (`duration_millis == 0`) or paused toasts accumulating invisibly behind `max_visible`.
        let mut queue = ToastQueue::new();
        let cap = queue.max_queued();
        assert_eq!(cap, super::DEFAULT_MAX_QUEUED_TOASTS);

        for index in 1..=5_000_u64 {
            let id = queue.push(
                ToastItem::new(0, ToastTone::Danger, text!("Sticky {index}"), index * MILLI).with_duration_millis(0),
            );
            if index % 7 == 0 {
                let _ = queue.pause(id);
            }
        }

        assert_eq!(queue.len(), cap, "queue must never exceed max_queued under sticky overflow");
        let visible = queue.visible();
        assert_eq!(visible.len(), DEFAULT_MAX_VISIBLE_TOASTS);
        assert_eq!(visible[0].title, "Sticky 4997");
        assert_eq!(visible[3].title, "Sticky 5000");

        let custom = ToastQueue::new().with_max_visible(12);
        assert_eq!(custom.max_queued(), 48);
    }
}
