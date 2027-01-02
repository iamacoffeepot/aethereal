//! `merge_trees` and `merge_trees_with_resolutions`: three-way merges of two trees that share a base (ADR-0068).
//!
//! Each name of a directory is resolved from what the base, ours, and theirs hold at it: a side that left the base's
//! node untouched takes the other side's, two sides that reached the same node keep it, and two directories changed on
//! both sides are merged entry by entry beneath. Anything else both sides changed differently is a [`MergeConflict`],
//! and every one of them is reported, so a caller sees each path to settle at once or passes explicit
//! [`ConflictResolution`]s to settle them in one atomic merge.

mod commit;

#[cfg(feature = "vault")]
pub use commit::check_merge;
pub use commit::{MergeCheck, Merged, Merging, crossed};

use crate::diff::child;
use crate::{BlobWrite, Name, Node, Tree, TreeError, TreePath, TreeRead, TreeWrite};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Plain, Str};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::error::Error;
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

impl ConflictKind {
    /// The node `ours` holds at this conflict, or `None` when `ours` removed it.
    #[must_use]
    pub const fn ours(&self) -> Option<&Node> {
        match self {
            Self::BothModified { ours, .. }
            | Self::BothAdded { ours, .. }
            | Self::RemovedByTheirs { ours, .. }
            | Self::FileAndDirectory { ours, .. } => Some(ours),
            Self::RemovedByOurs { .. } => None,
        }
    }

    /// The node `theirs` holds at this conflict, or `None` when `theirs` removed it.
    #[must_use]
    pub const fn theirs(&self) -> Option<&Node> {
        match self {
            Self::BothModified { theirs, .. }
            | Self::BothAdded { theirs, .. }
            | Self::RemovedByOurs { theirs, .. }
            | Self::FileAndDirectory { theirs, .. } => Some(theirs),
            Self::RemovedByTheirs { .. } => None,
        }
    }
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

/// How a caller settles one [`MergeConflict`] path during [`merge_trees_with_resolutions`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.conflict_action")]
pub enum ConflictAction {
    /// Keep `ours`'s node at the conflicting path (or remove it when `ours` removed it).
    KeepOurs,
    /// Take `theirs`'s node at the conflicting path (or remove it when `theirs` removed it).
    TakeTheirs,
    /// Remove the entry at the conflicting path from the merged tree.
    Delete,
    /// Stage UTF-8 text as a file blob and write that file at the conflicting path.
    WriteText {
        /// Full UTF-8 content for the resolved file.
        content: Str,
    },
}

/// One explicit resolution for a conflicting path reported by a three-way merge.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.conflict_resolution")]
pub struct ConflictResolution {
    /// Path of the conflicting entry (matching [`MergeConflict::path`]).
    pub path: TreePath,
    /// How to resolve the conflict at `path`.
    pub action: ConflictAction,
}

/// Why [`merge_trees_with_resolutions`] failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeResolutionError<E> {
    /// The underlying tree or blob store failed, or a path exceeded the maximum length.
    Tree(TreeError<E>),
    /// More than one resolution targeted the same path.
    DuplicateResolution {
        /// The path named more than once.
        path: TreePath,
    },
    /// A resolution named a path that did not conflict in this three-way merge.
    NotConflicted {
        /// The non-conflicting path.
        path: TreePath,
    },
}

impl<E: fmt::Display> fmt::Display for MergeResolutionError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tree(error) => fmt::Display::fmt(error, f),
            Self::DuplicateResolution { path } => write!(f, "duplicate conflict resolution for `{path}`"),
            Self::NotConflicted { path } => {
                write!(f, "cannot apply conflict resolution for `{path}`: path did not conflict")
            }
        }
    }
}

impl<E: Error + 'static> Error for MergeResolutionError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Tree(error) => Some(error),
            Self::DuplicateResolution { .. } | Self::NotConflicted { .. } => None,
        }
    }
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

/// One resolved entry planned for a merged directory before any tree or blob is written to the store.
enum PlannedEntry {
    /// An existing node kept directly from `base`, `ours`, or `theirs`.
    Node(Node),
    /// UTF-8 text from [`ConflictAction::WriteText`] to stage as a file blob during the write pass.
    Text { content: Str, executable: bool },
}

/// One merged directory planned in post-order: its static/text entries plus the names of descended child directories,
/// whose results lie on the write-pass result stack in order.
struct PlannedDir {
    entries: BTreeMap<Name, PlannedEntry>,
    descended: Vec<Name>,
}

/// What is left to do, on the merge's planning stack.
enum Work {
    /// Resolves each name of a step's directories at a path, the root when it has none.
    Enter { path: Option<TreePath>, step: MergeStep },
    /// Records a planned directory once every descended child beneath it has been recorded.
    Leave { entries: BTreeMap<Name, PlannedEntry>, descended: Vec<Name> },
}

/// What a merged directory came to during the write pass.
enum MergedDir {
    /// A directory holding at least one entry.
    Directory(Ref<Tree>),
    /// Nothing: every entry was removed.
    Nothing,
}

/// Outcome of the read-only merge planning pass.
enum MergePlan {
    /// Nothing needed to be read or written: `root` is already the merged tree.
    Trivial(Ref<Tree>),
    /// Every conflict was settled: write `dirs` bottom-up to produce the merged root.
    Ready(Vec<PlannedDir>),
    /// One or more conflicts remained unresolved; nothing should be written.
    Conflicted(Vec<MergeConflict>),
}

/// Applies one explicit [`ConflictAction`] to a conflict of `kind`, producing the planned entry (if not removed).
fn apply_conflict_action(kind: &ConflictKind, action: &ConflictAction) -> Option<PlannedEntry> {
    match action {
        ConflictAction::KeepOurs => kind.ours().cloned().map(PlannedEntry::Node),
        ConflictAction::TakeTheirs => kind.theirs().cloned().map(PlannedEntry::Node),
        ConflictAction::Delete => None,
        ConflictAction::WriteText { content } => {
            let executable = matches!(kind.ours(), Some(Node::Executable(_)))
                || (kind.ours().is_none() && matches!(kind.theirs(), Some(Node::Executable(_))));
            Some(PlannedEntry::Text { content: content.clone(), executable })
        }
    }
}

/// Read-only planning pass shared by [`merge_trees`] and [`merge_trees_with_resolutions`].
///
/// Validates duplicate and non-conflicting resolution paths before any tree or blob is written to `store`.
fn plan_merge<S: TreeRead>(
    store: &S,
    base: Option<Ref<Tree>>,
    ours: Ref<Tree>,
    theirs: Ref<Tree>,
    resolutions: &[ConflictResolution],
) -> Result<MergePlan, MergeResolutionError<S::Error>> {
    let mut remaining = BTreeMap::new();
    for resolution in resolutions {
        if remaining.insert(&resolution.path, &resolution.action).is_some() {
            return Err(MergeResolutionError::DuplicateResolution { path: resolution.path.clone() });
        }
    }

    if ours == theirs || base == Some(theirs) {
        if let Some((unused, _)) = remaining.iter().next() {
            return Err(MergeResolutionError::NotConflicted { path: (*unused).clone() });
        }
        return Ok(MergePlan::Trivial(ours));
    }
    if base == Some(ours) {
        if let Some((unused, _)) = remaining.iter().next() {
            return Err(MergeResolutionError::NotConflicted { path: (*unused).clone() });
        }
        return Ok(MergePlan::Trivial(theirs));
    }

    let mut conflicts = Vec::new();
    let mut planned = Vec::new();
    let mut stack = Vec::from([Work::Enter { path: None, step: MergeStep { base, ours, theirs } }]);

    while let Some(work) = stack.pop() {
        match work {
            Work::Enter { path, step } => {
                let level =
                    resolve_level(store, &step).map_err(|error| MergeResolutionError::Tree(TreeError::Store(error)))?;
                let mut entries = BTreeMap::new();
                let mut descended = Vec::new();
                let mut beneath = Vec::new();

                for (name, resolution) in level {
                    match resolution {
                        Resolution::Keep(Some(node)) => {
                            entries.insert(name, PlannedEntry::Node(node));
                        }
                        Resolution::Keep(None) => {}
                        Resolution::Descend(step) => {
                            let child_path = child(path.as_ref(), &name).map_err(MergeResolutionError::Tree)?;
                            beneath.push(Work::Enter { path: Some(child_path), step });
                            descended.push(name);
                        }
                        Resolution::Conflict(kind) => {
                            let conflict_path = child(path.as_ref(), &name).map_err(MergeResolutionError::Tree)?;
                            if let Some(action) = remaining.remove(&conflict_path) {
                                if let Some(entry) = apply_conflict_action(&kind, action) {
                                    entries.insert(name, entry);
                                }
                            } else {
                                conflicts.push(MergeConflict { path: conflict_path, kind: *kind });
                            }
                        }
                    }
                }

                stack.push(Work::Leave { entries, descended });
                // Pushed last to first, so the first is merged next and its result lies first on the result stack.
                stack.extend(beneath.into_iter().rev());
            }
            Work::Leave { entries, descended } => {
                planned.push(PlannedDir { entries, descended });
            }
        }
    }

    if let Some((unused, _)) = remaining.iter().next() {
        return Err(MergeResolutionError::NotConflicted { path: (*unused).clone() });
    }
    if !conflicts.is_empty() {
        conflicts.sort_by(|one, other| one.path.cmp(&other.path));
        return Ok(MergePlan::Conflicted(conflicts));
    }

    Ok(MergePlan::Ready(planned))
}

/// Writes a conflict-free [`MergePlan::Ready`] bottom-up to `store`.
fn materialize_plan<S: TreeWrite>(
    store: &mut S,
    planned: Vec<PlannedDir>,
    mut write_blob: impl FnMut(&mut S, &Blob) -> Result<Ref<Blob>, S::Error>,
) -> Result<Ref<Tree>, TreeError<S::Error>> {
    let mut results = Vec::new();
    for PlannedDir { entries, descended } in planned {
        let mut built = BTreeMap::new();
        for (name, entry) in entries {
            let node = match entry {
                PlannedEntry::Node(node) => node,
                PlannedEntry::Text { content, executable } => {
                    let blob = write_blob(store, &Blob(content.as_bytes().to_vec())).map_err(TreeError::Store)?;
                    if executable {
                        Node::Executable(blob)
                    } else {
                        Node::File(blob)
                    }
                }
            };
            built.insert(name, node);
        }

        let merged = results.split_off(results.len().saturating_sub(descended.len()));
        for (name, merged) in descended.into_iter().zip(merged) {
            if let MergedDir::Directory(tree) = merged {
                built.insert(name, Node::Directory(tree));
            }
        }

        if built.is_empty() {
            results.push(MergedDir::Nothing);
        } else {
            let tree = store.write_tree(&Tree::new(built)).map_err(TreeError::Store)?;
            results.push(MergedDir::Directory(tree));
        }
    }

    match results.pop() {
        Some(MergedDir::Directory(root)) => Ok(root),
        // The merge removed every entry: the root is the empty tree, the one directory a tree may hold empty.
        _ => store.write_tree(&Tree::empty()).map_err(TreeError::Store),
    }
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
    match plan_merge(store, base, ours, theirs, &[]) {
        Ok(MergePlan::Trivial(root)) => Ok(TreeMerge::Merged(root)),
        Ok(MergePlan::Conflicted(conflicts)) => Ok(TreeMerge::Conflicted(conflicts)),
        Ok(MergePlan::Ready(planned)) => materialize_plan(store, planned, |_, _| {
            unreachable!("empty conflict resolutions never stage WriteText blobs")
        })
        .map(TreeMerge::Merged),
        Err(MergeResolutionError::Tree(error)) => Err(error),
        Err(MergeResolutionError::DuplicateResolution { .. } | MergeResolutionError::NotConflicted { .. }) => {
            unreachable!("empty conflict resolutions cannot duplicate or fail to match a conflict")
        }
    }
}

/// The three-way merge of `ours` and `theirs` from `base`, applying explicit [`ConflictResolution`]s to conflicting
/// paths on top of the automatic non-conflicting merge.
///
/// Every entry in `resolutions` must target a distinct path that actually conflicts in this merge; any unresolved
/// conflict is returned in [`TreeMerge::Conflicted`] without writing any trees or blobs to `store`.
///
/// # Errors
///
/// - [`MergeResolutionError::DuplicateResolution`] when `resolutions` names the same path more than once.
/// - [`MergeResolutionError::NotConflicted`] when a resolution names a path that did not conflict.
/// - [`MergeResolutionError::Tree`] when a path exceeds 1024 bytes or `store` fails to read or write.
pub fn merge_trees_with_resolutions<S, E>(
    store: &mut S,
    base: Option<Ref<Tree>>,
    ours: Ref<Tree>,
    theirs: Ref<Tree>,
    resolutions: &[ConflictResolution],
) -> Result<TreeMerge, MergeResolutionError<E>>
where
    S: TreeWrite<Error = E> + BlobWrite<Error = E>,
{
    match plan_merge(store, base, ours, theirs, resolutions)? {
        MergePlan::Trivial(root) => Ok(TreeMerge::Merged(root)),
        MergePlan::Conflicted(conflicts) => Ok(TreeMerge::Conflicted(conflicts)),
        MergePlan::Ready(planned) => materialize_plan(store, planned, |store, blob| store.write_blob(blob))
            .map(TreeMerge::Merged)
            .map_err(MergeResolutionError::Tree),
    }
}

#[cfg(test)]
mod tests;
