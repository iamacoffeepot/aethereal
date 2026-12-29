//! Ephemeral enter/exit motion for popups and tooltips kept inside `Screen.unkept` (ADR-0074).
//!
//! Opening a popup or tooltip under [`MotionPolicy::Full`] seeds a 110 ms `EaseOutCubic` fade-in (`0.0 -> 1.0`) paired
//! with a subtle 4 px directional slide away from its anchor (`MotionPolicy::Reduced` keeps the opacity fade only;
//! `MotionPolicy::Instant` snaps immediately).
//!
//! Closing a popup or tooltip under `Full` or `Reduced` drops its pointer hit layer and focus trap immediately on
//! frame 0 while retaining a lightweight visual-only draw snapshot (`Slot::Draw`, `Slot::Shift`, `Slot::Unshift`) that
//! fades out over 90 ms `EaseOutCubic` (`1.0 -> 0.0`) and auto-drops cleanly on completion.

use super::super::Slot;
use super::super::layers::{DrawKey, Layer};
use super::super::pictures::Pictures;
use crate::draw::{Binding, Content};
use crate::marks::Marks;
use crate::style::{Easing, Motion, MotionPolicy, Transition};
use crate::tree::KeyPath;
use crate::widget::Side;
use aethereal_actor::Time;
use aethereal_math::{Rect2, Vec2};
use core::mem;

/// Duration of a popup or tooltip enter animation, in milliseconds.
pub const POPUP_ENTER_MILLIS: u32 = 110;

/// Subtle directional slide distance on popup and tooltip enter under [`MotionPolicy::Full`], in logical pixels.
pub const POPUP_ENTER_SLIDE_PIXELS: f32 = 4.0;

/// Duration of an ephemeral popup or tooltip visual exit fade, in milliseconds.
pub const POPUP_EXIT_MILLIS: u32 = 90;

/// Duration of an ephemeral popup or tooltip visual exit fade, in nanoseconds.
const POPUP_EXIT_NANOS: u64 = (POPUP_EXIT_MILLIS as u64) * 1_000_000;

/// Motion curve used for popup and tooltip enter transitions.
pub const POPUP_ENTER_MOTION: Motion = Motion::Ease(Transition::ease(POPUP_ENTER_MILLIS, Easing::EaseOutCubic));

/// Transition curve used for ephemeral popup and tooltip visual exit fades.
pub const POPUP_EXIT_TRANSITION: Transition = Transition::ease(POPUP_EXIT_MILLIS, Easing::EaseOutCubic);

/// Reserved custom animation slot on a modal popup node for fading its full-viewport scrim on enter.
pub const SCRIM_OPACITY_SLOT: u16 = 0xFE01;

/// Computes the initial logical-pixel offset from which an opening popup or tooltip slides 4 px away from `anchor`
/// into its resting `placed` position.
pub fn enter_offset_pixels(anchor: Rect2, placed: Vec2, extent: Vec2, side: Side) -> Vec2 {
    if side == Side::Center {
        return Vec2::new(0.0, POPUP_ENTER_SLIDE_PIXELS);
    }
    if placed.y >= anchor.max.y - 0.5 {
        return Vec2::new(0.0, -POPUP_ENTER_SLIDE_PIXELS);
    }
    if placed.y + extent.y <= anchor.min.y + 0.5 {
        return Vec2::new(0.0, POPUP_ENTER_SLIDE_PIXELS);
    }
    if placed.x >= anchor.max.x - 0.5 {
        return Vec2::new(-POPUP_ENTER_SLIDE_PIXELS, 0.0);
    }
    if placed.x + extent.x <= anchor.min.x + 0.5 {
        return Vec2::new(POPUP_ENTER_SLIDE_PIXELS, 0.0);
    }
    match side {
        Side::Below => Vec2::new(0.0, -POPUP_ENTER_SLIDE_PIXELS),
        Side::Above | Side::Center => Vec2::new(0.0, POPUP_ENTER_SLIDE_PIXELS),
        Side::Right => Vec2::new(-POPUP_ENTER_SLIDE_PIXELS, 0.0),
        Side::Left => Vec2::new(POPUP_ENTER_SLIDE_PIXELS, 0.0),
    }
}

/// Visual-only slot layout of an open popup layer kept so its live `Screen::layers` contents can be snapshotted at
/// the exact moment it closes (reflecting any in-place targeted repaints while open).
#[derive(Debug, Clone)]
struct PopupSnapshot {
    popup_path: KeyPath,
    slots: Vec<Slot>,
}

/// One actively fading-out popup or tooltip retained purely visually (zero pointer hits or focus trap).
#[derive(Debug, Clone)]
struct ExitingPopup {
    popup_path: KeyPath,
    slots: Vec<Slot>,
    layers: Vec<(DrawKey, Content)>,
    start_nanos: u64,
}

/// Ephemeral tracker for open popup visual snapshots and active 90 ms visual-only exit fades.
#[derive(Debug, Default)]
pub struct PopupExits {
    open_snapshots: Vec<PopupSnapshot>,
    exiting: Vec<ExitingPopup>,
    just_finished: bool,
}

impl PopupExits {
    /// Whether `popup_path` was already open on the previous painted frame.
    #[must_use]
    pub fn was_open(&self, popup_path: &KeyPath) -> bool {
        self.open_snapshots.iter().any(|snapshot| snapshot.popup_path == *popup_path)
    }

    /// Whether any ephemeral popup or tooltip exit fade is currently running.
    #[must_use]
    pub fn has_active(&self) -> bool {
        !self.exiting.is_empty()
    }

    /// Drops all open snapshots and active exit fades immediately, returning whether any active exit fade was cleared.
    pub fn clear(&mut self) -> bool {
        self.open_snapshots.clear();
        let had = !self.exiting.is_empty();
        self.exiting.clear();
        if had {
            self.just_finished = true;
        }

        had
    }

    /// Advances active exit fades to `now`, dropping expired entries and returning whether this frame requires a paint
    /// pass (either an active fade or a fade that just finished and must retire its layers).
    pub fn advance(&mut self, now: Time) -> bool {
        let had_finished = mem::take(&mut self.just_finished);
        if self.exiting.is_empty() {
            return had_finished;
        }
        let now_nanos = now.nanos();
        self.exiting.retain(|entry| now_nanos.saturating_sub(entry.start_nanos) < POPUP_EXIT_NANOS);

        true
    }

    /// Promotes newly closed popups into 90 ms visual-only exit fades (under `Full` / `Reduced`), drops re-opened or
    /// expired exits, and emits scaled draw contents and visual-only slots (zero hits, backdrops, or calls).
    #[allow(
        clippy::too_many_arguments,
        reason = "reconciles closed popup snapshots against live layout draws and assets"
    )]
    pub fn reconcile_and_emit(
        &mut self,
        policy: MotionPolicy,
        now: Time,
        open_paths: &[KeyPath],
        concealed_paths: &[KeyPath],
        active_draws: &mut Vec<DrawKey>,
        drawn: &mut Vec<(DrawKey, Content)>,
        current_layers: &[Layer],
        marks: &Marks,
        pictures: &Pictures,
    ) -> Vec<Slot> {
        if policy == MotionPolicy::Instant {
            self.open_snapshots.clear();
            self.exiting.clear();
            return Vec::new();
        }
        let now_nanos = now.nanos();
        self.exiting.retain(|entry| {
            let reopened = open_paths.iter().any(|path| path == &entry.popup_path);
            let concealed = concealed_paths.iter().any(|path| path == &entry.popup_path);
            let collides = entry.layers.iter().any(|(key, _)| active_draws.contains(key));

            !reopened && !concealed && !collides
        });
        for snapshot in mem::take(&mut self.open_snapshots) {
            let still_open = open_paths.iter().any(|path| path == &snapshot.popup_path);
            let concealed = concealed_paths.iter().any(|path| path == &snapshot.popup_path);
            if still_open || concealed {
                continue;
            }
            let mut captured = Vec::new();
            let mut collides = false;
            for slot in &snapshot.slots {
                let Slot::Draw(key) = slot else {
                    continue;
                };
                if active_draws.contains(key) {
                    collides = true;
                    break;
                }
                if let Ok(index) = current_layers.binary_search_by(|layer| layer.key().cmp(key)) {
                    captured.push((key.clone(), current_layers[index].content().clone()));
                }
            }
            if !collides && !captured.is_empty() {
                self.exiting.push(ExitingPopup {
                    popup_path: snapshot.popup_path,
                    slots: snapshot.slots,
                    layers: captured,
                    start_nanos: now_nanos,
                });
            }
        }
        self.exiting.retain(|entry| {
            let within_duration = now_nanos.saturating_sub(entry.start_nanos) < POPUP_EXIT_NANOS;
            let assets_ready = entry.layers.iter().all(|(_, content)| assets_available(content, marks, pictures));

            within_duration && assets_ready
        });

        let mut slots = Vec::new();
        for entry in &self.exiting {
            let elapsed_millis = nanos_to_millis(now_nanos.saturating_sub(entry.start_nanos));
            let progress = POPUP_EXIT_TRANSITION.sample(elapsed_millis);
            let factor = (1.0 - progress).clamp(0.0, 1.0);
            for (key, content) in &entry.layers {
                drawn.push((key.clone(), content.scaled_opacity(factor)));
                active_draws.push(key.clone());
            }
            slots.extend(entry.slots.iter().cloned());
        }

        slots
    }

    /// Records visual-only slot layouts for every currently open popup layer so their latest GPU contents can be
    /// snapshotted cleanly if they close on a future frame.
    pub fn capture_open(&mut self, policy: MotionPolicy, live_tops: &[(KeyPath, Vec<Slot>)]) {
        self.open_snapshots.clear();
        if policy == MotionPolicy::Instant || live_tops.is_empty() {
            return;
        }
        for (popup_path, raw_slots) in live_tops {
            let visual_slots = filter_visual_slots(raw_slots);
            if visual_slots.iter().any(|slot| matches!(slot, Slot::Draw(_))) {
                self.open_snapshots.push(PopupSnapshot { popup_path: popup_path.clone(), slots: visual_slots });
            }
        }
    }
}

/// Extracts only visual slots (`Draw`, `Shift`, `Unshift`) from a popup layer, stripping every `Hit`, `Backdrop`,
/// `Dismiss`, `Call`, and `Child` slot while keeping `Shift`/`Unshift` pairs balanced.
fn filter_visual_slots(slots: &[Slot]) -> Vec<Slot> {
    let mut out = Vec::with_capacity(slots.len());
    let mut shift_depth = 0_usize;
    for slot in slots {
        match slot {
            Slot::Draw(key) => out.push(Slot::Draw(key.clone())),
            Slot::Shift { origin, clip } => {
                shift_depth += 1;
                out.push(Slot::Shift { origin: *origin, clip: *clip });
            }
            Slot::Unshift if shift_depth > 0 => {
                shift_depth -= 1;
                out.push(Slot::Unshift);
            }
            Slot::Unshift
            | Slot::Hit { .. }
            | Slot::HoverBridge { .. }
            | Slot::Backdrop { .. }
            | Slot::Dismiss { .. }
            | Slot::Call { .. }
            | Slot::Child { .. } => {}
        }
    }
    for _ in 0..shift_depth {
        out.push(Slot::Unshift);
    }

    out
}

/// Checks that any external GPU texture referenced by `content` (SVG mark or picture) is still retained on the screen.
fn assets_available(content: &Content, marks: &Marks, pictures: &Pictures) -> bool {
    match content {
        Content::Quads { binding: Binding::Mark(svg), .. } => marks.texture(*svg).is_some(),
        Content::Quads { binding: Binding::Picture(picture), .. } => pictures.texture(*picture).is_some(),
        Content::Quads { .. } | Content::Text { .. } => true,
    }
}

/// Converts nanoseconds to milliseconds as `f32` via `f64` to preserve sub-millisecond precision.
fn nanos_to_millis(nanos: u64) -> f32 {
    #[allow(clippy::cast_precision_loss, reason = "f64 preserves sub-millisecond elapsed duration precision")]
    let millis = (nanos as f64) / 1_000_000.0;
    #[allow(clippy::cast_possible_truncation, reason = "popup exit duration is at most 90 ms")]
    let out = millis as f32;

    out
}
