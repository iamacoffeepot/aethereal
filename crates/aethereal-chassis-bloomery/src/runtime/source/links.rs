//! Asynchronous [`SourceTools`] state machines for cross-branch Merkle link tools: `link_branch`, `sync_link`,
//! `unlink_branch`, and `list_links` (ADR-0068).

use super::{Cache, Next, Reading, SourceTools, Wanted, answered, appended, head, unstaged};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_journal::{Batch, Cause, Head, Journal, ReadArtifact, Ref, Symbol};
use aethereal_bloomery_tree::{
    BranchLink, Commit, Node, Tree, TreePath, TreeRead, list_links, lookup_raw, put_link, remove_link,
    resolve_link_target,
};
use aethereal_bloomery_views::{
    BranchHead, BranchLinks, BranchSnapshot, LinkRemoved, LinkStatus, LinkUpdated, ListedLink, SyncLinksOutcome,
    SyncedLink,
};
use aethereal_data::{Plain, Str, text};
use core::mem;
use std::collections::BTreeSet;

/// State held while `link_branch` reads local and upstream spines.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct LinkFetching {
    branch: BranchHead,
    upstream: BranchHead,
    local_path: TreePath,
    source_path: Option<TreePath>,
    follow: bool,
    cache: Cache,
}

/// State machine for `link_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum LinkStage {
    /// Waiting for `BranchView`.
    Heads,
    /// Reading the local spine on `branch` and the upstream spine on `upstream`.
    Fetching(Box<LinkFetching>),
}

impl LinkStage {
    /// Returns the tree cache while fetching.
    pub fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Fetching(fetching) => Some(&mut fetching.cache),
            Self::Heads => None,
        }
    }
}

/// State held while `unlink_branch` reads the local spine to `local_path`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct UnlinkFetching {
    branch: BranchHead,
    local_path: TreePath,
    cache: Cache,
}

/// State machine for `unlink_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum UnlinkStage {
    /// Waiting for `BranchView`.
    Heads,
    /// Reading the local spine to `local_path` on `branch`.
    Fetching(Box<UnlinkFetching>),
}

impl UnlinkStage {
    /// Returns the tree cache while fetching.
    pub fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Fetching(fetching) => Some(&mut fetching.cache),
            Self::Heads => None,
        }
    }
}

/// State machine for `list_links`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ListLinksStage {
    /// Waiting for `BranchView`.
    Heads,
    /// Reading local directories of `branch` (stopping at link boundaries).
    Scanning { branch: BranchHead, heads: BranchSnapshot, cache: Cache },
    /// Reading upstream `source_path` spines for every discovered link.
    Resolving { branch: BranchHead, heads: BranchSnapshot, links: Vec<(TreePath, BranchLink)>, cache: Cache },
}

impl ListLinksStage {
    /// Returns the tree cache while scanning or resolving.
    pub const fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Scanning { cache, .. } | Self::Resolving { cache, .. } => Some(cache),
            Self::Heads => None,
        }
    }
}

/// State machine for `sync_link`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum SyncLinksStage {
    /// Waiting for `BranchView`.
    Heads,
    /// Reading local directories of `branch` (or the single spine when `local_path` is set).
    Scanning {
        branch: BranchHead,
        heads: BranchSnapshot,
        local_path: Option<TreePath>,
        follow_only: bool,
        cache: Cache,
    },
    /// Reading upstream `source_path` spines for all candidate links to compare hashes.
    Resolving {
        branch: BranchHead,
        heads: BranchSnapshot,
        local_path: Option<TreePath>,
        links: Vec<(TreePath, BranchLink)>,
        cache: Cache,
    },
}

impl SyncLinksStage {
    /// Returns the tree cache while scanning or resolving.
    pub const fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Scanning { cache, .. } | Self::Resolving { cache, .. } => Some(cache),
            Self::Heads => None,
        }
    }
}

/// Transitions `link_branch` once `BranchView` answers.
pub fn start_link(
    branch: Symbol,
    local_path: TreePath,
    upstream_head: Symbol,
    source_path: Option<TreePath>,
    follow: bool,
    heads: &BranchSnapshot,
) -> Result<LinkStage, Str> {
    if branch == upstream_head {
        return Err(text!("cannot link `{branch}` to itself"));
    }
    let branch_head = head(heads, branch)?;
    let upstream = head(heads, upstream_head)?;

    Ok(LinkStage::Fetching(Box::new(LinkFetching {
        branch: branch_head,
        upstream,
        local_path,
        source_path,
        follow,
        cache: Cache::default(),
    })))
}

/// Transitions `unlink_branch` once `BranchView` answers.
pub fn start_unlink(branch: Symbol, local_path: TreePath, heads: &BranchSnapshot) -> Result<UnlinkStage, Str> {
    let branch_head = head(heads, branch)?;

    Ok(UnlinkStage::Fetching(Box::new(UnlinkFetching { branch: branch_head, local_path, cache: Cache::default() })))
}

/// Transitions `list_links` once `BranchView` answers.
pub fn start_list_links(branch: Symbol, heads: &BranchSnapshot) -> Result<ListLinksStage, Str> {
    let branch_head = head(heads, branch)?;

    Ok(ListLinksStage::Scanning { branch: branch_head, heads: heads.clone(), cache: Cache::default() })
}

/// Transitions `sync_link` once `BranchView` answers.
pub fn start_sync_links(
    branch: Symbol,
    local_path: Option<TreePath>,
    follow_only: bool,
    heads: &BranchSnapshot,
) -> Result<SyncLinksStage, Str> {
    let branch_head = head(heads, branch)?;

    Ok(SyncLinksStage::Scanning {
        branch: branch_head,
        heads: heads.clone(),
        local_path,
        follow_only,
        cache: Cache::default(),
    })
}

/// Advances `link_branch` once pending artifact reads finish.
pub fn step_link(stage: &mut LinkStage, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Next, Fault> {
    let LinkStage::Fetching(fetching) = stage else {
        return Ok(Next::Wait);
    };
    let LinkFetching { branch, upstream, local_path, source_path, follow, cache } = &mut **fetching;

    let mut needed = BTreeSet::new();
    collect_path_reads(cache, branch.tree, Some(local_path), false, &mut needed);
    collect_path_reads(cache, upstream.tree, source_path.as_ref(), true, &mut needed);
    if ask_trees(cache, needed, call, turn)? {
        return Ok(Next::Wait);
    }

    let target = match resolve_link_target(cache, upstream.tree, source_path.as_ref()) {
        Ok(target) => target,
        Err(error) => return Ok(Next::Refuse(text!("cannot resolve link target on `{}`: {error}", upstream.head))),
    };
    let link = BranchLink { target, head: upstream.head, source_path: source_path.clone(), follow: *follow };
    let new_tree = match put_link(cache, branch.tree, local_path, link.clone()) {
        Ok(tree) => tree,
        Err(error) => return Ok(Next::Refuse(text!("{error}"))),
    };

    if new_tree == branch.tree {
        let output = LinkUpdated {
            branch: branch.head,
            commit: branch.commit,
            tree: branch.tree,
            local_path: local_path.clone(),
            link,
            changed: false,
        };
        return Ok(answered(&output));
    }

    let message = text!("link `{local_path}` from `{}`", upstream.head);
    let (batch, commit) = match commit_tree_batch(cache, *branch, new_tree, message) {
        Ok(pair) => pair,
        Err(why) => return Ok(Next::Refuse(why)),
    };
    let output = LinkUpdated {
        branch: branch.head,
        commit,
        tree: new_tree,
        local_path: local_path.clone(),
        link,
        changed: true,
    };

    Ok(appended(branch.head, &batch, &output))
}

/// Advances `unlink_branch` once pending artifact reads finish.
pub fn step_unlink(stage: &mut UnlinkStage, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Next, Fault> {
    let UnlinkStage::Fetching(fetching) = stage else {
        return Ok(Next::Wait);
    };
    let UnlinkFetching { branch, local_path, cache } = &mut **fetching;

    let mut needed = BTreeSet::new();
    collect_path_reads(cache, branch.tree, Some(local_path), false, &mut needed);
    if ask_trees(cache, needed, call, turn)? {
        return Ok(Next::Wait);
    }

    let (new_tree, removed) = match remove_link(cache, branch.tree, local_path) {
        Ok(pair) => pair,
        Err(error) => return Ok(Next::Refuse(text!("{error}"))),
    };

    let message = text!("unlink `{local_path}` from `{}`", removed.head);
    let (batch, commit) = match commit_tree_batch(cache, *branch, new_tree, message) {
        Ok(pair) => pair,
        Err(why) => return Ok(Next::Refuse(why)),
    };
    let output = LinkRemoved { branch: branch.head, commit, tree: new_tree, local_path: local_path.clone(), removed };

    Ok(appended(branch.head, &batch, &output))
}

/// Advances `list_links` once pending artifact reads finish.
pub fn step_list_links(stage: &mut ListLinksStage, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Next, Fault> {
    match stage {
        ListLinksStage::Heads => Ok(Next::Wait),
        ListLinksStage::Scanning { branch, heads, cache } => {
            let mut needed = BTreeSet::new();
            collect_own_dir_reads(cache, branch.tree, &mut needed);
            if ask_trees(cache, needed, call, turn)? {
                return Ok(Next::Wait);
            }

            let links = match list_links(cache, branch.tree) {
                Ok(links) => links,
                Err(error) => return Ok(Next::Refuse(text!("{error}"))),
            };
            let branch = *branch;
            let heads = heads.clone();
            let cache = mem::take(cache);
            *stage = ListLinksStage::Resolving { branch, heads, links, cache };
            Ok(Next::Again)
        }
        ListLinksStage::Resolving { branch, heads, links, cache } => {
            let mut needed = BTreeSet::new();
            for (_, link) in links.iter() {
                if let Some(upstream) = heads.get(link.head) {
                    collect_path_reads(cache, upstream.tree, link.source_path.as_ref(), true, &mut needed);
                }
            }
            if ask_trees(cache, needed, call, turn)? {
                return Ok(Next::Wait);
            }

            let mut listed = Vec::with_capacity(links.len());
            for (local_path, link) in links.iter() {
                let status = evaluate_link_status(cache, heads, link);
                listed.push(ListedLink { local_path: local_path.clone(), link: link.clone(), status });
            }
            let output = BranchLinks { branch: branch.head, tree: branch.tree, links: listed };

            Ok(answered(&output))
        }
    }
}

/// Advances `sync_link` once pending artifact reads finish.
pub fn step_sync_links(stage: &mut SyncLinksStage, call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<Next, Fault> {
    match stage {
        SyncLinksStage::Heads => Ok(Next::Wait),
        SyncLinksStage::Scanning { branch, heads, local_path, follow_only, cache } => {
            let mut needed = BTreeSet::new();
            if let Some(path) = local_path.as_ref() {
                collect_path_reads(cache, branch.tree, Some(path), false, &mut needed);
            } else {
                collect_own_dir_reads(cache, branch.tree, &mut needed);
            }
            if ask_trees(cache, needed, call, turn)? {
                return Ok(Next::Wait);
            }

            let candidates = match select_sync_candidates(cache, branch.tree, local_path.as_ref(), *follow_only) {
                Ok(candidates) => candidates,
                Err(why) => return Ok(Next::Refuse(why)),
            };

            let branch = *branch;
            let heads = heads.clone();
            let local_path = local_path.clone();
            let cache = mem::take(cache);
            *stage = SyncLinksStage::Resolving { branch, heads, local_path, links: candidates, cache };
            Ok(Next::Again)
        }
        SyncLinksStage::Resolving { branch, heads, local_path, links, cache } => {
            let mut needed = BTreeSet::new();
            for (_, link) in links.iter() {
                if let Some(upstream) = heads.get(link.head) {
                    collect_path_reads(cache, upstream.tree, link.source_path.as_ref(), true, &mut needed);
                }
            }
            if ask_trees(cache, needed, call, turn)? {
                return Ok(Next::Wait);
            }

            Ok(apply_sync_links(cache, *branch, heads, local_path.is_some(), links))
        }
    }
}

/// Selects candidate links to sync for `sync_link`, refusing missing or non-link explicit paths.
fn select_sync_candidates(
    cache: &Cache,
    root: Ref<Tree>,
    local_path: Option<&TreePath>,
    follow_only: bool,
) -> Result<Vec<(TreePath, BranchLink)>, Str> {
    if let Some(target_path) = local_path {
        return match lookup_raw(cache, root, target_path) {
            Ok(Some(Node::Link(link))) => Ok(vec![(target_path.clone(), link)]),
            Ok(Some(_)) => Err(text!("`{target_path}` is not a cross-branch link")),
            Ok(None) => Err(text!("nothing is at `{target_path}`")),
            Err(error) => Err(text!("{error}")),
        };
    }

    let all = list_links(cache, root).map_err(|error| text!("{error}"))?;
    if follow_only {
        Ok(all.into_iter().filter(|(_, link)| link.follow).collect())
    } else {
        Ok(all)
    }
}

/// Applies all stale link updates in `links`, returning a zero-op answer when no Merkle hash changed.
fn apply_sync_links(
    cache: &mut Cache,
    branch: BranchHead,
    heads: &BranchSnapshot,
    single_target: bool,
    links: &[(TreePath, BranchLink)],
) -> Next {
    let mut current_tree = branch.tree;
    let mut updated = Vec::new();
    let mut unchanged = Vec::new();
    let mut missing = Vec::new();

    for (path, link) in links {
        match evaluate_link_status(cache, heads, link) {
            LinkStatus::UpToDate => unchanged.push(path.clone()),
            LinkStatus::UpstreamMissing => {
                if single_target {
                    return Next::Refuse(text!("upstream target for link `{path}` from `{}` is missing", link.head));
                }
                missing.push(path.clone());
            }
            LinkStatus::UpdateAvailable { upstream_target } => {
                let refreshed = link.with_target(upstream_target);
                current_tree = match put_link(cache, current_tree, path, refreshed) {
                    Ok(next) => next,
                    Err(error) => return Next::Refuse(text!("{error}")),
                };
                updated.push(SyncedLink {
                    local_path: path.clone(),
                    head: link.head,
                    previous_target: link.target,
                    new_target: upstream_target,
                });
            }
        }
    }

    // Zero-op when no link's Merkle hash actually changed: write no commit and append nothing.
    if updated.is_empty() || current_tree == branch.tree {
        let output = SyncLinksOutcome {
            branch: branch.head,
            commit: branch.commit,
            tree: branch.tree,
            updated,
            unchanged,
            missing,
            changed: false,
        };
        return answered(&output);
    }

    let message = if updated.len() == 1 {
        text!("sync link `{}` from `{}`", updated[0].local_path, updated[0].head)
    } else {
        text!("sync {} cross-branch links", updated.len())
    };
    let (batch, commit) = match commit_tree_batch(cache, branch, current_tree, message) {
        Ok(pair) => pair,
        Err(why) => return Next::Refuse(why),
    };
    let output = SyncLinksOutcome {
        branch: branch.head,
        commit,
        tree: current_tree,
        updated,
        unchanged,
        missing,
        changed: true,
    };

    appended(branch.head, &batch, &output)
}

/// Evaluates `link`'s live status against `heads` using trees already fetched into `cache`.
fn evaluate_link_status(cache: &Cache, heads: &BranchSnapshot, link: &BranchLink) -> LinkStatus {
    let Some(upstream) = heads.get(link.head) else {
        return LinkStatus::UpstreamMissing;
    };
    let resolved = resolve_link_target(cache, upstream.tree, link.source_path.as_ref());
    match resolved {
        Ok(current) if current == link.target => LinkStatus::UpToDate,
        Ok(upstream_target) => LinkStatus::UpdateAvailable { upstream_target },
        Err(_) => LinkStatus::UpstreamMissing,
    }
}

/// Collects the next unread tree reference(s) needed along `path` from `root`.
fn collect_path_reads(
    cache: &Cache,
    root: Ref<Tree>,
    path: Option<&TreePath>,
    follow_links: bool,
    needed: &mut BTreeSet<Ref<Tree>>,
) {
    if !cache.has_tree(root) {
        needed.insert(root);
        return;
    }
    let Some(path) = path else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };

    let mut current = root;
    for name in parent.names() {
        let Ok(tree) = cache.read_tree(current) else {
            needed.insert(current);
            return;
        };
        let next = match tree.get(&name) {
            Some(Node::Directory(sub)) => Some(*sub),
            Some(Node::Link(link)) if follow_links => link.target.tree(),
            _ => None,
        };
        let Some(sub) = next else {
            return;
        };
        if !cache.has_tree(sub) {
            needed.insert(sub);
            return;
        }
        current = sub;
    }
}

/// Collects every currently-discovered unread local directory (`Node::Directory` only, never crossing `Node::Link`)
/// reachable from `root`.
fn collect_own_dir_reads(cache: &Cache, root: Ref<Tree>, needed: &mut BTreeSet<Ref<Tree>>) {
    let mut stack = vec![root];
    let mut visited = BTreeSet::new();
    while let Some(tree_ref) = stack.pop() {
        if !visited.insert(tree_ref) {
            continue;
        }
        let Ok(tree) = cache.read_tree(tree_ref) else {
            needed.insert(tree_ref);
            continue;
        };
        for node in tree.entries.values() {
            if let Some(sub) = node.directory() {
                stack.push(sub);
            }
        }
    }
}

/// Asks `Journal` for every tree in `needed`, returning `true` when the call must wait for answers.
fn ask_trees(
    cache: &mut Cache,
    needed: BTreeSet<Ref<Tree>>,
    call: u64,
    turn: &mut Turn<'_, SourceTools>,
) -> Result<bool, Fault> {
    for tree in needed {
        if !cache.has_tree(tree) {
            let reading = Reading { call, wanted: Wanted::Tree(tree) };
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: tree.digest() }, &reading)?;
            cache.asked();
        }
    }

    Ok(!cache.is_settled())
}

/// Stages all newly written trees in `cache`, a child commit parented on `branch.commit`, and the head move for
/// `branch.head`.
fn commit_tree_batch(
    cache: &Cache,
    branch: BranchHead,
    new_tree: Ref<Tree>,
    message: Str,
) -> Result<(Batch, Ref<Commit>), Str> {
    let mut batch = Batch::new();
    for tree in cache.written() {
        batch.stage(tree).map_err(unstaged)?;
    }
    let commit = Commit { tree: new_tree, parents: vec![branch.commit], message, author: Some(text!("bloomery")) };
    let commit_ref = batch.stage(&commit).map_err(unstaged)?;
    batch.event(&Head::<Commit>::new(branch.head).move_to(commit_ref).into_event(), Cause::Seed).map_err(unstaged)?;

    Ok((batch, commit_ref))
}
