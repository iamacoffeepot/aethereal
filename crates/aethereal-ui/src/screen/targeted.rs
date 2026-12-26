//! Targeted `O(dirty)` animation-only repaint fast path for [`Screen`] (ADR-0074).
//!
//! When an animation ticks on an otherwise unchanged screen (`same && !stale && animated`), all layout boxes, scroll
//! offsets, focus/hover/selection standings, key declarations, and draw-list structure remain identical. Instead of
//! walking all `N` nodes in `Screen::lay_out`, this module redraws only the nodes in `Animator::dirty_indices()` (plus
//! the subtrees of any dirty container whose cascaded `opacity` or `scale` changed) and settles their GPU layers in
//! place.
//!
//! Validation runs in a two-phase commit before mutating `Screen::layers` or emitting `Orders`; any structural or
//! binding change (such as `translate` requiring `Entry::Shift`, a popup or child slot, a culled/unlisted node, or a
//! `DrawKey` count/binding mismatch) bails out cleanly to full `Screen::lay_out`.

use super::animate::{Animator, NodeTargets};
use super::listings::{ListingSnapshot, Listings, Visual};
use super::orders::Orders;
use super::popups::popper;
use super::{Fresh, Last, Outcome, Screen, Sent, draw_box_surface, effective_transition, resolve_node_targets};
use crate::child::calling;
use crate::draw::{Content, layered_with_opacity};
use crate::fonts::{Asker, Measuring};
use crate::style::Style;
use crate::tree::{KeyPath, Node, Shape, Tree};
use crate::widget::{Draws, Hovered, Piece, VisualTransform};
use aethereal_actor::Time;
use aethereal_math::Vec2;

/// Validated redraw result for one node, ready to commit into `Listings` and `Screen::layers`.
struct NodeRepaint {
    at: usize,
    visual: Visual,
    parent_opacity: f32,
    parent_transform: VisualTransform,
    layers: Vec<(usize, Content)>,
}

/// Shared read-only and scratch references threaded through the targeted redraw pass.
struct TargetedPass<'a, 'm> {
    tree: &'a Tree,
    shape: &'a Shape,
    listings: &'a Listings,
    layers: &'a [super::layers::Layer],
    measuring: &'m mut Measuring<'a>,
    pieces: &'m mut Vec<Piece>,
    animator: &'m mut Animator,
    now: Time,
}

/// Attempts to repaint only the nodes whose animations stepped (or settled) at `now`, skipping full `lay_out`.
///
/// Returns `Some(Outcome::Laid)` if every dirty node was updated in place without changing draw-list structure, or
/// `None` when a fallback to full `Screen::lay_out` is required.
pub fn try_repaint(screen: &mut Screen, orders: &mut Orders, now: Time) -> Option<Outcome> {
    let ready = screen.fresh == Fresh::Current
        && screen.program.made().is_some()
        && screen.in_making == 0
        && screen.sent == Sent::Current;
    if !ready {
        return None;
    }
    let scale = screen.scale();
    let worked = &mut *screen.unkept;
    if worked.popup_exits.has_active() {
        return None;
    }
    let Last::Built(tree) = &worked.last else {
        return None;
    };
    let shape = &worked.shape;
    let fonts = &mut worked.fonts;
    let texts = &mut worked.texts;
    let listings = &mut worked.listings;
    let pieces = &mut worked.pieces;
    let animator = &mut worked.animator;
    let targeted_repaints = &mut worked.targeted_repaints;
    let aligned = listings.matches_shape(shape) && animator.shape_generation() == shape.generation();
    if !aligned {
        return None;
    }
    let dirty_indices: Vec<usize> = animator.dirty_indices()?.to_vec();
    let mut measuring = fonts.measuring_with_marks(texts, &screen.marks, scale);
    pieces.clear();

    let mut pass = TargetedPass {
        tree,
        shape,
        listings,
        layers: &screen.layers,
        measuring: &mut measuring,
        pieces,
        animator,
        now,
    };
    let mut repaints: Vec<NodeRepaint> = Vec::with_capacity(dirty_indices.len());
    let mut covered_until = 0_usize;
    let mut eligible = true;
    for root_at in dirty_indices {
        if root_at < covered_until {
            continue;
        }
        let Some(next_covered) = pass.collect_dirty_root(root_at, &mut repaints) else {
            eligible = false;
            break;
        };
        covered_until = covered_until.max(next_covered);
    }
    pass.pieces.clear();
    let waited = pass.measuring.waited();
    if !eligible || waited {
        return None;
    }

    for repaint in repaints {
        listings.update_visual(repaint.at, repaint.visual, repaint.parent_opacity, repaint.parent_transform);
        for (layer_index, content) in repaint.layers {
            screen.layers[layer_index].update_in_place(content, orders);
        }
    }
    *targeted_repaints += 1;
    animator.finish_frame();
    screen.record_text_orders(orders);

    Some(Outcome::Laid)
}

impl<'a> TargetedPass<'a, '_> {
    /// Collects validated redraw updates for dirty node `root_at` (and its subtree if `opacity` or `scale` cascaded),
    /// returning the next flat index past the repainted span, or `None` to trigger full-layout fallback.
    fn collect_dirty_root(&mut self, root_at: usize, repaints: &mut Vec<NodeRepaint>) -> Option<usize> {
        let path = self.shape.path(root_at)?;
        let node = self.tree.find(path)?;
        let snapshot = self.listings.snapshot(root_at)?;
        let parent_opacity = snapshot.parent_opacity;
        let parent_transform = snapshot.parent_transform;
        let (repaint, cascades) = self.redraw_node(root_at, path, node, snapshot, parent_opacity, parent_transform)?;
        let effective_opacity = repaint.visual.opacity;
        let effective_transform = repaint.visual.transform;
        repaints.push(repaint);

        if !cascades {
            return Some(root_at + 1);
        }
        self.collect_subtree(root_at, node, effective_opacity, effective_transform, repaints)?;

        Some(self.shape.subtree_end(root_at))
    }

    /// Recursively collects validated redraw updates for all descendants of `node` at `at` after an ancestor's
    /// cascaded `opacity` or `scale` changed.
    fn collect_subtree(
        &mut self,
        at: usize,
        node: &Node,
        parent_opacity: f32,
        parent_transform: VisualTransform,
        repaints: &mut Vec<NodeRepaint>,
    ) -> Option<()> {
        let child_indices = self.shape.children(at);
        let child_nodes = node.children();
        if child_indices.len() != child_nodes.len() {
            return None;
        }
        for (child_node, &child_at) in child_nodes.iter().zip(child_indices) {
            let child_path = self.shape.path(child_at)?;
            let same_segment = child_path.segments().last().copied() == Some(child_node.segment());
            if !same_segment {
                return None;
            }
            let snapshot = self.listings.snapshot(child_at)?;
            let (repaint, _) =
                self.redraw_node(child_at, child_path, child_node, snapshot, parent_opacity, parent_transform)?;
            let next_opacity = repaint.visual.opacity;
            let next_transform = repaint.visual.transform;
            repaints.push(repaint);
            if !child_node.children().is_empty() {
                self.collect_subtree(child_at, child_node, next_opacity, next_transform, repaints)?;
            }
        }

        Some(())
    }

    /// Redraws a single eligible node and validates that its emitted layers can update existing `Screen::layers` in
    /// place without altering draw-list structure.
    fn redraw_node(
        &mut self,
        at: usize,
        path: &'a KeyPath,
        node: &Node,
        snapshot: ListingSnapshot<'_>,
        parent_opacity: f32,
        parent_transform: VisualTransform,
    ) -> Option<(NodeRepaint, bool)> {
        let widget = node.widget();
        let unsupported = calling(widget).is_some() || popper(widget).is_some() || snapshot.has_later;
        if unsupported {
            return None;
        }
        let style = node.style();
        let disabled = widget.disabled();
        let standing = snapshot.standing;
        let laid = snapshot.laid;
        let targets: NodeTargets = resolve_node_targets(style, standing, disabled);
        let motion = effective_transition(style, standing.elevated);
        let sampled = self.animator.sample_node(path, at, targets, motion, self.now);

        let translate_px = Vec2::new(sampled.translate_x, sampled.translate_y) * laid.scale;
        let translates = translate_px.x.abs() > 1e-4 || translate_px.y.abs() > 1e-4;
        if translates || snapshot.has_translate_shift {
            return None;
        }

        let local_opacity = sampled.opacity.clamp(0.0, 1.0);
        let local_scale = sampled.scale.max(0.0);
        let opacity = (parent_opacity * local_opacity).clamp(0.0, 1.0);
        let local_transform = if (local_scale - 1.0).abs() > 1e-5 {
            let size = laid.rect.size();
            let origin =
                laid.rect.min + Vec2::new(size.x * style.transform_origin.x, size.y * style.transform_origin.y);
            VisualTransform::around(local_scale, origin)
        } else {
            VisualTransform::IDENTITY
        };
        let transform = parent_transform.compose(local_transform);
        let outer_clip = snapshot.visual.outer_clip;
        let visual = Visual {
            background: sampled.background,
            border_colour: sampled.border_colour,
            foreground: sampled.foreground,
            opacity,
            transform,
            outer_clip,
            custom_animating: sampled.custom_animating,
        };
        let cascades = opacity.to_bits() != snapshot.visual.opacity.to_bits()
            || transform.bits() != snapshot.visual.transform.bits();

        self.measuring.at(path, Asker::Drawing);
        self.pieces.clear();
        let active_press = !disabled && standing.pressed;
        let active_hover = !disabled && standing.hovered == Hovered::Yes;
        let mut surface_draws = Draws::new(self.pieces, self.measuring, standing.focused, standing.lit)
            .with_opacity(visual.opacity)
            .with_visual_transform(visual.transform.scale, visual.transform.offset, visual.outer_clip);
        draw_box_surface(style, &laid, (active_hover, active_press, standing.elevated), &visual, &mut surface_draws);

        let colour = visual.foreground;
        let tinted = (colour != style.colour).then(|| Style { colour, ..style.clone() });
        let drawn_style = tinted.as_ref().unwrap_or(style);
        let mut widget_draws = Draws::new(self.pieces, self.measuring, standing.focused, standing.lit)
            .selecting(standing.selected)
            .hovering(standing.hovered)
            .with_backdrop(standing.backdrop)
            .with_opacity(visual.opacity)
            .with_visual_transform(visual.transform.scale, visual.transform.offset, visual.outer_clip)
            .with_animator(self.animator, path, at, self.now);
        widget.draw(snapshot.state, drawn_style, &laid, &mut widget_draws);

        let contents = layered_with_opacity(self.pieces, visual.opacity);
        if contents.len() != snapshot.draw_count {
            return None;
        }
        let mut layer_updates = Vec::with_capacity(contents.len());
        for (layer_index, content) in contents.into_iter().enumerate() {
            let layer_number = u32::try_from(layer_index).ok()?;
            let found = self.layers.binary_search_by(|layer| {
                layer.key().path.cmp(path).then_with(|| layer.key().layer.cmp(&layer_number))
            });
            let Ok(slot_index) = found else {
                return None;
            };
            if !self.layers[slot_index].can_update_in_place(&content) {
                return None;
            }
            layer_updates.push((slot_index, content));
        }

        let repaint = NodeRepaint { at, visual, parent_opacity, parent_transform, layers: layer_updates };

        Some((repaint, cascades))
    }
}
