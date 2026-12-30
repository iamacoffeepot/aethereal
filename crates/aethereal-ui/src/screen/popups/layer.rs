//! The top layer as a screen lists it: what it lists beneath the top layer, then each open popup's layer in tree order,
//! the markup's; a popup's own draws and hit listed over its anchor's; and where a popup's content is placed.

use super::super::animate::{AnimChannel, Animator};
use super::super::around::Around;
use super::super::layers::DrawKey;
use super::super::{ListedOut, Slot};
use super::exit::{POPUP_ENTER_MOTION, SCRIM_OPACITY_SLOT, enter_offset_pixels};
use super::intent::PopupCorridorGeometry;
use super::{Popper, Stands, Surface, conceal};
use crate::draw::layered;
use crate::layout::Boxed;
use crate::style::MotionPolicy;
use crate::table::Table;
use crate::tree::{Flat, KeyPath};
use crate::widget::{Axis, Laid, Opens, Piece, Quad, Sample, Side, anchor};
use aethereal_actor::Time;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;

/// Reserved [`DrawKey::layer`] index for a modal popup's full-viewport scrim quad.
const SCRIM_LAYER: u32 = u32::MAX;

/// What a screen lists of its widgets as a layout walks them: beneath its top layer, then the layer of each open popup,
/// in the order the walk opened them, which is tree order.
#[derive(Debug, Default)]
pub struct Layers {
    dismiss: Option<Rect2>,
    base: Vec<Slot>,
    tops: Vec<(usize, Vec<Slot>)>,
}

impl Layers {
    /// Opens the layer of the popup at `popup` in the list, over every layer opened before it.
    pub fn open(&mut self, popup: usize) {
        self.tops.push((popup, Vec::new()));
    }

    /// Registers a full-viewport pass-through press hit beneath all widgets so clicking transparent space outside the
    /// screen still dismisses open non-modal popups.
    pub fn dismiss_outside(&mut self, screen: Rect2) {
        self.dismiss = Some(screen);
    }

    /// Lists `slots`, of a widget that stands as `stands` says, after what was listed there before.
    pub fn list(&mut self, stands: Stands, slots: impl IntoIterator<Item = Slot>) {
        match stands {
            Stands::Base => self.base.extend(slots),
            Stands::Top { popup } => {
                if let Some((_, layer)) = self.tops.iter_mut().find(|(opened, _)| *opened == popup) {
                    layer.extend(slots);
                }
            }
            Stands::Hidden => {}
        }
    }

    /// Lists each of `pending` that waits for no widget at or past `at` in the list: what a popup lists over its anchor,
    /// once its anchor's are listed.
    pub fn settle(&mut self, pending: &mut Vec<Pending>, at: usize) {
        while let Some(last) = pending.last() {
            let due = last.until <= at;
            if !due {
                break;
            }
            let Some(Pending { stands, slots, .. }) = pending.pop() else {
                break;
            };
            self.list(stands, slots);
        }
    }

    /// Open popup layers currently queued above the base layer, paired with each popup's flat tree index.
    pub fn tops(&self) -> &[(usize, Vec<Slot>)] {
        &self.tops
    }

    /// Clears queued base and popup slots while retaining the base buffer's heap allocation.
    pub fn clear(&mut self) {
        self.dismiss = None;
        self.base.clear();
        self.tops.clear();
    }

    /// Shrinks retained slot storage toward `min_capacity`.
    pub fn shrink_to(&mut self, min_capacity: usize) {
        self.dismiss = None;
        self.base.clear();
        self.base.shrink_to(min_capacity);
        self.tops.clear();
        self.tops.shrink_to(16);
    }

    /// Writes everything listed into `order`, reusing both `self.base` and `order` capacities across frames.
    pub fn write_order_with_exiting(&mut self, exiting_slots: Vec<Slot>, order: &mut Vec<Slot>) {
        let extra = exiting_slots.len() + usize::from(self.dismiss.is_some());
        let top_total: usize = self.tops.iter().map(|(_, layer)| layer.len()).sum();
        order.clear();
        order.reserve(self.base.len() + extra + top_total);
        if let Some(rect) = self.dismiss.take() {
            order.push(Slot::Dismiss { rect });
        }
        order.append(&mut self.base);
        order.extend(exiting_slots);
        for (_, mut layer) in self.tops.drain(..) {
            order.append(&mut layer);
        }
    }
}

/// What a popup lists over its anchor: its own draws and hit, listed where it stands once the walk reaches `until`, the
/// first place past its anchor's descendants.
#[derive(Debug)]
pub struct Pending {
    pub until: usize,
    pub stands: Stands,
    pub slots: Vec<Slot>,
}

/// The first place in `flat`, a tree's nodes in tree order, past each node's descendants.
pub fn spans(flat: &[Flat<'_>]) -> Vec<usize> {
    let mut ends = Vec::with_capacity(flat.len());
    spans_into(flat, &mut ends);

    ends
}

/// Fills `ends` with the first place in `flat` past each node's descendants, reusing `ends`'s allocation.
pub fn spans_into(flat: &[Flat<'_>], ends: &mut Vec<usize>) {
    ends.clear();
    ends.extend(1..=flat.len());
    for (at, node) in flat.iter().enumerate().rev() {
        if let Some(last) = node.children.iter().map(|child| ends[*child]).max() {
            ends[at] = last;
        }
    }
}

/// Where content `extent` big is placed against an anchor at `anchor`, its top left: on `side` of the anchor, or on the
/// other side when it does not fit on that one and the other has more room; then shifted as little as it can to stay
/// within `bounds`, its start at the bounds' start when it is longer than they are. Content below or above the anchor
/// starts at the anchor's left edge, and content right or left of it at its top edge.
pub fn place(anchor: Rect2, extent: Vec2, side: Side, bounds: Rect2) -> Vec2 {
    if side == Side::Center {
        let desired = bounds.min + (bounds.size() - extent) * 0.5;
        let x = shifted(desired.x, extent.x, bounds.min.x, bounds.max.x);
        let y = shifted(desired.y, extent.y, bounds.min.y, bounds.max.y);

        return Vec2::new(x, y);
    }
    let (axis, across, forward) = match side {
        Side::Below => (Axis::Column, Axis::Row, true),
        Side::Above => (Axis::Column, Axis::Row, false),
        Side::Right => (Axis::Row, Axis::Column, true),
        Side::Left => (Axis::Row, Axis::Column, false),
        Side::Center => unreachable!(),
    };

    let length = axis.along(extent);
    let after = axis.along(bounds.max) - axis.along(anchor.max);
    let before = axis.along(anchor.min) - axis.along(bounds.min);
    let (ahead, behind) = if forward {
        (after, before)
    } else {
        (before, after)
    };
    let fits = length <= ahead;
    let roomier = behind > ahead;
    let flips = !fits && roomier;
    let onward = forward != flips;
    let start = if onward {
        axis.along(anchor.max)
    } else {
        axis.along(anchor.min) - length
    };
    let main = shifted(start, length, axis.along(bounds.min), axis.along(bounds.max));
    let cross =
        shifted(across.along(anchor.min), across.along(extent), across.along(bounds.min), across.along(bounds.max));

    axis.vector(main) + across.vector(cross)
}

/// The part of a popup laid at `laid` that the scrolls around it leave in view, which its content is placed against so
/// it never stands against a part they cut away: none when they cut it wholly out of view.
fn in_view(laid: &Laid) -> Option<Rect2> {
    let shown = laid.rect.intersection(laid.clip);
    if shown.is_empty() {
        return None;
    }

    Some(shown)
}

/// Opens the layer of `popper`, the open popup at `at` in `flat` laid at `laid`, in `layers`, behind a backdrop over
/// `screen` when it is modal; and hands each piece of its content on to `around`, slid from where it was laid out,
/// `boxes`, to where it is placed within `screen` against the part of the popup in view. While the scrolls around it
/// cut the popup wholly out of view its content stands hidden in `surfaces`, `ends` the first place past each node's
/// descendants, and nothing is opened.
#[allow(
    clippy::too_many_arguments,
    reason = "lift wires popup placement, modal scrim fade, and enter animation seeding"
)]
pub fn lift(
    (out, surfaces, around, animator): (&mut ListedOut, &mut [Surface], &mut Around, &mut Animator),
    (table, flat, boxes, ends): (&Table, &[Flat<'_>], &[Boxed], &[usize]),
    (at, popper, laid, anchor_at, screen, already_open, now): (
        usize,
        Popper<'_>,
        &Laid,
        Option<Vec2>,
        Rect2,
        bool,
        Time,
    ),
) -> bool {
    let node = &flat[at];
    let placed_against = if popper.side() == Side::Center {
        screen
    } else {
        let Some(shown) = in_view(laid) else {
            conceal((node, flat), ends, surfaces);
            return false;
        };
        anchor_at.map_or(shown, |point| Rect2 { min: point, max: point })
    };
    let policy = animator.policy();
    out.layers.open(at);
    if popper.modal() {
        let mut slots = Vec::new();
        if let Some(mut colour) = popper.scrim().filter(|colour| colour.alpha > 0.0) {
            if policy != MotionPolicy::Instant {
                if !already_open {
                    animator.seed_scalar(node.path.clone(), AnimChannel::Custom(SCRIM_OPACITY_SLOT), 0.0);
                }
                let scrim_opacity = animator
                    .sample_custom_at(node.path, at, SCRIM_OPACITY_SLOT, 1.0, POPUP_ENTER_MOTION, now)
                    .clamp(0.0, 1.0);
                colour.alpha *= scrim_opacity;
            }
            let scrim_key = DrawKey { path: node.path.clone(), layer: SCRIM_LAYER };
            let scrim_quad = Quad {
                rect: screen,
                clip: screen,
                colour,
                border_width: 0.0,
                border_colour: colour,
                radius: 0.0,
                sample: Sample::Solid,
            };
            let mut pieces = vec![Piece::Quad(scrim_quad)];
            for content in layered(&mut pieces) {
                out.drawn.push((scrim_key.clone(), content));
                out.active_draws.push(scrim_key.clone());
                slots.push(Slot::Draw(scrim_key.clone()));
            }
        }
        slots.push(Slot::Backdrop { path: node.path.clone(), rect: screen });
        out.layers.list(Stands::Top { popup: at }, slots);
    } else if matches!(popper.layer.opens, Opens::Pressed { .. } | Opens::Secondary { .. } | Opens::Hovered { .. }) {
        out.layers.dismiss_outside(screen);
    }
    let mut content_bounds: Option<Rect2> = None;
    for child in node.children.iter().filter(|child| !popper.is_anchor(node.path, flat[**child].path)) {
        let child_laid = boxes[*child].rect;
        let placed = place(placed_against, child_laid.size(), popper.side(), screen);
        around.lift(*child, child_laid.min - placed, screen);
        if matches!(popper.layer.opens, Opens::Hovered { .. }) {
            let bounds =
                hittable_content_bounds(table, flat, surfaces, boxes, *child, ends[*child], placed, laid.scale);
            content_bounds = Some(content_bounds.map_or(bounds, |existing| union_rect(existing, bounds)));
        }
        if !already_open && policy != MotionPolicy::Instant {
            let child_path = flat[*child].path;
            animator.seed_scalar(child_path.clone(), AnimChannel::Opacity, 0.0);
            if policy == MotionPolicy::Full {
                let offset = enter_offset_pixels(placed_against, placed, child_laid.size(), popper.side());
                animator.seed_scalar(child_path.clone(), AnimChannel::TranslateX, offset.x);
                animator.seed_scalar(child_path.clone(), AnimChannel::TranslateY, offset.y);
            }
        }
    }
    if matches!(popper.layer.opens, Opens::Hovered { .. }) {
        record_hover_corridor(out, at, node.path, placed_against, content_bounds, popper.side(), laid.scale, screen);
    }

    true
}

/// Records corridor geometry for an open hover popup and emits a pass-through `Slot::HoverBridge` when a positive gap
/// separates its anchor from its hittable content.
#[allow(clippy::too_many_arguments, reason = "corridor recording consumes the lifted anchor and content geometry")]
fn record_hover_corridor(
    out: &mut ListedOut,
    at: usize,
    popup_path: &KeyPath,
    placed_against: Rect2,
    content_bounds: Option<Rect2>,
    side: Side,
    scale: f32,
    screen: Rect2,
) {
    let Some(content_rect) = content_bounds else {
        return;
    };
    let Some(geometry) = PopupCorridorGeometry::resolve(placed_against, content_rect, side, scale) else {
        return;
    };
    if let Some(bridge_rect) = geometry.hit_bridge_rect(screen) {
        out.layers.list(Stands::Top { popup: at }, [Slot::HoverBridge { path: popup_path.clone(), rect: bridge_rect }]);
    }
    out.hover_corridors.push((popup_path.clone(), geometry));
}

/// Computes the screen-space bounding rectangle of hittable or filled descendants inside a lifted hover popup content
/// subtree, falling back to the content root's placed box when the subtree has no explicit fill or pointer hit.
#[allow(clippy::too_many_arguments, reason = "lifted content bounds reads flattened layout slices directly")]
fn hittable_content_bounds(
    table: &Table,
    flat: &[Flat<'_>],
    surfaces: &[Surface],
    boxes: &[Boxed],
    root: usize,
    end: usize,
    placed: Vec2,
    scale: f32,
) -> Rect2 {
    let root_box = boxes[root].rect;
    let shift = placed - root_box.min;
    let root_translate = flat[root].node.style().translate * scale;
    let mut bounds: Option<Rect2> = None;

    for index in root..end {
        if surfaces[index].stands == Stands::Hidden {
            continue;
        }
        let node = &flat[index];
        let style = node.node.style();
        let state = table.bytes_at(index, node.path).unwrap_or_default();
        let fills = style.background.alpha > 0.0 || style.has_border() || style.has_hover_style();
        let hits = node.node.widget().pointer(state) != Pointer::Ignores;
        if !fills && !hits {
            continue;
        }
        let own_translate = if index == root {
            Vec2::ZERO
        } else {
            style.translate * scale
        };
        let total_shift = shift + root_translate + own_translate;
        let rect = Rect2 { min: boxes[index].rect.min + total_shift, max: boxes[index].rect.max + total_shift };
        if rect.is_empty() {
            continue;
        }
        bounds = Some(bounds.map_or(rect, |existing| union_rect(existing, rect)));
    }

    bounds.unwrap_or_else(|| Rect2::from_origin_size(placed + root_translate, root_box.size()))
}

/// Axis-aligned bounding union of two rectangles.
fn union_rect(lhs: Rect2, rhs: Rect2) -> Rect2 {
    Rect2 {
        min: Vec2::new(lhs.min.x.min(rhs.min.x), lhs.min.y.min(rhs.min.y)),
        max: Vec2::new(lhs.max.x.max(rhs.max.x), lhs.max.y.max(rhs.max.y)),
    }
}

/// The first place in `flat` past the anchor of the popup `node` at `at`, `ends` the first place past each node's
/// descendants: where what the popup lists over its anchor is listed. Past the popup itself when it has no anchor.
pub fn past_anchor(node: &Flat<'_>, flat: &[Flat<'_>], ends: &[usize], at: usize) -> usize {
    if !node.node.widget().anchored() {
        return at + 1;
    }
    let first = anchor(node.path);
    let held = node.children.iter().find(|child| *flat[**child].path == first);

    held.map_or(at + 1, |held| ends[*held])
}

/// `start`, of something `length` long, moved as little as it can to lie within `low` to `high`: to `low` when it is
/// longer than they are apart.
fn shifted(start: f32, length: f32, low: f32, high: f32) -> f32 {
    start.min(high - length).max(low)
}
