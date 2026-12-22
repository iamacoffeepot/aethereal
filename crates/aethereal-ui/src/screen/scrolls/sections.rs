//! Spacer-backed lazy layout for flex list sections (`Column` / `Row` with `items:`) nested inside a matching-axis
//! ancestor `Scroll`.
//!
//! Each item of a nested list follows the lifecycle `Estimated -> Active <-> Dormant -> Estimated`:
//! - Unbuilt items outside the ancestor scroll's culling margin occupy only their measured/mean pitch inside
//!   [`Measures`] (a Fenwick tree) and are represented to Taffy as a single leading spacer (`Segment::Place(0)`) and
//!   trailing spacer (`Segment::Place(1)`).
//! - Built items inside the culling margin (plus any focused or selected items) are real `Segment::Item` nodes whose
//!   laid-out pitches refine [`Measures`] in `O(built * log count)`.
//! - When variable-height refinement changes the leading spacer's length while scrolled past item 0,
//!   [`compensate_anchors`] shifts the ancestor scroll's `Stand::At` offset by the exact anchor delta before settling,
//!   keeping the visible content rock-steady on screen.

use super::found::{gap_pixels, set_across_node};
use super::measures::Measures;
use super::window::MEASURED_WHOLE;
use super::{MARGIN, Window};
use crate::layout::Boxed;
use crate::style::{Distribute, Length, Style};
use crate::table::Table;
use crate::tree::{ByPath, Flat, KeyPath, Node, Segment};
use crate::widget::{Arrange, Axis, Keeps, Lines, Stand};
use crate::widgets::Column;
use aethereal_math::Rect2;

/// Maximum items built on the cold first layout of an unmeasured flex section (`<= 64` builds whole on frame 1;
/// `> 64` probes 64 items so frame 1 already fills the viewport and seeds accurate height estimates).
pub const COLD_PROBE: u32 = MEASURED_WHOLE;

/// Minimum anchor drift in physical pixels before compensating the ancestor scroll's offset.
const ANCHOR_DRIFT_EPSILON: f32 = 0.5;

/// Per-screen state kept across layouts for every flex list section (`Column` / `Row` with `items:`).
#[derive(Debug, Default)]
pub(in crate::screen) struct Sections {
    by_path: ByPath<Section>,
}

impl Sections {
    /// What the last layout recorded for the flex list section at `path`, if any.
    pub(super) fn get(&self, path: &KeyPath) -> Option<&Section> {
        self.by_path.get(path)
    }
}

/// What layout last discovered about a flex list section.
#[derive(Debug)]
pub(super) enum Section {
    /// Not inside a matching-axis ancestor `Scroll`, or fails flex-stacking / cross-axis constraints: build whole.
    Whole,
    /// Inside a matching-axis ancestor `Scroll`: lazily sliced with leading/trailing spacers.
    Windowed(SectionWindow),
}

/// Measurement and scroll-binding state for one spacer-windowed flex section.
#[derive(Debug)]
pub(super) struct SectionWindow {
    pub scroll: KeyPath,
    pub offset_in_scroll: f32,
    pub gap_pixels: f32,
    pub scale: f32,
    pub measures: Measures,
    pub built: Vec<BuiltItem>,
    pub cull_window: Option<(f32, f32)>,
    /// Expected shift of the first built item's content offset on the next view due to newly measured pitches
    /// changing `measures.before(first_built)`, so `slice()` targets the same items that `compensate_anchors` will
    /// pin before settling.
    pub pending_drift: f32,
}

/// One built `Segment::Item` child recorded at the last layout of a [`SectionWindow`].
#[derive(Debug, Clone, Copy)]
pub(super) struct BuiltItem {
    pub place: u32,
    pub key: Segment,
    pub start_in_scroll: f32,
}

/// Spacer configuration emitted around a flex section's built items in [`super::Rows::finish`].
#[derive(Debug)]
pub(super) enum RowSpacers {
    /// Direct scroll windowing or unscrolled/whole list: emit built items directly.
    None,
    /// Spacer-backed lazy flex section along `axis`: emit optional lead/tail spacers around `window_start..window_end`.
    Section {
        axis: Axis,
        window_start: u32,
        window_end: u32,
        lead_logical_pixels: f32,
        tail_logical_pixels: f32,
        whole_logical_pixels: f32,
    },
}

/// Planning result for one flex section during `view()`, before extra focused/selected items are merged.
pub(super) struct SectionSlice {
    pub window_start: u32,
    pub window_end: u32,
    pub lead_pixels: f32,
    pub tail_pixels: f32,
    pub whole_pixels: f32,
    pub scale: f32,
    pub spacers_active: bool,
}

impl SectionWindow {
    /// Computes the visible+margin item slice and spacer pixel lengths for a list of `count` items using the ancestor
    /// scroll's live `stand` and `window`.
    pub(super) fn slice(&self, count: u32, scroll_window: Option<&Window>, stand: Stand, keeps: Keeps) -> SectionSlice {
        if count == 0 {
            return SectionSlice {
                window_start: 0,
                window_end: 0,
                lead_pixels: 0.0,
                tail_pixels: 0.0,
                whole_pixels: 0.0,
                scale: self.scale,
                spacers_active: false,
            };
        }
        let Some(win) = scroll_window else {
            return SectionSlice {
                window_start: 0,
                window_end: count.min(COLD_PROBE),
                lead_pixels: 0.0,
                tail_pixels: 0.0,
                whole_pixels: 0.0,
                scale: self.scale,
                spacers_active: false,
            };
        };
        if !self.measures.has_measured() {
            return SectionSlice {
                window_start: 0,
                window_end: count.min(COLD_PROBE),
                lead_pixels: 0.0,
                tail_pixels: 0.0,
                whole_pixels: 0.0,
                scale: self.scale,
                spacers_active: false,
            };
        }
        let base_offset = win.offset_of(stand, keeps).max(0.0);
        let live_offset = (base_offset + self.pending_drift).max(0.0);
        let view_len = win.view().max(0.0);
        let prev_cull = self
            .cull_window
            .map(|(min, max)| ((min + self.pending_drift).max(0.0), (max + self.pending_drift).max(0.0)));
        let (cull_min, cull_max) = live_cull_range(prev_cull, live_offset, view_len);
        let local_min = cull_min - self.offset_in_scroll;
        let local_max = cull_max - self.offset_in_scroll;
        let total_pixels = (self.measures.estimate_whole(count) - self.gap_pixels).max(0.0);

        if local_max <= 0.0 || local_min >= total_pixels {
            return SectionSlice {
                window_start: 0,
                window_end: 0,
                lead_pixels: 0.0,
                tail_pixels: 0.0,
                whole_pixels: total_pixels,
                scale: self.scale,
                spacers_active: true,
            };
        }

        let start_idx = self.measures.estimate_at(local_min.max(0.0), count).0;
        let end_idx = self.measures.estimate_at(local_max.min(total_pixels), count).0;
        let window_start = start_idx.saturating_sub(MARGIN);
        let window_end = end_idx.saturating_add(1 + MARGIN).min(count);
        let lead_pixels = if window_start > 0 {
            (self.measures.estimate_before(window_start, count) - self.gap_pixels).max(0.0)
        } else {
            0.0
        };
        let tail_pixels = if window_end < count {
            (total_pixels - self.measures.estimate_before(window_end, count)).max(0.0)
        } else {
            0.0
        };

        SectionSlice {
            window_start,
            window_end,
            lead_pixels,
            tail_pixels,
            whole_pixels: 0.0,
            scale: self.scale,
            spacers_active: true,
        }
    }

    /// The places of a list of `count` items that a short list, of at most [`MEASURED_WHOLE`], builds beside its window
    /// because it has not measured them, so its bar is exact once each is built: an item new to the list, or one it
    /// moved under. Only those: an item it measured is built only while it can show, so a list that grows by an item
    /// builds that one, not every item it scrolled past, which would enter the tree and leave it again with every
    /// text they measured. None for a longer list.
    pub fn unmeasured(&self, count: u32) -> Vec<u32> {
        if count > MEASURED_WHOLE {
            return Vec::new();
        }

        self.measures.unmeasured_places(count).collect()
    }

    /// Estimated pitch of the item at `place` in a list of `count` items.
    pub(super) fn item_pitch(&self, place: u32, count: u32) -> f32 {
        (self.measures.estimate_before(place.saturating_add(1), count) - self.measures.estimate_before(place, count))
            .max(0.0)
    }
}

/// Computes the active `[min, max]` culling range along a scroll axis from its live `offset` and `view_len`, preserving
/// `prev` while the live view remains inside it and within 4x scale (matching `Around::cull_window` hysteresis).
fn live_cull_range(prev: Option<(f32, f32)>, offset: f32, view_len: f32) -> (f32, f32) {
    if view_len <= 0.0 {
        return (offset, offset);
    }
    let view_end = offset + view_len;
    if let Some((prev_min, prev_max)) = prev {
        let covers = offset >= prev_min && view_end <= prev_max;
        let fits_scale = (prev_max - prev_min) <= view_len.mul_add(4.0, 1.0);
        if covers && fits_scale {
            return (prev_min, prev_max);
        }
    }
    let margin = view_len * 0.5;
    ((offset - margin).max(0.0), view_end + margin)
}

/// Builds a non-shrinking invisible spacer node of `logical_pixels` along `axis`.
pub(super) fn spacer_node(axis: Axis, segment: Segment, logical_pixels: f32) -> Node {
    let style = match axis {
        Axis::Column => Style {
            height: Length::Pixels(logical_pixels),
            min_height: Length::Pixels(logical_pixels),
            shrink: 0.0,
            ..Style::default()
        },
        Axis::Row => Style {
            width: Length::Pixels(logical_pixels),
            min_width: Length::Pixels(logical_pixels),
            shrink: 0.0,
            ..Style::default()
        },
    };
    Node::new(segment, Column, style, Vec::new())
}

/// Finds the nearest ancestor `Scroll` of `at` along the same `axis`, stopping at popup boundaries.
fn ancestor_scroll(at: usize, axis: Axis, flat: &[Flat<'_>], parents: &[usize]) -> Option<usize> {
    let mut cur = at;
    while cur != 0 {
        let parent = parents[cur];
        if parent == cur {
            break;
        }
        match flat[parent].node.widget().arrange() {
            Arrange::Scroll(scroll_axis) if scroll_axis == axis => {
                if matches!(flat[parent].node.widget().lines(), Lines::Window { .. })
                    || matches!(flat[parent].node.lines(), Lines::Window { .. })
                {
                    return None;
                }
                return Some(parent);
            }
            Arrange::Popup(_) => {
                // Popup content stands in the screen's top layer, detached from scrolls around its anchor.
                let is_anchor = flat[cur].path.segments().last() == Some(&Segment::Place(0));
                if !is_anchor {
                    return None;
                }
            }
            _ => {}
        }
        cur = parent;
    }
    None
}

/// Before `scrolled()` settles scroll states, checks whether any windowed flex section's leading spacer changed height
/// due to variable-height refinement and compensates the ancestor scroll's `Stand::At` offset so the visible anchor
/// item stays pinned to the same pixel on screen.
pub(in crate::screen) fn compensate_anchors(
    table: &mut Table,
    flat: &[Flat<'_>],
    parents: &[usize],
    boxes: &[Boxed],
    sections: &Sections,
) {
    let mut deltas: Vec<(usize, f32)> = Vec::new();
    for (at, node) in flat.iter().enumerate() {
        let Arrange::Flex(axis) = node.node.widget().arrange() else {
            continue;
        };
        let Lines::Window { at: places, .. } = node.node.lines() else {
            continue;
        };
        let Some(Section::Windowed(prev)) = sections.by_path.get(node.path) else {
            continue;
        };
        let Some(scroll_at) = ancestor_scroll(at, axis, flat, parents) else {
            continue;
        };
        if flat[scroll_at].path != &prev.scroll {
            continue;
        }
        let has_lead_spacer = node
            .children
            .first()
            .is_some_and(|child| matches!(flat[*child].path.segments().last(), Some(Segment::Place(0))));
        if !has_lead_spacer {
            continue;
        }
        let scroll_content_min = axis.along(boxes[scroll_at].content.min);
        let item_children =
            node.children.iter().filter(|child| matches!(flat[**child].path.segments().last(), Some(Segment::Item(_))));
        let drift = item_children.zip(places.iter().copied()).find_map(|(child, place)| {
            let key = *flat[*child].path.segments().last()?;
            let old = prev.built.iter().find(|item| item.key == key && item.place == place)?;
            let now_start = axis.along(boxes[*child].rect.min) - scroll_content_min;
            Some(now_start - old.start_in_scroll)
        });
        if let Some(delta) = drift
            && delta.abs() > ANCHOR_DRIFT_EPSILON
            && !deltas.iter().any(|(s, _)| *s == scroll_at)
        {
            deltas.push((scroll_at, delta));
        }
    }

    for (scroll_at, delta) in deltas {
        let scroll_node = &flat[scroll_at];
        let widget = scroll_node.node.widget();
        let kept = table.bytes(scroll_node.path).map_or_else(|| widget.first_state(), <[u8]>::to_vec);
        let Stand::At(mut anchor) = widget.stand(&kept) else {
            continue;
        };
        anchor.into = (anchor.into + delta).max(0.0);
        let mut next = kept;
        widget.stand_at(&mut next, Stand::At(anchor));
        table.write(scroll_node.path, widget.state_kind(), next);
    }
}

/// Updates `sections` after layout and `Around::stand` complete, measuring every built item pitch into each windowed
/// section's Fenwick tree. Returns `true` if any section transitioned out of its cold probe and needs one follow-up
/// `Prepare` to emit spacers or build unscrolled items whole.
pub(in crate::screen) fn update_sections(
    flat: &[Flat<'_>],
    parents: &[usize],
    boxes: &[Boxed],
    culls: &ByPath<Rect2>,
    scale: f32,
    sections: &mut Sections,
) -> bool {
    let mut next_by_path: ByPath<Section> = ByPath::default();
    let mut needs_relayout = false;

    for (at, node) in flat.iter().enumerate() {
        let Arrange::Flex(axis) = node.node.widget().arrange() else {
            continue;
        };
        let Lines::Window { count, at: places } = node.node.lines() else {
            continue;
        };
        let style = node.node.style();
        let packs = matches!(style.justify_content, Distribute::Normal | Distribute::Start);
        let can_window = packs && !style.wrap && set_across_node(flat, parents, at, axis);
        let scroll_at = can_window.then(|| ancestor_scroll(at, axis, flat, parents)).flatten();

        let Some(scroll_at) = scroll_at else {
            if places.len() < *count as usize {
                needs_relayout = true;
            }
            next_by_path.insert(node.path.clone(), Section::Whole);
            continue;
        };

        let (window, relayout) = measure_section(
            (at, scroll_at, axis),
            (*count, places),
            (flat, boxes, culls, scale),
            sections.by_path.remove(node.path),
        );
        if relayout {
            needs_relayout = true;
        }
        next_by_path.insert(node.path.clone(), Section::Windowed(window));
    }

    sections.by_path = next_by_path;
    needs_relayout
}

/// Measures one spacer-windowed flex section at `at` inside its ancestor scroll `scroll_at`, carrying previous
/// measurements when the cross-axis width, scale, and item keys still match.
fn measure_section(
    (at, scroll_at, axis): (usize, usize, Axis),
    (count, places): (u32, &[u32]),
    (flat, boxes, culls, scale): (&[Flat<'_>], &[Boxed], &ByPath<Rect2>, f32),
    prev: Option<Section>,
) -> (SectionWindow, bool) {
    let node = &flat[at];
    let scroll_path = flat[scroll_at].path.clone();
    let scroll_content_min = axis.along(boxes[scroll_at].content.min);
    let offset_in_scroll = axis.along(boxes[at].content.min) - scroll_content_min;
    let across = axis.across(boxes[at].content.size());
    let gap_px = gap_pixels(node.node.style(), axis, axis.along(boxes[at].content.size()), scale);

    let item_children: Vec<usize> = node
        .children
        .iter()
        .copied()
        .filter(|child| matches!(flat[*child].path.segments().last(), Some(Segment::Item(_))))
        .collect();
    let built: Vec<BuiltItem> = item_children
        .iter()
        .copied()
        .zip(places.iter().copied())
        .map(|(child, place)| BuiltItem {
            place,
            key: flat[child].path.segments().last().copied().unwrap_or(Segment::Place(place)),
            start_in_scroll: axis.along(boxes[child].rect.min) - scroll_content_min,
        })
        .collect();

    let mut measures = Measures::new(across, scale);
    let had_prev_window = match prev {
        Some(Section::Windowed(mut prev_win)) => {
            let matched = built.iter().find_map(|now_item| {
                prev_win.built.iter().find(|old| old.key == now_item.key).map(|old| (*old, *now_item))
            });
            if matched.is_some() || prev_win.built.is_empty() || built.is_empty() {
                measures.carry(&mut prev_win.measures);
                if let Some((old, now_item)) = matched {
                    measures.shift(i64::from(now_item.place) - i64::from(old.place));
                }
            }
            true
        }
        Some(Section::Whole) | None => false,
    };
    measures.resize(count);
    for (child, place) in item_children.into_iter().zip(places.iter().copied()) {
        measures.set(place, axis.along(boxes[child].rect.size()) + gap_px);
    }

    let has_lead_spacer = node
        .children
        .first()
        .is_some_and(|child| matches!(flat[*child].path.segments().last(), Some(Segment::Place(0))));
    let pending_drift = if has_lead_spacer
        && let Some(first_built) = built.first()
        && first_built.place > 0
    {
        let drift = offset_in_scroll + measures.before(first_built.place) - first_built.start_in_scroll;
        if drift.abs() > ANCHOR_DRIFT_EPSILON {
            drift
        } else {
            0.0
        }
    } else {
        0.0
    };

    let has_spacer =
        node.children.iter().any(|child| matches!(flat[*child].path.segments().last(), Some(Segment::Place(0 | 1))));
    let needs_relayout = !had_prev_window && places.len() < count as usize && !has_spacer;
    let cull_window = culls.get(&scroll_path).filter(|rect| !rect.is_empty()).map(|rect| {
        let min = (axis.along(rect.min) - scroll_content_min).max(0.0);
        let max = (axis.along(rect.max) - scroll_content_min).max(min);
        (min, max)
    });

    (
        SectionWindow {
            scroll: scroll_path,
            offset_in_scroll,
            gap_pixels: gap_px,
            scale,
            measures,
            built,
            cull_window,
            pending_drift,
        },
        needs_relayout,
    )
}

#[cfg(test)]
mod tests {
    use super::super::super::input::tests::laid;
    use super::super::super::orders::Order;
    use super::super::super::tests::{mono, screen};
    use super::super::super::{Fresh, Screen};
    use super::COLD_PROBE;
    use crate::style::{Gap, Length, Space, Style};
    use crate::tree::{KeyPath, Node, Segment, Tree};
    use crate::widgets::{Button, Column, Scroll, Text};
    use aethereal_actor::Level;
    use aethereal_data::text;
    use aethereal_math::Vec2;
    use aethereal_render::text::{Face, Font};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Ev {
        Click(u32),
    }

    fn ready() -> Screen {
        let mut s = screen();
        s.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());
        s
    }

    fn section_column(
        screen: &Screen,
        list_path: &KeyPath,
        segment: Segment,
        style: Style,
        count: usize,
        height_of: impl Fn(u32) -> f32,
    ) -> Node {
        let mono_style = Style { font: Font::Mono, ..Style::default() };
        let mut rows = screen.rows(list_path, &Column, count, |at| u64::try_from(at).unwrap_or(u64::MAX).into());
        for at in rows.places() {
            let idx = u32::try_from(at).unwrap_or(u32::MAX);
            let row_style = Style { height: Length::Pixels(height_of(idx)), shrink: 0.0, ..Style::default() };
            let label = Node::new(Segment::Place(0), Text::new(text!("item {idx}")), mono_style.clone(), Vec::new());
            let row = Node::new(Segment::Item(idx.into()), Button::new(Ev::Click(idx)), row_style, vec![label]);
            rows.push(at, row);
        }
        let (lines, children) = rows.finish();
        Node::new(segment, Column, style, children).with_lines(lines)
    }

    fn item_count(node: &Node) -> usize {
        node.children().iter().filter(|child| matches!(child.segment(), Segment::Item(_))).count()
    }

    #[test]
    fn nested_column_section_windows_5000_items_with_headers_and_zero_wraps_warning() {
        // Catches nested `Column { items: }` inside a `Scroll` building all 5,000 items eagerly, logging a
        // Windowing::Wraps warning, rebuilding on within-margin scrolls, or landing at the wrong y offset after a
        // large jump.
        let scroll_path = KeyPath::of(&[Segment::Place(0)]);
        let list_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
        let list_style =
            Style { gap: Gap { rows: Space::Pixels(4.0), columns: Space::Pixels(0.0) }, ..Style::default() };
        let build = |s: &Screen| {
            let header = Node::new(
                Segment::Place(0),
                Column,
                Style { height: Length::Pixels(40.0), shrink: 0.0, ..Style::default() },
                Vec::new(),
            );
            let list = section_column(s, &list_path, Segment::Place(1), list_style.clone(), 5_000, |_| 20.0);
            let footer = Node::new(
                Segment::Place(2),
                Column,
                Style { height: Length::Pixels(40.0), shrink: 0.0, ..Style::default() },
                Vec::new(),
            );
            let scroll_style =
                Style { width: Length::Pixels(200.0), height: Length::Pixels(100.0), ..Style::default() };
            Tree::new(Node::new(Segment::Place(0), Scroll::down(), scroll_style, vec![header, list, footer]))
        };

        let mut s = ready();
        let t1 = build(&s);
        let built_cold = item_count(t1.find(&list_path).expect("list exists"));
        assert_eq!(built_cold, COLD_PROBE as usize, "cold frame must probe at most COLD_PROBE items, not 5,000");
        let (_, orders1) = laid(&mut s, t1, &[]);
        assert!(
            !orders1.iter().any(|o| matches!(o, Order::Log(Level::Warn, msg) if msg.contains("plain child"))),
            "spacer-windowed section must not emit Windowing::Wraps warning"
        );
        assert_eq!(s.fresh, Fresh::Stale, "cold probe requests one follow-up Prepare to emit tail spacer");

        // Frame 2: settles with tail spacer and trims built items to viewport + half-view margin.
        let t2 = build(&s);
        let list2 = t2.find(&list_path).expect("list exists");
        let built_settled = item_count(list2);
        assert!(
            built_settled < 20,
            "settled 100px viewport should build < 20 items out of 5,000, built {built_settled}"
        );
        assert!(
            list2.children().last().is_some_and(|c| c.segment() == Segment::Place(1)),
            "settled list should emit trailing spacer"
        );
        let _ = laid(&mut s, t2, &[]);
        assert_eq!(s.fresh, Fresh::Current);
        let footer_path = KeyPath::of(&[Segment::Place(0), Segment::Place(2)]);
        let footer_y = s.laid(&footer_path).expect("footer laid").rect.min.y;
        let expected_footer_y = 40.0 + 4_999.0_f32.mul_add(4.0, 5_000.0 * 20.0);
        assert!((footer_y - expected_footer_y).abs() < 1.0, "footer y {footer_y} vs expected {expected_footer_y}");

        // Small 10px scroll inside the 50px half-view margin produces an identical Tree.
        let before = build(&s);
        let _ = s.wheel(&scroll_path, Vec2::new(0.0, 10.0));
        let after_small = build(&s);
        assert_eq!(before, after_small, "within-margin scroll must build the exact same section slice and spacers");

        // Large jump to y = 60,000px (around item 2,500) slices around item 2,500 on that very frame.
        let _ = s.wheel(&scroll_path, Vec2::new(0.0, 59_990.0));
        let t_mid = build(&s);
        let list_mid = t_mid.find(&list_path).expect("list exists");
        let built_mid = item_count(list_mid);
        assert!(built_mid < 25, "mid-list jump should build < 25 items out of 5,000, built {built_mid}");
        assert!(
            list_mid.children().first().is_some_and(|c| c.segment() == Segment::Place(0)),
            "mid-list jump should emit leading spacer"
        );
        assert!(
            list_mid.children().last().is_some_and(|c| c.segment() == Segment::Place(1)),
            "mid-list jump should emit trailing spacer"
        );
        let item_2500 = KeyPath::of(&[Segment::Place(0), Segment::Place(1), Segment::Item(2500_u32.into())]);
        assert!(t_mid.find(&item_2500).is_some(), "item 2500 must be built immediately on the jump frame");
        let _ = laid(&mut s, t_mid, &[]);
        let laid_2500 = s.laid(&item_2500).expect("item 2500 laid");
        // Content y = 40 + 2500 * 24 = 60,040; scroll offset = 60,000 => screen y = 40.0.
        assert!(
            (laid_2500.rect.min.y - 40.0).abs() < 1.0,
            "item 2500 should sit at screen y=40.0, got {}",
            laid_2500.rect.min.y
        );
    }

    #[test]
    fn two_sibling_sections_in_one_scroll_slice_independently_and_collapse_offscreen_to_one_spacer() {
        // Catches multi-section scrolls (like headers + two sibling lists in one Scroll) failing to collapse an
        // off-screen sibling section to a single whole spacer or miscomputing offsets across sections.
        let scroll_path = KeyPath::of(&[Segment::Place(0)]);
        let sec_a_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
        let sec_b_path = KeyPath::of(&[Segment::Place(0), Segment::Place(3)]);
        let build = |s: &Screen| {
            let hdr_a = Node::new(
                Segment::Place(0),
                Column,
                Style { height: Length::Pixels(30.0), shrink: 0.0, ..Style::default() },
                Vec::new(),
            );
            let sec_a = section_column(s, &sec_a_path, Segment::Place(1), Style::default(), 500, |_| 20.0);
            let hdr_b = Node::new(
                Segment::Place(2),
                Column,
                Style { height: Length::Pixels(30.0), shrink: 0.0, ..Style::default() },
                Vec::new(),
            );
            let sec_b = section_column(s, &sec_b_path, Segment::Place(3), Style::default(), 500, |_| 20.0);
            let scroll_style =
                Style { width: Length::Pixels(200.0), height: Length::Pixels(100.0), ..Style::default() };
            Tree::new(Node::new(Segment::Place(0), Scroll::down(), scroll_style, vec![hdr_a, sec_a, hdr_b, sec_b]))
        };

        let mut s = ready();
        {
            let tree = build(&s);
            let _ = laid(&mut s, tree, &[]);
        }
        let t2 = build(&s);
        assert!(item_count(t2.find(&sec_a_path).expect("sec A")) < 20);
        let b2 = t2.find(&sec_b_path).expect("sec B");
        assert_eq!(item_count(b2), 0, "off-screen section B must build 0 items");
        assert_eq!(b2.children().len(), 1, "off-screen section B must collapse to 1 whole spacer");
        let _ = laid(&mut s, t2, &[]);

        // Scroll to y = 10,010px: straddles hdr_b (at 10,030..10,060) between end of sec A and start of sec B.
        let _ = s.wheel(&scroll_path, Vec2::new(0.0, 10_010.0));
        let t_mid = build(&s);
        let a_mid = t_mid.find(&sec_a_path).expect("sec A");
        let b_mid = t_mid.find(&sec_b_path).expect("sec B");
        assert!(item_count(a_mid) > 0 && item_count(a_mid) < 20, "sec A builds only its tail slice");
        assert!(item_count(b_mid) > 0 && item_count(b_mid) < 20, "sec B builds only its head slice");
        let _ = laid(&mut s, t_mid, &[]);

        // Scroll deeper into sec B (y = 15,010px): sec A collapses to 0 items + 1 whole spacer.
        let _ = s.wheel(&scroll_path, Vec2::new(0.0, 5_000.0));
        let t_deep = build(&s);
        let a_deep = t_deep.find(&sec_a_path).expect("sec A");
        let b_deep = t_deep.find(&sec_b_path).expect("sec B");
        assert_eq!(item_count(a_deep), 0, "off-screen section A must collapse to 0 items");
        assert_eq!(a_deep.children().len(), 1, "off-screen section A must collapse to 1 whole spacer");
        assert!(item_count(b_deep) > 0 && item_count(b_deep) < 25, "sec B builds only its visible slice");
    }

    #[test]
    fn variable_height_refinement_compensates_ancestor_scroll_without_visual_jump() {
        // Catches tall items entering view and nudging the estimated mean height causing the leading spacer to grow
        // and visually jump the scroll viewport away from the anchored visible item.
        let scroll_path = KeyPath::of(&[Segment::Place(0)]);
        let list_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
        let height_of = |idx: u32| {
            if idx < 200 {
                20.0
            } else {
                60.0
            }
        };
        let build = |s: &Screen| {
            let list = section_column(s, &list_path, Segment::Place(0), Style::default(), 500, height_of);
            let scroll_style =
                Style { width: Length::Pixels(200.0), height: Length::Pixels(100.0), ..Style::default() };
            Tree::new(Node::new(Segment::Place(0), Scroll::down(), scroll_style, vec![list]))
        };

        let mut s = ready();
        {
            let tree = build(&s);
            let _ = laid(&mut s, tree, &[]);
        }
        {
            let tree = build(&s);
            let _ = laid(&mut s, tree, &[]);
        }

        // Jump to y = 5,000px (estimated item 250, which turns out to be 60px tall instead of 20px).
        let _ = s.wheel(&scroll_path, Vec2::new(0.0, 5_000.0));
        let t_jump = build(&s);
        let _ = laid(&mut s, t_jump, &[]);
        let anchor_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Item(250_u32.into())]);
        let y_before = s.laid(&anchor_path).expect("item 250 laid on jump frame").rect.min.y;

        // Next layout uses the newly measured 60px pitches (growing LeadSpacer), and compensate_anchors must keep
        // item 250 pinned to the same screen y.
        {
            let tree = build(&s);
            let _ = laid(&mut s, tree, &[]);
        }
        let y_after = s.laid(&anchor_path).expect("item 250 still laid after refinement").rect.min.y;
        assert!(
            (y_after - y_before).abs() < 1.0,
            "variable-height refinement jumped item 250 from screen y={y_before} to y={y_after}"
        );
    }

    #[test]
    fn unscrolled_column_over_cold_probe_transitions_to_whole_on_second_prepare() {
        // Catches an unscrolled Column with > COLD_PROBE items getting stuck at COLD_PROBE items instead of
        // transitioning to Section::Whole and building every item.
        let list_path = KeyPath::of(&[Segment::Place(0)]);
        let build =
            |s: &Screen| Tree::new(section_column(s, &list_path, Segment::Place(0), Style::default(), 100, |_| 10.0));

        let mut s = ready();
        let t1 = build(&s);
        assert_eq!(item_count(t1.find(&list_path).expect("list")), COLD_PROBE as usize);
        let _ = laid(&mut s, t1, &[]);
        assert_eq!(s.fresh, Fresh::Stale);

        let t2 = build(&s);
        let list2 = t2.find(&list_path).expect("list");
        assert_eq!(item_count(list2), 100, "unscrolled column must build all 100 items on second Prepare");
        assert_eq!(list2.children().len(), 100, "unscrolled column must emit zero spacers");
        let _ = laid(&mut s, t2, &[]);
        assert_eq!(s.fresh, Fresh::Current);
    }

    #[test]
    fn nested_section_keeps_offscreen_focused_item_alive() {
        // Catches scrolling far past a focused item in a nested Column section dropping that item from the Tree and
        // clearing its focus/state.
        let scroll_path = KeyPath::of(&[Segment::Place(0)]);
        let list_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
        let item_0 = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Item(0_u32.into())]);
        let build = |s: &Screen| {
            let list = section_column(s, &list_path, Segment::Place(0), Style::default(), 500, |_| 20.0);
            let scroll_style =
                Style { width: Length::Pixels(200.0), height: Length::Pixels(100.0), ..Style::default() };
            Tree::new(Node::new(Segment::Place(0), Scroll::down(), scroll_style, vec![list]))
        };

        let mut s = ready();
        {
            let tree = build(&s);
            let _ = laid(&mut s, tree, &[]);
        }
        {
            let tree = build(&s);
            let _ = laid(&mut s, tree, &[]);
        }
        s.focus(&item_0);
        {
            let tree = build(&s);
            let _ = laid(&mut s, tree, &[]);
        }

        let _ = s.wheel(&scroll_path, Vec2::new(0.0, 5_000.0));
        let t_scrolled = build(&s);
        let list = t_scrolled.find(&list_path).expect("list");
        assert!(t_scrolled.find(&item_0).is_some(), "focused item 0 must stay built while scrolled far away");
        assert!(item_count(list) < 25, "focused retention must not force building the whole 500-item list");
    }

    #[test]
    fn nested_flex_items_inside_windowed_keeps_end_scroll_never_collapse_to_blank_spacer() {
        use super::{Keeps, Lines, Section};
        use crate::tree::ItemKey;
        let build = || {
            let calls: Vec<Node> = (0_u32..8)
                .map(|idx| {
                    Node::new(
                        Segment::Item(ItemKey::new(u64::from(idx))),
                        Text::new(text!("call {idx}")),
                        Style { font: Font::Mono, height: Length::Pixels(22.0), ..Style::default() },
                        Vec::new(),
                    )
                })
                .collect();
            let tool_list = Node::new(
                Segment::Place(1),
                Column,
                Style {
                    width: Length::Share(1.0),
                    gap: Gap { columns: Space::Pixels(0.0), rows: Space::Pixels(2.0) },
                    ..Style::default()
                },
                calls,
            )
            .with_lines(Lines::Window { count: 8, at: (0..8).collect() });
            let msg = Node::new(
                Segment::Item(ItemKey::new(1)),
                Column,
                Style { width: Length::Share(1.0), ..Style::default() },
                vec![
                    Node::new(
                        Segment::Place(0),
                        Text::new(text!("Worked for 12s · 8 tool calls")),
                        Style { font: Font::Mono, height: Length::Pixels(24.0), ..Style::default() },
                        Vec::new(),
                    ),
                    tool_list,
                ],
            );
            let chat = Node::new(
                Segment::Place(0),
                Scroll { keeps: Keeps::End, ..Scroll::down() }.list(Lines::Window { count: 1, at: vec![0] }),
                Style { width: Length::Pixels(340.0), height: Length::Pixels(500.0), ..Style::default() },
                vec![msg],
            );
            Tree::new(chat)
        };

        let mut screen = ready();
        let _ = laid(&mut screen, build(), &[]);
        let _ = laid(&mut screen, build(), &[]);
        let tool_path = KeyPath::of(&[Segment::Place(0), Segment::Item(ItemKey::new(1)), Segment::Place(1)]);
        assert!(
            matches!(screen.unkept.sections.get(&tool_path), Some(Section::Whole)),
            "nested flex items inside a direct windowed Scroll must remain Section::Whole"
        );
    }
}
