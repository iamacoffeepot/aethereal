//! A screen's scrolls (ADR-0056: Lists and conditions are settings; Focus and keys): which items of a list in a scroll
//! the view builds, where each scroll stands among what it holds, the wheel, and focus moved by Tab brought into view.
//!
//! A scroll stands at an item, by its key, some pixels into it, or at its end ([`Stand`]): how many items its view
//! builds never rests on a kept or guessed length. Its bar does: it is by pixel, each item's pitch kept as the last
//! layout that built it measured it, the rest at the mean ([`measures`]), and a list of at most
//! [`MEASURED_WHOLE`](window::MEASURED_WHOLE) items builds every item it has not measured once, so its bar is exact.
//! A list in a scroll whose type windows its items ([`Widget::WINDOWS`](crate::Widget::WINDOWS)),
//! as `Scroll` does, builds only the items that can show. No item is shorter than the least length its last layout
//! found ([`found`]), so a view `view` pixels long shows at most `ceil(view / least) + 1` of them, whatever their
//! lengths. The view asks [`Screen::rows`] for the window of the list at a key path: from the item the scroll stands
//! at, found by its key near where it was, that many items on, and `MARGIN` more each way, so Tab finds the next
//! item built and a turn of the wheel shows no gap; or the last that many, standing at its end. The focused item is
//! built wherever it stands, so it keeps its focus and its state while it is scrolled out of view, and so are the items
//! the screen's selection's two ends stand in, so tree order places them; a view built to copy the selection builds
//! every item between them (ADR-0056: Copy and paste). A scroll never laid out builds the item it stands at, and the
//! next view builds the window its layout bounds.
//!
//! ```text
//! view ──> Screen::rows(list, scroll, count, key) ──> Rows: the window, from where it stands and its last layout
//!      ──> each item at Rows::places: push(at, node) ──> finish ──> Scroll { lines: Window { count, at } }
//! layout ──> the items built, one after another ──> Window: each one's place, key, start and length
//!        ──> the scroll settled: the item its view's start is in, and how far its children slide
//! ```
//!
//! A slide past the items built, as a fling of the wheel, goes as far as they reach in one pass, and keeps the rest in
//! how far into its item the scroll stands: the next view builds the window from there, and its layout settles it on.
//! The tree holds only what was built, by value, so an unchanged list at an unchanged stand is the same tree, and is
//! skipped.

mod found;
mod measures;
mod sections;
#[cfg(test)]
mod tests;
mod window;

pub(super) use found::windows;
use sections::{COLD_PROBE, RowSpacers, Section, spacer_node};
pub(super) use sections::{Sections, compensate_anchors, update_sections};
pub(super) use window::{Window, Windowing};

use super::selection::Building;
use super::{Fresh, Last, Screen, Worked};
use crate::input::Used;
use crate::table::{Focus, Made, Mark, Selection};
use crate::tree::{Element, ItemKey, KeyPath, Node, Segment};
use crate::widget::{Anchor, Arrange, Axis, Jump, Keeps, Lines, Stand};
use aethereal_math::{Rect2, Vec2};
use core::iter::{self, FusedIterator};
use core::ops::{Range, RangeInclusive};
use std::vec;
use window::items;

/// How many items past those that can show a list in a scroll builds each way.
pub const MARGIN: u32 = 2;

/// Compact sorted set of item indices to build for a windowed scroll or flex section.
///
/// Stores the contiguous visible window plus up to three out-of-window items (focus and selection endpoints) inline on
/// the stack so steady-state scrolling allocates zero heap buffers for item indices.
#[derive(Debug, Clone)]
enum PlaceSet {
    Inline { before: [u32; 3], before_len: u8, window: Range<u32>, after: [u32; 3], after_len: u8 },
    Spilled(Vec<u32>),
}

impl PlaceSet {
    /// Creates an inline place set covering the contiguous range `start..end`.
    const fn from_range(start: u32, end: u32) -> Self {
        Self::Inline { before: [0; 3], before_len: 0, window: start..end, after: [0; 3], after_len: 0 }
    }

    /// Creates an empty inline place set.
    const fn empty() -> Self {
        Self::from_range(0, 0)
    }

    /// Number of distinct item indices held by this set.
    fn len(&self) -> usize {
        match self {
            Self::Inline { before_len, window, after_len, .. } => {
                usize::from(*before_len) + window.len() + usize::from(*after_len)
            }
            Self::Spilled(vec) => vec.len(),
        }
    }

    /// Inserts `at` in sorted order, returning `true` when `at` was newly added.
    fn insert(&mut self, at: u32) -> bool {
        match self {
            Self::Inline { before, before_len, window, after, after_len } => {
                let in_window = at >= window.start && at < window.end;
                if in_window {
                    return false;
                }
                if at < window.start {
                    if let Some(inserted) = insert_small(before, before_len, at) {
                        return inserted;
                    }
                } else if let Some(inserted) = insert_small(after, after_len, at) {
                    return inserted;
                }
                self.spill();
                self.insert(at)
            }
            Self::Spilled(vec) => {
                let pos = vec.partition_point(|place| *place < at);
                if vec.get(pos) == Some(&at) {
                    return false;
                }
                vec.insert(pos, at);
                true
            }
        }
    }

    /// Merges every index in `range` into the sorted set, deduplicating automatically.
    fn extend_range(&mut self, range: RangeInclusive<u32>) {
        if range.is_empty() {
            return;
        }
        self.spill();
        if let Self::Spilled(vec) = self {
            vec.extend(range);
            vec.sort_unstable();
            vec.dedup();
        }
    }

    /// Converts an inline place set into a heap-backed sorted vector when extra indices overflow inline storage.
    fn spill(&mut self) {
        let Self::Inline { before, before_len, window, after, after_len } = self else {
            return;
        };
        let b_len = usize::from(*before_len);
        let a_len = usize::from(*after_len);
        let mut vec = Vec::with_capacity(b_len + window.len() + a_len);
        vec.extend_from_slice(&before[..b_len]);
        vec.extend(window.clone());
        vec.extend_from_slice(&after[..a_len]);
        *self = Self::Spilled(vec);
    }

    /// Produces an owned iterator over the item indices in ascending order without borrowing `self`.
    fn iter_places(&self) -> RowPlaces {
        match self {
            Self::Inline { before, before_len, window, after, after_len } => RowPlaces {
                inner: PlaceIter::Inline {
                    before: *before,
                    before_pos: 0,
                    before_len: *before_len,
                    window: window.clone(),
                    after: *after,
                    after_pos: 0,
                    after_len: *after_len,
                },
            },
            Self::Spilled(vec) => RowPlaces { inner: PlaceIter::Spilled(vec.clone().into_iter()) },
        }
    }
}

/// Inserts `value` into a sorted 3-slot inline array; returns `Some(true)` if added, `Some(false)` if already present,
/// or `None` if the inline array is full and must spill.
fn insert_small(slots: &mut [u32; 3], len: &mut u8, value: u32) -> Option<bool> {
    let count = usize::from(*len);
    let pos = slots[..count].partition_point(|place| *place < value);
    if pos < count && slots[pos] == value {
        return Some(false);
    }
    if count == slots.len() {
        return None;
    }
    slots.copy_within(pos..count, pos + 1);
    slots[pos] = value;
    *len += 1;

    Some(true)
}

/// Backing iterator state for [`RowPlaces`].
#[derive(Debug, Clone)]
enum PlaceIter {
    Inline {
        before: [u32; 3],
        before_pos: u8,
        before_len: u8,
        window: Range<u32>,
        after: [u32; 3],
        after_pos: u8,
        after_len: u8,
    },
    Spilled(vec::IntoIter<u32>),
}

/// Owned iterator over the list indices that [`Rows`] should build in ascending order.
#[derive(Debug, Clone)]
pub struct RowPlaces {
    inner: PlaceIter,
}

impl Iterator for RowPlaces {
    type Item = usize;

    fn next(&mut self) -> Option<Self::Item> {
        let place = match &mut self.inner {
            PlaceIter::Inline { before, before_pos, before_len, window, after, after_pos, after_len } => {
                if *before_pos < *before_len {
                    let value = before[usize::from(*before_pos)];
                    *before_pos += 1;
                    Some(value)
                } else if let Some(value) = window.next() {
                    Some(value)
                } else if *after_pos < *after_len {
                    let value = after[usize::from(*after_pos)];
                    *after_pos += 1;
                    Some(value)
                } else {
                    None
                }
            }
            PlaceIter::Spilled(iter) => iter.next(),
        };

        place.map(|value| usize::try_from(value).unwrap_or(usize::MAX))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();

        (len, Some(len))
    }
}

impl DoubleEndedIterator for RowPlaces {
    fn next_back(&mut self) -> Option<Self::Item> {
        let place = match &mut self.inner {
            PlaceIter::Inline { before, before_pos, before_len, window, after, after_pos, after_len } => {
                if *after_len > *after_pos {
                    *after_len -= 1;
                    Some(after[usize::from(*after_len)])
                } else if let Some(value) = window.next_back() {
                    Some(value)
                } else if *before_len > *before_pos {
                    *before_len -= 1;
                    Some(before[usize::from(*before_len)])
                } else {
                    None
                }
            }
            PlaceIter::Spilled(iter) => iter.next_back(),
        };

        place.map(|value| usize::try_from(value).unwrap_or(usize::MAX))
    }
}

impl ExactSizeIterator for RowPlaces {
    fn len(&self) -> usize {
        match &self.inner {
            PlaceIter::Inline { before_pos, before_len, window, after_pos, after_len, .. } => {
                usize::from(*before_len - *before_pos) + window.len() + usize::from(*after_len - *after_pos)
            }
            PlaceIter::Spilled(iter) => iter.len(),
        }
    }
}

impl FusedIterator for RowPlaces {}

/// What a list in a scroll builds in this view: the places of the items in its window, and of the item that has its
/// screen's focus wherever it stands, in order; then each item built, beside its place in the list.
#[derive(Debug)]
pub struct Rows {
    count: u32,
    places: PlaceSet,
    at: Vec<u32>,
    built: Vec<Node>,
    spacers: RowSpacers,
}

impl Rows {
    /// Rows that will build the items at `places`, in a list of `count`. Each place builds one item, so the built
    /// vectors are sized for them all and never grow.
    fn of(count: u32, places: PlaceSet, spacers: RowSpacers) -> Self {
        let len = places.len();
        let at = Vec::with_capacity(len);
        let built = Vec::with_capacity(len);

        Self { count, places, at, built, spacers }
    }

    /// The places in the list of the items to build, in order.
    #[must_use]
    pub fn places(&self) -> RowPlaces {
        self.places.iter_places()
    }

    /// Builds `row`, the node of the item at `at` in the list, after those built before it.
    pub fn push(&mut self, at: usize, row: Node) {
        self.at.push(place(at));
        self.built.push(row);
    }

    /// The scroll or flex section's lines, the list's count and each built item's place, and the children built (with
    /// any leading/trailing spacers for lazy flex sections), in order.
    #[must_use]
    pub fn finish(self) -> (Lines, Vec<Node>) {
        match self.spacers {
            RowSpacers::None => (Lines::Window { count: self.count, at: self.at }, self.built),
            RowSpacers::Section {
                axis,
                window_start,
                window_end,
                lead_logical_pixels,
                tail_logical_pixels,
                whole_logical_pixels,
            } => {
                if self.built.is_empty() {
                    let children = if whole_logical_pixels > 0.0 {
                        vec![spacer_node(axis, Segment::Place(0), whole_logical_pixels)]
                    } else {
                        Vec::new()
                    };
                    return (Lines::Window { count: self.count, at: Vec::new() }, children);
                }
                let all_inside = self.at.iter().all(|&item_at| item_at >= window_start && item_at < window_end);
                if all_inside {
                    let spacer_count = usize::from(lead_logical_pixels > 0.0) + usize::from(tail_logical_pixels > 0.0);
                    let mut children = Vec::with_capacity(self.built.len() + spacer_count);
                    if lead_logical_pixels > 0.0 {
                        children.push(spacer_node(axis, Segment::Place(0), lead_logical_pixels));
                    }
                    children.extend(self.built);
                    if tail_logical_pixels > 0.0 {
                        children.push(spacer_node(axis, Segment::Place(1), tail_logical_pixels));
                    }

                    return (Lines::Window { count: self.count, at: self.at }, children);
                }

                let mut before = Vec::new();
                let mut inside = Vec::new();
                let mut after = Vec::new();
                for (item_at, node) in self.at.into_iter().zip(self.built) {
                    if item_at < window_start {
                        before.push((item_at, node));
                    } else if item_at < window_end {
                        inside.push((item_at, node));
                    } else {
                        after.push((item_at, node));
                    }
                }
                let mut ordered_at = Vec::with_capacity(before.len() + inside.len() + after.len());
                let mut children = Vec::with_capacity(ordered_at.capacity() + 2);
                for (item_at, node) in before {
                    ordered_at.push(item_at);
                    children.push(node);
                }
                if lead_logical_pixels > 0.0 {
                    children.push(spacer_node(axis, Segment::Place(0), lead_logical_pixels));
                }
                for (item_at, node) in inside {
                    ordered_at.push(item_at);
                    children.push(node);
                }
                if tail_logical_pixels > 0.0 {
                    children.push(spacer_node(axis, Segment::Place(1), tail_logical_pixels));
                }
                for (item_at, node) in after {
                    ordered_at.push(item_at);
                    children.push(node);
                }
                (Lines::Window { count: self.count, at: ordered_at }, children)
            }
        }
    }
}

/// A place in a list, as a scroll's lines keep it: a list past four billion items keeps its last at the most it counts.
fn place(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// Where a list's window is built from: on from the item at `item`, its view starting `into` pixels into it; or back
/// from the list's end.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin {
    Item { item: u32, into: f32 },
    End,
}

/// How many items a view `view` pixels long shows at most when none is shorter than `least` pixels: `ceil(view /
/// least) + 1`.
fn shown_most(view: f32, least: f32) -> u32 {
    let most = (view / least).ceil() + 1.0;
    // Bounded by the list's count where it is used, which a u32 counts.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let most = most.clamp(1.0, items(u32::MAX)) as u32;

    most
}

/// How many items a slide of `pixels` reaches past, when none is shorter than `least` pixels.
fn reached(pixels: f32, least: f32) -> u32 {
    let positive = pixels > 0.0;
    if !positive {
        return 0;
    }

    shown_most(pixels, least) - 1
}

/// The places a window of a list of `count` builds, from `from`, a view `view` pixels long, no item shorter than
/// `least`: from the item it stands at, the items that can show of the slide past it, and `MARGIN` more each way;
/// at most `ceil(view / least) + 1 + 2 * MARGIN` in all, a slide past that settling over passes.
fn bounded(from: Origin, count: u32, view: f32, least: f32) -> (u32, u32) {
    let shown = shown_most(view, least);
    let most = shown.saturating_add(2 * MARGIN);
    match from {
        Origin::End => (count.saturating_sub(shown + MARGIN), count),
        Origin::Item { item, into } => {
            let back = reached(-into, least).saturating_add(MARGIN).min(shown + MARGIN);
            let on = shown_most(into.max(0.0) + view, least).saturating_add(MARGIN).min(most - back).max(1);
            let end = item.saturating_add(on).min(count);
            let short = item.saturating_add(on) - end;
            let first = item.saturating_sub(back.saturating_add(short));

            (first, end)
        }
    }
}

impl Screen {
    /// What the list of `count` items, each keyed as `key` says by its place, in `scroll`, the scroll at `list`, builds
    /// in this view: the items that can show from where it stands, by its last layout, with `MARGIN` more each way;
    /// the item it stands at before it was ever laid out; every item while it fails a condition of windowing; wherever
    /// they stand, the item that has the screen's focus or holds the widget that has, and those the screen's selection's
    /// ends stand in; and, as the view is built to copy the selection, every item between its ends.
    #[must_use]
    pub fn rows<E: Element>(&self, list: &KeyPath, scroll: &E, count: usize, key: impl Fn(usize) -> ItemKey) -> Rows {
        if !E::WINDOWS
            && let Some(axis) = E::SECTION_AXIS
        {
            return self.section_rows(list, axis, count, key);
        }
        let count = place(count);
        let keyed = |at: u32| Segment::Item(key(usize::try_from(at).unwrap_or(usize::MAX)));
        let found = self.found(list);
        let from = match self.stood(list) {
            Stand::At(anchor) => {
                let near = locate(anchor.key, anchor.item, count, &keyed);
                Origin::Item { item: near, into: anchor.into }
            }
            Stand::Item(item) => Origin::Item { item: item.min(count.saturating_sub(1)), into: 0.0 },
            Stand::Share(share) => {
                let (item, into) = found.map_or((0, 0.0), |window| window.located(share));
                Origin::Item { item: item.min(count.saturating_sub(1)), into }
            }
            Stand::End { .. } => Origin::End,
            Stand::Unplaced => match scroll.keeps() {
                Keeps::End => Origin::End,
                Keeps::Offset => Origin::Item { item: 0, into: 0.0 },
            },
        };
        let windowing = found.map_or(Windowing::Unmeasured, Window::windowing);
        let (first, end) = match windowing {
            Windowing::Bounded { .. } if found.is_some_and(|window| window.measures_whole(count)) => (0, count),
            Windowing::Bounded { least } => {
                let view = found.map_or(0.0, Window::view);
                bounded(from, count, view, least)
            }
            Windowing::Unmeasured => match from {
                Origin::End => (count.saturating_sub(1), count),
                Origin::Item { item, .. } => (item, item.saturating_add(1).min(count)),
            },
            Windowing::Whole | Windowing::Wraps | Windowing::Every(_) => (0, count),
        };
        let mut places = PlaceSet::from_range(first, end);
        let focused = match self.table.focus() {
            Focus::On(path) => path.item_of(list),
            Focus::Nowhere => None,
        };
        if let Some(at) = focused.and_then(|key| held(key, found, count, &keyed)) {
            places.insert(at);
        }
        if let Selection::Made(made) = self.table.selection() {
            for key in made.marked().filter_map(|path| path.item_of(list)) {
                if let Some(at) = held(key, found, count, &keyed) {
                    places.insert(at);
                }
            }
            if self.building == Building::Selection {
                if let Some(range) = between(made, list, (found, count), &keyed) {
                    places.extend_range(range);
                }
            }
        }

        Rows::of(count, places, RowSpacers::None)
    }

    /// What a flex list section (`Column` / `Row` with `items:`) builds in this view: all items if unscrolled or
    /// short, a cold probe of [`COLD_PROBE`] items on first layout of a long list, or only the visible+margin slice
    /// with leading/trailing spacers once bound to a matching-axis ancestor `Scroll`.
    fn section_rows(&self, list: &KeyPath, axis: Axis, count: usize, key: impl Fn(usize) -> ItemKey) -> Rows {
        let count = place(count);
        if count == 0 {
            return Rows::of(0, PlaceSet::empty(), RowSpacers::None);
        }
        let keyed = |at: u32| Segment::Item(key(usize::try_from(at).unwrap_or(usize::MAX)));
        let (window_start, window_end, mut lead_px, mut tail_px, whole_px, scale, spacers_active, section_win) =
            match self.unkept.sections.get(list) {
                Some(Section::Whole) => (0, count, 0.0, 0.0, 0.0, 1.0, false, None),
                None => (0, count.min(COLD_PROBE), 0.0, 0.0, 0.0, 1.0, false, None),
                Some(Section::Windowed(sec)) => {
                    let scroll_win = self.found(&sec.scroll);
                    let stand = self.stood(&sec.scroll);
                    let keeps = self.scroll_keeps(&sec.scroll);
                    let slice = sec.slice(count, scroll_win, stand, keeps);
                    (
                        slice.window_start,
                        slice.window_end,
                        slice.lead_pixels,
                        slice.tail_pixels,
                        slice.whole_pixels,
                        slice.scale,
                        slice.spacers_active,
                        Some(sec),
                    )
                }
            };

        let mut places = PlaceSet::from_range(window_start, window_end);
        let mut insert_extra = |at: u32| {
            let added = places.insert(at);
            if !added || !spacers_active {
                return;
            }
            let Some(sec) = section_win else {
                return;
            };
            let pitch = sec.item_pitch(at, count);
            if at < window_start {
                lead_px = (lead_px - pitch).max(0.0);
            } else if at >= window_end {
                tail_px = (tail_px - pitch).max(0.0);
            }
        };

        let focused = match self.table.focus() {
            Focus::On(path) => path.item_of(list),
            Focus::Nowhere => None,
        };
        if let Some(at) = focused.and_then(|item_key| held_in_section(item_key, section_win, count, &keyed)) {
            insert_extra(at);
        }
        if let Selection::Made(made) = self.table.selection() {
            for item_key in made.marked().filter_map(|path| path.item_of(list)) {
                if let Some(at) = held_in_section(item_key, section_win, count, &keyed) {
                    insert_extra(at);
                }
            }
        }
        if let Some(sec) = section_win {
            for at in sec.unmeasured(count) {
                insert_extra(at);
            }
        }
        if self.building == Building::Selection {
            if let Selection::Made(made) = self.table.selection() {
                if let Some(range) = between_in_section(made, list, (section_win, count), &keyed) {
                    places.extend_range(range);
                }
            }
        }

        let spacers = if spacers_active {
            let inv_scale = 1.0 / scale.max(f32::MIN_POSITIVE);
            RowSpacers::Section {
                axis,
                window_start,
                window_end,
                lead_logical_pixels: lead_px * inv_scale,
                tail_logical_pixels: tail_px * inv_scale,
                whole_logical_pixels: whole_px * inv_scale,
            }
        } else {
            RowSpacers::None
        };

        Rows::of(count, places, spacers)
    }

    /// How the scroll at `path` in the last tree built keeps its stand, defaulting to `Keeps::Offset`.
    fn scroll_keeps(&self, path: &KeyPath) -> Keeps {
        let Last::Built(tree) = &self.unkept.last else {
            return Keeps::Offset;
        };
        tree.find(path).map_or(Keeps::Offset, |node| node.widget().keeps())
    }

    /// What the last layout found of the scroll at `list`, if it laid one out there.
    fn found(&self, list: &KeyPath) -> Option<&Window> {
        self.unkept.windows.iter().find(|window| window.path() == list)
    }

    /// Where the scroll at `path` in the last tree built stands, honoring any pending jump queued before its first build.
    fn stood(&self, path: &KeyPath) -> Stand {
        if let Some((_, to)) = self.unkept.pending_jumps.iter().rev().find(|(queued, _)| queued == path) {
            return match *to {
                Jump::End => Stand::End { start: Anchor::FIRST },
                Jump::Item(item) => Stand::Item(item),
            };
        }
        let Last::Built(tree) = &self.unkept.last else {
            return Stand::Unplaced;
        };
        let Some(node) = tree.find(path) else {
            return Stand::Unplaced;
        };
        let widget = node.widget();
        self.table.bytes(path).map_or_else(|| widget.stand(&widget.first_state()), |state| widget.stand(state))
    }

    /// Sends the scroll at `path` to `to`: its end, or the start of the item at a place in what it holds, which the
    /// next view builds and its layout settles it at. Queues the jump when `path` is not yet in the built tree so a
    /// newly shown scroll jumps cleanly on its first frame.
    pub fn jump(&mut self, path: &KeyPath, to: Jump) {
        if self.apply_jump(path, to) {
            self.unkept.pending_jumps.retain(|(queued, _)| queued != path);
            return;
        }
        self.unkept.pending_jumps.retain(|(queued, _)| queued != path);
        self.unkept.pending_jumps.push((path.clone(), to));
        self.fresh = Fresh::Stale;
    }

    fn apply_jump(&mut self, path: &KeyPath, to: Jump) -> bool {
        let Last::Built(tree) = &self.unkept.last else {
            return false;
        };
        let Some(node) = tree.find(path) else {
            return false;
        };
        let widget = node.widget();
        let Arrange::Scroll(_) = widget.arrange() else {
            return false;
        };
        let mut state = self.table.bytes(path).map_or_else(|| widget.first_state(), <[u8]>::to_vec);
        let stand = match to {
            Jump::End => widget.stand(&state).ended(),
            Jump::Item(item) => Stand::Item(item),
        };
        widget.stand_at(&mut state, stand);
        self.table.write(path, widget.state_kind(), state);
        self.fresh = Fresh::Stale;
        true
    }

    pub(super) fn settle_jumps(&mut self) {
        if self.unkept.pending_jumps.is_empty() {
            return;
        }
        let queued = core::mem::take(&mut self.unkept.pending_jumps);
        for (path, to) in queued {
            let _ = self.apply_jump(&path, to);
        }
    }

    /// Slides the scroll at `path` by `by` pixels along its axis, from where its last layout settled it, within what it
    /// holds: how far it moved, none when it is not a scroll or is at its end that way. A slide past the items it built
    /// goes on from them at the next view. A move lays the screen out at the next `Prepare`.
    pub(super) fn slide(&mut self, path: &KeyPath, by: f32) -> f32 {
        let Worked { last: Last::Built(tree), windows, .. } = &*self.unkept else {
            return 0.0;
        };
        let found = windows.iter().find(|window| window.path() == path);
        let (Some(node), Some(window)) = (tree.find(path), found) else {
            return 0.0;
        };
        let widget = node.widget();
        let mut state = self.table.bytes(path).map_or_else(|| widget.first_state(), <[u8]>::to_vec);
        let (stand, moved) = window.slide(widget.stand(&state), widget.keeps(), by);
        let still = moved == 0.0;
        if still {
            return 0.0;
        }
        widget.stand_at(&mut state, stand);
        self.table.write(path, widget.state_kind(), state);
        self.fresh = Fresh::Stale;

        moved
    }

    /// The axis of the scroll at `path` in the last tree built, if a scroll stands there.
    pub(super) fn scrolls(&self, path: &KeyPath) -> Option<Axis> {
        let Last::Built(tree) = &self.unkept.last else {
            return None;
        };
        match tree.find(path).map(|node| node.widget().arrange()) {
            Some(Arrange::Scroll(axis)) => Some(axis),
            _ => None,
        }
    }

    /// Turns the wheel by `delta` over the widget at `path`: the innermost scroll at or around it that can still move
    /// that way along its axis moves, and one at its end lets it pass outward, as far as the popup whose content it is
    /// in: a popup's content does not slide the scroll its anchor stands in. When a turn carries only vertical delta
    /// (`delta.x == 0.0`) and no scroll moved along its own axis, falls back to the innermost horizontal (`Axis::Row`)
    /// scroll along the same chain so vertical mouse wheels scroll horizontal-only strips smoothly.
    pub(super) fn wheel(&mut self, path: &KeyPath, delta: Vec2) -> Used {
        let around: Vec<KeyPath> = iter::once(path.clone()).chain(self.surfaced(path)).collect();
        for at in &around {
            let Some(axis) = self.scrolls(at) else {
                continue;
            };
            let moved = self.slide(at, axis.along(delta));
            let took = moved != 0.0;
            if took {
                return Used::Used;
            }
        }
        if delta.x == 0.0 && delta.y != 0.0 {
            for at in &around {
                if self.scrolls(at) == Some(Axis::Row) && self.slide(at, delta.y) != 0.0 {
                    return Used::Used;
                }
            }
        }

        Used::Passed
    }

    /// Brings the widget at `path` into view: each scroll around it, innermost first and up to the popup whose content
    /// it is in, slides as little as it can to show the widget's box within its content box, as far as it can scroll.
    /// Queues the reveal until the next laid frame when `path` is not yet laid out.
    pub fn reveal(&mut self, path: &KeyPath) {
        if self.laid(path).is_none() {
            self.unkept.pending_reveals.retain(|queued| queued != path);
            self.unkept.pending_reveals.push(path.clone());
            self.fresh = Fresh::Stale;
            return;
        }
        self.unkept.pending_reveals.retain(|queued| queued != path);
        let _ = self.apply_reveal(path);
    }

    fn apply_reveal(&mut self, path: &KeyPath) -> bool {
        let Some(mut rect) = self.laid(path).map(|laid| laid.rect) else {
            return false;
        };
        let mut any_moved = false;
        for at in self.surfaced(path) {
            let Some(axis) = self.scrolls(&at) else {
                continue;
            };
            let Some(view) = self.laid(&at).map(|laid| laid.content) else {
                continue;
            };
            let by = into_view(rect, view, axis);
            let moved = self.slide(&at, by);
            if moved != 0.0 {
                any_moved = true;
            }
            rect = Rect2 { min: rect.min - axis.vector(moved), max: rect.max - axis.vector(moved) };
        }
        any_moved
    }

    pub(super) fn settle_reveals(&mut self) -> bool {
        if self.unkept.pending_reveals.is_empty() {
            return false;
        }
        let queued = core::mem::take(&mut self.unkept.pending_reveals);
        let mut any_moved = false;
        for path in queued {
            if self.apply_reveal(&path) {
                any_moved = true;
            }
        }
        any_moved
    }
}

/// The places of every item of the list at `list`, of `count`, each keyed as `keyed` says, between the ends of
/// `made`, when it runs within the scroll there: from the first item, or the one its start stands in, to the last,
/// or the one its end stands in. None when it runs within another.
fn between(
    made: &Made,
    list: &KeyPath,
    (found, count): (Option<&Window>, u32),
    keyed: &impl Fn(u32) -> Segment,
) -> Option<RangeInclusive<u32>> {
    let ours = made.scope == *list;
    let empty = count == 0;
    if !ours || empty {
        return None;
    }
    let place = |mark: &Mark, missing: u32| match mark {
        Mark::Start => 0,
        Mark::End => count - 1,
        Mark::At { path, .. } => path.item_of(list).and_then(|key| held(key, found, count, keyed)).unwrap_or(missing),
    };
    let (anchor, caret) = (place(&made.anchor, 0), place(&made.caret, count - 1));

    Some(anchor.min(caret)..=anchor.max(caret))
}

/// The place in a list of `count`, each keyed as `keyed` says, of the item keyed `key`, looked for outward from where the
/// last layout found it, as `found` says, or the list's start: none when no item is keyed so.
/// Locates `key` in a flex section of `count` items, starting near its last built place if known.
fn held_in_section(
    key: ItemKey,
    section: Option<&sections::SectionWindow>,
    count: u32,
    keyed: &impl Fn(u32) -> Segment,
) -> Option<u32> {
    if count == 0 {
        return None;
    }
    let near = section
        .and_then(|sec| sec.built.iter().find(|item| item.key == Segment::Item(key)).map(|item| item.place))
        .unwrap_or(0);
    let at = locate(Segment::Item(key), near, count, keyed);
    (keyed(at) == Segment::Item(key)).then_some(at)
}

/// Every item index of a flex section at `list` between the endpoints of `made` when copying a selection.
fn between_in_section(
    made: &Made,
    list: &KeyPath,
    (section, count): (Option<&sections::SectionWindow>, u32),
    keyed: &impl Fn(u32) -> Segment,
) -> Option<RangeInclusive<u32>> {
    if count == 0 || (made.scope != *list && !made.scope.holds(list)) {
        return None;
    }
    let place = |mark: &Mark, missing: u32| match mark {
        Mark::Start => 0,
        Mark::End => count - 1,
        Mark::At { path, .. } => {
            path.item_of(list).and_then(|key| held_in_section(key, section, count, keyed)).unwrap_or(missing)
        }
    };
    let (anchor, caret) = (place(&made.anchor, 0), place(&made.caret, count - 1));

    Some(anchor.min(caret)..=anchor.max(caret))
}

fn held(key: ItemKey, found: Option<&Window>, count: u32, keyed: &impl Fn(u32) -> Segment) -> Option<u32> {
    if count == 0 {
        return None;
    }
    let near = found.and_then(|window| window.place_of(Segment::Item(key))).unwrap_or(0);
    let at = locate(Segment::Item(key), near, count, keyed);
    let keyed_so = keyed(at) == Segment::Item(key);

    keyed_so.then_some(at)
}

/// The place in a list of `count` of the item keyed `key`, looked for from `near` outward: `near`, within the list,
/// when no item is keyed so.
fn locate(key: Segment, near: u32, count: u32, keyed: &impl Fn(u32) -> Segment) -> u32 {
    let last = count.saturating_sub(1);
    let near = near.min(last);
    let empty = count == 0;
    if empty {
        return 0;
    }
    for distance in 0..count {
        let on = near.checked_add(distance).filter(|on| *on <= last);
        let back = near.checked_sub(distance).filter(|_| distance > 0);
        let gone = on.is_none() && back.is_none();
        if gone {
            break;
        }
        for at in on.into_iter().chain(back) {
            let found = keyed(at) == key;
            if found {
                return at;
            }
        }
    }

    near
}

/// How far a scroll along `axis` whose content box is `view` slides to show `rect` within it: none when it shows
/// already; back to its start when it is before, or too long to show whole; on to its end when it is past.
fn into_view(rect: Rect2, view: Rect2, axis: Axis) -> f32 {
    let before = axis.along(rect.min) - axis.along(view.min);
    let past = axis.along(rect.max) - axis.along(view.max);
    if before < 0.0 {
        before
    } else if past > 0.0 {
        past.min(before)
    } else {
        0.0
    }
}
