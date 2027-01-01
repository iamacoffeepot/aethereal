//! Laying a tree out (ADR-0056: Layout is Taffy): Taffy's flexbox and grid algorithms, run through its low-level
//! traits over the tree's nodes in tree order, never over Taffy's own tree. The root is the screen's size; every length
//! is the style's times the UI scale; and a leaf measures its content, a text with its font's metrics, as Taffy asks.
//!
//! A scroll is a flex container whose children are never shrunk, so they run past its box. When it built only a window
//! of a list's items, those it built are laid out one after another as any children are, and what it reaches is theirs:
//! no item it did not build is measured, counted, or guessed at. Where it slides them, and what it cuts them to, is the
//! screen's, which keeps where it stands among its items ([`Stand`](crate::Stand)).
//!
//! A popup lays out its anchor alone, as a `Stack` lays out its child. The content of each open popup is laid out after
//! the rest, each piece as its own root, out of flow in the screen's box: as wide and tall as it asks, within the
//! screen, from the screen's top left. Where it is placed against its anchor is the screen's, which knows where its
//! anchor stands once every scroll around it has slid it (ADR-0056: Popups draw in one top layer per screen).
//!
//! A screen keeps what each layout found for the next ([`Layouts`]): the last boxes, handed back while its tree lays out
//! as it did, and what Taffy keeps of each node, so a layout lays out again only the nodes whose layout changed and
//! those that hold them, as Taffy's own tree does when a node is marked dirty.

mod kept;
#[cfg(test)]
mod tests;

pub use kept::Layouts;

use crate::fonts::{Asker, Measuring};
use crate::style::{Edges, Length, Parent, flow};
use crate::tree::Flat;
use crate::widget::{Arrange, Axis, Offer, Offered, anchor};
use aethereal_math::{Rect2, Vec2};
use core::cell::OnceCell;
use core::slice::Iter;
use kept::Kept;
use taffy::{
    AvailableSpace, CacheTree, Dimension, Layout, LayoutContainingBlock, LayoutFlexboxContainer, LayoutGridContainer,
    LayoutInput, LayoutOutput, LayoutPartialTree, NodeId, Position, RunMode, Size, TraversePartialTree,
    compute_cached_layout, compute_flexbox_layout, compute_grid_layout, compute_leaf_layout, compute_oof_layout,
};

/// Where layout put one node, in its screen's pixels from the screen's top left, as though no scroll had slid it: its
/// border box; its content box, the border box less its border, its room, and its padding; and how far its children
/// reach from its content box's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Boxed {
    pub rect: Rect2,
    pub content: Rect2,
    pub extent: Vec2,
}

/// Where layout put one node within its parent: its border box's top left from its parent's, its size, and how far
/// its content box is inset from its border box's top left and from its bottom right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub local: Vec2,
    pub size: Vec2,
    pub inset_min: Vec2,
    pub inset_max: Vec2,
}

impl Placement {
    /// Where it was laid out as `layout` says.
    fn of(layout: &Layout) -> Self {
        let (inset_min, inset_max) = insets(layout);

        Self { local: Vec2::new(layout.location.x, layout.location.y), size: size_of(layout), inset_min, inset_max }
    }

    /// Its border box and its content box, its parent's border box's top left at `origin`: the same figures for the
    /// same placement and origin, whoever works them out.
    pub fn boxes(&self, origin: Vec2) -> (Rect2, Rect2) {
        let rect = Rect2::from_origin_size(origin + self.local, self.size);
        let inner_min = rect.min + self.inset_min;
        let inner_max = rect.max - self.inset_max;
        let content =
            Rect2 { min: inner_min, max: Vec2::new(inner_max.x.max(inner_min.x), inner_max.y.max(inner_min.y)) };

        (rect, content)
    }

    /// It, `place` pixels along `axis` from its parent's content box's start, placed so: where a scroll keeps a child
    /// it built in what it holds.
    #[must_use]
    pub fn along(self, axis: Axis, place: f32, parent: &Self) -> Self {
        let local = match axis {
            Axis::Row => Vec2::new(parent.inset_min.x + place, self.local.y),
            Axis::Column => Vec2::new(self.local.x, parent.inset_min.y + place),
        };

        Self { local, ..self }
    }
}

/// What a layout found: each node's boxes, and where it was placed within its parent, in tree order.
#[derive(Debug, Default, PartialEq)]
pub struct Laidout {
    pub boxes: Vec<Boxed>,
    pub placements: Vec<Placement>,
}

/// Writes into `out` where each of `flat`, laid out as `layouts` with its children laid out in its box `flowing` and
/// `tops` rooted on their own, stands, reusing `out` and `origins` allocations across passes.
fn boxed_into(
    flat: &[Flat<'_>],
    tops: &[usize],
    flowing: &[&[usize]],
    layouts: &[Layout],
    origins: &mut Vec<Vec2>,
    out: &mut Laidout,
) {
    out.placements.clear();
    out.placements.extend(layouts.iter().map(Placement::of));
    out.boxes.clear();
    out.boxes.reserve(flat.len());
    origins.clear();
    origins.resize(flat.len(), Vec2::ZERO);
    for (at, placement) in out.placements.iter().enumerate() {
        let rooted = tops.contains(&at);
        let origin = if rooted {
            Vec2::ZERO
        } else {
            origins[at]
        };
        let (rect, content) = placement.boxes(origin);
        for child in flat[at].children {
            origins[*child] = rect.min;
        }
        let mut extent = Vec2::ZERO;
        for child in flowing[at] {
            extent = extent.max(out.placements[*child].local + out.placements[*child].size - placement.inset_min);
        }
        out.boxes.push(Boxed { rect, content, extent });
    }
}

/// The places in `flat` of the children of `node` laid out in its box: a popup's anchor alone, and every other node's
/// children.
fn in_flow<'flat>(node: &Flat<'flat>, flat: &[Flat<'_>]) -> &'flat [usize] {
    match node.node.widget().arrange() {
        Arrange::Popup(_) => {
            if !node.node.widget().anchored() {
                return &[];
            }
            let anchor = anchor(node.path);
            let held = node.children.iter().position(|child| *flat[*child].path == anchor);
            held.map_or(&[], |at| &node.children[at..=at])
        }
        Arrange::Flex(_) | Arrange::Grid | Arrange::Stack | Arrange::Scroll(_) | Arrange::Leaf => node.children,
    }
}

/// A node's border box's size, as Taffy laid it out.
const fn size_of(layout: &Layout) -> Vec2 {
    Vec2::new(layout.size.width, layout.size.height)
}

/// How far a node's border box is inset to its content box from its top left, and from its bottom right.
fn insets(layout: &Layout) -> (Vec2, Vec2) {
    let Layout { border, padding, .. } = *layout;
    let min = Vec2::new(border.left + padding.left, border.top + padding.top);
    let max = Vec2::new(border.right + padding.right, border.bottom + padding.bottom);

    (min, max)
}

/// One node as Taffy lays it out: how it arranges its children, the node, the places of the children it lays out in its
/// box, what its style is converted to Taffy's with, its style as Taffy reads it, converted as Taffy first reads it,
/// and what Taffy keeps of it.
struct Laying<'flat> {
    arrange: Arrange,
    flat: &'flat Flat<'flat>,
    children: &'flat [usize],
    converting: Converting,
    style: OnceCell<taffy::Style>,
    kept: Kept,
}

/// What a node's style is converted to Taffy's with beside the style itself: how it arranges its children, how its
/// parent arranges it, the room it keeps, the UI scale, and where it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Converting {
    arrange: Arrange,
    parent: Parent,
    room: Edges<f32>,
    scale: f32,
    stands: Stands,
}

/// Where a node stands in the layout beside its style: the root, the screen's size; the root of an open popup's
/// content, out of flow; or within its parent's flow.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stands {
    Root(Vec2),
    Top,
    Flowing,
}

impl Laying<'_> {
    /// Its style as Taffy reads it, converted the first time it is read.
    fn style(&self) -> &taffy::Style {
        self.style.get_or_init(|| {
            let Converting { arrange, parent, room, scale, stands } = self.converting;
            let mut style = flow(self.flat.node.style(), arrange, parent, room, scale);
            match stands {
                Stands::Root(size) => {
                    style.size = Size { width: Dimension::length(size.x), height: Dimension::length(size.y) };
                }
                Stands::Top => style.position = Position::Absolute,
                Stands::Flowing => {}
            }
            style
        })
    }
}

/// A tree's nodes as Taffy walks them, by their places in tree order, with the fonts its leaves measure by.
struct Tree<'flat, 'measuring> {
    nodes: Vec<Laying<'flat>>,
    measuring: &'measuring mut Measuring<'flat>,
}

impl<'flat> Tree<'flat, '_> {
    /// The node Taffy names `id`.
    fn node(&self, id: NodeId) -> &Laying<'flat> {
        &self.nodes[usize::from(id)]
    }

    /// What Taffy keeps of the node it names `id`, to write.
    fn kept(&mut self, id: NodeId) -> &mut Kept {
        &mut self.nodes[usize::from(id)].kept
    }
}

/// The children of a node, as Taffy names them.
struct Children<'a>(Iter<'a, usize>);

impl Iterator for Children<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        self.0.next().map(|at| NodeId::from(*at))
    }
}

impl TraversePartialTree for Tree<'_, '_> {
    type ChildIter<'a>
        = Children<'a>
    where
        Self: 'a;

    fn child_ids(&self, parent: NodeId) -> Children<'_> {
        Children(self.node(parent).children.iter())
    }

    fn child_count(&self, parent: NodeId) -> usize {
        self.node(parent).children.len()
    }

    fn get_child_id(&self, parent: NodeId, index: usize) -> NodeId {
        NodeId::from(self.node(parent).children[index])
    }
}

impl LayoutPartialTree for Tree<'_, '_> {
    type CoreContainerStyle<'a>
        = &'a taffy::Style
    where
        Self: 'a;

    type CustomIdent = String;

    fn get_core_container_style(&self, node: NodeId) -> &taffy::Style {
        self.node(node).style()
    }

    fn set_unrounded_layout(&mut self, node: NodeId, layout: &Layout) {
        self.kept(node).layout = *layout;
    }

    fn compute_child_layout(&mut self, node: NodeId, inputs: LayoutInput) -> LayoutOutput {
        compute_cached_layout(self, node, inputs, |tree, node, inputs| {
            let arrange = tree.node(node).arrange;
            let mut output = match arrange {
                Arrange::Flex(_) => {
                    let bounded = bound_available(inputs, tree.node(node));
                    compute_flexbox_layout(tree, node, bounded)
                }
                Arrange::Scroll(_) => compute_flexbox_layout(tree, node, inputs),
                Arrange::Grid | Arrange::Stack | Arrange::Popup(_) => compute_grid_layout(tree, node, inputs),
                Arrange::Leaf => {
                    let Tree { nodes, measuring } = tree;
                    let laying = &mut nodes[usize::from(node)];
                    let (output, heard) = leaf(laying, measuring, inputs);
                    laying.kept.cache.heard(heard, laying.converting);
                    output
                }
            };
            let performs = inputs.run_mode == RunMode::PerformLayout;
            if performs {
                compute_oof_layout(tree, node, &mut output);
            }

            output
        })
    }
}

/// Clamps `inputs.available_space` to a flex container's own `max_width` and `max_height` (respecting `min_width` /
/// `min_height` precedence), so an auto-sized container with `max_width` wraps its children and sizes its height
/// against that bound instead of its wider parent.
fn bound_available(inputs: LayoutInput, laying: &Laying<'_>) -> LayoutInput {
    let style = laying.flat.node.style();
    let scale = laying.converting.scale;
    let available_space = Size {
        width: clamp_available(
            inputs.available_space.width,
            resolved_length(style.min_width, inputs.parent_size.width, scale),
            resolved_length(style.max_width, inputs.parent_size.width, scale),
        ),
        height: clamp_available(
            inputs.available_space.height,
            resolved_length(style.min_height, inputs.parent_size.height, scale),
            resolved_length(style.max_height, inputs.parent_size.height, scale),
        ),
    };

    LayoutInput { available_space, ..inputs }
}

fn resolved_length(length: Length, parent: Option<f32>, scale: f32) -> Option<f32> {
    match length {
        Length::Auto => None,
        Length::Pixels(pixels) => Some(pixels * scale),
        Length::Share(share) => parent.map(|parent| parent * share),
    }
}

fn clamp_available(available: AvailableSpace, min_bound: Option<f32>, max_bound: Option<f32>) -> AvailableSpace {
    let Some(max_bound) = max_bound else {
        return available;
    };
    let limit = min_bound.map_or(max_bound, |min_bound| max_bound.max(min_bound));
    match available {
        AvailableSpace::Definite(extent) => AvailableSpace::Definite(extent.min(limit)),
        AvailableSpace::MinContent | AvailableSpace::MaxContent => available,
    }
}

/// What a leaf heard while it laid out: nothing, as its style sized it, or what its widget measured within what offer.
/// Taffy measures a leaf at most once each time it lays it out.
#[derive(Debug, Clone, Copy)]
enum Heard {
    Nothing,
    Measured(Offer, Vec2),
}

/// What `laying`, a leaf, lays out as for `inputs`, its content measured with `measuring` as Taffy asks, and what it
/// heard as it measured.
fn leaf<'flat>(laying: &Laying<'flat>, measuring: &mut Measuring<'flat>, inputs: LayoutInput) -> (LayoutOutput, Heard) {
    let mut heard = Heard::Nothing;
    let measured = |known: Size<Option<f32>>, available: Size<AvailableSpace>| {
        let offer =
            Offer { width: offered(known.width, available.width), height: offered(known.height, available.height) };
        let content = remeasure(laying.flat, measuring, offer);
        heard = Heard::Measured(offer, content);

        Size { width: content.x, height: content.y }
    };
    let output = compute_leaf_layout(inputs, laying.style(), |_, _| 0.0, measured);

    (output, heard)
}

/// What the widget of `flat`, a leaf, measures within `offer`, with `measuring`.
fn remeasure<'flat>(flat: &'flat Flat<'flat>, measuring: &mut Measuring<'flat>, offer: Offer) -> Vec2 {
    measuring.at(flat.path, Asker::Layout);

    flat.node.widget().measure(flat.node.style(), measuring, offer)
}

/// The space offered along one axis: exactly its known size, or as Taffy offers it.
fn offered(known: Option<f32>, available: AvailableSpace) -> Offered {
    match (known, available) {
        (Some(exactly), _) => Offered::Exactly(exactly),
        (None, AvailableSpace::Definite(most)) => Offered::AtMost(most),
        (None, AvailableSpace::MinContent) => Offered::MinContent,
        (None, AvailableSpace::MaxContent) => Offered::MaxContent,
    }
}

impl LayoutContainingBlock for Tree<'_, '_> {
    type OofItemStyle<'a>
        = &'a taffy::Style
    where
        Self: 'a;

    fn get_oof_item_style(&self, node: NodeId) -> &taffy::Style {
        self.node(node).style()
    }

    fn clear_hoisted_children(&mut self, node: NodeId) {
        self.kept(node).hoisted.clear();
    }

    fn add_hoisted_children(&mut self, node: NodeId, hoisted: &[NodeId]) {
        self.kept(node).hoisted.extend_from_slice(hoisted);
    }
}

impl CacheTree for Tree<'_, '_> {
    fn cache_get(&mut self, node: NodeId, inputs: &LayoutInput) -> Option<LayoutOutput> {
        self.kept(node).cache.get(inputs)
    }

    fn cache_store(&mut self, node: NodeId, inputs: &LayoutInput, output: LayoutOutput) {
        self.kept(node).cache.store(inputs, output);
    }

    fn cache_clear(&mut self, node: NodeId) {
        self.kept(node).cache.clear();
    }
}

impl LayoutFlexboxContainer for Tree<'_, '_> {
    type FlexboxContainerStyle<'a>
        = &'a taffy::Style
    where
        Self: 'a;

    type FlexboxItemStyle<'a>
        = &'a taffy::Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node: NodeId) -> &taffy::Style {
        self.node(node).style()
    }

    fn get_flexbox_child_style(&self, child: NodeId) -> &taffy::Style {
        self.node(child).style()
    }
}

impl LayoutGridContainer for Tree<'_, '_> {
    type GridContainerStyle<'a>
        = &'a taffy::Style
    where
        Self: 'a;

    type GridItemStyle<'a>
        = &'a taffy::Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, node: NodeId) -> &taffy::Style {
        self.node(node).style()
    }

    fn get_grid_child_style(&self, child: NodeId) -> &taffy::Style {
        self.node(child).style()
    }
}
