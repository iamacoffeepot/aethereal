//! Ancestry walking, three-way tree merging, Smart HTTP target validation, and atomic Journal batch construction
//! for [`GitBridge`](super::GitBridge) pull and push operations.

use super::{Fetched, GitBridge, PullStage, PushAncestry, PushStage, ReadingArtifact, WantedArtifact};
use crate::types::{
    GitPullOutcome, GitPushOutcome, GitRemoteConfig, GitSyncDirection, GitSynced, HeadNames, NameReach, SyncedNames,
};
use crate::validate::{check_syncable_head, parse_remote_url, validate_author_identity, validate_remote_config};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_journal::{Batch, Cause, Head, Journal, ReadArtifact, Ref, Seq, Symbol};
use aethereal_bloomery_tree::git::remote::{Naming, PushGit, RemoteTarget};
use aethereal_bloomery_tree::git::{GitIdentity, GitNames, GitOid, NamedCommit};
use aethereal_bloomery_tree::{
    Commit, MergeStep, Tree, TreeCache, TreeMerge, commit_range, commits_past, is_ancestor, merge_base, merge_trees,
};
use aethereal_data::{Plain, Str, text, to_bytes};
use aethereal_http::{HostName, Peer, SecretAuth};
use aethereal_secrets::SecretName;
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Next transition produced by stepping a pull or push state machine.
pub enum SyncTransition {
    /// Waiting on in-flight pull artifact reads.
    WaitPull(PullStage),
    /// Waiting on in-flight push ancestry reads.
    WaitPush(PushStage),
    /// Ready to send `PushGit` to `GitRemote`.
    SendPush { tip: Ref<Commit>, at_seq: Seq, request: PushGit },
    /// Ready to append a Journal batch and answer the caller with `output`.
    Append { batch: Vec<u8>, output: Vec<u8> },
    /// Operation refused cleanly with a user-facing error message.
    Refuse(Str),
}

/// What a fetch names: every commit when some read before are not named yet.
#[must_use]
pub const fn fetch_naming(reach: NameReach) -> Naming {
    match reach {
        NameReach::Whole => Naming::New,
        NameReach::Tips => Naming::Whole,
    }
}

/// Validates a [`GitRemoteConfig`] including host-side `SecretName` rules and syncable head eligibility.
///
/// # Errors
///
/// Returns a descriptive reason if the head is non-syncable, any config field is invalid, or the target peer/secret
/// cannot be built.
pub fn validate_host_config(config: &GitRemoteConfig) -> Result<GitRemoteConfig, Str> {
    check_syncable_head(config.head)?;
    let validated = validate_remote_config(config)?;
    if let Some(secret) = validated.secret_name.as_deref() {
        let _ = SecretName::new(secret).map_err(|error| text!("invalid secret name `{secret}`: {error:?}"))?;
    }
    let _ = build_remote_target(&validated)?;
    Ok(validated)
}

/// Builds a Smart HTTP [`RemoteTarget`] for `GitRemote` using `SecretAuth` by vault key name alone.
///
/// # Errors
///
/// Returns a descriptive reason if the URL, hostname, or secret name is invalid.
pub fn build_remote_target(config: &GitRemoteConfig) -> Result<RemoteTarget, Str> {
    let parsed = parse_remote_url(config.url.as_str())?;
    let host_label = parsed.host.clone();
    let host =
        HostName::new(parsed.host).map_err(|_| text!("remote host `{host_label}` exceeds hostname length bounds"))?;
    let peer = if parsed.scheme_https {
        Peer::Tls { host, port: parsed.port }
    } else {
        Peer::Tcp { host, port: parsed.port }
    };
    let auth = match config.secret_name.as_deref() {
        Some(name) => {
            if !parsed.scheme_https {
                return Err(Str::from_static("Secret authentication requires an https:// remote URL"));
            }
            let secret = SecretName::new(name).map_err(|error| text!("invalid secret name `{name}`: {error:?}"))?;
            Some(SecretAuth::bearer(secret))
        }
        None => None,
    };
    Ok(RemoteTarget { peer, repo_path: parsed.repo_path, auth })
}

/// Requests unread commits from `Journal` for `commits`, returning whether any reads are now in flight.
pub fn ask_commits(
    call: u64,
    commits: &[Ref<Commit>],
    cache: &mut TreeCache,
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
    cache: &mut TreeCache,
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
pub fn unread_parents(cache: &TreeCache, frontier: &[Ref<Commit>]) -> Vec<Ref<Commit>> {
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
        PullStage::WalkingHistory { local, fetched, named, frontier, cache, at_seq } => advance_pull_history(
            call,
            head,
            config,
            fast_forward_only,
            local,
            fetched,
            named,
            &frontier,
            cache,
            at_seq,
            turn,
        ),
        PullStage::MergingTrees { local, fetched, base_tree, local_tree, remote_tree, steps, cache, at_seq } => {
            advance_pull_merge(
                call,
                head,
                config,
                local,
                fetched,
                base_tree,
                local_tree,
                remote_tree,
                steps,
                cache,
                at_seq,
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
    fetched: Fetched,
    named: Vec<Ref<Commit>>,
    frontier: &[Ref<Commit>],
    mut cache: TreeCache,
    at_seq: Seq,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<SyncTransition, Fault> {
    let next_frontier = unread_parents(&cache, frontier);
    if ask_commits(call, &next_frontier, &mut cache, turn)? {
        return Ok(SyncTransition::WaitPull(PullStage::WalkingHistory {
            local,
            fetched,
            named,
            frontier: next_frontier,
            cache,
            at_seq,
        }));
    }

    let remote = fetched.commit;
    if is_ancestor(&cache, local, remote).unwrap_or(false) {
        return Ok(encode_pull_head_move(head, fetched));
    }
    // The remote's commit may have been pushed from here, and read back as another: what was pushed is in the history.
    let held = named.iter().copied().find(|commit| is_ancestor(&cache, *commit, local).unwrap_or(false));
    if let Some(held) = held {
        return Ok(encode_pull_noop(head, Fetched { commit: held, ..fetched }, local));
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
            fetched,
            base_tree,
            local_tree,
            remote_tree,
            steps,
            cache,
            at_seq,
        }));
    }
    advance_pull_merge(
        call,
        head,
        config,
        local,
        fetched,
        base_tree,
        local_tree,
        remote_tree,
        steps,
        cache,
        at_seq,
        turn,
    )
}

#[allow(clippy::too_many_arguments, reason = "pull three-way merge state")]
fn advance_pull_merge(
    call: u64,
    head: Symbol,
    config: &GitRemoteConfig,
    local: Ref<Commit>,
    fetched: Fetched,
    base_tree: Ref<Tree>,
    local_tree: Ref<Tree>,
    remote_tree: Ref<Tree>,
    mut steps: Vec<MergeStep>,
    mut cache: TreeCache,
    at_seq: Seq,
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
                fetched,
                base_tree,
                local_tree,
                remote_tree,
                steps: next_steps,
                cache,
                at_seq,
            }));
        }
        steps = next_steps;
    }

    match merge_trees(&mut cache, Some(base_tree), local_tree, remote_tree) {
        Ok(TreeMerge::Merged(merged_tree)) => Ok(encode_pull_merge(head, config, local, fetched, merged_tree, &cache)),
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
    cache: &TreeCache,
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
    force: bool,
    recorded_at_millis: u64,
    stage: PushStage,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<SyncTransition, Fault> {
    match stage {
        PushStage::CheckingAncestry(ancestry) => {
            let PushAncestry { tip, named, last_synced_oid, frontier, mut cache, names, at_seq } = *ancestry;
            let next_frontier = unread_parents(&cache, &frontier);
            if ask_commits(call, &next_frontier, &mut cache, turn)? {
                return Ok(SyncTransition::WaitPush(PushStage::CheckingAncestry(Box::new(PushAncestry {
                    tip,
                    named,
                    last_synced_oid,
                    frontier: next_frontier,
                    cache,
                    names,
                    at_seq,
                }))));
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

            let behind_names = match held_behind(&cache, base, tip, &names) {
                Ok(behind) => behind,
                Err(reason) => return Ok(SyncTransition::Refuse(text!("`{}`: {reason}", config.head))),
            };
            match build_push_request(config, base, behind_names, tip, recorded_at_millis, force) {
                Ok(request) => Ok(SyncTransition::SendPush { tip, at_seq, request }),
                Err(reason) => Ok(SyncTransition::Refuse(reason)),
            }
        }
        PushStage::Pushing { tip, at_seq } => Ok(SyncTransition::WaitPush(PushStage::Pushing { tip, at_seq })),
    }
}

/// The commits behind `base` at which a push from there to `tip` stops, and their Git names as `names` has them: what the
/// remote holds of the history `tip` reaches around `base`, as through a merge of what forked before it. One that is not
/// named was never there, and is sent: unless the names of some that are may be missing, when the push is refused.
fn held_behind(
    cache: &TreeCache,
    base: Option<NamedCommit>,
    tip: Ref<Commit>,
    names: &HeadNames,
) -> Result<Vec<NamedCommit>, Str> {
    let Some(base) = base else {
        return Ok(Vec::new());
    };
    let unwalked = |error| text!("failed to walk the commits to push: {error}");
    let named: BTreeMap<Ref<Commit>, GitOid> = names.iter().map(|named| (named.commit, named.oid)).collect();
    let behind: BTreeSet<Ref<Commit>> = commit_range(cache, None, base.commit).map_err(unwalked)?.into_iter().collect();
    let held = behind.iter().copied().filter(|commit| *commit == base.commit || named.contains_key(commit)).collect();
    let sent = commits_past(cache, held, &[tip]).map_err(unwalked)?;

    let sends_behind = sent.iter().any(|commit| behind.contains(commit));
    if sends_behind && names.may_miss() {
        return Err(Str::from_static(
            "the push reaches a commit from before the last sync whose Git name is not known, as it was synced before \
             names were kept; pull first, which names every commit the remote holds",
        ));
    }

    let parents: BTreeSet<Ref<Commit>> =
        sent.iter().filter_map(|commit| cache.commit(*commit)).flat_map(|commit| commit.parents.clone()).collect();
    let stops = parents.into_iter().filter(|commit| *commit != base.commit && behind.contains(commit));

    Ok(stops.filter_map(|commit| named.get(&commit).map(|&oid| NamedCommit { commit, oid })).collect())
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

/// Encodes an atomic Journal batch moving `head` to the commit `fetched` and recording `GitSynced`.
pub fn encode_pull_head_move(head: Symbol, fetched: Fetched) -> SyncTransition {
    let mut batch = Batch::new();
    if let Err(error) = batch.event(&Head::<Commit>::new(head).move_to(fetched.commit).into_event(), Cause::Seed) {
        return SyncTransition::Refuse(text!("failed to stage head move: {error}"));
    }
    let Fetched { commit, oid, .. } = fetched;
    let outcome = GitPullOutcome { head, remote_oid: oid, bloomery_commit: commit, updated: true, merged: false };

    encode_pulled(batch, fetched, &outcome)
}

/// Encodes a no-op pull batch recording `GitSynced { updated: false }` without moving `head`, which is at `local` and
/// holds the remote's commit as `held` has it.
pub fn encode_pull_noop(head: Symbol, held: Fetched, local: Ref<Commit>) -> SyncTransition {
    let outcome = GitPullOutcome { head, remote_oid: held.oid, bloomery_commit: local, updated: false, merged: false };

    encode_pulled(Batch::new(), held, &outcome)
}

/// Encodes `batch` with the `GitSynced` of a pull that came to `outcome`, its remote's commit being `held`'s here: that
/// commit, and not what the head then points at, is what the remote holds.
fn encode_pulled(batch: Batch, held: Fetched, outcome: &GitPullOutcome) -> SyncTransition {
    let &GitPullOutcome { head, remote_oid, updated, .. } = outcome;
    let Fetched { commit, names, .. } = held;
    let synced =
        GitSynced { direction: GitSyncDirection::Pull, head, remote_oid, bloomery_commit: commit, updated, names };

    encode_synced(batch, synced, outcome)
}

/// Encodes `batch` with `synced` and its tool `outcome`.
fn encode_synced<T: Plain>(mut batch: Batch, synced: GitSynced, outcome: &T) -> SyncTransition {
    if let Err(error) = batch.event(&synced, Cause::Seed) {
        return SyncTransition::Refuse(text!("failed to stage git sync event: {error}"));
    }
    match (to_bytes(&batch), to_bytes(outcome)) {
        (Ok(batch), Ok(output)) => SyncTransition::Append { batch, output },
        (Err(error), _) | (_, Err(error)) => SyncTransition::Refuse(text!("failed to encode git outcome: {error}")),
    }
}

/// Encodes an atomic Journal batch staging merged trees, a merge commit, `HeadMoved`, and `GitSynced`.
fn encode_pull_merge(
    head: Symbol,
    config: &GitRemoteConfig,
    local: Ref<Commit>,
    fetched: Fetched,
    merged_tree: Ref<Tree>,
    cache: &TreeCache,
) -> SyncTransition {
    let mut batch = Batch::new();
    for tree in cache.written() {
        if let Err(error) = batch.stage(tree) {
            return SyncTransition::Refuse(text!("failed to stage merged tree: {error}"));
        }
    }
    let merge_commit = Commit {
        tree: merged_tree,
        parents: vec![local, fetched.commit],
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
    let outcome =
        GitPullOutcome { head, remote_oid: fetched.oid, bloomery_commit: commit_ref, updated: true, merged: true };

    encode_pulled(batch, fetched, &outcome)
}

/// Encodes an atomic Journal batch recording a completed `Push` sync outcome, which sent the commits of `names`. With
/// none, as they did not read, the next pull names the whole history again.
pub fn encode_push_synced(
    head: Symbol,
    old_oid: GitOid,
    new_oid: GitOid,
    tip: Ref<Commit>,
    names: Option<GitNames>,
) -> SyncTransition {
    let updated = old_oid != new_oid;
    let mut batch = Batch::new();
    let names = match names {
        None => SyncedNames::Untold,
        Some(names) if names.commits.is_empty() => SyncedNames::Known,
        Some(names) => match batch.stage(&names) {
            Ok(names) => SyncedNames::New(names),
            Err(error) => return SyncTransition::Refuse(text!("failed to stage git names: {error}")),
        },
    };
    let (direction, remote_oid) = (GitSyncDirection::Push, new_oid);
    let synced = GitSynced { direction, head, remote_oid, bloomery_commit: tip, updated, names };
    let outcome = GitPushOutcome { head, old_oid, new_oid, bloomery_commit: tip, updated };

    encode_synced(batch, synced, &outcome)
}
