//! A tree's nodes in tree order, kept from one flattening to the next (ADR-0056: A screen is an actor): each node's
//! path, its place among its parent's children, and the places of its children, so a node that stood at its path in
//! the last flattening takes its path and its list of children from it, and only a node new to the tree makes a path.
//!
//! What a flattening hands on beside the nodes is where each stood in the last ([`Was`]): what a screen keeps of each
//! node in tree order, its layout and its listing, follows its node there, so a list grown by one item moves what is
//! kept of the rest rather than letting it go.
//!
//! ```text
//! last shape ──┐
//! tree ────────┴─> walk in tree order: a child at its parent's last child's key ──> its path and children taken
//!                                      a child new to its parent                ──> a path made
//!              ──> nodes, each beside where it stood (Was), and the shape kept for the next
//! ```

use super::{Flat, Flattened, KeyPath, MOST_DEPTH, Node, Segment, Tree, TreeRefused};
use core::mem;
use std::collections::BTreeSet;

/// What a screen keeps of its tree's last flattening for the next: each node's path, its place among its parent's
/// children as the view built them, and the places of its children, in tree order; and the number of the flattening,
/// counted from one, by which what else is kept in tree order knows whether it stands in this order.
/// Minimum retained capacity floor below which flattening scratch buffers are never shrunk.
const SHAPE_SHRINK_MIN_CAPACITY: usize = 256;

/// Shrink threshold factor for flattening scratch buffers.
const SHAPE_SHRINK_FACTOR: usize = 4;

/// Consecutive oversized flatten passes required before shrinking scratch buffers.
const SHAPE_SHRINK_HYSTERESIS_PASSES: u32 = 64;

#[derive(Debug, Default)]
pub struct Shape {
    entries: Vec<Shaped>,
    prev_entries: Vec<Shaped>,
    was: Vec<Was>,
    generation: u64,
    oversized_passes: u32,
}

/// One node of a tree's last flattening.
#[derive(Debug)]
struct Shaped {
    path: KeyPath,
    born: usize,
    children: Vec<usize>,
}

impl Shaped {
    /// What tells it from its siblings.
    fn segment(&self) -> Option<Segment> {
        self.path.segments().last().copied()
    }
}

/// Where a node of a flattening stood in the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Was {
    /// At this place: it stood at its path then.
    At(usize),
    /// Nowhere: no node stood at its path.
    New,
}

/// Whether a flattening stands as the last one did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reshaped {
    /// Each node stands where it stood, at the same path, and no other did.
    Same,
    /// Some node came, went, or moved.
    Changed,
}

impl Shape {
    /// The place of the node at `path` in the last flattening, if one stood there.
    pub fn position(&self, path: &KeyPath) -> Option<usize> {
        self.entries.iter().position(|entry| entry.path == *path)
    }

    /// The generation number of the last flattening stored in this shape.
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Number of nodes in the last flattening.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The [`KeyPath`] of the node at `at` in the last flattening, if in bounds.
    pub fn path(&self, at: usize) -> Option<&KeyPath> {
        self.entries.get(at).map(|entry| &entry.path)
    }

    /// The flat indices of the direct children of the node at `at` in the last flattening.
    pub fn children(&self, at: usize) -> &[usize] {
        self.entries.get(at).map_or(&[], |entry| entry.children.as_slice())
    }

    /// The exclusive end flat index of the subtree rooted at `at` in preorder traversal.
    pub fn subtree_end(&self, at: usize) -> usize {
        let mut cursor = at;
        while let Some(&last_child) = self.children(cursor).last() {
            cursor = last_child;
        }

        cursor + 1
    }

    /// Shrinks flattening scratch vectors after sustained post-spike downsizing.
    fn apply_shrink_hysteresis(&mut self) {
        let node_count = self.entries.len();
        let capacity = self.entries.capacity().max(self.prev_entries.capacity());
        let oversized =
            capacity > node_count.saturating_mul(SHAPE_SHRINK_FACTOR) && capacity > SHAPE_SHRINK_MIN_CAPACITY;
        if oversized {
            self.oversized_passes = self.oversized_passes.saturating_add(1);
            if self.oversized_passes >= SHAPE_SHRINK_HYSTERESIS_PASSES {
                let target = node_count.max(SHAPE_SHRINK_MIN_CAPACITY);
                self.entries.shrink_to(target);
                self.prev_entries.shrink_to(target);
                self.was.shrink_to(target);
                self.oversized_passes = 0;
            }
        } else {
            self.oversized_passes = 0;
        }
    }
}

/// A node being walked, with what it was met as, and where it stood in the last flattening.
struct Walked<'tree> {
    node: &'tree Node,
    parent: Parent,
    was: Was,
}

/// Where a node being walked was met: as the root, or as a child of the node at `at` in the list, `born` its place
/// among that node's children.
#[derive(Debug, Clone, Copy)]
enum Parent {
    Root,
    At { at: usize, born: usize },
}

impl Tree {
    /// Its nodes in tree order, the order they lay out and draw in, each beside its path and the places of its
    /// children in the list, and where it stood in `shape`, the last flattening, which keeps this one for the next:
    /// walked with a stack of its own, so a tree's depth costs no frames. A node at the path of one in `shape` takes its
    /// path and its list of children from it. An item whose key a sibling before it has is left out, with its
    /// descendants, and named in [`Flattened::twice`]; children whose keys stand in order, as markup's places and most
    /// lists' keys do, share none, and are taken as they are.
    ///
    /// # Errors
    ///
    /// [`TreeRefused::Deep`] for a node past [`MOST_DEPTH`], and [`TreeRefused::Twice`] for two siblings at one place in
    /// the markup, which only a tree built by hand can hold. `shape` then keeps nothing.
    pub(crate) fn flat<'tree>(&'tree self, shape: &'tree mut Shape) -> Result<Flattened<'tree>, TreeRefused> {
        shape.generation += 1;
        mem::swap(&mut shape.entries, &mut shape.prev_entries);
        shape.entries.clear();
        shape.was.clear();
        let olds = &mut shape.prev_entries;
        let entries = &mut shape.entries;
        let was = &mut shape.was;
        entries.reserve(olds.len());
        was.reserve(olds.len());
        let mut nodes: Vec<&Node> = Vec::with_capacity(olds.len());
        let mut twice = Vec::new();
        let mut matched: Vec<(usize, &Node, Was)> = Vec::new();
        let rooted = olds.first().and_then(Shaped::segment) == Some(self.root.segment);
        let first = if rooted {
            Was::At(0)
        } else {
            Was::New
        };
        let mut stack = vec![Walked { node: &self.root, parent: Parent::Root, was: first }];
        while let Some(Walked { node, parent, was: stood }) = stack.pop() {
            let at = entries.len();
            let (born, path) = match (parent, stood) {
                (Parent::Root, Was::At(old)) => (0, olds[old].path.clone()),
                (Parent::Root, Was::New) => (0, KeyPath::of(&[node.segment])),
                (Parent::At { at: parent, born }, Was::At(old)) => {
                    entries[parent].children.push(at);
                    (born, olds[old].path.clone())
                }
                (Parent::At { at: parent, born }, Was::New) => {
                    entries[parent].children.push(at);
                    (born, entries[parent].path.child(node.segment))
                }
            };
            let deep = path.segments().len() > MOST_DEPTH;
            if deep {
                entries.clear();
                olds.clear();
                was.clear();
                return Err(TreeRefused::Deep { path });
            }
            let mut children = match stood {
                Was::At(old) => mem::take(&mut olds[old].children),
                Was::New => Vec::new(),
            };
            matched.clear();
            let ordered = node.children.windows(2).all(|pair| pair[0].segment < pair[1].segment);
            let mut cursor = 0;
            if ordered {
                for (born, child) in node.children.iter().enumerate() {
                    let was = beside(olds, &children, &mut cursor, child.segment);
                    matched.push((born, child, was));
                }
            } else {
                let mut seen = BTreeSet::new();
                for (born, child) in node.children.iter().enumerate() {
                    let fresh = seen.insert(child.segment);
                    match child.segment {
                        _ if fresh => {
                            let was = beside(olds, &children, &mut cursor, child.segment);
                            matched.push((born, child, was));
                        }
                        Segment::Place(_) => {
                            entries.clear();
                            olds.clear();
                            was.clear();
                            return Err(TreeRefused::Twice { path: path.child(child.segment) });
                        }
                        Segment::Item(_) => twice.push(path.child(child.segment)),
                    }
                }
            }
            while let Some((born, child, was)) = matched.pop() {
                stack.push(Walked { node: child, parent: Parent::At { at, born }, was });
            }
            children.clear();
            entries.push(Shaped { path, born, children });
            nodes.push(node);
            was.push(stood);
        }
        let old_count = olds.len();
        olds.clear();
        let counted = entries.len() == old_count;
        let stood = was.iter().enumerate().all(|(at, was)| *was == Was::At(at));
        let reshaped = if counted && stood {
            Reshaped::Same
        } else {
            Reshaped::Changed
        };

        shape.apply_shrink_hysteresis();

        let generation = shape.generation;
        let nodes = shape
            .entries
            .iter()
            .zip(nodes)
            .map(|(entry, node)| Flat { path: &entry.path, node, born: entry.born, children: &entry.children })
            .collect();

        Ok(Flattened { nodes, twice, was: shape.was.as_slice(), reshaped, generation })
    }
}

impl Tree {
    /// The nodes `keep` keeps, in tree order, each beside its path: the nodes a flattening holds, walked by the same
    /// rules with a stack of its own, but a path is made only for a node kept, so a screen that looks for a few widgets
    /// among many, its popups, pays no path and no list of children for the rest.
    ///
    /// # Errors
    ///
    /// As `Tree::flat`: [`TreeRefused::Deep`] for a node past [`MOST_DEPTH`], and [`TreeRefused::Twice`] for two
    /// siblings at one place in the markup.
    pub fn picked(&self, keep: impl Fn(&Node) -> bool) -> Result<Vec<(KeyPath, &Node)>, TreeRefused> {
        let mut picked = Vec::new();
        let mut segments: Vec<Segment> = Vec::new();
        let mut kept: Vec<&Node> = Vec::new();
        let mut stack: Vec<(&Node, usize)> = vec![(&self.root, 0)];
        while let Some((node, above)) = stack.pop() {
            segments.truncate(above);
            segments.push(node.segment);
            let deep = segments.len() > MOST_DEPTH;
            if deep {
                return Err(TreeRefused::Deep { path: KeyPath::of(&segments) });
            }
            if keep(node) {
                picked.push((KeyPath::of(&segments), node));
            }
            kept.clear();
            let ordered = node.children.windows(2).all(|pair| pair[0].segment < pair[1].segment);
            if ordered {
                kept.extend(&node.children);
            } else {
                let mut seen = BTreeSet::new();
                for child in &node.children {
                    let fresh = seen.insert(child.segment);
                    match child.segment {
                        _ if fresh => kept.push(child),
                        Segment::Place(_) => {
                            segments.push(child.segment);
                            return Err(TreeRefused::Twice { path: KeyPath::of(&segments) });
                        }
                        Segment::Item(_) => {}
                    }
                }
            }
            let depth = segments.len();
            stack.extend(kept.iter().rev().map(|child| (*child, depth)));
        }

        Ok(picked)
    }

    /// Its nodes in tree order beside the paths and children `shape` keeps, when `shape` is the last flattening of a
    /// tree that stands as this one does, each node at its segment with as many children: read, not kept, so it makes
    /// no path and leaves the number of the flattening as it was, which what else is kept in tree order follows.
    /// Nothing when any node stands otherwise, or holds a child the flattening left out.
    #[must_use]
    pub fn flat_kept<'tree>(&'tree self, shape: &'tree Shape) -> Option<Vec<Flat<'tree>>> {
        let entries = &shape.entries;
        let mut nodes: Vec<Flat<'tree>> = Vec::with_capacity(entries.len());
        let mut stack = vec![(&self.root, 0)];
        while let Some((node, at)) = stack.pop() {
            let entry = entries.get(at)?;
            let in_order = at == nodes.len();
            let stands = entry.segment() == Some(node.segment);
            let whole = entry.children.len() == node.children.len();
            let kept = in_order && stands && whole;
            if !kept {
                return None;
            }
            stack.extend(node.children.iter().zip(&entry.children).rev().map(|(child, at)| (child, *at)));
            nodes.push(Flat { path: &entry.path, node, born: entry.born, children: &entry.children });
        }
        let counted = nodes.len() == entries.len();

        counted.then_some(nodes)
    }
}

/// Where the child at `segment` of a node stood in the last flattening, among `children`, the places in `olds` of the
/// children it had there: at the one `cursor` reaches, as children that keep their order are met in step, or at the
/// one of its key past it or before it; or nowhere.
fn beside(olds: &[Shaped], children: &[usize], cursor: &mut usize, segment: Segment) -> Was {
    let next = children.get(*cursor).copied();
    let in_step = next.is_some_and(|old| olds[old].segment() == Some(segment));
    if let (true, Some(old)) = (in_step, next) {
        *cursor += 1;
        return Was::At(old);
    }

    children.iter().copied().find(|old| olds[*old].segment() == Some(segment)).map_or(Was::New, Was::At)
}
