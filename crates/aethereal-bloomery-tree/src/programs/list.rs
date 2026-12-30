//! `ListTree`: bounded, optionally depth- and glob-filtered entries of a directory of a tree.

use super::branch::BranchName;
use super::directory::DirectoryPath;
use super::fetched::Fetched;
use super::glob::matches_glob;
use super::{EntryKind, fault, no_branch};
use crate::diff::child;
use crate::link::LinksFollowed;
use crate::{MemoryError, Tree, TreeError, TreePath, TreeRead, list};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramMode, ProgramName, Pure};
use aethereal_data::{Plain, Str, text};
use alloc::vec::Vec;

/// Default maximum entries returned in a single `list_tree` call.
const DEFAULT_MAX_ENTRIES: u32 = 200;
/// Hard ceiling on entries returned in a single `list_tree` call.
const MAX_ALLOWED_ENTRIES: u32 = 1000;

/// The directory [`ListTree`] lists and optional depth, glob, and count bounds.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.list_tree_input")]
pub struct ListTreeInput {
    /// The tree the directory is in.
    pub tree: Ref<Tree>,
    /// The branch to list instead of the workspace (`engine/main` or `branch/<name>`).
    pub branch: Option<BranchName>,
    /// Where the directory is, from the tree's root: the root itself when left out or empty.
    pub path: Option<DirectoryPath>,
    /// Whether entries beneath the directory are listed too, or only its direct children (`false` by default).
    pub recursive: Option<bool>,
    /// Optional maximum directory depth to descend (`1` = direct children only; overrides `recursive` when set).
    pub max_depth: Option<u32>,
    /// Optional glob filter (e.g. `*.rs` matches basenames; `crates/**/*.rs` matches full paths).
    pub glob: Option<Str>,
    /// Optional maximum entries to return (defaults to `200`, capped at `1000`).
    pub max_entries: Option<u32>,
}

/// A directory's entries, as [`ListTree`] listed them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.list_tree_output")]
pub struct ListTreeOutput {
    /// Matching entries, in canonical walk order, capped at `max_entries`.
    pub entries: Vec<ListedEntry>,
    /// Total matching entries encountered before capping.
    pub total_seen: u32,
    /// Whether `entries` was capped below `total_seen`.
    pub truncated: bool,
}

/// One entry of a listing, with its compact kind (no raw Merkle hashes).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ListedEntry {
    /// Where the entry is, from the tree's root.
    pub path: TreePath,
    /// What it is: a file, an executable, a symbolic link with its target, or a directory.
    pub kind: EntryKind,
}

/// Lists the entries of a directory of a tree, or of the tree's root, with optional depth, glob, and entry bounds
/// (ADR-0068 §6).
///
/// It reads the directories from the root down to the one listed, then each level beneath it (up to `max_depth`) in
/// one batched round trip per level. Nothing at the path, anything there but a directory, or `max_depth == 0` fails
/// the run, saying which.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListTree;

impl Program for ListTree {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.list_tree");
    const DOC: &'static str = "Lists the entries of a directory of the tree, by its path from the tree's root, or of \
                               the root when `path` is left out or empty: each entry's path and kind (`File`, \
                               `Executable`, `Symlink`, `Directory`, or `Link`, a mounted branch listed like a \
                               directory). Lists direct children alone by default. Pass `branch` (`engine/main` or \
                               `branch/<name>`) to list that branch instead of the workspace, `recursive: true` (or \
                               `max_depth`) to descend, `glob` (such as `*.rs` or `crates/**/*.rs`) to filter paths, \
                               and `max_entries` (default 200) to bound output size.";

    type Mode = Pure;
    type Input = ListTreeInput;
    type Result = ListTreeOutput;

    async fn run(&self, input: &ListTreeInput, env: &mut Env) -> Result<ListTreeOutput, FaultError> {
        no_branch(input.branch.as_ref())?;

        list_tree_in(env, input.tree, input).await
    }
}

/// Lists `tree` through `env` as `input` asks, whatever tree or branch `input` itself names.
pub async fn list_tree_in<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    input: &ListTreeInput,
) -> Result<ListTreeOutput, FaultError> {
    let depth_limit = match input.max_depth {
        Some(0) => return Err(FaultError::new(text!("max_depth must be at least 1"))),
        Some(limit) => limit,
        None if input.recursive.unwrap_or(false) => u32::MAX,
        None => 1,
    };
    let max_entries = input.max_entries.unwrap_or(DEFAULT_MAX_ENTRIES).clamp(1, MAX_ALLOWED_ENTRIES);
    let glob = input.glob.as_deref();
    let path = input.path.as_ref().and_then(DirectoryPath::path);

    let mut fetched = Fetched::new();
    fetched.fetch_path(env, tree, path).await?;
    let directory = list(&fetched, tree, path).map_err(fault)?;
    let mut entries = Vec::new();
    let beneath = listed(path, directory, LinksFollowed::default(), glob, &mut entries).map_err(fault)?;

    let mut level = if depth_limit > 1 {
        beneath
    } else {
        Vec::new()
    };
    let mut depth = 1u32;
    while !level.is_empty() && depth < depth_limit {
        fetched.fetch_all(env, level.iter().map(|beneath| beneath.tree)).await?;
        let mut next = Vec::new();
        for beneath in level {
            let directory = fetched.read_tree(beneath.tree).map_err(fault)?;
            let deeper = listed(Some(&beneath.path), directory, beneath.links, glob, &mut entries).map_err(fault)?;
            next.extend(deeper);
        }
        depth = depth.saturating_add(1);
        level = next;
    }
    entries.sort_unstable_by(|one, other| one.path.cmp(&other.path));

    let total_seen = u32::try_from(entries.len()).unwrap_or(u32::MAX);
    let cap = usize::try_from(max_entries).unwrap_or(usize::MAX);
    let truncated = entries.len() > cap;
    if truncated {
        entries.truncate(cap);
    }

    Ok(ListTreeOutput { entries, total_seen, truncated })
}

/// A directory a listing has yet to descend into.
struct Beneath {
    /// Where it is, from the tree's root.
    path: TreePath,
    /// Its tree.
    tree: Ref<Tree>,
    /// The links followed from the directory listed to it.
    links: LinksFollowed,
}

/// Adds each matching entry of `directory`, at `path` past `links` links, to `entries`, and answers with every
/// subdirectory to descend.
fn listed(
    path: Option<&TreePath>,
    directory: Tree,
    links: LinksFollowed,
    glob: Option<&str>,
    entries: &mut Vec<ListedEntry>,
) -> Result<Vec<Beneath>, TreeError<MemoryError>> {
    let mut directories = Vec::new();
    for (name, node) in directory.entries {
        let entry_path = child(path, &name)?;
        if let Some(tree) = node.readable_tree() {
            let links = links.entering(&node, &entry_path)?;
            directories.push(Beneath { path: entry_path.clone(), tree, links });
        }
        if glob.is_none_or(|pattern| matches_glob(pattern, &entry_path)) {
            entries.push(ListedEntry { path: entry_path, kind: EntryKind::of(&node) });
        }
    }

    Ok(directories)
}
