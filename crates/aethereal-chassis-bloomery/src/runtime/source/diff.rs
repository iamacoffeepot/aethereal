//! Read-only `diff_branch` state machine for [`SourceTools`] (Bloomery ADR-0006 Phase 2B).
//!
//! Walks two Merkle trees (`base`, defaulting to `engine/main`, and `branch`) through `Journal::ReadArtifact`,
//! skipping equal subtrees without reading them, then computes bounded unified diffs for changed UTF-8 files without
//! ever mutating any head or appending to the journal.

use super::{Cache, Next, Reading, SourceTools, Wanted, answered, head};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_journal::{Blob, Journal, ReadArtifact, Ref, Symbol};
use aethereal_bloomery_stage::{BranchDiff, BranchDiffFile, BranchDiffStatus};
use aethereal_bloomery_tree::programs::unified_diff;
use aethereal_bloomery_tree::{Node, Tree, TreeChange, TreeError, TreeRead, diff};
use aethereal_bloomery_views::{BranchHead, BranchSnapshot};
use aethereal_data::{Plain, Str, text};
use core::mem;
use core::str;
use std::collections::BTreeSet;

/// Maximum changed files expanded with line diffs in one `diff_branch` response.
const MAX_DIFF_FILES: usize = 64;

/// Maximum unified diff lines included per file in one `diff_branch` response.
const MAX_DIFF_LINES_PER_FILE: usize = 400;

/// Maximum blob size in bytes examined as UTF-8 text.
const MAX_TEXT_BLOB_BYTES: usize = 512 * 1024;

/// State held while reading trees for `diff_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct DiffTreesFetching {
    branch: BranchHead,
    base: BranchHead,
    cache: Cache,
}

/// State held while reading changed file blobs for `diff_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct DiffBlobsFetching {
    branch: BranchHead,
    base: BranchHead,
    changes: Vec<TreeChange>,
    cache: Cache,
}

/// Asynchronous read-only state machine for `diff_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum DiffStage {
    /// Waiting for `BranchView`.
    Heads,
    /// Reading differing directory trees between `base` and `branch`.
    Trees(Box<DiffTreesFetching>),
    /// Reading changed file blobs to compute unified line diffs.
    Blobs(Box<DiffBlobsFetching>),
}

impl DiffStage {
    /// Returns the artifact cache while reads are in flight.
    pub fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Trees(fetching) => Some(&mut fetching.cache),
            Self::Blobs(fetching) => Some(&mut fetching.cache),
            Self::Heads => None,
        }
    }
}

/// Starts `diff_branch` once `BranchView` answered the current heads.
pub fn start_diff(branch: Symbol, base: Symbol, heads: &BranchSnapshot) -> Result<DiffStage, Str> {
    let branch_head = head(heads, branch)?;
    let base_head = head(heads, base)?;
    Ok(DiffStage::Trees(Box::new(DiffTreesFetching { branch: branch_head, base: base_head, cache: Cache::default() })))
}

/// Steps the read-only `diff_branch` state machine once pending artifact reads have settled.
pub fn step_diff(stage: &mut DiffStage, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Next, Fault> {
    match stage {
        DiffStage::Heads => Ok(Next::Wait),
        DiffStage::Trees(fetching) => {
            if fetching.base.tree == fetching.branch.tree {
                let empty = BranchDiff {
                    branch: Str::copy_str(fetching.branch.head.as_str()),
                    base: Str::copy_str(fetching.base.head.as_str()),
                    files: Vec::new(),
                    total_added: 0,
                    total_removed: 0,
                };
                return Ok(answered(&empty));
            }
            let missing = collect_missing_trees(&fetching.cache, fetching.base.tree, fetching.branch.tree);
            if !missing.is_empty() {
                ask_trees(&mut fetching.cache, &missing, call, turn)?;
                return Ok(Next::Wait);
            }
            let changes = match diff(&fetching.cache, fetching.base.tree, fetching.branch.tree) {
                Ok(changes) => changes,
                Err(TreeError::Store(err)) => {
                    return Ok(Next::Refuse(text!("could not read branch tree: {err}")));
                }
                Err(err) => {
                    return Ok(Next::Refuse(text!("could not diff branch trees: {err}")));
                }
            };
            let limited: Vec<TreeChange> = changes.into_iter().take(MAX_DIFF_FILES).collect();
            let blob_refs = collect_needed_blobs(&fetching.cache, &limited);
            let branch = fetching.branch;
            let base = fetching.base;
            let mut cache = mem::take(&mut fetching.cache);
            if !blob_refs.is_empty() {
                ask_blobs(&mut cache, &blob_refs, call, turn)?;
                *stage = DiffStage::Blobs(Box::new(DiffBlobsFetching { branch, base, changes: limited, cache }));
                return Ok(Next::Wait);
            }
            let result = build_branch_diff(branch, base, &limited, &cache);
            Ok(answered(&result))
        }
        DiffStage::Blobs(fetching) => {
            let result = build_branch_diff(fetching.branch, fetching.base, &fetching.changes, &fetching.cache);
            Ok(answered(&result))
        }
    }
}

fn read_or_mark_missing(cache: &Cache, tree_ref: Option<Ref<Tree>>, missing: &mut BTreeSet<Ref<Tree>>) -> Option<Tree> {
    let reference = tree_ref?;
    cache.read_tree(reference).map_or_else(
        |_| {
            missing.insert(reference);
            None
        },
        Some,
    )
}

fn collect_missing_trees(cache: &Cache, from: Ref<Tree>, to: Ref<Tree>) -> Vec<Ref<Tree>> {
    let mut missing = BTreeSet::new();
    let mut stack = vec![(Some(from), Some(to))];
    while let Some((left, right)) = stack.pop() {
        if left == right {
            continue;
        }
        let left_tree = read_or_mark_missing(cache, left, &mut missing);
        let right_tree = read_or_mark_missing(cache, right, &mut missing);
        if (left.is_some() && left_tree.is_none()) || (right.is_some() && right_tree.is_none()) {
            continue;
        }
        match (left_tree, right_tree) {
            (Some(a), Some(b)) => {
                for (name, node_a) in &a.entries {
                    match (node_a, b.entries.get(name)) {
                        (Node::Directory(dir_a), Some(Node::Directory(dir_b))) if dir_a != dir_b => {
                            stack.push((Some(*dir_a), Some(*dir_b)));
                        }
                        (Node::Directory(dir_a), None) => stack.push((Some(*dir_a), None)),
                        (Node::Directory(dir_a), Some(other)) if !matches!(other, Node::Directory(_)) => {
                            stack.push((Some(*dir_a), None));
                        }
                        _ => {}
                    }
                }
                for (name, node_b) in &b.entries {
                    match (a.entries.get(name), node_b) {
                        (None, Node::Directory(dir_b)) => stack.push((None, Some(*dir_b))),
                        (Some(other), Node::Directory(dir_b)) if !matches!(other, Node::Directory(_)) => {
                            stack.push((None, Some(*dir_b)));
                        }
                        _ => {}
                    }
                }
            }
            (Some(a), None) => {
                for node in a.entries.values() {
                    if let Node::Directory(dir) = node {
                        stack.push((Some(*dir), None));
                    }
                }
            }
            (None, Some(b)) => {
                for node in b.entries.values() {
                    if let Node::Directory(dir) = node {
                        stack.push((None, Some(*dir)));
                    }
                }
            }
            (None, None) => {}
        }
    }
    missing.into_iter().collect()
}

fn ask_trees(cache: &mut Cache, trees: &[Ref<Tree>], call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<(), Fault> {
    for &tree in trees {
        if cache.has_tree(tree) {
            continue;
        }
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: tree.digest() }, &Reading { call, wanted: Wanted::Tree(tree) })?;
        cache.asked();
    }
    Ok(())
}

fn collect_needed_blobs(cache: &Cache, changes: &[TreeChange]) -> Vec<Ref<Blob>> {
    let mut needed = BTreeSet::new();
    for change in changes {
        match change {
            TreeChange::Added { node, .. } | TreeChange::Removed { node, .. } => {
                if let Some(blob) = file_blob(node) {
                    if !cache.has_blob(blob) {
                        needed.insert(blob);
                    }
                }
            }
            TreeChange::Modified { from, to, .. } => {
                if let Some(blob) = file_blob(from) {
                    if !cache.has_blob(blob) {
                        needed.insert(blob);
                    }
                }
                if let Some(blob) = file_blob(to) {
                    if !cache.has_blob(blob) {
                        needed.insert(blob);
                    }
                }
            }
        }
    }
    needed.into_iter().collect()
}

fn ask_blobs(cache: &mut Cache, blobs: &[Ref<Blob>], call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<(), Fault> {
    for &blob in blobs {
        if cache.has_blob(blob) {
            continue;
        }
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: blob.digest() }, &Reading { call, wanted: Wanted::Blob(blob) })?;
        cache.asked();
    }
    Ok(())
}

fn file_blob(node: &Node) -> Option<Ref<Blob>> {
    match node {
        Node::File(blob) | Node::Executable(blob) => Some(*blob),
        Node::Directory(_) | Node::Symlink(_) | Node::Link(_) => None,
    }
}

fn blob_utf8(cache: &Cache, blob: Option<Ref<Blob>>) -> Option<&str> {
    let reference = blob?;
    let loaded = cache.blob(reference)?;
    if loaded.0.len() > MAX_TEXT_BLOB_BYTES || loaded.0.contains(&0) {
        return None;
    }
    str::from_utf8(&loaded.0).ok()
}

fn build_branch_diff(branch: BranchHead, base: BranchHead, changes: &[TreeChange], cache: &Cache) -> BranchDiff {
    let mut files = Vec::new();
    let mut total_added = 0_u32;
    let mut total_removed = 0_u32;

    for change in changes {
        let path_str = Str::copy_str(change.path().as_str());
        let (status, old_blob, new_blob) = match change {
            TreeChange::Added { node, .. } => (BranchDiffStatus::Added, None, file_blob(node)),
            TreeChange::Removed { node, .. } => (BranchDiffStatus::Removed, file_blob(node), None),
            TreeChange::Modified { from, to, .. } => {
                let status = match (file_blob(from), file_blob(to)) {
                    (Some(_), Some(_)) => BranchDiffStatus::Modified,
                    _ => BranchDiffStatus::TypeChanged,
                };
                (status, file_blob(from), file_blob(to))
            }
        };

        let old_text = match old_blob {
            Some(_) => blob_utf8(cache, old_blob),
            None => Some(""),
        };
        let new_text = match new_blob {
            Some(_) => blob_utf8(cache, new_blob),
            None => Some(""),
        };

        let (added_lines, removed_lines, diff_lines) = match (old_text, new_text) {
            (Some(old_str), Some(new_str)) => {
                let patch = unified_diff(old_str, new_str, 3);
                let mut lines = Vec::new();
                lines.push(text!("diff --git a/{} b/{}", path_str.as_str(), path_str.as_str()));
                let old_header = if status == BranchDiffStatus::Added {
                    Str::from_static("--- /dev/null")
                } else {
                    text!("--- a/{}", path_str.as_str())
                };
                let new_header = if status == BranchDiffStatus::Removed {
                    Str::from_static("+++ /dev/null")
                } else {
                    text!("+++ b/{}", path_str.as_str())
                };
                lines.push(old_header);
                lines.push(new_header);
                for line in patch.patch.lines().take(MAX_DIFF_LINES_PER_FILE) {
                    lines.push(Str::copy_str(line));
                }
                (patch.added_lines, patch.removed_lines, lines)
            }
            _ => (
                0,
                0,
                vec![
                    text!("diff --git a/{} b/{}", path_str.as_str(), path_str.as_str()),
                    Str::from_static("Binary or non-file entry changed"),
                ],
            ),
        };

        total_added = total_added.saturating_add(added_lines);
        total_removed = total_removed.saturating_add(removed_lines);
        files.push(BranchDiffFile { path: path_str, status, added_lines, removed_lines, diff_lines });
    }

    BranchDiff {
        branch: Str::copy_str(branch.head.as_str()),
        base: Str::copy_str(base.head.as_str()),
        files,
        total_added,
        total_removed,
    }
}
