//! The top layer as a screen lists it: what it lists beneath the top layer, then each open popup's layer in tree order,
//! the markup's; a popup's own draws and hit listed over its anchor's; and where a popup's content is placed.

use super::super::animate::{AnimChannel, Animator};
use super::super::around::Around;
use super::super::layers::DrawKey;
use super::super::{ListedOut, Slot};
use super::exit::{POPUP_ENTER_MOTION, SCRIM_OPACITY_SLOT, enter_offset_pixels};
use super::{Popper, Stands, Surface, conceal};
use crate::draw::layered;
use crate::layout::Boxed;
use crate::style::MotionPolicy;
use crate::tree::Flat;
use crate::widget::{Axis, Laid, Opens, Piece, Quad, Sample, Side, anchor};
use aethereal_actor::Time;
use aethereal_math::{Rect2, Vec2};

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

    /// Everything listed, with any pass-through outside-dismiss hit at the bottom, then beneath the top layer, then
    /// any ephemeral visual-only exiting popup snapshots, then each live open popup's layer in turn.
    pub fn order_with_exiting(self, exiting_slots: Vec<Slot>) -> Vec<Slot> {
        let mut order = Vec::with_capacity(self.base.len() + exiting_slots.len() + usize::from(self.dismiss.is_some()));
        if let Some(rect) = self.dismiss {
            order.push(Slot::Dismiss { rect });
        }
        order.extend(self.base);
        order.extend(exiting_slots);
        for (_, layer) in self.tops {
            order.extend(layer);
        }

        order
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
    let mut ends: Vec<usize> = (1..=flat.len()).collect();
    for (at, node) in flat.iter().enumerate().rev() {
        if let Some(last) = node.children.iter().map(|child| ends[*child]).max() {
            ends[at] = last;
        }
    }

    ends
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
    (flat, boxes, ends): (&[Flat<'_>], &[Boxed], &[usize]),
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
    let first = anchor(node.path);
    for child in node.children.iter().filter(|child| *flat[**child].path != first) {
        let laid = boxes[*child].rect;
        let placed = place(placed_against, laid.size(), popper.side(), screen);
        around.lift(*child, laid.min - placed, screen);
        if !already_open && policy != MotionPolicy::Instant {
            let child_path = flat[*child].path;
            animator.seed_scalar(child_path.clone(), AnimChannel::Opacity, 0.0);
            if policy == MotionPolicy::Full {
                let offset = enter_offset_pixels(placed_against, placed, laid.size(), popper.side());
                animator.seed_scalar(child_path.clone(), AnimChannel::TranslateX, offset.x);
                animator.seed_scalar(child_path.clone(), AnimChannel::TranslateY, offset.y);
            }
        }
    }

    true
}

/// The first place in `flat` past the anchor of the popup `node` at `at`, `ends` the first place past each node's
/// descendants: where what the popup lists over its anchor is listed. Past the popup itself when it has no anchor.
pub fn past_anchor(node: &Flat<'_>, flat: &[Flat<'_>], ends: &[usize], at: usize) -> usize {
    let first = anchor(node.path);
    let held = node.children.iter().find(|child| *flat[**child].path == first);

    held.map_or(at + 1, |held| ends[*held])
}

/// `start`, of something `length` long, moved as little as it can to lie within `low` to `high`: to `low` when it is
/// longer than they are apart.
fn shifted(start: f32, length: f32, low: f32, high: f32) -> f32 {
    start.min(high - length).max(low)
}
