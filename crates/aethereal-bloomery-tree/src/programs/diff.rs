//! `DiffTrees`: Merkle structural diff with bounded unified line patches.

use super::fetched::Fetched;
use super::patch::{count_diff_lines, unified_diff};
use super::{BLOB_BATCH_SIZE, EntryKind, fault, text_blob};
use crate::diff::child;
use crate::{MemoryError, Node, Tree, TreeChange, TreePath, TreeRead, diff, lookup};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, ProgramMode, program};
use aethereal_data::{Plain, Str};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::iter;

/// Default unified diff context lines.
const DEFAULT_CONTEXT_LINES: u32 = 3;
/// Maximum unified diff context lines.
const MAX_CONTEXT_LINES: u32 = 10;
/// Default byte budget across all unified patches in one `diff_trees` response.
const DEFAULT_MAX_PATCH_BYTES: u32 = 32 * 1024;
/// Hard ceiling on unified patch bytes in one `diff_trees` response.
const MAX_ALLOWED_PATCH_BYTES: u32 = 48 * 1024;

/// The two trees [`DiffTrees`] compares, and optional path/patch controls.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.diff_trees_input")]
pub struct DiffTreesInput {
    /// The older tree.
    pub base: Ref<Tree>,
    /// The newer tree.
    pub target: Ref<Tree>,
    /// Optional file or directory path to scope the diff to.
    pub path: Option<TreePath>,
    /// Whether to include unified line patches for changed text files (`true` by default).
    pub include_patch: Option<bool>,
    /// Number of unchanged context lines around each hunk (`3` by default, capped at `10`).
    pub context_lines: Option<u32>,
    /// Maximum total bytes of unified patches returned (`32768` by default, capped at `49152`).
    pub max_patch_bytes: Option<u32>,
}

/// Whether a path was added, modified, or removed between `base` and `target`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.change_status")]
pub enum ChangeStatus {
    /// Present only in `target`.
    Added,
    /// Present in both `base` and `target` with different contents or kind.
    Modified,
    /// Present only in `base`.
    Removed,
}

/// One changed path reported by [`DiffTrees`], with optional line counts and unified patch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.diff_file")]
pub struct DiffFile {
    /// Changed path from the tree's root.
    pub path: TreePath,
    /// Whether the path was added, modified, or removed.
    pub status: ChangeStatus,
    /// Entry kind (`target`'s kind for `Added`/`Modified`, `base`'s kind for `Removed`).
    pub kind: EntryKind,
    /// Lines added (0 when `include_patch` is false, non-file, binary, or truncated).
    pub added_lines: u32,
    /// Lines removed (0 when `include_patch` is false, non-file, binary, or truncated).
    pub removed_lines: u32,
    /// Whether either side was binary, non-UTF-8, or exceeded the text blob limit.
    pub binary: bool,
    /// Unified diff hunks (`@@ -old,count +new,count @@`), omitted when `include_patch` is false, non-text, or capped.
    pub patch: Option<Str>,
}

/// What changed from one tree to another.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.diff_trees_output")]
pub struct DiffTreesOutput {
    /// Every changed path in canonical walk order, with optional unified patches.
    pub files: Vec<DiffFile>,
    /// Whether one or more file patches were omitted or trimmed to fit `max_patch_bytes`.
    pub truncated: bool,
}

/// Compares two trees (the session's baseline and current workspace), returning each added, modified, or removed path
/// with its kind, added/removed line counts, and unified line diff hunks (bounded by `max_patch_bytes`, default
/// 32 KiB). Pass optional `path` to scope to one file or subtree, `include_patch: false` for a fast path-only summary,
/// and `context_lines` (default 3).
#[program(name = "bloomery.tree.diff_trees")]
pub async fn diff_trees(input: &DiffTreesInput, env: &mut Env<_>) -> Result<DiffTreesOutput, FaultError> {
    diff_trees_in(
        env,
        Some(input.base),
        input.target,
        input.path.as_ref(),
        input.include_patch,
        input.context_lines,
        input.max_patch_bytes,
    )
    .await
}

/// Compares `base` (`None` for a root commit with no parent) to `target`, returning changed paths and optional unified
/// line diffs bounded by `max_patch_bytes`.
pub async fn diff_trees_in<M: ProgramMode>(
    env: &mut Env<M>,
    base: Option<Ref<Tree>>,
    target: Ref<Tree>,
    path: Option<&TreePath>,
    include_patch: Option<bool>,
    context_lines: Option<u32>,
    max_patch_bytes: Option<u32>,
) -> Result<DiffTreesOutput, FaultError> {
    let include_patch = include_patch.unwrap_or(true);
    let context_lines = context_lines.unwrap_or(DEFAULT_CONTEXT_LINES).min(MAX_CONTEXT_LINES);
    let max_patch_bytes =
        usize::try_from(max_patch_bytes.unwrap_or(DEFAULT_MAX_PATCH_BYTES).clamp(1, MAX_ALLOWED_PATCH_BYTES))
            .unwrap_or(32 * 1024);

    let changes = match base {
        Some(base_tree) => collect_changes(env, base_tree, target, path).await?,
        None => collect_root_changes(env, target, path).await?,
    };
    if changes.is_empty() {
        return Ok(DiffTreesOutput { files: Vec::new(), truncated: false });
    }

    if !include_patch {
        let files = changes.iter().map(summary_of).collect();
        return Ok(DiffTreesOutput { files, truncated: false });
    }

    build_patched_output(env, &changes, context_lines, max_patch_bytes).await
}

/// Collects every entry of `target` (or beneath `scope`) as `TreeChange::Added`, for a root commit with no parent.
async fn collect_root_changes<M: ProgramMode>(
    env: &mut Env<M>,
    target: Ref<Tree>,
    scope: Option<&TreePath>,
) -> Result<Vec<TreeChange>, FaultError> {
    let mut fetched = Fetched::new();
    let mut out = Vec::new();
    let Some(scope_path) = scope else {
        walk_whole(env, &mut fetched, None, target, WholeSide::Added, &mut out).await?;
        return Ok(out);
    };

    fetched.fetch_path(env, target, scope_path.parent().as_ref()).await?;
    let Some(node) = lookup(&fetched, target, scope_path).map_err(fault)? else {
        return Ok(out);
    };
    out.push(TreeChange::Added { path: scope_path.clone(), node: node.clone() });
    if let Node::Directory(dir) = node {
        walk_whole(env, &mut fetched, Some(scope_path), dir, WholeSide::Added, &mut out).await?;
    }

    Ok(out)
}

/// Collects structural [`TreeChange`]s between `base` and `target`, optionally scoped to `scope`.
async fn collect_changes<M: ProgramMode>(
    env: &mut Env<M>,
    base: Ref<Tree>,
    target: Ref<Tree>,
    scope: Option<&TreePath>,
) -> Result<Vec<TreeChange>, FaultError> {
    if base == target {
        return Ok(Vec::new());
    }

    let mut fetched = Fetched::new();
    let Some(scope_path) = scope else {
        let mut level = alloc::vec![Pending::Compare(base, target)];
        while !level.is_empty() {
            fetched.fetch_all(env, level.iter().flat_map(Pending::trees)).await?;
            let mut next = Vec::new();
            for pending in level {
                pending.beneath(&fetched, &mut next).map_err(fault)?;
            }
            level = next;
        }
        return diff(&fetched, base, target).map_err(fault);
    };

    fetched.fetch_path(env, base, scope_path.parent().as_ref()).await?;
    fetched.fetch_path(env, target, scope_path.parent().as_ref()).await?;
    let base_node = lookup(&fetched, base, scope_path).map_err(fault)?;
    let target_node = lookup(&fetched, target, scope_path).map_err(fault)?;

    match (base_node, target_node) {
        (None, None) => Ok(Vec::new()),
        (Some(was), Some(is)) if was == is => Ok(Vec::new()),
        (Some(Node::Directory(from)), Some(Node::Directory(to))) => {
            let mut level = alloc::vec![Pending::Compare(from, to)];
            while !level.is_empty() {
                fetched.fetch_all(env, level.iter().flat_map(Pending::trees)).await?;
                let mut next = Vec::new();
                for pending in level {
                    pending.beneath(&fetched, &mut next).map_err(fault)?;
                }
                level = next;
            }
            let sub_changes = diff(&fetched, from, to).map_err(fault)?;
            prefix_changes(scope_path, sub_changes)
        }
        (was, is) => {
            let mut out = Vec::new();
            match (&was, &is) {
                (None, Some(node)) => out.push(TreeChange::Added { path: scope_path.clone(), node: node.clone() }),
                (Some(node), None) => out.push(TreeChange::Removed { path: scope_path.clone(), node: node.clone() }),
                (Some(from), Some(to)) => {
                    out.push(TreeChange::Modified { path: scope_path.clone(), from: from.clone(), to: to.clone() });
                }
                (None, None) => {}
            }
            if let Some(Node::Directory(dir)) = was {
                walk_whole(env, &mut fetched, Some(scope_path), dir, WholeSide::Removed, &mut out).await?;
            }
            if let Some(Node::Directory(dir)) = is {
                walk_whole(env, &mut fetched, Some(scope_path), dir, WholeSide::Added, &mut out).await?;
            }
            Ok(out)
        }
    }
}

/// Whether a whole subtree exists only on the `Added` or `Removed` side.
#[derive(Debug, Clone, Copy)]
enum WholeSide {
    /// Only in `target`.
    Added,
    /// Only in `base`.
    Removed,
}

/// Reports every entry beneath `root_dir` at `prefix` as added or removed, fetching one level at a time.
async fn walk_whole<M: ProgramMode>(
    env: &mut Env<M>,
    fetched: &mut Fetched,
    prefix: Option<&TreePath>,
    root_dir: Ref<Tree>,
    side: WholeSide,
    out: &mut Vec<TreeChange>,
) -> Result<(), FaultError> {
    fetched.fetch(env, root_dir).await?;
    let mut level = alloc::vec![(prefix.cloned(), root_dir)];
    let mut collected = Vec::new();

    while !level.is_empty() {
        let mut next = Vec::new();
        for (dir_path, dir_ref) in level {
            let tree = fetched.read_tree(dir_ref).map_err(fault)?;
            for (name, node) in tree.entries {
                let entry_path = child::<MemoryError>(dir_path.as_ref(), &name).map_err(fault)?;
                if let Some(sub) = node.directory() {
                    next.push((Some(entry_path.clone()), sub));
                }
                let change = match side {
                    WholeSide::Added => TreeChange::Added { path: entry_path, node },
                    WholeSide::Removed => TreeChange::Removed { path: entry_path, node },
                };
                collected.push(change);
            }
        }
        if !next.is_empty() {
            fetched.fetch_all(env, next.iter().map(|(_, sub)| *sub)).await?;
        }
        level = next;
    }

    collected.sort_unstable_by(|left, right| left.path().cmp(right.path()));
    out.extend(collected);
    Ok(())
}

/// Prefixes every relative [`TreeChange`] under `prefix`.
fn prefix_changes(prefix: &TreePath, changes: Vec<TreeChange>) -> Result<Vec<TreeChange>, FaultError> {
    let mut out = Vec::with_capacity(changes.len());
    for change in changes {
        let joined = TreePath::parse(&alloc::format!("{prefix}/{}", change.path())).map_err(fault)?;
        out.push(match change {
            TreeChange::Added { node, .. } => TreeChange::Added { path: joined, node },
            TreeChange::Modified { from, to, .. } => TreeChange::Modified { path: joined, from, to },
            TreeChange::Removed { node, .. } => TreeChange::Removed { path: joined, node },
        });
    }

    Ok(out)
}

/// Summary-only [`DiffFile`] without fetching any file blobs.
fn summary_of(change: &TreeChange) -> DiffFile {
    match change {
        TreeChange::Added { path, node } => DiffFile {
            path: path.clone(),
            status: ChangeStatus::Added,
            kind: EntryKind::of(node),
            added_lines: 0,
            removed_lines: 0,
            binary: false,
            patch: None,
        },
        TreeChange::Modified { path, to, .. } => DiffFile {
            path: path.clone(),
            status: ChangeStatus::Modified,
            kind: EntryKind::of(to),
            added_lines: 0,
            removed_lines: 0,
            binary: false,
            patch: None,
        },
        TreeChange::Removed { path, node } => DiffFile {
            path: path.clone(),
            status: ChangeStatus::Removed,
            kind: EntryKind::of(node),
            added_lines: 0,
            removed_lines: 0,
            binary: false,
            patch: None,
        },
    }
}

/// Blob pair `(old_blob, new_blob)` needed to patch a single [`TreeChange`], if either side is a file.
const fn blob_pair(change: &TreeChange) -> (Option<Ref<Blob>>, Option<Ref<Blob>>) {
    match change {
        TreeChange::Added { node: Node::File(blob) | Node::Executable(blob), .. } => (None, Some(*blob)),
        TreeChange::Removed { node: Node::File(blob) | Node::Executable(blob), .. } => (Some(*blob), None),
        TreeChange::Modified { from, to, .. } => {
            let old = match from {
                Node::File(blob) | Node::Executable(blob) => Some(*blob),
                _ => None,
            };
            let new = match to {
                Node::File(blob) | Node::Executable(blob) => Some(*blob),
                _ => None,
            };
            (old, new)
        }
        _ => (None, None),
    }
}

/// Fetches changed file blobs in bounded batches and attaches unified patches up to `max_patch_bytes`.
async fn build_patched_output<M: ProgramMode>(
    env: &mut Env<M>,
    changes: &[TreeChange],
    context_lines: u32,
    max_patch_bytes: usize,
) -> Result<DiffTreesOutput, FaultError> {
    let mut files = Vec::with_capacity(changes.len());
    let mut blobs: BTreeMap<Ref<Blob>, Blob> = BTreeMap::new();
    let mut used_bytes = 0usize;
    let mut truncated = false;
    let mut index = 0usize;

    while index < changes.len() {
        // Prefetch up to BLOB_BATCH_SIZE unique blobs starting from `index`.
        let mut to_fetch: Vec<Ref<Blob>> = Vec::new();
        let mut lookahead = index;
        while lookahead < changes.len() && to_fetch.len() < BLOB_BATCH_SIZE {
            let (old_ref, new_ref) = blob_pair(&changes[lookahead]);
            for blob_ref in old_ref.into_iter().chain(new_ref) {
                if !blobs.contains_key(&blob_ref) && !to_fetch.contains(&blob_ref) {
                    to_fetch.push(blob_ref);
                }
            }
            lookahead += 1;
        }
        if !to_fetch.is_empty() {
            let fetched_blobs = env.read_all(&to_fetch).await;
            for (blob_ref, result) in to_fetch.into_iter().zip(fetched_blobs) {
                blobs.insert(blob_ref, result?);
            }
        }

        let batch_end = lookahead.max(index + 1);
        for change in &changes[index..batch_end] {
            let mut file = summary_of(change);
            let (old_ref, new_ref) = blob_pair(change);
            if old_ref.is_none() && new_ref.is_none() {
                files.push(file);
                continue;
            }
            let old_text = old_ref.map_or(Some(""), |blob_ref| blobs.get(&blob_ref).and_then(text_blob));
            let new_text = new_ref.map_or(Some(""), |blob_ref| blobs.get(&blob_ref).and_then(text_blob));
            let (Some(old_str), Some(new_str)) = (old_text, new_text) else {
                file.binary = true;
                files.push(file);
                continue;
            };

            if truncated {
                let (added_lines, removed_lines) = count_diff_lines(old_str, new_str);
                file.added_lines = added_lines;
                file.removed_lines = removed_lines;
                files.push(file);
                continue;
            }

            let diffed = unified_diff(old_str, new_str, context_lines);
            file.added_lines = diffed.added_lines;
            file.removed_lines = diffed.removed_lines;

            if !diffed.patch.is_empty() {
                let remaining = max_patch_bytes.saturating_sub(used_bytes);
                if diffed.patch.len() <= remaining {
                    used_bytes += diffed.patch.len();
                    file.patch = Some(Str::from_owned(diffed.patch));
                } else if used_bytes == 0 {
                    // First patch alone exceeds budget: trim cleanly at a line boundary so caller still gets useful hunks.
                    let trimmed = trim_at_line_boundary(&diffed.patch, max_patch_bytes);
                    used_bytes = max_patch_bytes;
                    file.patch = Some(Str::from_owned(trimmed));
                    truncated = true;
                } else {
                    truncated = true;
                }
            }
            files.push(file);
        }

        // Release blobs from this batch once processed so linear memory stays bounded.
        blobs.clear();
        index = batch_end;
    }

    Ok(DiffTreesOutput { files, truncated })
}

/// Trims `text` to at most `max_bytes` on a UTF-8 line boundary (or character boundary for a single oversized line).
fn trim_at_line_boundary(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return String::from(text);
    }
    let prefix = &text[..text.floor_char_boundary(max_bytes)];
    let cut = prefix.rfind('\n').map_or(prefix.len(), |newline| newline + 1);

    String::from(&text[..cut])
}

/// Directories a diff reads, on a level of its walk.
#[derive(Debug, Clone, Copy)]
enum Pending {
    /// Two different directories at one path, compared entry by entry.
    Compare(Ref<Tree>, Ref<Tree>),
    /// A directory only one tree holds at a path, every entry beneath it reported.
    Whole(Ref<Tree>),
}

impl Pending {
    /// The directories it reads.
    fn trees(&self) -> impl Iterator<Item = Ref<Tree>> {
        let (first, second) = match *self {
            Self::Compare(older, newer) => (older, Some(newer)),
            Self::Whole(tree) => (tree, None),
        };

        iter::once(first).chain(second)
    }

    /// Adds to `next` the directories a diff reads beneath it, from `fetched`, which holds its own.
    fn beneath<S: TreeRead>(self, fetched: &S, next: &mut Vec<Self>) -> Result<(), S::Error> {
        let (older, newer) = match self {
            Self::Compare(older, newer) => (fetched.read_tree(older)?, fetched.read_tree(newer)?),
            Self::Whole(tree) => {
                let tree = fetched.read_tree(tree)?;
                next.extend(tree.entries.values().filter_map(Node::directory).map(Self::Whole));
                return Ok(());
            }
        };

        for (name, was) in &older.entries {
            match (was, newer.get(name)) {
                (was, Some(is)) if was == is => {}
                (Node::Directory(from), Some(Node::Directory(to))) => next.push(Self::Compare(*from, *to)),
                // The entry changed kind, or is gone: what is beneath either side's directory is reported whole.
                (was, is) => {
                    next.extend(was.directory().map(Self::Whole));
                    next.extend(is.and_then(Node::directory).map(Self::Whole));
                }
            }
        }
        let added = newer.entries.iter().filter(|(name, _)| older.get(name).is_none());
        next.extend(added.filter_map(|(_, node)| node.directory()).map(Self::Whole));

        Ok(())
    }
}

#[cfg(feature = "vault")]
pub use vault_diff::{diff_trees_in_vault, find_enclosing_crate_dir_in_vault};

#[cfg(feature = "vault")]
mod vault_diff {
    use super::{
        BLOB_BATCH_SIZE, DEFAULT_CONTEXT_LINES, DEFAULT_MAX_PATCH_BYTES, MAX_ALLOWED_PATCH_BYTES, MAX_CONTEXT_LINES,
        Pending, WholeSide, blob_pair, prefix_changes, summary_of, trim_at_line_boundary,
    };
    use crate::diff::child;
    use crate::programs::patch::{count_diff_lines, unified_diff};
    use crate::programs::{DiffTreesOutput, fault, text_blob};
    use crate::{MemoryError, Node, Tree, TreeChange, TreePath, TreeRead, diff, lookup};
    use aethereal_bloomery_journal::{Blob, Found, Ref, Stored, Vault};
    use aethereal_bloomery_program::FaultError;
    use aethereal_data::{Budget, Digest, Kind, KindId, Plain, Str, from_bytes, text, verify_framed};
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use alloc::vec::Vec;

    const VAULT_DECODE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

    fn decode_vault_entry<T: Kind + Plain>(digest: Digest, found: Found<Stored>) -> Result<T, FaultError> {
        let stored = match found {
            Found::Found(stored) => stored,
            Found::Missing => return Err(FaultError::new(text!("missing artifact {digest} in vault"))),
        };
        let payload = verify_framed(&stored.framed, digest, T::KEY, KindId::of::<T>())
            .map_err(|_| FaultError::new(text!("corrupt or mismatched artifact {digest} in vault")))?;
        from_bytes::<T>(payload, &mut Budget::new(VAULT_DECODE_BUDGET_BYTES))
            .map_err(|error| FaultError::new(text!("failed to decode vault artifact {digest}: {error}")))
    }

    struct VaultFetched {
        trees: BTreeMap<Ref<Tree>, Tree>,
    }

    impl VaultFetched {
        const fn new() -> Self {
            Self { trees: BTreeMap::new() }
        }

        async fn fetch(&mut self, vault: &dyn Vault, reference: Ref<Tree>) -> Result<(), FaultError> {
            if self.trees.contains_key(&reference) {
                return Ok(());
            }
            let found = vault
                .read_artifact(reference.digest())
                .await
                .map_err(|_| FaultError::new(text!("vault read error for {}", reference.digest())))?;
            let tree: Tree = decode_vault_entry(reference.digest(), found)?;
            self.trees.insert(reference, tree);
            Ok(())
        }

        async fn fetch_all(
            &mut self,
            vault: &dyn Vault,
            refs: impl IntoIterator<Item = Ref<Tree>>,
        ) -> Result<(), FaultError> {
            for reference in refs {
                self.fetch(vault, reference).await?;
            }
            Ok(())
        }

        async fn fetch_path(
            &mut self,
            vault: &dyn Vault,
            root: Ref<Tree>,
            dir: Option<&TreePath>,
        ) -> Result<(), FaultError> {
            self.fetch(vault, root).await?;
            let Some(dir) = dir else {
                return Ok(());
            };
            let mut current = root;
            for segment in dir.segments() {
                let next = {
                    let Some(tree) = self.trees.get(&current) else {
                        return Ok(());
                    };
                    tree.entries
                        .iter()
                        .find(|(name, _)| name.as_str() == segment)
                        .and_then(|(_, node)| node.directory())
                };
                let Some(next) = next else {
                    return Ok(());
                };
                self.fetch(vault, next).await?;
                current = next;
            }
            Ok(())
        }
    }

    impl TreeRead for VaultFetched {
        type Error = MemoryError;

        fn read_tree(&self, reference: Ref<Tree>) -> Result<Tree, Self::Error> {
            self.trees.get(&reference).cloned().ok_or(MemoryError::Missing { digest: reference.digest() })
        }
    }

    /// Walks up from `file_path` inside `root` in `vault` to find the nearest enclosing directory holding `Cargo.toml`.
    pub async fn find_enclosing_crate_dir_in_vault(
        vault: &dyn Vault,
        root: Ref<Tree>,
        file_path: &TreePath,
    ) -> Result<Option<Str>, FaultError> {
        let mut fetched = VaultFetched::new();
        let mut dir = file_path.parent();
        loop {
            fetched.fetch_path(vault, root, dir.as_ref()).await?;
            let manifest_path = match &dir {
                Some(prefix) => TreePath::parse(&alloc::format!("{prefix}/Cargo.toml")).map_err(fault)?,
                None => TreePath::parse("Cargo.toml").map_err(fault)?,
            };
            if let Some(Node::File(_) | Node::Executable(_)) = lookup(&fetched, root, &manifest_path).map_err(fault)? {
                return Ok(Some(dir.map_or_else(Str::empty, |p| Str::copy_str(p.as_str()))));
            }
            match dir {
                Some(current) => dir = current.parent(),
                None => return Ok(None),
            }
        }
    }

    /// Compares `base` (`None` for a root commit with no parent) to `target` directly over a host [`Vault`], returning
    /// changed paths and bounded unified line diffs.
    pub async fn diff_trees_in_vault(
        vault: &dyn Vault,
        base: Option<Ref<Tree>>,
        target: Ref<Tree>,
        path: Option<&TreePath>,
        include_patch: Option<bool>,
        context_lines: Option<u32>,
        max_patch_bytes: Option<u32>,
    ) -> Result<DiffTreesOutput, FaultError> {
        let include_patch = include_patch.unwrap_or(true);
        let context_lines = context_lines.unwrap_or(DEFAULT_CONTEXT_LINES).min(MAX_CONTEXT_LINES);
        let max_patch_bytes =
            usize::try_from(max_patch_bytes.unwrap_or(DEFAULT_MAX_PATCH_BYTES).clamp(1, MAX_ALLOWED_PATCH_BYTES))
                .unwrap_or(32 * 1024);

        let changes = match base {
            Some(base_tree) => collect_changes_vault(vault, base_tree, target, path).await?,
            None => collect_root_changes_vault(vault, target, path).await?,
        };
        if changes.is_empty() {
            return Ok(DiffTreesOutput { files: Vec::new(), truncated: false });
        }
        if !include_patch {
            let files = changes.iter().map(summary_of).collect();
            return Ok(DiffTreesOutput { files, truncated: false });
        }

        let mut files = Vec::with_capacity(changes.len());
        let mut blobs: BTreeMap<Ref<Blob>, Blob> = BTreeMap::new();
        let mut used_bytes = 0usize;
        let mut truncated = false;
        let mut index = 0usize;

        while index < changes.len() {
            let mut to_fetch: Vec<Ref<Blob>> = Vec::new();
            let mut lookahead = index;
            while lookahead < changes.len() && to_fetch.len() < BLOB_BATCH_SIZE {
                let (old_ref, new_ref) = blob_pair(&changes[lookahead]);
                for blob_ref in old_ref.into_iter().chain(new_ref) {
                    if !blobs.contains_key(&blob_ref) && !to_fetch.contains(&blob_ref) {
                        to_fetch.push(blob_ref);
                    }
                }
                lookahead += 1;
            }
            for blob_ref in to_fetch {
                let found = vault
                    .read_artifact(blob_ref.digest())
                    .await
                    .map_err(|_| FaultError::new(text!("vault read error for {}", blob_ref.digest())))?;
                let blob: Blob = decode_vault_entry(blob_ref.digest(), found)?;
                blobs.insert(blob_ref, blob);
            }

            let batch_end = lookahead.max(index + 1);
            for change in &changes[index..batch_end] {
                let mut file = summary_of(change);
                let (old_ref, new_ref) = blob_pair(change);
                if old_ref.is_none() && new_ref.is_none() {
                    files.push(file);
                    continue;
                }
                let old_text = old_ref.map_or(Some(""), |blob_ref| blobs.get(&blob_ref).and_then(text_blob));
                let new_text = new_ref.map_or(Some(""), |blob_ref| blobs.get(&blob_ref).and_then(text_blob));
                let (Some(old_str), Some(new_str)) = (old_text, new_text) else {
                    file.binary = true;
                    files.push(file);
                    continue;
                };

                if truncated {
                    let (added_lines, removed_lines) = count_diff_lines(old_str, new_str);
                    file.added_lines = added_lines;
                    file.removed_lines = removed_lines;
                    files.push(file);
                    continue;
                }

                let diffed = unified_diff(old_str, new_str, context_lines);
                file.added_lines = diffed.added_lines;
                file.removed_lines = diffed.removed_lines;
                if !diffed.patch.is_empty() {
                    let remaining = max_patch_bytes.saturating_sub(used_bytes);
                    if diffed.patch.len() <= remaining {
                        used_bytes += diffed.patch.len();
                        file.patch = Some(Str::from_owned(diffed.patch));
                    } else if used_bytes == 0 {
                        let trimmed = trim_at_line_boundary(&diffed.patch, max_patch_bytes);
                        used_bytes = max_patch_bytes;
                        file.patch = Some(Str::from_owned(trimmed));
                        truncated = true;
                    } else {
                        truncated = true;
                    }
                }
                files.push(file);
            }

            blobs.clear();
            index = batch_end;
        }

        Ok(DiffTreesOutput { files, truncated })
    }

    async fn collect_root_changes_vault(
        vault: &dyn Vault,
        target: Ref<Tree>,
        scope: Option<&TreePath>,
    ) -> Result<Vec<TreeChange>, FaultError> {
        let mut fetched = VaultFetched::new();
        let mut out = Vec::new();
        let Some(scope_path) = scope else {
            walk_whole_vault(vault, &mut fetched, None, target, WholeSide::Added, &mut out).await?;
            return Ok(out);
        };
        fetched.fetch_path(vault, target, scope_path.parent().as_ref()).await?;
        let Some(node) = lookup(&fetched, target, scope_path).map_err(fault)? else {
            return Ok(out);
        };
        out.push(TreeChange::Added { path: scope_path.clone(), node: node.clone() });
        if let Node::Directory(dir) = node {
            walk_whole_vault(vault, &mut fetched, Some(scope_path), dir, WholeSide::Added, &mut out).await?;
        }
        Ok(out)
    }

    async fn collect_changes_vault(
        vault: &dyn Vault,
        base: Ref<Tree>,
        target: Ref<Tree>,
        scope: Option<&TreePath>,
    ) -> Result<Vec<TreeChange>, FaultError> {
        if base == target {
            return Ok(Vec::new());
        }
        let mut fetched = VaultFetched::new();
        let Some(scope_path) = scope else {
            let mut level = vec![Pending::Compare(base, target)];
            while !level.is_empty() {
                fetched.fetch_all(vault, level.iter().flat_map(Pending::trees)).await?;
                let mut next = Vec::new();
                for pending in level {
                    pending.beneath(&fetched, &mut next).map_err(fault)?;
                }
                level = next;
            }
            return diff(&fetched, base, target).map_err(fault);
        };

        fetched.fetch_path(vault, base, scope_path.parent().as_ref()).await?;
        fetched.fetch_path(vault, target, scope_path.parent().as_ref()).await?;
        let base_node = lookup(&fetched, base, scope_path).map_err(fault)?;
        let target_node = lookup(&fetched, target, scope_path).map_err(fault)?;

        match (base_node, target_node) {
            (None, None) => Ok(Vec::new()),
            (Some(was), Some(is)) if was == is => Ok(Vec::new()),
            (Some(Node::Directory(from)), Some(Node::Directory(to))) => {
                let mut level = vec![Pending::Compare(from, to)];
                while !level.is_empty() {
                    fetched.fetch_all(vault, level.iter().flat_map(Pending::trees)).await?;
                    let mut next = Vec::new();
                    for pending in level {
                        pending.beneath(&fetched, &mut next).map_err(fault)?;
                    }
                    level = next;
                }
                let sub_changes = diff(&fetched, from, to).map_err(fault)?;
                prefix_changes(scope_path, sub_changes)
            }
            (was, is) => {
                let mut out = Vec::new();
                match (&was, &is) {
                    (None, Some(node)) => out.push(TreeChange::Added { path: scope_path.clone(), node: node.clone() }),
                    (Some(node), None) => {
                        out.push(TreeChange::Removed { path: scope_path.clone(), node: node.clone() })
                    }
                    (Some(from), Some(to)) => {
                        out.push(TreeChange::Modified { path: scope_path.clone(), from: from.clone(), to: to.clone() });
                    }
                    (None, None) => {}
                }
                if let Some(Node::Directory(dir)) = was {
                    walk_whole_vault(vault, &mut fetched, Some(scope_path), dir, WholeSide::Removed, &mut out).await?;
                }
                if let Some(Node::Directory(dir)) = is {
                    walk_whole_vault(vault, &mut fetched, Some(scope_path), dir, WholeSide::Added, &mut out).await?;
                }
                Ok(out)
            }
        }
    }

    async fn walk_whole_vault(
        vault: &dyn Vault,
        fetched: &mut VaultFetched,
        prefix: Option<&TreePath>,
        root_dir: Ref<Tree>,
        side: WholeSide,
        out: &mut Vec<TreeChange>,
    ) -> Result<(), FaultError> {
        fetched.fetch(vault, root_dir).await?;
        let mut level = vec![(prefix.cloned(), root_dir)];
        let mut collected = Vec::new();
        while !level.is_empty() {
            let mut next = Vec::new();
            for (dir_path, dir_ref) in level {
                let tree = fetched.read_tree(dir_ref).map_err(fault)?;
                for (name, node) in tree.entries {
                    let entry_path = child::<MemoryError>(dir_path.as_ref(), &name).map_err(fault)?;
                    if let Some(sub) = node.directory() {
                        next.push((Some(entry_path.clone()), sub));
                    }
                    let change = match side {
                        WholeSide::Added => TreeChange::Added { path: entry_path, node },
                        WholeSide::Removed => TreeChange::Removed { path: entry_path, node },
                    };
                    collected.push(change);
                }
            }
            if !next.is_empty() {
                fetched.fetch_all(vault, next.iter().map(|(_, sub)| *sub)).await?;
            }
            level = next;
        }
        collected.sort_unstable_by(|left, right| left.path().cmp(right.path()));
        out.extend(collected);
        Ok(())
    }
}
