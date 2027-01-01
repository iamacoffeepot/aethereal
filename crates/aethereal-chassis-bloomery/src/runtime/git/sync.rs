//! Ancestry walking, three-way tree merging, and atomic batch construction for [`GitBridge`](super::GitBridge)
//! pull and push operations.

use super::super::source::Cache;
use super::fold::build_remote_target;
use super::{CommitEffect, GitBridge, ReadingArtifact, WantedArtifact};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_journal::{Batch, Cause, Head, Journal, ReadArtifact, Ref, Symbol};
use aethereal_bloomery_stage::{
    GitPullOutcome, GitPushOutcome, GitRemoteConfig, GitSyncDirection, GitSynced, validate_author_identity,
};
use aethereal_bloomery_tree::git::remote::PushGit;
use aethereal_bloomery_tree::git::{GitIdentity, GitOid, NamedCommit};
use aethereal_bloomery_tree::{Commit, MergeStep, Tree, TreeMerge, commit_range, is_ancestor, merge_base, merge_trees};
use aethereal_data::{Plain, Str, text, to_bytes};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Progress of a pull operation after `GitRemote::FetchGit` returns the fetched commit.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.pull_stage")]
pub enum PullStage {
    /// Walking commit ancestry between local and remote commits to classify fast-forward vs. merge.
    WalkingHistory {
        local: Ref<Commit>,
        remote: Ref<Commit>,
        remote_oid: GitOid,
        /// Each commit `remote_oid` is known to name: the one just fetched, and one pushed as it, if any.
        named: Vec<Ref<Commit>>,
        frontier: Vec<Ref<Commit>>,
        cache: Cache,
    },
    /// Loading trees level-by-level for a three-way merge between `base`, `local`, and `remote`.
    MergingTrees {
        local: Ref<Commit>,
        remote: Ref<Commit>,
        remote_oid: GitOid,
        base_tree: Ref<Tree>,
        local_tree: Ref<Tree>,
        remote_tree: Ref<Tree>,
        steps: Vec<MergeStep>,
        cache: Cache,
    },
}

impl PullStage {
    /// The commit the head pointed at as the walk began.
    pub const fn local(&self) -> Ref<Commit> {
        match self {
            Self::WalkingHistory { local, .. } | Self::MergingTrees { local, .. } => *local,
        }
    }
}

/// Progress of a push operation before and during `GitRemote::PushGit`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.push_stage")]
pub enum PushStage {
    /// Walking commit ancestry from `tip` to find the commit the remote's ref named as it was last synced: one of
    /// `named`, those `last_synced_oid` is known to name.
    CheckingAncestry {
        tip: Ref<Commit>,
        named: Vec<Ref<Commit>>,
        last_synced_oid: GitOid,
        frontier: Vec<Ref<Commit>>,
        cache: Cache,
    },
    /// Waiting for `GitRemote::PushGit` to complete.
    Pushing { tip: Ref<Commit> },
}

/// Next transition produced by stepping a pull or push state machine.
pub enum SyncTransition {
    /// Waiting on in-flight artifact reads.
    WaitPull(PullStage),
    /// Waiting on in-flight push ancestry reads.
    WaitPush(PushStage),
    /// Ready to send `PushGit` to `GitRemote`.
    SendPush { tip: Ref<Commit>, request: PushGit },
    /// Ready to append a Journal batch, which does `effect`, and answer the caller with `output`.
    Append { batch: Vec<u8>, output: Vec<u8>, effect: CommitEffect },
    /// Operation refused cleanly with a user-facing error message.
    Refuse(Str),
}

/// Requests unread commits from `Journal` for `commits`, returning whether any reads are now in flight.
pub fn ask_commits(
    call: u64,
    commits: &[Ref<Commit>],
    cache: &mut Cache,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<bool, Fault> {
    let mut asked = BTreeSet::new();
    for commit in commits {
        if cache.has_commit(*commit) || !asked.insert(*commit) {
            continue;
        }
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: commit.digest() },
            &ReadingArtifact { call, wanted: WantedArtifact::Commit(*commit) },
        )?;
        cache.asked();
    }
    Ok(!cache.is_settled())
}

/// Requests unread trees from `Journal` for `trees`, returning whether any reads are now in flight.
pub fn ask_trees(
    call: u64,
    trees: &[Ref<Tree>],
    cache: &mut Cache,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<bool, Fault> {
    let mut asked = BTreeSet::new();
    for tree in trees {
        if cache.has_tree(*tree) || !asked.insert(*tree) {
            continue;
        }
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: tree.digest() },
            &ReadingArtifact { call, wanted: WantedArtifact::Tree(*tree) },
        )?;
        cache.asked();
    }
    Ok(!cache.is_settled())
}

/// Returns unread parents of every commit currently in `frontier`.
pub fn unread_parents(cache: &Cache, frontier: &[Ref<Commit>]) -> Vec<Ref<Commit>> {
    let mut parents: Vec<Ref<Commit>> = frontier
        .iter()
        .filter_map(|commit| cache.commit(*commit))
        .flat_map(|commit| commit.parents.iter().copied())
        .filter(|parent| !cache.has_commit(*parent))
        .collect();
    parents.sort_unstable();
    parents.dedup();
    parents
}

/// Advances a pull operation once all pending commit or tree reads have settled.
pub fn advance_pull(
    call: u64,
    head: Symbol,
    config: &GitRemoteConfig,
    fast_forward_only: bool,
    stage: PullStage,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<SyncTransition, Fault> {
    match stage {
        PullStage::WalkingHistory { local, remote, remote_oid, named, frontier, cache } => advance_pull_history(
            call,
            head,
            config,
            fast_forward_only,
            local,
            remote,
            remote_oid,
            named,
            &frontier,
            cache,
            turn,
        ),
        PullStage::MergingTrees { local, remote, remote_oid, base_tree, local_tree, remote_tree, steps, cache } => {
            advance_pull_merge(
                call,
                head,
                config,
                local,
                remote,
                remote_oid,
                base_tree,
                local_tree,
                remote_tree,
                steps,
                cache,
                turn,
            )
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "pull history resolution state")]
fn advance_pull_history(
    call: u64,
    head: Symbol,
    config: &GitRemoteConfig,
    fast_forward_only: bool,
    local: Ref<Commit>,
    remote: Ref<Commit>,
    remote_oid: GitOid,
    named: Vec<Ref<Commit>>,
    frontier: &[Ref<Commit>],
    mut cache: Cache,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<SyncTransition, Fault> {
    let next_frontier = unread_parents(&cache, frontier);
    if ask_commits(call, &next_frontier, &mut cache, turn)? {
        return Ok(SyncTransition::WaitPull(PullStage::WalkingHistory {
            local,
            remote,
            remote_oid,
            named,
            frontier: next_frontier,
            cache,
        }));
    }

    if is_ancestor(&cache, local, remote).unwrap_or(false) {
        return Ok(encode_pull_head_move(head, remote_oid, remote));
    }
    // The remote's commit may have been pushed from here, and read back as another: what was pushed is in the history.
    let held = named.iter().copied().find(|commit| is_ancestor(&cache, *commit, local).unwrap_or(false));
    if let Some(held) = held {
        return Ok(encode_pull_noop(head, remote_oid, held, local));
    }

    if fast_forward_only {
        return Ok(SyncTransition::Refuse(text!(
            "`{head}` has diverged from remote `{}`; pull with `fast_forward_only = false` to merge",
            config.remote_branch
        )));
    }

    let Ok(bases) = merge_base(&cache, local, remote) else {
        return Ok(SyncTransition::Refuse(Str::from_static("failed to compute merge base during pull")));
    };
    let Some(&base) = bases.first() else {
        return Ok(SyncTransition::Refuse(text!(
            "`{head}` and remote `{}` share no common ancestor; cannot merge unrelated histories",
            config.remote_branch
        )));
    };
    let Some((base_tree, local_tree, remote_tree)) = merge_root_trees(&cache, base, local, remote) else {
        return Ok(SyncTransition::Refuse(Str::from_static("commit history cache was incomplete during pull")));
    };
    let steps = vec![MergeStep { base: Some(base_tree), ours: local_tree, theirs: remote_tree }];
    let initial_trees = [base_tree, local_tree, remote_tree];
    if ask_trees(call, &initial_trees, &mut cache, turn)? {
        return Ok(SyncTransition::WaitPull(PullStage::MergingTrees {
            local,
            remote,
            remote_oid,
            base_tree,
            local_tree,
            remote_tree,
            steps,
            cache,
        }));
    }
    advance_pull_merge(
        call,
        head,
        config,
        local,
        remote,
        remote_oid,
        base_tree,
        local_tree,
        remote_tree,
        steps,
        cache,
        turn,
    )
}

#[allow(clippy::too_many_arguments, reason = "pull three-way merge state")]
fn advance_pull_merge(
    call: u64,
    head: Symbol,
    config: &GitRemoteConfig,
    local: Ref<Commit>,
    remote: Ref<Commit>,
    remote_oid: GitOid,
    base_tree: Ref<Tree>,
    local_tree: Ref<Tree>,
    remote_tree: Ref<Tree>,
    mut steps: Vec<MergeStep>,
    mut cache: Cache,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<SyncTransition, Fault> {
    while !steps.is_empty() {
        let mut next_steps = Vec::new();
        for step in &steps {
            match step.beneath(&cache) {
                Ok(children) => next_steps.extend(children),
                Err(error) => {
                    return Ok(SyncTransition::Refuse(text!("tree read failed during pull merge: {error}")));
                }
            }
        }
        let to_read: Vec<Ref<Tree>> = next_steps.iter().flat_map(MergeStep::trees).collect();
        if !to_read.is_empty() && ask_trees(call, &to_read, &mut cache, turn)? {
            return Ok(SyncTransition::WaitPull(PullStage::MergingTrees {
                local,
                remote,
                remote_oid,
                base_tree,
                local_tree,
                remote_tree,
                steps: next_steps,
                cache,
            }));
        }
        steps = next_steps;
    }

    match merge_trees(&mut cache, Some(base_tree), local_tree, remote_tree) {
        Ok(TreeMerge::Merged(merged_tree)) => {
            Ok(encode_pull_merge(head, config, remote_oid, local, remote, merged_tree, &cache))
        }
        Ok(TreeMerge::Conflicted(conflicts)) => {
            let mut detail = String::from("merge conflicts during git pull:");
            for conflict in &conflicts {
                let _ = write!(&mut detail, " {}", conflict.path);
            }
            Ok(SyncTransition::Refuse(Str::from_owned(detail)))
        }
        Err(error) => Ok(SyncTransition::Refuse(text!("three-way merge failed during git pull: {error}"))),
    }
}

fn merge_root_trees(
    cache: &Cache,
    base: Ref<Commit>,
    local: Ref<Commit>,
    remote: Ref<Commit>,
) -> Option<(Ref<Tree>, Ref<Tree>, Ref<Tree>)> {
    Some((cache.commit(base)?.tree, cache.commit(local)?.tree, cache.commit(remote)?.tree))
}

/// Advances a push ancestry check once all pending commit reads have settled.
pub fn advance_push(
    call: u64,
    config: &GitRemoteConfig,
    names: &[NamedCommit],
    force: bool,
    recorded_at_millis: u64,
    stage: PushStage,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<SyncTransition, Fault> {
    match stage {
        PushStage::CheckingAncestry { tip, named, last_synced_oid, frontier, mut cache } => {
            let next_frontier = unread_parents(&cache, &frontier);
            if ask_commits(call, &next_frontier, &mut cache, turn)? {
                return Ok(SyncTransition::WaitPush(PushStage::CheckingAncestry {
                    tip,
                    named,
                    last_synced_oid,
                    frontier: next_frontier,
                    cache,
                }));
            }

            // The cache holds the tip's history and nothing else.
            let held = named.into_iter().find(|commit| cache.has_commit(*commit));
            let base = held.map(|commit| NamedCommit { commit, oid: last_synced_oid });
            if base.is_none() && !force {
                return Ok(SyncTransition::Refuse(text!(
                    "`{}` has diverged from last synced commit; pull first or push with `force = true`",
                    config.head
                )));
            }

            let names = match names_behind(&cache, base, tip, names) {
                Ok(names) => names,
                Err(reason) => return Ok(SyncTransition::Refuse(reason)),
            };
            match build_push_request(config, base, names, tip, recorded_at_millis, force) {
                Ok(request) => Ok(SyncTransition::SendPush { tip, request }),
                Err(reason) => Ok(SyncTransition::Refuse(reason)),
            }
        }
        PushStage::Pushing { tip } => Ok(SyncTransition::WaitPush(PushStage::Pushing { tip })),
    }
}

/// The names `names` has for commits behind `base` that a commit pushed from there to `tip` has as its parent.
fn names_behind(
    cache: &Cache,
    base: Option<NamedCommit>,
    tip: Ref<Commit>,
    names: &[NamedCommit],
) -> Result<Vec<NamedCommit>, Str> {
    let pushed = commit_range(cache, base.map(|base| base.commit), tip)
        .map_err(|error| text!("failed to walk the commits to push: {error}"))?;
    let parents: BTreeSet<Ref<Commit>> =
        pushed.iter().filter_map(|commit| cache.commit(*commit)).flat_map(|commit| commit.parents.clone()).collect();

    Ok(names.iter().filter(|named| parents.contains(&named.commit)).copied().collect())
}

/// Builds a validated [`PushGit`] request using the remote's `GitLinkPolicy` and explicit author attribution, `names`
/// the Git names known of commits behind `base`.
pub fn build_push_request(
    config: &GitRemoteConfig,
    base: Option<NamedCommit>,
    names: Vec<NamedCommit>,
    tip: Ref<Commit>,
    recorded_at_millis: u64,
    force: bool,
) -> Result<PushGit, Str> {
    let (author_name, author_email) =
        validate_author_identity(config.author_name.as_str(), config.author_email.as_str())?;
    let remote = build_remote_target(config)?;
    Ok(PushGit {
        remote,
        remote_ref: config.remote_branch.clone(),
        base: base.map(|base| base.commit),
        tip,
        git_base_oid: base.map(|base| base.oid),
        names,
        recorded_at_millis,
        force,
        link_policy: config.link_policy,
        identity_override: Some(GitIdentity { name: author_name, email: author_email }),
    })
}

/// Encodes an atomic Journal batch moving `head` to `commit`, the remote's, and recording `GitSynced`.
pub fn encode_pull_head_move(head: Symbol, remote_oid: GitOid, commit: Ref<Commit>) -> SyncTransition {
    let mut batch = Batch::new();
    if let Err(error) = batch.event(&Head::<Commit>::new(head).move_to(commit).into_event(), Cause::Seed) {
        return SyncTransition::Refuse(text!("failed to stage head move: {error}"));
    }
    let outcome = GitPullOutcome { head, remote_oid, bloomery_commit: commit, updated: true, merged: false };

    encode_pulled(batch, commit, &outcome)
}

/// Encodes a no-op pull batch recording `GitSynced { updated: false }` without moving `head`, which is at `local` and
/// holds the remote's commit as `held`.
pub fn encode_pull_noop(head: Symbol, remote_oid: GitOid, held: Ref<Commit>, local: Ref<Commit>) -> SyncTransition {
    let outcome = GitPullOutcome { head, remote_oid, bloomery_commit: local, updated: false, merged: false };

    encode_pulled(Batch::new(), held, &outcome)
}

/// Encodes `batch` with the `GitSynced` of a pull that came to `outcome`, its remote's commit being `held` here: that
/// commit, and not what the head then points at, is what the remote holds.
fn encode_pulled(mut batch: Batch, held: Ref<Commit>, outcome: &GitPullOutcome) -> SyncTransition {
    let &GitPullOutcome { head, remote_oid, bloomery_commit, updated, .. } = outcome;
    let synced = GitSynced { direction: GitSyncDirection::Pull, head, remote_oid, bloomery_commit: held, updated };
    if let Err(error) = batch.event(&synced, Cause::Seed) {
        return SyncTransition::Refuse(text!("failed to stage git sync event: {error}"));
    }
    let moved = updated.then_some(bloomery_commit);

    encode_transition(&batch, outcome, CommitEffect::Synced { synced, moved })
}

/// Encodes an atomic Journal batch staging merged trees, a merge commit, `HeadMoved`, and `GitSynced`.
fn encode_pull_merge(
    head: Symbol,
    config: &GitRemoteConfig,
    remote_oid: GitOid,
    local: Ref<Commit>,
    remote: Ref<Commit>,
    merged_tree: Ref<Tree>,
    cache: &Cache,
) -> SyncTransition {
    let mut batch = Batch::new();
    for tree in cache.written() {
        if let Err(error) = batch.stage(tree) {
            return SyncTransition::Refuse(text!("failed to stage merged tree: {error}"));
        }
    }
    let merge_commit = Commit {
        tree: merged_tree,
        parents: vec![local, remote],
        message: text!("Merge remote {} into {head}\n", config.remote_branch),
        author: Some(text!("{} <{}>", config.author_name, config.author_email)),
    };
    let commit_ref = match batch.stage(&merge_commit) {
        Ok(reference) => reference,
        Err(error) => return SyncTransition::Refuse(text!("failed to stage merge commit: {error}")),
    };
    if let Err(error) = batch.event(&Head::<Commit>::new(head).move_to(commit_ref).into_event(), Cause::Seed) {
        return SyncTransition::Refuse(text!("failed to stage merge head move: {error}"));
    }
    let outcome = GitPullOutcome { head, remote_oid, bloomery_commit: commit_ref, updated: true, merged: true };

    encode_pulled(batch, remote, &outcome)
}

/// Encodes an atomic Journal batch recording a completed `Push` sync outcome.
pub fn encode_push_synced(head: Symbol, old_oid: GitOid, new_oid: GitOid, tip: Ref<Commit>) -> SyncTransition {
    let updated = old_oid != new_oid;
    let mut batch = Batch::new();
    let synced =
        GitSynced { direction: GitSyncDirection::Push, head, remote_oid: new_oid, bloomery_commit: tip, updated };
    if let Err(error) = batch.event(&synced, Cause::Seed) {
        return SyncTransition::Refuse(text!("failed to stage git push sync event: {error}"));
    }
    let outcome = GitPushOutcome { head, old_oid, new_oid, bloomery_commit: tip, updated };
    encode_transition(&batch, &outcome, CommitEffect::Synced { synced, moved: None })
}

fn encode_transition<T: Plain>(batch: &Batch, outcome: &T, effect: CommitEffect) -> SyncTransition {
    match (to_bytes(batch), to_bytes(outcome)) {
        (Ok(batch), Ok(output)) => SyncTransition::Append { batch, output, effect },
        (Err(error), _) | (_, Err(error)) => SyncTransition::Refuse(text!("failed to encode git outcome: {error}")),
    }
}
