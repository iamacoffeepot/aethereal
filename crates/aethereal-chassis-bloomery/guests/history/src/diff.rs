//! Incremental Merkle tree diffing and bounded line-by-line text diff rendering for [`HistoryPanel`](crate::HistoryPanel).

use aethereal_bloomery_desk_ui::review::DiffLineKind;
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_tree::{Node, Tree};
use aethereal_data::{Digest, Str, text};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum line count per side for exact LCS line alignment before falling back to block diffing.
const MAX_LCS_LINES_PER_SIDE: usize = 160;

/// Maximum rendered diff lines kept in one file preview.
pub const MAX_DIFF_PREVIEW_LINES: usize = 400;

/// Optional Merkle tree reference without `Option<T>` in struct fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TreeSlot {
    #[default]
    Absent,
    Ref(Ref<Tree>),
}

/// Optional file blob reference without `Option<T>` in struct fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BlobSlot {
    #[default]
    Absent,
    Ref(Ref<Blob>),
}

/// Change status of one file between a commit's parent tree and the commit's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChangeKind {
    Added,
    Modified,
    Removed,
}

impl FileChangeKind {
    /// Single-character badge rendered beside changed file paths.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Removed => "D",
        }
    }
}

/// One changed file discovered by walking two Merkle trees from `Journal`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFileChange {
    pub path: Str,
    pub kind: FileChangeKind,
    pub before: BlobSlot,
    pub after: BlobSlot,
}

/// One rendered line in the commit diff inspector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLineRow {
    pub id: u64,
    pub kind: DiffLineKind,
    pub gutter: Str,
    pub body: Str,
}

/// Result of walking two trees against a local `Digest -> Tree` cache.
#[derive(Debug, Default)]
pub struct TreeDiffWalk {
    pub changes: Vec<CommitFileChange>,
    pub missing_trees: Vec<Digest>,
}

/// Walks `from` and `to` using already-fetched `trees`, collecting file changes and any subtree digests still needed
/// from `Journal::ReadArtifact`. Identical subtree references are skipped without reading them.
#[must_use]
pub fn walk_tree_diff(trees: &BTreeMap<Digest, Tree>, from: TreeSlot, to: TreeSlot) -> TreeDiffWalk {
    let mut walk = TreeDiffWalk::default();
    let mut seen_missing = BTreeSet::new();
    walk_pair(trees, "", from, to, &mut walk, &mut seen_missing);
    walk
}

fn walk_pair(
    trees: &BTreeMap<Digest, Tree>,
    prefix: &str,
    from: TreeSlot,
    to: TreeSlot,
    walk: &mut TreeDiffWalk,
    seen_missing: &mut BTreeSet<Digest>,
) {
    if from == to {
        return;
    }
    let mut missing = false;
    let from_tree = match from {
        TreeSlot::Absent => None,
        TreeSlot::Ref(tree_ref) => match trees.get(&tree_ref.digest()) {
            Some(tree) => Some(tree),
            None => {
                if seen_missing.insert(tree_ref.digest()) {
                    walk.missing_trees.push(tree_ref.digest());
                }
                missing = true;
                None
            }
        },
    };
    let to_tree = match to {
        TreeSlot::Absent => None,
        TreeSlot::Ref(tree_ref) => match trees.get(&tree_ref.digest()) {
            Some(tree) => Some(tree),
            None => {
                if seen_missing.insert(tree_ref.digest()) {
                    walk.missing_trees.push(tree_ref.digest());
                }
                missing = true;
                None
            }
        },
    };
    if missing {
        return;
    }

    let mut names = BTreeSet::new();
    if let Some(tree) = from_tree {
        for name in tree.entries.keys() {
            names.insert(name.as_str());
        }
    }
    if let Some(tree) = to_tree {
        for name in tree.entries.keys() {
            names.insert(name.as_str());
        }
    }

    for name in names {
        let child_path = if prefix.is_empty() {
            Str::copy_str(name)
        } else {
            text!("{prefix}/{name}")
        };
        let old_node = from_tree.and_then(|tree| tree.get(name));
        let new_node = to_tree.and_then(|tree| tree.get(name));
        if old_node == new_node {
            continue;
        }
        match (old_node, new_node) {
            (Some(Node::Directory(old_dir)), Some(Node::Directory(new_dir))) => {
                walk_pair(
                    trees,
                    child_path.as_str(),
                    TreeSlot::Ref(*old_dir),
                    TreeSlot::Ref(*new_dir),
                    walk,
                    seen_missing,
                );
            }
            (None, Some(Node::Directory(new_dir))) => {
                walk_pair(trees, child_path.as_str(), TreeSlot::Absent, TreeSlot::Ref(*new_dir), walk, seen_missing);
            }
            (Some(Node::Directory(old_dir)), None) => {
                walk_pair(trees, child_path.as_str(), TreeSlot::Ref(*old_dir), TreeSlot::Absent, walk, seen_missing);
            }
            (None, Some(new_node)) => {
                walk.changes.push(CommitFileChange {
                    path: child_path,
                    kind: FileChangeKind::Added,
                    before: BlobSlot::Absent,
                    after: node_blob_slot(new_node),
                });
            }
            (Some(old_node), None) => {
                walk.changes.push(CommitFileChange {
                    path: child_path,
                    kind: FileChangeKind::Removed,
                    before: node_blob_slot(old_node),
                    after: BlobSlot::Absent,
                });
            }
            (Some(old_node), Some(new_node)) => {
                if let Some(old_dir) = old_node.directory() {
                    walk_pair(trees, child_path.as_str(), TreeSlot::Ref(old_dir), TreeSlot::Absent, walk, seen_missing);
                }
                if let Some(new_dir) = new_node.directory() {
                    walk_pair(trees, child_path.as_str(), TreeSlot::Absent, TreeSlot::Ref(new_dir), walk, seen_missing);
                }
                if old_node.directory().is_none() || new_node.directory().is_none() {
                    walk.changes.push(CommitFileChange {
                        path: child_path,
                        kind: FileChangeKind::Modified,
                        before: node_blob_slot(old_node),
                        after: node_blob_slot(new_node),
                    });
                }
            }
            (None, None) => {}
        }
    }
}

const fn node_blob_slot(node: &Node) -> BlobSlot {
    match node.blob() {
        Some(blob) => BlobSlot::Ref(blob),
        None => BlobSlot::Absent,
    }
}

/// Computes bounded unified diff lines between `before` and `after` UTF-8 text snapshots.
#[must_use]
pub fn compute_text_diff(before: &str, after: &str, max_lines: usize) -> Vec<DiffLineRow> {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let mut rows = Vec::new();
    let mut next_id = 1_u64;

    if old_lines.len() <= MAX_LCS_LINES_PER_SIDE && new_lines.len() <= MAX_LCS_LINES_PER_SIDE {
        let m = old_lines.len();
        let n = new_lines.len();
        let width = n + 1;
        let mut dp = vec![0_u32; (m + 1) * width];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                let value = if old_lines[i] == new_lines[j] {
                    dp[(i + 1) * width + (j + 1)] + 1
                } else {
                    dp[(i + 1) * width + j].max(dp[i * width + (j + 1)])
                };
                dp[i * width + j] = value;
            }
        }
        let mut i = 0;
        let mut j = 0;
        while (i < m || j < n) && rows.len() < max_lines {
            if i < m && j < n && old_lines[i] == new_lines[j] {
                rows.push(DiffLineRow {
                    id: next_id,
                    kind: DiffLineKind::Context,
                    gutter: text!("{:>3} {:>3} ", i + 1, j + 1),
                    body: Str::copy_str(old_lines[i]),
                });
                next_id += 1;
                i += 1;
                j += 1;
            } else if j < n && (i == m || dp[i * width + (j + 1)] >= dp[(i + 1) * width + j]) {
                rows.push(DiffLineRow {
                    id: next_id,
                    kind: DiffLineKind::Added,
                    gutter: text!("    {:>3}+", j + 1),
                    body: Str::copy_str(new_lines[j]),
                });
                next_id += 1;
                j += 1;
            } else {
                rows.push(DiffLineRow {
                    id: next_id,
                    kind: DiffLineKind::Removed,
                    gutter: text!("{:>3}    -", i + 1),
                    body: Str::copy_str(old_lines[i]),
                });
                next_id += 1;
                i += 1;
            }
        }
    } else {
        for (idx, line) in old_lines.iter().enumerate() {
            if rows.len() >= max_lines / 2 {
                break;
            }
            rows.push(DiffLineRow {
                id: next_id,
                kind: DiffLineKind::Removed,
                gutter: text!("{:>3}    -", idx + 1),
                body: Str::copy_str(line),
            });
            next_id += 1;
        }
        for (idx, line) in new_lines.iter().enumerate() {
            if rows.len() >= max_lines {
                break;
            }
            rows.push(DiffLineRow {
                id: next_id,
                kind: DiffLineKind::Added,
                gutter: text!("    {:>3}+", idx + 1),
                body: Str::copy_str(line),
            });
            next_id += 1;
        }
    }

    if rows.is_empty() {
        rows.push(DiffLineRow {
            id: 1,
            kind: DiffLineKind::Hunk,
            gutter: Str::from_static("   info "),
            body: Str::from_static("No textual differences"),
        });
    }
    rows
}

/// Formats a short 10-hex-character commit or artifact digest prefix for compact timeline rows.
#[must_use]
pub fn short_digest(digest: Digest) -> Str {
    let hex = text!("{digest}");
    let slice = hex.as_str().get(..10).unwrap_or(hex.as_str());
    Str::copy_str(slice)
}
