//! What a screen keeps of its layouts from one to the next (ADR-0056: Layout is Taffy): the last boxes, handed back while its tree lays out as it did, and what Taffy keeps of each
//! node, so a layout lays out again only the nodes whose layout changed and those that hold them, as Taffy's own tree
//! does when a node is marked dirty.

#[cfg(test)]
mod tests;

use super::{Converting, Heard, Laidout, Laying, Stands, Tree, boxed_into, in_flow, remeasure};
use crate::fonts::{Asker, Measuring};
use crate::style::Parent;
use crate::tree::{Flattened, Reshaped, Stamps, Was};
use crate::widget::{Arrange, Offer};
use aethereal_math::Vec2;
use core::cell::OnceCell;
use core::mem;
use taffy::{AvailableSpace, Cache, Layout, LayoutInput, LayoutOutput, NodeId, Size, compute_root_layout};

/// What a screen keeps of its layouts from one to the next: what Taffy
/// kept of each node, in the tree order of the flattening it was laid out from, and the boxes of the last layout, with
/// whether they hold.
///
/// A layout whose tree lays out as the last one did, at the same size, scale, and open popups, is the last one: its
/// boxes are handed back, and Taffy does not run. Otherwise Taffy runs, and a node whose layout is kept, whose own
/// settings and whose children's laid out as they did, answers from what it kept, so only what changed and what holds
/// it is laid out again. What it kept follows the node to where it stands in the new flattening ([`Was`]), and holds
/// while the node has laid out as it did since the build that layout was of ([`Stamps`]), or, for a leaf that changed
/// only in what its widget measures, while it answers as it did everything Taffy asked it since; a node new to the tree, or
/// one whose cache is empty, is laid out again with all that holds it. Every node kept is let go at another UI scale,
/// which every length and measure reads, and after a layout that met a font whose metrics had not come. A node's style
/// is converted to Taffy's only as Taffy first reads it, so a node within one that answers from its cache is never
/// converted: Taffy's style holds a pointer, so it is not kept in a screen, which moves between threads.
/// Minimum retained capacity floor below which Taffy layout scratch buffers are never shrunk.
const LAYOUT_SHRINK_MIN_CAPACITY: usize = 256;

/// Shrink threshold factor for Taffy layout scratch buffers.
const LAYOUT_SHRINK_FACTOR: usize = 4;

/// Consecutive oversized Taffy passes required before shrinking scratch buffers.
const LAYOUT_SHRINK_HYSTERESIS_PASSES: u32 = 64;

/// Reusable scratch buffers for Taffy layout passes in [`Layouts`].
#[derive(Debug, Default)]
struct LayoutBuffers {
    prev_nodes: Vec<Kept>,
    parents: Vec<Parent>,
    anew: Vec<bool>,
    reached: Vec<bool>,
    reached_stack: Vec<usize>,
    layouts: Vec<Layout>,
    origins: Vec<Vec2>,
    oversized_passes: u32,
}

impl LayoutBuffers {
    /// Applies post-spike shrink hysteresis to Taffy scratch buffers before a pass over `node_count` nodes.
    fn prepare(&mut self, node_count: usize, laidout: &mut Laidout) {
        let capacity = self.layouts.capacity();
        let oversized =
            capacity > node_count.saturating_mul(LAYOUT_SHRINK_FACTOR) && capacity > LAYOUT_SHRINK_MIN_CAPACITY;
        if oversized {
            self.oversized_passes = self.oversized_passes.saturating_add(1);
            if self.oversized_passes >= LAYOUT_SHRINK_HYSTERESIS_PASSES {
                let target = node_count.max(LAYOUT_SHRINK_MIN_CAPACITY);
                self.prev_nodes.clear();
                self.prev_nodes.shrink_to(target);
                self.parents.clear();
                self.parents.shrink_to(target);
                self.anew.clear();
                self.anew.shrink_to(target);
                self.reached.clear();
                self.reached.shrink_to(target);
                self.reached_stack.clear();
                self.reached_stack.shrink_to(target);
                self.layouts.clear();
                self.layouts.shrink_to(target);
                self.origins.clear();
                self.origins.shrink_to(target);
                laidout.boxes.clear();
                laidout.boxes.shrink_to(target);
                laidout.placements.clear();
                laidout.placements.shrink_to(target);
                self.oversized_passes = 0;
            }
        } else {
            self.oversized_passes = 0;
        }
    }
}

#[derive(Debug, Default)]
pub struct Layouts {
    /// What Taffy kept of each node, in the tree order of the flattening numbered `generation`.
    nodes: Vec<Kept>,
    generation: u64,
    /// The UI scale the nodes kept were laid out at.
    scale: f32,
    /// The boxes the last layout gave.
    laidout: Laidout,
    holds: Holds,
    /// Cumulative number of Taffy layout passes executed (excludes cached `holds` fast-path hits).
    runs: u64,
    /// Reusable per-pass scratch buffers for Taffy layout computation.
    buffers: LayoutBuffers,
}

/// Whether the boxes a screen's last layout gave hold for the tree it lays out next.
#[derive(Debug, Default)]
enum Holds {
    /// They do not: nothing was laid out, or a font's metrics had not come.
    #[default]
    Not,
    /// They do while the tree lays out as it did, at what this says.
    At(LaidAt),
}

/// What a layout was laid out at beside its tree: the build of the tree, the screen's size and UI scale, and the places
/// of the open popups' content.
#[derive(Debug)]
struct LaidAt {
    built: u64,
    size: Vec2,
    scale: f32,
    tops: Vec<usize>,
}

impl LaidAt {
    /// Whether it holds for a tree that last laid out otherwise at the build `relaid`, standing as `reshaped` says, at
    /// `size`, `scale`, and `tops`.
    fn holds(&self, relaid: u64, reshaped: Reshaped, size: Vec2, scale: f32, tops: &[usize]) -> bool {
        let unchanged = relaid <= self.built;
        let standing = reshaped == Reshaped::Same;
        let sized = self.size == size;
        let scaled = self.scale.to_bits() == scale.to_bits();
        let topped = self.tops == tops;

        unchanged && standing && sized && scaled && topped
    }
}

/// What Taffy keeps of one node from one layout to the next: its place in tree order when it was kept, which Taffy
/// names it by; Taffy's cache of what it laid out, boxed, as it is far larger than the rest and what is kept of a node
/// moves with it each layout its tree's order changes; where its parent laid it; the boxes out of flow it holds, by
/// their places; and the build of the tree it was laid out in, none for a node not laid out.
#[derive(Debug)]
pub(super) struct Kept {
    at: usize,
    pub(super) cache: Cached,
    pub(super) layout: Layout,
    pub(super) hoisted: Vec<NodeId>,
    built: u64,
}

/// The most measures a leaf keeps beside Taffy's cache, which holds ten entries: past it, a leaf that changes is laid out
/// anew.
const MOST_MEASURES: usize = 16;

/// Taffy's cache of what it laid out of a node: nothing yet, or what it stored, boxed.
#[derive(Debug)]
pub(super) enum Cached {
    Empty,
    Held(Box<Held>),
}

/// What Taffy stored of a node, and for a leaf what its widget measured since it was last let go, so a leaf whose widget
/// changes can be asked again. Kept in the box, as only a node whose cache holds something can answer from it.
#[derive(Debug)]
pub struct Held {
    cache: Cache,
    measures: Measures,
}

/// What a leaf's widget measured within each offer since its cache was last let go. Taffy measures a leaf at most once
/// each time it lays it out, and what it lays out as follows from what it was asked, its style, and what it measured, so
/// every entry its cache holds was laid out from one of these. Nothing yet; what it measured, its style converted to
/// Taffy's with what this holds; or more than [`MOST_MEASURES`], or with its style converted otherwise, so not kept.
#[derive(Debug)]
enum Measures {
    Unmeasured,
    Kept(Converting, Vec<(Offer, Vec2)>),
    Spilled,
}

impl Measures {
    /// Keeps `content`, measured within `offer` by a leaf whose style was converted with `converting`.
    fn keep(&mut self, offer: Offer, content: Vec2, converting: Converting) {
        match self {
            Self::Unmeasured => *self = Self::Kept(converting, vec![(offer, content)]),
            Self::Kept(kept, measures) if *kept == converting && measures.len() < MOST_MEASURES => {
                measures.push((offer, content));
            }
            Self::Kept(..) | Self::Spilled => *self = Self::Spilled,
        }
    }
}

impl Cached {
    /// What Taffy stored for `inputs`, if it stored it.
    pub(super) fn get(&mut self, inputs: &LayoutInput) -> Option<LayoutOutput> {
        match self {
            Self::Empty => None,
            Self::Held(held) => held.cache.get(inputs),
        }
    }

    /// Stores `output` for `inputs`.
    pub(super) fn store(&mut self, inputs: &LayoutInput, output: LayoutOutput) {
        self.held().cache.store(inputs, output);
    }

    /// Keeps what a leaf whose style was converted with `converting` `heard` as it laid out.
    pub fn heard(&mut self, heard: Heard, converting: Converting) {
        if let Heard::Measured(offer, content) = heard {
            self.held().measures.keep(offer, content, converting);
        }
    }

    /// What it holds, held anew if it held nothing.
    fn held(&mut self) -> &mut Held {
        match self {
            Self::Held(held) => held,
            Self::Empty => {
                *self = Self::Held(Box::new(Held { cache: Cache::new(), measures: Measures::Unmeasured }));
                self.held()
            }
        }
    }

    /// Lets go of everything stored, keeping the room it was stored in.
    pub(super) fn clear(&mut self) {
        if let Self::Held(held) = self {
            let _ = held.cache.clear();
            held.measures = Measures::Unmeasured;
        }
    }

    /// Whether nothing is stored.
    fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Held(held) => held.cache.is_empty(),
        }
    }

    /// Whether a leaf, its style converted with `converting` as it was when it measured, measures with `measure` as it
    /// did within every offer since it was last let go: false when it measured nothing, or more than was kept.
    fn measures_alike(&self, converting: &Converting, mut measure: impl FnMut(Offer) -> Vec2) -> bool {
        let held = match self {
            Self::Held(held) => held,
            Self::Empty => return false,
        };
        match &held.measures {
            Measures::Kept(kept, measures) => {
                let converted = kept == converting;

                converted && measures.iter().all(|(offer, content)| measure(*offer) == *content)
            }
            Measures::Unmeasured | Measures::Spilled => false,
        }
    }
}

impl Kept {
    /// A node at `at`, laid out nowhere yet.
    fn new(at: usize) -> Self {
        Self { at, cache: Cached::Empty, layout: Layout::with_order(0), hoisted: Vec::new(), built: 0 }
    }

    /// It, at `at` in tree order: what it hoisted moves with it, as its subtree stands unchanged.
    fn moved(mut self, at: usize) -> Self {
        let moved = at != self.at;
        if moved {
            for hoisted in &mut self.hoisted {
                *hoisted = NodeId::from(usize::from(*hoisted) + at - self.at);
            }
            self.at = at;
        }

        self
    }
}

/// Whether what `laying` kept holds though its node, stamped `stamps`, laid out otherwise since: a leaf that changed
/// only in what its widget measures, its style converted as it was, which measures as it did within every offer Taffy
/// made it. Every answer it kept holds, and its parent reads nothing else of it, so nothing that holds it lays out
/// otherwise.
fn remeasured<'flat>(laying: &Laying<'flat>, stamps: Stamps, measuring: &mut Measuring<'flat>) -> bool {
    let kept = &laying.kept;
    let shaped = stamps.shaped <= kept.built;
    let bare = laying.flat.children.is_empty();
    let alone = shaped && bare;
    if !alone {
        return false;
    }

    match laying.arrange {
        Arrange::Leaf => {
            kept.cache.measures_alike(&laying.converting, |offer| remeasure(laying.flat, measuring, offer))
        }
        Arrange::Flex(_) | Arrange::Grid | Arrange::Stack | Arrange::Scroll(_) | Arrange::Popup(_) => false,
    }
}

impl Layouts {
    /// Cumulative number of Taffy layout passes executed by this screen.
    #[must_use]
    pub const fn runs(&self) -> u64 {
        self.runs
    }

    /// Lays `flattened`, a tree's nodes in tree order, of the build `built`, which last laid out otherwise at the build
    /// `relaid`, out in a screen `size` pixels across and down at `scale` pixels to the logical pixel, measuring text
    /// with `measuring`, and then each node at a place among `tops` as a root of its own, out of flow in the screen's
    /// box, the content of an open popup: each node's boxes, in the same order. A node within a
    /// popup's content whose root is not among `tops` is laid out nowhere.
    ///
    /// The last layout's boxes when the tree lays out as it did, at the same size, scale, and tops.
    #[allow(clippy::too_many_arguments)]
    pub fn lay_out<'flat>(
        &mut self,
        flattened: &'flat Flattened<'flat>,
        tops: &[usize],
        measuring: &mut Measuring<'flat>,
        (size, scale): (Vec2, f32),
        (built, relaid): (u64, u64),
    ) -> &Laidout {
        let holds = match &self.holds {
            Holds::At(at) => at.holds(relaid, flattened.reshaped, size, scale, tops),
            Holds::Not => false,
        };
        if holds {
            self.generation = flattened.generation;
            return &self.laidout;
        }
        self.laid(flattened, tops, measuring, size, scale, built);
        let waited = measuring.waited();
        self.holds = if waited {
            self.nodes.clear();
            Holds::Not
        } else {
            Holds::At(LaidAt { built, size, scale, tops: tops.to_vec() })
        };

        &self.laidout
    }

    /// Lays `flattened` out with Taffy, as [`Self::lay_out`] says, from what was kept of each node that lays out as it
    /// did, keeps what Taffy kept of each, and writes the boxes into `self.laidout`.
    fn laid<'flat>(
        &mut self,
        flattened: &'flat Flattened<'flat>,
        tops: &[usize],
        measuring: &mut Measuring<'flat>,
        size: Vec2,
        scale: f32,
        built: u64,
    ) {
        self.runs += 1;
        let flat = flattened.nodes.as_slice();
        let rescaled = self.scale.to_bits() != scale.to_bits();
        let following = self.generation + 1 == flattened.generation;
        self.buffers.prepare(flat.len(), &mut self.laidout);

        mem::swap(&mut self.nodes, &mut self.buffers.prev_nodes);
        self.nodes.clear();
        let was = &mut self.buffers.prev_nodes;
        if rescaled || !following {
            was.clear();
            self.scale = scale;
        }
        self.generation = flattened.generation;

        let parents = &mut self.buffers.parents;
        parents.clear();
        parents.resize(flat.len(), Parent::Other);
        for flat in flat {
            let parent = Parent::of(flat.node.widget().arrange());
            for child in flat.children {
                parents[*child] = parent;
            }
        }

        let flowing: Vec<&[usize]> = flat.iter().map(|node| in_flow(node, flat)).collect();
        let anew = &mut self.buffers.anew;
        anew.clear();
        anew.resize(flat.len(), false);
        let mut nodes: Vec<Laying<'_>> = Vec::with_capacity(flat.len());
        for (at, ((node, parent), children)) in flat.iter().zip(parents.iter().copied()).zip(&flowing).enumerate() {
            let widget = node.node.widget();
            let arrange = widget.arrange();
            measuring.at(node.path, Asker::Layout);
            let room = widget.room(node.node.style(), measuring);
            let stands = if at == 0 {
                Stands::Root(size)
            } else if tops.contains(&at) {
                Stands::Top
            } else {
                Stands::Flowing
            };
            let converting = Converting { arrange, parent, room, scale, stands };
            let kept = match flattened.was.get(at) {
                Some(Was::At(old)) if *old < was.len() => mem::replace(&mut was[*old], Kept::new(at)).moved(at),
                Some(Was::At(_) | Was::New) | None => Kept::new(at),
            };
            let mut laying = Laying { arrange, flat: node, children, converting, style: OnceCell::new(), kept };
            let stamps = node.node.stamps();
            let laid_alike = stamps.laid <= laying.kept.built;
            let holds = laid_alike || remeasured(&laying, stamps, measuring);
            if !holds {
                laying.kept.cache.clear();
            }
            anew[at] = laying.kept.cache.is_empty();
            nodes.push(laying);
        }
        was.clear();

        mark_reached(&flowing, tops, &mut self.buffers.reached, &mut self.buffers.reached_stack);
        for (at, reached) in self.buffers.reached.iter().enumerate().rev() {
            let holds = flowing[at].iter().any(|child| anew[*child]);
            let unreached = !*reached;
            let relaid = anew[at] || holds || unreached;
            if relaid {
                anew[at] = true;
                let laying = &mut nodes[at].kept;
                laying.cache.clear();
                laying.layout = Layout::with_order(0);
            }
        }

        let mut tree = Tree { nodes, measuring };
        let space = Size { width: AvailableSpace::Definite(size.x), height: AvailableSpace::Definite(size.y) };
        compute_root_layout(&mut tree, NodeId::from(0_usize), space);
        for top in tops {
            compute_root_layout(&mut tree, NodeId::from(*top), space);
        }

        let layouts = &mut self.buffers.layouts;
        layouts.clear();
        layouts.extend(tree.nodes.iter().map(|laying| laying.kept.layout));
        self.nodes.reserve(tree.nodes.len());
        self.nodes.extend(tree.nodes.into_iter().map(|laying| {
            let mut kept = laying.kept;
            kept.built = built;
            kept
        }));

        boxed_into(flat, tops, &flowing, layouts, &mut self.buffers.origins, &mut self.laidout);
    }
}

/// Marks in `reached` which nodes whose children laid out in their boxes are `flowing` are laid out: the root and each
/// of `tops`, and every node within one laid out in its box, reusing `reached` and `stack`.
fn mark_reached(flowing: &[&[usize]], tops: &[usize], reached: &mut Vec<bool>, stack: &mut Vec<usize>) {
    reached.clear();
    reached.resize(flowing.len(), false);
    stack.clear();
    stack.extend_from_slice(tops);
    stack.push(0);
    while let Some(at) = stack.pop() {
        let Some(node) = reached.get_mut(at) else {
            continue;
        };
        *node = true;
        stack.extend_from_slice(flowing[at]);
    }
}
