//! `merge_trees`: a three-way merge of two trees that share a base (ADR-0068).
//!
//! Each name of a directory is resolved from what the base, ours, and theirs hold at it: a side that left the base's
//! node untouched takes the other side's, two sides that reached the same node keep it, and two directories changed on
//! both sides are merged entry by entry beneath. Anything else both sides changed differently is a [`MergeConflict`],
//! and every one of them is reported, so a caller sees each path to settle at once.

use crate::diff::child;
use crate::{Name, Node, Tree, TreeError, TreePath, TreeRead, TreeWrite};
use aethereal_bloomery_journal::Ref;
use aethereal_data::Plain;
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::fmt;

/// How both sides of a merge changed one path differently, carrying the exact nodes present for that conflict.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ConflictKind {
    /// Both sides replaced `base` with different nodes.
    BothModified { base: Node, ours: Node, theirs: Node },
    /// Neither side had a base at the path, and each added something different.
    BothAdded { ours: Node, theirs: Node },
    /// Ours removed `base`, and theirs changed it.
    RemovedByOurs { base: Node, theirs: Node },
    /// Theirs removed `base`, and ours changed it.
    RemovedByTheirs { base: Node, ours: Node },
    /// One side holds a directory at the path, and the other does not.
    FileAndDirectory { base: Option<Node>, ours: Node, theirs: Node },
}

impl fmt::Display for ConflictKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BothModified { .. } => "both modified",
            Self::BothAdded { .. } => "both added",
            Self::RemovedByOurs { .. } => "removed by ours, modified by theirs",
            Self::RemovedByTheirs { .. } => "modified by ours, removed by theirs",
            Self::FileAndDirectory { .. } => "a directory on one side, not on the other",
        })
    }
}

/// One path both sides of a merge changed differently, with how the sides differ.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct MergeConflict {
    /// Where it is.
    pub path: TreePath,
    /// How the sides differ and the nodes involved.
    pub kind: ConflictKind,
}

/// What a three-way merge came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum TreeMerge {
    /// Every change of both sides was taken: the merged tree's root.
    Merged(Ref<Tree>),
    /// Both sides changed these paths differently, in the order of their paths: no tree was written.
    Conflicted(Vec<MergeConflict>),
}

/// Three directories a merge reads at one path: the base's, when it has one there, ours, and theirs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct MergeStep {
    /// The base's directory: none when the base holds none at the path, so both sides added theirs.
    pub base: Option<Ref<Tree>>,
    /// Ours.
    pub ours: Ref<Tree>,
    /// Theirs.
    pub theirs: Ref<Tree>,
}

impl MergeStep {
    /// The directories it reads.
    pub fn trees(&self) -> impl Iterator<Item = Ref<Tree>> {
        self.base.into_iter().chain([self.ours, self.theirs])
    }

    /// The steps a merge takes beneath it, read from `store`, which holds its own directories: a caller that reads
    /// trees a level at a time walks these to fetch every directory [`merge_trees`] reads, and no other.
    ///
    /// # Errors
    ///
    /// The store's error when one of its directories cannot be read.
    pub fn beneath<S: TreeRead>(&self, store: &S) -> Result<Vec<Self>, S::Error> {
        let resolved = resolve_level(store, self)?;
        Ok(resolved
            .into_iter()
            .filter_map(|(_, resolution)| match resolution {
                Resolution::Descend(step) => Some(step),
                Resolution::Keep(_) | Resolution::Conflict(_) => None,
            })
            .collect())
    }
}

/// How one name of a directory merges.
enum Resolution {
    /// The node the merged directory holds at it: none when both sides leave it removed.
    Keep(Option<Node>),
    /// Two directories each side changed, merged entry by entry.
    Descend(MergeStep),
    /// Both sides changed it differently.
    Conflict(Box<ConflictKind>),
}

/// How one entry holding `base`, `ours`, and `theirs` merges.
fn resolve(base: Option<&Node>, ours: Option<&Node>, theirs: Option<&Node>) -> Resolution {
    if ours == theirs {
        return Resolution::Keep(ours.cloned());
    }
    base.map_or_else(|| resolve_added(ours, theirs), |base| resolve_existing(base, ours, theirs))
}

/// Resolves a path that existed in `base` where `ours != theirs`.
fn resolve_existing(base: &Node, ours: Option<&Node>, theirs: Option<&Node>) -> Resolution {
    if ours == Some(base) {
        return Resolution::Keep(theirs.cloned());
    }
    if theirs == Some(base) {
        return Resolution::Keep(ours.cloned());
    }
    match (ours, theirs) {
        (None, Some(theirs)) => {
            Resolution::Conflict(Box::new(ConflictKind::RemovedByOurs { base: base.clone(), theirs: theirs.clone() }))
        }
        (Some(ours), None) => {
            Resolution::Conflict(Box::new(ConflictKind::RemovedByTheirs { base: base.clone(), ours: ours.clone() }))
        }
        (Some(Node::Directory(ours)), Some(Node::Directory(theirs))) => {
            Resolution::Descend(MergeStep { base: base.directory(), ours: *ours, theirs: *theirs })
        }
        (Some(ours @ Node::Directory(_)), Some(theirs)) | (Some(ours), Some(theirs @ Node::Directory(_))) => {
            Resolution::Conflict(Box::new(ConflictKind::FileAndDirectory {
                base: Some(base.clone()),
                ours: ours.clone(),
                theirs: theirs.clone(),
            }))
        }
        (Some(ours), Some(theirs)) => Resolution::Conflict(Box::new(ConflictKind::BothModified {
            base: base.clone(),
            ours: ours.clone(),
            theirs: theirs.clone(),
        })),
        (None, None) => Resolution::Keep(None),
    }
}

/// Resolves a path that did not exist in `base` where `ours != theirs`.
fn resolve_added(ours: Option<&Node>, theirs: Option<&Node>) -> Resolution {
    match (ours, theirs) {
        (Some(ours), None) => Resolution::Keep(Some(ours.clone())),
        (None, Some(theirs)) => Resolution::Keep(Some(theirs.clone())),
        (Some(Node::Directory(ours)), Some(Node::Directory(theirs))) => {
            Resolution::Descend(MergeStep { base: None, ours: *ours, theirs: *theirs })
        }
        (Some(ours @ Node::Directory(_)), Some(theirs)) | (Some(ours), Some(theirs @ Node::Directory(_))) => {
            Resolution::Conflict(Box::new(ConflictKind::FileAndDirectory {
                base: None,
                ours: ours.clone(),
                theirs: theirs.clone(),
            }))
        }
        (Some(ours), Some(theirs)) => {
            Resolution::Conflict(Box::new(ConflictKind::BothAdded { ours: ours.clone(), theirs: theirs.clone() }))
        }
        (None, None) => Resolution::Keep(None),
    }
}

/// Resolves every entry in `step`'s directories, in sorted name order.
fn resolve_level<S: TreeRead>(store: &S, step: &MergeStep) -> Result<Vec<(Name, Resolution)>, S::Error> {
    let base = match step.base {
        Some(base) => store.read_tree(base)?,
        None => Tree::empty(),
    };
    let ours = store.read_tree(step.ours)?;
    let theirs = store.read_tree(step.theirs)?;
    let names: BTreeSet<&Name> = base.entries.keys().chain(ours.entries.keys()).chain(theirs.entries.keys()).collect();

    Ok(names
        .into_iter()
        .map(|name| {
            let resolution = resolve(base.entries.get(name), ours.entries.get(name), theirs.entries.get(name));
            (name.clone(), resolution)
        })
        .collect())
}

/// What is left to do, on the merge's work stack.
enum Work {
    /// Resolves each name of a step's directories at a path, the root when it has none.
    Enter { path: Option<TreePath>, step: MergeStep },
    /// Writes a merged directory: `entries` as resolved, and each name of `descended` from a merged directory beneath,
    /// whose results lie on the result stack in the order of the names.
    Leave { entries: BTreeMap<Name, Node>, descended: Vec<Name> },
}

/// What a merged directory came to.
enum Merged {
    /// A directory holding at least one entry.
    Directory(Ref<Tree>),
    /// Nothing: every entry was removed, or a conflict was met and nothing is written.
    Nothing,
}

/// The three-way merge of `ours` and `theirs`, whose common base is `base`: none when they share no history, so
/// whatever both hold was added on both sides.
///
/// A side whose root is the base's, or two sides with one root, are merged without reading a tree; beneath, two
/// directories with one reference are passed over unread, as [`diff`](crate::diff) passes them. The merged tree is
/// written to `store` only when nothing conflicts, each directory a merge leaves empty removed but the root, as a
/// [`remove`](crate::remove) leaves no empty directory.
///
/// The walk keeps its own stack, so its depth is bounded by memory and by the 1024 bytes of a path, not by the call
/// stack.
///
/// # Errors
///
/// [`TreeError::PathTooLong`] when a tree is nested past where a path can name, and [`TreeError::Store`] when a tree
/// cannot be read or written.
pub fn merge_trees<S: TreeWrite>(
    store: &mut S,
    base: Option<Ref<Tree>>,
    ours: Ref<Tree>,
    theirs: Ref<Tree>,
) -> Result<TreeMerge, TreeError<S::Error>> {
    if ours == theirs || base == Some(theirs) {
        return Ok(TreeMerge::Merged(ours));
    }
    if base == Some(ours) {
        return Ok(TreeMerge::Merged(theirs));
    }

    let mut conflicts = Vec::new();
    let mut results = Vec::new();
    let mut stack = Vec::from([Work::Enter { path: None, step: MergeStep { base, ours, theirs } }]);
    while let Some(work) = stack.pop() {
        match work {
            Work::Enter { path, step } => {
                let level = resolve_level(store, &step).map_err(TreeError::Store)?;
                let mut entries = BTreeMap::new();
                let mut descended = Vec::new();
                let mut beneath = Vec::new();
                for (name, resolution) in level {
                    match resolution {
                        Resolution::Keep(Some(node)) => {
                            entries.insert(name, node);
                        }
                        Resolution::Keep(None) => {}
                        Resolution::Descend(step) => {
                            beneath.push(Work::Enter { path: Some(child(path.as_ref(), &name)?), step });
                            descended.push(name);
                        }
                        Resolution::Conflict(kind) => {
                            let path = child(path.as_ref(), &name)?;
                            conflicts.push(MergeConflict { path, kind: *kind });
                        }
                    }
                }
                stack.push(Work::Leave { entries, descended });
                // Pushed last to first, so the first is merged next and its result lies first on the result stack.
                stack.extend(beneath.into_iter().rev());
            }
            Work::Leave { mut entries, descended } => {
                let merged = results.split_off(results.len().saturating_sub(descended.len()));
                for (name, merged) in descended.into_iter().zip(merged) {
                    if let Merged::Directory(tree) = merged {
                        entries.insert(name, Node::Directory(tree));
                    }
                }

                // Once a conflict is met no tree is written: the merge answers only the conflicts.
                if entries.is_empty() || !conflicts.is_empty() {
                    results.push(Merged::Nothing);
                } else {
                    let tree = store.write_tree(&Tree::new(entries)).map_err(TreeError::Store)?;
                    results.push(Merged::Directory(tree));
                }
            }
        }
    }

    if !conflicts.is_empty() {
        conflicts.sort_by(|one, other| one.path.cmp(&other.path));
        return Ok(TreeMerge::Conflicted(conflicts));
    }

    match results.pop() {
        Some(Merged::Directory(root)) => Ok(TreeMerge::Merged(root)),
        // The merge removed every entry: the root is the empty tree, the one directory a tree may hold empty.
        _ => Ok(TreeMerge::Merged(store.write_tree(&Tree::empty()).map_err(TreeError::Store)?)),
    }
}

#[cfg(test)]
mod tests;
