//! Reusable per-frame scratch buffers for [`Screen::lay_out`](super::Screen) so steady-state layout passes avoid
//! allocating and freeing fresh per-node vectors on every frame, with post-spike shrink hysteresis so transient large
//! trees do not pin excess heap capacity permanently.

use super::around::{Around, Slid};
use super::{ListedOut, Slot};
use crate::layout::{Boxed, Placement};
use crate::tree::{ByPath, KeyPath};
use crate::widget::Selected;
use aethereal_math::{Rect2, Vec2};

/// Minimum retained capacity floor below which scratch buffers are never shrunk.
const SHRINK_MIN_CAPACITY: usize = 256;

/// Shrink threshold factor: a scratch buffer is considered oversized when its capacity exceeds `node_count * 4`.
const SHRINK_FACTOR: usize = 4;

/// Number of consecutive oversized layout passes required before shrinking scratch buffers back down.
const SHRINK_HYSTERESIS_PASSES: u32 = 64;

/// Reusable scratch buffers owned by [`Worked`](super::Worked) and recycled across layout passes.
#[derive(Debug, Default)]
pub struct LayoutScratch {
    pub around: Around,
    pub selected: Vec<Selected>,
    pub tops: Vec<usize>,
    pub ends: Vec<usize>,
    pub parents: Vec<usize>,
    pub boxes: Vec<Boxed>,
    pub slids: Vec<Slid>,
    pub scroll_stack: Vec<(usize, Placement, Vec2)>,
    pub next_culls: ByPath<Rect2>,
    pub out: ListedOut,
    pub order: Vec<Slot>,
    pub concealed_popups: Vec<KeyPath>,
    pub live_tops: Vec<(KeyPath, Vec<Slot>)>,
    pub open_paths: Vec<KeyPath>,
    oversized_passes: u32,
}

impl LayoutScratch {
    /// Prepares all scratch buffers for a layout pass over `node_count` flattened nodes in `viewport_rect`.
    ///
    /// Applies post-spike shrink hysteresis when retained capacity stays more than four times larger than the active
    /// tree for [`SHRINK_HYSTERESIS_PASSES`] consecutive passes.
    pub fn begin_pass(&mut self, node_count: usize, viewport_rect: Rect2) {
        let capacity = self.around.capacity();
        let oversized = capacity > node_count.saturating_mul(SHRINK_FACTOR) && capacity > SHRINK_MIN_CAPACITY;
        if oversized {
            self.oversized_passes = self.oversized_passes.saturating_add(1);
            if self.oversized_passes >= SHRINK_HYSTERESIS_PASSES {
                self.shrink_to(node_count.max(SHRINK_MIN_CAPACITY));
                self.oversized_passes = 0;
            }
        } else {
            self.oversized_passes = 0;
        }

        self.around.reset(node_count, viewport_rect);
        self.selected.clear();
        self.tops.clear();
        self.ends.clear();
        self.parents.clear();
        self.boxes.clear();
        self.slids.clear();
        self.scroll_stack.clear();
        self.next_culls.clear();
        self.out.clear();
        self.order.clear();
        self.concealed_popups.clear();
        self.live_tops.clear();
        self.open_paths.clear();
    }

    /// Shrinks retained scratch buffers toward `min_capacity` after sustained post-spike downsizing.
    pub fn shrink_to(&mut self, min_capacity: usize) {
        self.around.shrink_to(min_capacity);
        self.selected.clear();
        self.selected.shrink_to(min_capacity);
        self.tops.clear();
        self.tops.shrink_to(min_capacity.min(64));
        self.ends.clear();
        self.ends.shrink_to(min_capacity);
        self.parents.clear();
        self.parents.shrink_to(min_capacity);
        self.boxes.clear();
        self.boxes.shrink_to(min_capacity);
        self.slids.clear();
        self.slids.shrink_to(min_capacity);
        self.scroll_stack.clear();
        self.scroll_stack.shrink_to(min_capacity);
        self.next_culls.clear();
        self.next_culls.shrink_to(min_capacity.min(64));
        self.out.shrink_to(min_capacity);
        self.order.clear();
        self.order.shrink_to(min_capacity);
        self.concealed_popups.clear();
        self.concealed_popups.shrink_to(16);
        self.live_tops.clear();
        self.live_tops.shrink_to(16);
        self.open_paths.clear();
        self.open_paths.shrink_to(16);
    }

    /// Current retained node-buffer capacity of the inner `Around` arrays (used by tests to verify reuse and shrink).
    #[cfg(test)]
    pub fn capacity(&self) -> usize {
        self.around.capacity()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_reuses_capacity_and_shrinks_after_sustained_downsize() {
        // Catches broken scratch buffer reuse, premature shrinking on transient dips, or unbounded peak retention.
        let mut scratch = LayoutScratch::default();
        let viewport = Rect2 { min: Vec2::ZERO, max: Vec2::new(800.0, 600.0) };

        scratch.begin_pass(2_000, viewport);
        let peak_capacity = scratch.capacity();
        assert!(peak_capacity >= 2_000, "scratch must grow to cover 2,000 nodes, got {peak_capacity}");

        scratch.begin_pass(2_000, viewport);
        assert_eq!(scratch.capacity(), peak_capacity, "steady-state pass must reuse existing buffer capacity");

        for _ in 0..(SHRINK_HYSTERESIS_PASSES - 1) {
            scratch.begin_pass(10, viewport);
            assert_eq!(scratch.capacity(), peak_capacity, "scratch must not shrink before hysteresis threshold");
        }

        scratch.begin_pass(10, viewport);
        assert!(
            scratch.capacity() < peak_capacity && scratch.capacity() <= SHRINK_MIN_CAPACITY * 2,
            "scratch must shrink after sustained post-spike downsizing, got {}",
            scratch.capacity()
        );
    }
}
