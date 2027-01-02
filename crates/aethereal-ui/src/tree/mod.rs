//! The tree a screen's view builds (ADR-0056): each node a widget with its settings, its resolved style, and its
//! children in layout and draw order, a later child over an earlier one. A view builds it whole in each `Prepare` that wants it,
//! and it is compared with the last by value, so nothing marks what changed.
//!
//! Each node is told apart from its siblings by its [`Segment`]: its place among its parent's children in the markup,
//! which stays the same while a sibling before it is hidden, so a widget keeps its key, and its state, whatever else
//! shows; or, for a child a widget's `items` repeats, the key of its item, so its state follows the item as the list
//! reorders and goes with it (ADR-0056: Lists and conditions are settings). A widget's identity is its [`KeyPath`], the
//! segments from the root to it.

mod compare;
mod element;
mod memo;
mod shape;
#[cfg(test)]
mod tests;

pub use compare::{Difference, Relaid};
pub use element::{
    Element, node_in_screen, node_in_screen_sourced, node_sourced, section_axis, styled_in_screen,
    styled_in_screen_sourced, styled_sourced, whole, windows,
};
pub use memo::{ByPath, Composite, Folding, Inputs, Look, Memos, same};
pub use shape::{Reshaped, Shape, Was};

use crate::drag::{DragSource, DropTarget};
use crate::input::{CarryTag, Erased, Raised};
use crate::style::Style;
use crate::widget::{Arrange, Built, Draws, Laid, Lines, Stateless, Widget, wrap_built};
use crate::widgets::Stack;
use aethereal_data::{Bare, Boundary, Decode, DecodeError, Encode, EncodeError, Plain, Reader, Schema, Str, Writer};
use core::borrow::Borrow;
use core::ops::Deref;
use core::sync::atomic::{AtomicUsize, Ordering};
use core::{fmt, mem};
use std::sync::Arc;

/// How deep a tree may be, the root at one: a view is written by hand, as markup, and stands far shallower.
pub const MOST_DEPTH: usize = 64;

/// One step of a key path: how a node is told apart from its siblings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
pub enum Segment {
    /// The node at its place among its parent's children in the markup, counted from zero: its place in the source,
    /// not among the siblings shown, so a sibling hidden before it moves no key.
    Place(u32),
    /// The node a widget's `items` built for the item of this key, wherever the item stands in its list.
    Item(ItemKey),
}

/// What tells one item of a list from the others, as `key item.id` names it: a field of the item, `Copy` and
/// compared by value, turned into the number its widget state is kept under. A type used as a key converts with
/// `From`, which the library gives every integer and a program writes for its own ids, and two items it tells apart
/// must convert to two keys: two items of one list with one key are one key to the library, and the later is left out
/// and logged, never merged with the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
pub struct ItemKey {
    key: u64,
}

impl ItemKey {
    /// The key numbered `key`.
    #[must_use]
    pub const fn new(key: u64) -> Self {
        Self { key }
    }
}

/// An unsigned integer is its own key.
macro_rules! unsigned_keys {
    ($($integer:ty),*) => {
        $(impl From<$integer> for ItemKey {
            fn from(key: $integer) -> Self {
                Self::new(u64::from(key))
            }
        })*
    };
}

unsigned_keys!(u8, u16, u32, u64);

/// A signed integer is keyed by its bits, so every value is a key of its own.
macro_rules! signed_keys {
    ($($integer:ty => $unsigned:ty),*) => {
        $(impl From<$integer> for ItemKey {
            fn from(key: $integer) -> Self {
                Self::new(u64::from(<$unsigned>::from_ne_bytes(key.to_ne_bytes())))
            }
        })*
    };
}

signed_keys!(i8 => u8, i16 => u16, i32 => u32, i64 => u64);

impl From<usize> for ItemKey {
    fn from(key: usize) -> Self {
        // A `usize` is at most 64 bits on every target this builds for.
        Self::new(u64::try_from(key).unwrap_or(u64::MAX))
    }
}

/// Where a widget stands in its screen's tree: the segments from the root to it, the root's first. It is the
/// widget's identity: its state is kept under it (ADR-0056: Widget state is kept by key), and so are its draws.
///
/// Its segments are shared by every copy of it, so a path is copied without copying them: a screen copies a widget's
/// path into everything it keeps of the widget, and that costs a count, not an allocation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Plain)]
pub struct KeyPath {
    segments: Shared,
}

/// A key path's segments, shared by its copies, and written as the sequence of them they are.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
struct Shared(Arc<[Segment]>);

impl Deref for Shared {
    type Target = [Segment];

    fn deref(&self) -> &[Segment] {
        &self.0
    }
}

impl Schema for Shared {
    const SHAPE: aethereal_data::Shape = <Vec<Segment> as Schema>::SHAPE;
}

impl Plain for Shared where Vec<Segment>: Encode<Bare> + Decode<Bare> {}

impl<B: Boundary> Encode<B> for Shared
where
    Vec<Segment>: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.to_vec().encode(out)
    }
}

impl<B: Boundary> Decode<B> for Shared
where
    Vec<Segment>: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Vec::<Segment>::decode(input).map(|segments| Self(segments.into()))
    }
}

impl KeyPath {
    /// Formats this key path as a compact slash-separated structural address (e.g. `0/2/#7/1`) using [`Str`].
    #[must_use]
    pub fn format_str(&self) -> Str {
        use core::fmt::Write as _;
        let mut out = String::new();
        for (idx, seg) in self.segments.iter().enumerate() {
            if idx > 0 {
                out.push('/');
            }
            match seg {
                Segment::Place(place) => {
                    let _ = write!(out, "{place}");
                }
                Segment::Item(item) => {
                    let _ = write!(out, "#{}", item.key);
                }
            }
        }
        Str::from_owned(out)
    }

    /// The path of `segments`, the root's first.
    #[must_use]
    pub fn of(segments: &[Segment]) -> Self {
        Self { segments: Shared(segments.into()) }
    }

    /// The path of a child of this one, told apart from its siblings by `segment`.
    #[must_use]
    pub fn child(&self, segment: Segment) -> Self {
        let segments: Arc<[Segment]> = self.segments.iter().copied().chain([segment]).collect();

        Self { segments: Shared(segments) }
    }

    /// Its segments, the root's first.
    #[must_use]
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    /// Whether `other` stands within the widget at this path, as one of its descendants.
    #[must_use]
    pub fn holds(&self, other: &Self) -> bool {
        let deeper = other.segments.len() > self.segments.len();

        deeper && other.segments.starts_with(&self.segments)
    }

    /// The paths of the widgets this one stands within, its parent's first and the root's last.
    pub fn ancestors(&self) -> impl Iterator<Item = Self> + '_ {
        (1..self.segments.len()).rev().map(|depth| Self::of(&self.segments[..depth]))
    }

    /// The key of the item of the list at `list` that this path stands at or within, if it is one of that list's items
    /// or within one.
    #[must_use]
    pub fn item_of(&self, list: &Self) -> Option<ItemKey> {
        let within = list.holds(self);
        if !within {
            return None;
        }
        match self.segments[list.segments.len()] {
            Segment::Item(key) => Some(key),
            Segment::Place(_) => None,
        }
    }
}

/// A path is its segments, so what is kept by path is found by a run of segments without making a path of them.
impl Borrow<[Segment]> for KeyPath {
    fn borrow(&self) -> &[Segment] {
        &self.segments.0
    }
}

/// One node of a tree: a widget, its style, and its children, told apart from its siblings by its segment; and what
/// its markup's `drag` and `drop` make of it, a widget dragged and one dropped on (ADR-0056: Drag and drop is one path).
/// Compile-time source location (`file!()`, `line!()`, and optional style symbol) attached to a [`Node`] by `view!`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    /// Source file path recorded by `file!()`.
    pub file: &'static str,
    /// 1-indexed line number recorded by `line!()`.
    pub line: u32,
    /// Optional style function name applied to this node in `view!`.
    pub style: Option<&'static str>,
}

pub struct Node {
    segment: Segment,
    widget: Box<dyn Built>,
    style: Style,
    children: Vec<Self>,
    source: Option<&'static SourceSpan>,
    extras: Extras,
    memo: Memo,
    stamps: Stamps,
}

/// What few nodes carry beside their widget, fixed when the view builds the node: a name, a drag, a drop, or a
/// windowed section's lines. They sit behind one box, so a node that carries none, nearly every node, is that much
/// smaller to move as the view builds it, and to drop.
#[derive(Debug)]
enum Extras {
    /// It carries none.
    Plain,
    /// It carries at least one.
    Carried(Box<Carried>),
}

/// What a node with extras carries.
#[derive(Debug)]
struct Carried {
    /// Optional author-declared markup name (`as Foo` in `view!`), used for universal draw-list inspection.
    name: Option<&'static str>,
    /// What a press and a move drag from it: none for a widget the markup gives no `drag`.
    drag: Option<DragSource>,
    /// What it takes dropped on it: none for a widget the markup gives no `drop`.
    drop: Option<DropTarget>,
    /// For a spacer-windowed flex section (`Column` / `Row` with `items:`), the total item count and the source
    /// index of each built `Segment::Item` child; [`Lines::Whole`] for all other nodes.
    lines: Lines,
}

impl Extras {
    /// What it carries, to be given one more extra: carried from now on, if it was plain.
    fn carried(&mut self) -> &mut Carried {
        match self {
            Self::Carried(carried) => carried,
            Self::Plain => {
                let carried = Carried { name: None, drag: None, drop: None, lines: Lines::Whole };
                *self = Self::Carried(Box::new(carried));
                self.carried()
            }
        }
    }

    fn name(&self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Carried(carried) => carried.name,
        }
    }

    fn drag(&self) -> Option<&DragSource> {
        match self {
            Self::Plain => None,
            Self::Carried(carried) => carried.drag.as_ref(),
        }
    }

    fn drop(&self) -> Option<&DropTarget> {
        match self {
            Self::Plain => None,
            Self::Carried(carried) => carried.drop.as_ref(),
        }
    }

    fn lines(&self) -> &Lines {
        match self {
            Self::Plain => &Lines::Whole,
            Self::Carried(carried) => &carried.lines,
        }
    }
}

/// The numbers of the builds of its screen's tree at which a node last laid out otherwise than the node before it at
/// its key path, and last drew otherwise, each the build it entered the tree at when it has not changed since: what a
/// screen kept of the node from a layout of an earlier build holds while these are no later than that build.
///
/// Beside them, the build at which it last laid out otherwise in what its parent reads of it other than what its widget
/// measures: its style, its children's keys, or its lines. While that holds and only its widget's measure changed, a
/// leaf that measures as it did for every space it was offered lays out as it did, and nothing that holds it does
/// otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamps {
    pub laid: u64,
    pub shaped: u64,
    pub drawn: u64,
}

impl Stamps {
    /// A node no merge has taken in: later than every build, so nothing kept of an earlier one holds for it.
    const UNMERGED: Self = Self { laid: u64::MAX, shaped: u64::MAX, drawn: u64::MAX };

    /// A node that changed at `build`, or entered the tree then.
    pub const fn at(build: u64) -> Self {
        Self { laid: build, shaped: build, drawn: build }
    }
}

/// Where a node stands with what its screen's view keeps of the composites marked `memo`.
#[derive(Debug)]
enum Memo {
    /// It is built at every view.
    Plain,
    /// It is the root of a composite marked `memo`, built at this view from these inputs.
    Built(Inputs),
    /// It is the root of a composite marked `memo`, its inputs kept by its screen.
    Root,
    /// It stands in place of a composite marked `memo` whose inputs stood: the last tree's node at its path is taken
    /// whole as the tree is merged.
    Kept,
}

impl Node {
    /// The widget `widget` at `segment` among its siblings, styled `style`, over `children` in layout and draw order.
    #[must_use]
    pub fn new<W: Widget>(segment: Segment, widget: W, style: Style, children: Vec<Self>) -> Self {
        let stamps = Stamps::UNMERGED;

        Self {
            segment,
            widget: Box::new(widget),
            style,
            children,
            source: None,
            extras: Extras::Plain,
            memo: Memo::Plain,
            stamps,
        }
    }

    /// It, styled `style` in place of its own: a composite's root styled where it is placed.
    #[must_use]
    pub(crate) fn restyled(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// The builds at which it last laid out otherwise and drew otherwise.
    pub(crate) const fn stamps(&self) -> Stamps {
        self.stamps
    }

    /// The marker of a composite at `segment` whose inputs stood: it draws nothing, and the last tree's node at its
    /// path takes its place as the tree is merged.
    fn kept(segment: Segment) -> Self {
        let mut kept = Self::new(segment, Stack, Style::default(), Vec::new());
        kept.memo = Memo::Kept;
        kept
    }

    /// Whether it is the marker of a kept composite.
    #[cfg(test)]
    pub(crate) const fn is_kept(&self) -> bool {
        matches!(self.memo, Memo::Kept)
    }

    /// It, the root of a composite marked `memo`, built from `inputs`.
    fn memoed(mut self, inputs: Inputs) -> Self {
        self.memo = Memo::Built(inputs);
        self
    }

    /// It, dragged as `source` says: what the markup's `drag`, and its `drop_accepted` and `drop_outside`, compile into.
    #[must_use]
    pub fn with_drag(mut self, source: DragSource) -> Self {
        self.extras.carried().drag = Some(source);
        self
    }

    /// It, taking drops as `target` says: what the markup's `drop` compiles into.
    #[must_use]
    pub fn with_drop(mut self, target: DropTarget) -> Self {
        self.extras.carried().drop = Some(target);
        self
    }

    /// What a press and a move drag from it, if it is a source.
    pub(crate) fn drag(&self) -> Option<&DragSource> {
        self.extras.drag()
    }

    /// What it takes dropped on it, if it is a target.
    pub(crate) fn drop_target(&self) -> Option<&DropTarget> {
        self.extras.drop()
    }

    /// Tags this node with its author-declared markup name (`as Name` in `view!`).
    /// Transforms this node's resolved [`Style`] in place without altering its [`Segment`] key or children.
    #[must_use]
    pub fn map_style(mut self, map: impl FnOnce(Style) -> Style) -> Self {
        self.style = map(self.style);
        self
    }

    #[must_use]
    pub fn with_name(mut self, name: &'static str) -> Self {
        self.extras.carried().name = Some(name);
        self
    }

    /// Its author-declared markup name (`as Name` in `view!`), when named.
    pub(crate) fn name(&self) -> Option<&'static str> {
        self.extras.name()
    }

    /// Attaches a static compile-time [`SourceSpan`] to this node with zero heap allocation.
    #[must_use]
    pub const fn with_source(mut self, source: &'static SourceSpan) -> Self {
        self.source = Some(source);
        self
    }

    /// Compile-time source location attached to this node by `view!`, when present.
    #[must_use]
    pub const fn source(&self) -> Option<&'static SourceSpan> {
        self.source
    }

    /// A temporary placeholder node marking a `widget!` composite's `children` slot while [`Self::relay_carrying`]
    /// walks only the composite's own template before caller `children` are spliced back in via [`Self::splice_slot`].
    #[doc(hidden)]
    #[must_use]
    pub fn slot_sentinel(token: usize) -> Self {
        Self::new(Segment::Place(0), SlotSentinel { token }, Style::default(), Vec::new())
    }

    /// Replaces the [`Self::slot_sentinel`] identified by `token` inside this template with caller-supplied `children`,
    /// never descending into `children` themselves.
    #[doc(hidden)]
    pub fn splice_slot(&mut self, token: usize, children: Vec<Self>) {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            let found = node.children.iter().position(|child| {
                child.widget.as_any().downcast_ref::<SlotSentinel>().is_some_and(|slot| slot.token == token)
            });
            if let Some(index) = found {
                if node.children.len() == 1 {
                    node.children = children;
                } else {
                    node.children.splice(index..=index, children);
                }
                return;
            }
            for child in &mut node.children {
                stack.push(child);
            }
        }
    }

    /// Appends caller-supplied `children` to this node's child list after [`Self::relay_carrying`] has run on a
    /// composite without an explicit `children` slot.
    #[doc(hidden)]
    pub fn append_children(&mut self, children: Vec<Self>) {
        self.children.extend(children);
    }

    /// Wraps this node's own widget in a `Relay` if and only if it carries [`CarryTag`] events, without touching its
    /// children. Used in O(1) for primitive widgets inside `widget!` composites with parameterized `raises`.
    #[doc(hidden)]
    #[must_use]
    pub fn relay_self<Out, E, V, F>(mut self, events: &E, values: &V, map: F) -> Self
    where
        Out: 'static,
        E: fmt::Debug + PartialEq + Clone + Send + 'static,
        V: fmt::Debug + PartialEq + Clone + Send + 'static,
        F: Fn(&E, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
    {
        if self.widget.carries_tag() {
            let inner = mem::replace(&mut self.widget, Box::new(Stack));
            self.widget = wrap_built::<Out, E, V, F>(inner, events.clone(), values.clone(), map);
        }

        self
    }

    /// Walks this composite's own template subtree (before caller `children` are spliced in) and wraps ONLY widgets
    /// whose [`Built::carries_tag`] is `true`.
    #[doc(hidden)]
    #[must_use]
    pub fn relay_carrying<Out, E, V, F>(mut self, events: &E, values: &V, map: F) -> Self
    where
        Out: 'static,
        E: fmt::Debug + PartialEq + Clone + Send + 'static,
        V: fmt::Debug + PartialEq + Clone + Send + 'static,
        F: Fn(&E, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
    {
        let mut stack = vec![&mut self];
        while let Some(node) = stack.pop() {
            if node.widget.carries_tag() {
                let inner = mem::replace(&mut node.widget, Box::new(Stack));
                node.widget = wrap_built::<Out, E, V, F>(inner, events.clone(), values.clone(), map);
            }
            for child in &mut node.children {
                stack.push(child);
            }
        }

        self
    }

    /// Counts total nodes in this subtree (including `self`).
    #[must_use]
    pub fn node_count(&self) -> usize {
        let mut count = 0;
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            count += 1;
            for child in &node.children {
                stack.push(child);
            }
        }

        count
    }

    /// Counts how many nodes in this subtree are wrapped in an event `Relay` adapter.
    #[must_use]
    pub fn relay_count(&self) -> usize {
        let mut count = 0;
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            if node.widget.is_relay() {
                count += 1;
            }
            for child in &node.children {
                stack.push(child);
            }
        }

        count
    }

    /// Tags this node with its flex section's windowed `lines` metadata (emitted by `view!` / `part!` for `Column`
    /// and `Row` with `items:`).
    #[must_use]
    pub fn with_lines(mut self, lines: Lines) -> Self {
        // A list that is not a windowed section is given its whole lines, which a plain node already answers.
        match (&mut self.extras, lines) {
            (Extras::Plain, Lines::Whole) => {}
            (extras, lines) => extras.carried().lines = lines,
        }

        self
    }

    /// Its flex section's windowed lines metadata, or [`Lines::Whole`] for non-section nodes.
    pub(crate) fn lines(&self) -> &Lines {
        self.extras.lines()
    }

    /// Its segment among its parent's children.
    pub(crate) const fn segment(&self) -> Segment {
        self.segment
    }

    /// Its children, in layout and draw order.
    pub(crate) fn children(&self) -> &[Self] {
        &self.children
    }

    /// The widget, as built.
    pub(crate) fn widget(&self) -> &dyn Built {
        &*self.widget
    }

    /// Its style, resolved from the style its markup names.
    pub(crate) const fn style(&self) -> &Style {
        &self.style
    }

    /// Its child told apart by `segment`, if it has one.
    fn child(&self, segment: Segment) -> Option<&Self> {
        self.children.iter().find(|child| child.segment == segment)
    }
}

/// Two nodes are one when they and everything within them are: walked in tree order with a stack of its own, so a
/// tree's depth costs no frames, and ended at the first pair that differs, so a tree that changed near its top is not
/// compared whole before it is merged.
impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((one, another)) = stack.pop() {
            if !one.same_alone(another) {
                return false;
            }
            stack.extend(one.children.iter().zip(&another.children).rev());
        }

        true
    }
}

impl Node {
    /// Whether it is `other` leaving aside what its children hold: its segment, the number of its children, and
    /// what it is itself, the cheapest first, ended at the first that differs.
    fn same_alone(&self, other: &Self) -> bool {
        self.segment == other.segment
            && self.children.len() == other.children.len()
            && self.lines() == other.lines()
            && self.drag() == other.drag()
            && self.drop_target() == other.drop_target()
            && self.widget.same(&*other.widget)
            && self.style == other.style
    }
}

impl fmt::Debug for Node {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Node")
            .field("segment", &self.segment)
            .field("widget", &self.widget)
            .field("style", &self.style)
            .field("children", &self.children)
            .field("drag", &self.drag())
            .field("drop", &self.drop_target())
            .finish_non_exhaustive()
    }
}

/// A screen's tree, from its root.
#[derive(Debug, PartialEq)]
pub struct Tree {
    root: Node,
}

impl Tree {
    /// The tree whose root is `root`.
    #[must_use]
    pub const fn new(root: Node) -> Self {
        Self { root }
    }

    /// The node at `path`, if the tree has one there: found a segment at a time, without a frame for each.
    pub(crate) fn find(&self, path: &KeyPath) -> Option<&Node> {
        let (first, rest) = path.segments.split_first()?;
        let rooted = *first == self.root.segment;
        if !rooted {
            return None;
        }

        rest.iter().try_fold(&self.root, |node, segment| node.child(*segment))
    }

    /// Counts how many nodes in this tree are wrapped in an event `Relay` adapter.
    #[must_use]
    pub fn relay_count(&self) -> usize {
        self.root.relay_count()
    }
}

static NEXT_SLOT_TOKEN: AtomicUsize = AtomicUsize::new(1);

/// Allocates a unique token identifying a `widget!` composite's `children` slot across nested `build_relayed` calls.
#[doc(hidden)]
#[must_use]
pub fn next_slot_token() -> usize {
    NEXT_SLOT_TOKEN.fetch_add(1, Ordering::Relaxed)
}

/// Internal sentinel placeholder kept only during `Element::build_relayed` and replaced before the tree is returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SlotSentinel {
    token: usize,
}

impl Widget for SlotSentinel {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}
}

/// A tree's nodes in tree order, and the items left out because a sibling before each had its key; where each node
/// stood in the last flattening, whether any stands otherwise, and the number of this flattening.
pub struct Flattened<'tree> {
    pub nodes: Vec<Flat<'tree>>,
    pub twice: Vec<KeyPath>,
    pub was: &'tree [Was],
    pub reshaped: Reshaped,
    pub generation: u64,
}

/// One node of a tree as it is laid out and drawn: its path, the node, its place among its parent's children as the
/// view built them, and the places of its children in the list.
pub struct Flat<'tree> {
    pub path: &'tree KeyPath,
    pub node: &'tree Node,
    pub born: usize,
    pub children: &'tree [usize],
}

/// Why a tree was not laid out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeRefused {
    /// A node stands deeper than [`MOST_DEPTH`].
    Deep { path: KeyPath },
    /// Two siblings stand at the place in the markup that ends `path`, so they would share a key.
    Twice { path: KeyPath },
}
