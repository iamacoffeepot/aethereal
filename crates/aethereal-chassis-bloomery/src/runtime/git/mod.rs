//! [`GitBridge`]: Bloomery runtime Git Smart HTTP bridge and engine tools (`configure_git_remote`,
//! `remove_git_remote`, `git_remote_status`, `pull_git_remote`, `push_git_remote`) wired to
//! `aethereal-bloomery-tree::git::remote::GitRemote`, `Journal`, and `StageBus` (ADR-0068).

mod fold;
mod sync;
#[cfg(test)]
mod tests;

use super::asked::Asked;
use super::placing::{Overtaken, Tip};
use super::source::Cache;
use aethereal_actor::{Answered, Anywhere, Fault, Held, Level, NoContext, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{
    Advanced, Append, Appended, ArtifactRead, Batch, Cause, DispatchOutcome, EntriesRead, Follower, GetHead, HeadIs,
    Journal, Listen, Ref, SchemaRead, Symbol, Unfollowed,
};
use aethereal_bloomery_stage::{
    ConfigureGitRemote, GitPullOutcome, GitRemoteConfig, GitRemoteConfigured, GitRemoteRemoved,
    GitRemoteRemovedOutcome, GitRemoteStatus, GitRemoteStatusOutcome, GitSyncDirection, PullGitRemote, PushGitRemote,
    RemoveGitRemote, StageBus, StageGitAction, StageGitPhase, StageGitRemoteStatus, StageGitSync, SubscribeGitBridge,
};
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::git::remote::{FetchGit, FetchedGit, GitRemote, PushGit, PushedGit};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Called, tools};
use fold::{
    GitRemoteRecord, apply_entry, build_remote_target, check_syncable_head, tracking_head_for, validate_host_config,
};
use std::collections::{BTreeMap, VecDeque};
use sync::{
    PullStage, PushStage, SyncTransition, advance_pull, advance_push, ask_commits, build_push_request,
    encode_pull_head_move, encode_pull_noop, encode_push_synced,
};

/// Maximum input bytes decoded for one Git bridge tool call.
const INPUT_BYTES: usize = 64 * 1024;

/// Configuration for [`GitBridge`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.config")]
pub struct GitBridgeConfig;

/// Which artifact a pull or push ancestry/merge step asked `Journal` for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.wanted_artifact")]
pub enum WantedArtifact {
    Commit(Ref<Commit>),
    Tree(Ref<Tree>),
}

/// Ask context for `Journal::ReadArtifact` calls during pull/push ancestry and merge walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.reading_artifact")]
pub struct ReadingArtifact {
    pub call: u64,
    pub wanted: WantedArtifact,
}

/// Ask context for `GitRemote::FetchGit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.fetching")]
pub struct FetchingRemote {
    call: u64,
}

/// Ask context for `GitRemote::PushGit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.pushing")]
pub struct PushingRemote {
    call: u64,
}

/// Ask context for `Journal::Append`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.appending")]
pub struct AppendingBatch {
    call: u64,
}

/// Who initiated an in-flight operation: a Toolbox caller or Desk over `StageBus`.
#[derive(Bound)]
enum OpCaller {
    Tool(Held<Called>),
    Stage,
}

/// Local mutation to apply immediately once an appended Journal batch commits.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.commit_effect")]
enum CommitEffect {
    Configure(GitRemoteConfig),
    Remove {
        head: Symbol,
    },
    Synced {
        direction: GitSyncDirection,
        head: Symbol,
        remote_oid: GitOid,
        bloomery_commit: Ref<Commit>,
        updated: bool,
        move_head: bool,
    },
}

/// A pull whose remote commit is fetched: what its walk starts from, and starts from again when its head moves under it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.fetched")]
struct FetchedPull {
    head: Symbol,
    config: GitRemoteConfig,
    fast_forward_only: bool,
    remote: Ref<Commit>,
    remote_oid: GitOid,
    overtaken: Overtaken,
}

/// What a batch to append holds, and so when it may land.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.landing")]
enum Landing {
    /// Records alone, which hold wherever any head points.
    Records { overtaken: Overtaken },
    /// The move of the pulled head, made as it pointed at `from`: it lands only while the head is still there.
    Move { from: Tip, pull: Box<FetchedPull> },
}

impl Landing {
    /// Counts an append refused because the log had moved on.
    fn overtaken(&mut self) -> Result<(), Str> {
        match self {
            Self::Records { overtaken } => overtaken.again(),
            Self::Move { pull, .. } => pull.overtaken.again(),
        }
    }
}

/// Active work tracked per operation id.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.work")]
enum OpWork {
    Fetching { head: Symbol, config: GitRemoteConfig, fast_forward_only: bool },
    Pull { pull: Box<FetchedPull>, stage: PullStage },
    Push { head: Symbol, config: GitRemoteConfig, force: bool, recorded_at_millis: u64, stage: PushStage },
    Appending { head: Symbol, batch: Vec<u8>, output: Vec<u8>, effect: CommitEffect, landing: Landing },
}

impl OpWork {
    fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Pull {
                stage: PullStage::WalkingHistory { cache, .. } | PullStage::MergingTrees { cache, .. },
                ..
            }
            | Self::Push { stage: PushStage::CheckingAncestry { cache, .. }, .. } => Some(cache),
            _ => None,
        }
    }
}

/// One in-flight Git remote operation.
#[derive(Bound)]
struct PendingOp {
    caller: OpCaller,
    work: OpWork,
}

/// What a tool call asks for: an action the stage may ask for too, or a head's status, which only a tool reads.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum ToolOrder {
    Act(StageGitAction),
    Status { head: Symbol },
}

/// One tool call queued until the log is folded as far as the Journal has it.
#[derive(Bound)]
struct QueuedToolCall {
    order: ToolOrder,
    held: Held<Called>,
}

/// Toolbox worker and `StageBus` bridge serving Bloomery's Git Smart HTTP remote configuration and pull/push sync.
#[derive(Bound)]
#[kind(name = "bloomery.git_bridge")]
pub struct GitBridge {
    remotes: BTreeMap<Symbol, GitRemoteRecord>,
    heads: BTreeMap<Symbol, Ref<Commit>>,
    follower: Follower,
    queued_calls: VecDeque<QueuedToolCall>,
    queued_actions: VecDeque<StageGitAction>,
    active: BTreeMap<u64, PendingOp>,
    /// The operations whose batch is appended once the log is folded as far as the Journal has it.
    landing: VecDeque<u64>,
    next_call: u64,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Journal, GitRemote, StageBus))]
impl GitBridge {
    fn begin(_: GitBridgeConfig, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<StageBus>(())).send(&SubscribeGitBridge)?;
        turn.to(path::<Journal>(())).ask_bare(&GetHead)?;

        Ok(Self {
            remotes: BTreeMap::new(),
            heads: BTreeMap::new(),
            follower: Follower::default(),
            queued_calls: VecDeque::new(),
            queued_actions: VecDeque::new(),
            active: BTreeMap::new(),
            landing: VecDeque::new(),
            next_call: 1,
        })
    }

    #[tell]
    fn journal_advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.follower.advanced(head);
        self.follow(turn)
    }

    #[tell]
    fn stage_action(&mut self, action: StageGitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.queued_actions.push_back(action);
        self.follower.check();
        self.follow(turn)
    }

    #[answer]
    fn head_is(&mut self, answered: Answered<HeadIs>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.head_is(&answered);
        self.read(read, turn)
    }

    #[answer]
    fn entries_read(&mut self, answered: Answered<EntriesRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.entries_read(&answered, |entries| turn.read(entries));
        self.read(read, turn)
    }

    #[answer]
    fn schema_read(&mut self, answered: Answered<SchemaRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let read = self.follower.schema_read(answered);
        self.read(read, turn)
    }

    #[answer]
    fn fetched(
        &mut self,
        (answered, FetchingRemote { call }): (Answered<FetchedGit>, FetchingRemote),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOp { caller, work }) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::Fetching { head, config, fast_forward_only } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };

        match answered {
            Answered::Yes(FetchedGit::Ok { git_oid, commit, journal_head, .. }) => {
                self.follower.advanced(journal_head);
                let overtaken = Overtaken::default();
                let pull =
                    FetchedPull { head, config, fast_forward_only, remote: commit, remote_oid: git_oid, overtaken };
                self.start_walk(call, Box::new(pull), caller, turn)
            }
            Answered::Yes(FetchedGit::Err(error)) => {
                self.fail_op(head, caller, &text!("git pull failed: {error}"), turn)
            }
            Answered::No(why) => self.fail_op(head, caller, &text!("git remote did not answer fetch: {why:?}"), turn),
        }
    }

    #[answer]
    fn pushed(
        &mut self,
        (answered, PushingRemote { call }): (Answered<PushedGit>, PushingRemote),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOp { caller, work }) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::Push { head, stage: PushStage::Pushing { tip }, .. } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };

        match answered {
            Answered::Yes(PushedGit::Ok { old_oid, new_oid }) => {
                let transition = encode_push_synced(head, old_oid, new_oid, tip);
                let effect = CommitEffect::Synced {
                    direction: GitSyncDirection::Push,
                    head,
                    remote_oid: new_oid,
                    bloomery_commit: tip,
                    updated: old_oid != new_oid,
                    move_head: false,
                };
                self.apply_transition(call, head, caller, transition, effect, turn)
            }
            Answered::Yes(PushedGit::Err(error)) => {
                self.fail_op(head, caller, &text!("git push failed: {error}"), turn)
            }
            Answered::No(why) => self.fail_op(head, caller, &text!("git remote did not answer push: {why:?}"), turn),
        }
    }

    #[answer]
    fn artifact_read(
        &mut self,
        (answered, ReadingArtifact { call, wanted }): (Answered<ArtifactRead>, ReadingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.active.remove(&call) else {
            return Ok(());
        };
        let Some(cache) = pending.work.cache_mut() else {
            self.active.insert(call, pending);
            return Ok(());
        };

        let kept = match wanted {
            WantedArtifact::Commit(commit) => {
                turn.artifact::<Commit>(commit.digest(), answered).map(|read| cache.keep_commit(commit, read))
            }
            WantedArtifact::Tree(tree) => {
                turn.artifact::<Tree>(tree.digest(), answered).map(|read| cache.keep_tree(tree, read))
            }
        };
        if let Err(reason) = kept {
            let head = work_head(&pending.work);
            return self.fail_op(head, pending.caller, &reason, turn);
        }

        if !cache.answered() {
            self.active.insert(call, pending);
            return Ok(());
        }

        match pending.work {
            OpWork::Pull { pull, stage } => self.walk_on(call, pull, stage, pending.caller, turn),
            OpWork::Push { head, config, force, recorded_at_millis, stage } => {
                let transition = advance_push(call, &config, force, recorded_at_millis, stage, turn)?;
                self.handle_push_transition(
                    call,
                    head,
                    config,
                    force,
                    recorded_at_millis,
                    pending.caller,
                    transition,
                    turn,
                )
            }
            other @ (OpWork::Fetching { .. } | OpWork::Appending { .. }) => {
                self.active.insert(call, PendingOp { caller: pending.caller, work: other });
                Ok(())
            }
        }
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, AppendingBatch { call }): (Answered<Appended>, AppendingBatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOp { caller, work }) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::Appending { head, batch, output, effect, mut landing } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };

        match answered {
            Answered::Yes(Appended::Committed { head: committed_head, .. }) => {
                self.follower.advanced(committed_head);
                self.apply_commit_effect(effect);
                self.sync_stage_bus(turn)?;
                finish_caller(caller, output, turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => {
                self.follower.advanced(actual);
                if let Err(why) = landing.overtaken() {
                    return self.fail_op(head, caller, &why, turn);
                }
                self.land_folded(call, caller, OpWork::Appending { head, batch, output, effect, landing }, turn)
            }
            refused => self.fail_op(head, caller, &text!("journal append refused: {refused:?}"), turn),
        }
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn configure_git_remote(
        &mut self,
        input: ConfigureGitRemote,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let ConfigureGitRemote { head, url, remote_branch, secret_name, author_name, author_email, link_policy } =
            input;
        let configure = |head| {
            let config =
                GitRemoteConfig { head, url, remote_branch, secret_name, author_name, author_email, link_policy };
            ToolOrder::Act(StageGitAction::Configure(config))
        };
        self.queue(&head, configure, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn remove_git_remote(&mut self, input: RemoveGitRemote, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.queue(&input.head, |head| ToolOrder::Act(StageGitAction::Remove { head }), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn git_remote_status(&mut self, input: GitRemoteStatus, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.queue(&input.head, |head| ToolOrder::Status { head }, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn pull_git_remote(&mut self, input: PullGitRemote, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let PullGitRemote { head, fast_forward_only } = input;
        self.queue(&head, |head| ToolOrder::Act(StageGitAction::Pull { head, fast_forward_only }), turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn push_git_remote(&mut self, input: PushGitRemote, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let PushGitRemote { head, force } = input;
        self.queue(&head, |head| ToolOrder::Act(StageGitAction::Push { head, force }), turn)
    }
}

impl GitBridge {
    /// Queues what `order` makes of the head `raw` names until the log is folded as far as the Journal has it, holding
    /// the call; or refuses a `raw` that names none.
    fn queue(
        &mut self,
        raw: &str,
        order: impl FnOnce(Symbol) -> ToolOrder,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let order = match parse_head(raw) {
            Ok(head) => order(head),
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };
        let (held, later) = turn.hold();
        self.queued_calls.push_back(QueuedToolCall { order, held });
        self.follower.check();
        self.follow(turn)?;

        Ok(Reply::Later(later))
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_call;
        self.next_call = self.next_call.saturating_add(1);
        id
    }

    /// The journal answered a read of the log: what it brought is folded, and the log is read on.
    fn read(&mut self, read: Result<(), Unfollowed>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Err(error) = read {
            turn.log(Level::Error, format_args!("the git bridge cannot follow the log: {error}"));
        }

        let mut changed = false;
        let passed = self.follower.fold(|followed| {
            let outcome = apply_entry(&mut self.remotes, &mut self.heads, followed.entry, followed.schemas);
            changed |= matches!(outcome, DispatchOutcome::Handled(true));
            outcome
        });
        for entry in passed {
            turn.log(Level::Error, format_args!("the git bridge cannot fold the log: {entry}"));
        }
        if changed {
            self.sync_stage_bus(turn)?;
        }

        self.follow(turn)
    }

    /// Asks for what the follower reads next, and once it has nothing to read, serves what waited for it.
    fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(next) = self.follower.next_read() {
            next.ask(&mut turn.to(path::<Journal>(())), &NoContext)?;
        }
        if self.follower.is_rested() {
            self.land_waiting(turn)?;
            self.drain_queued(turn)?;
        }

        Ok(())
    }

    /// Lands each batch that waited for the log to be folded.
    fn land_waiting(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while let Some(call) = self.landing.pop_front() {
            self.land(call, turn)?;
        }

        Ok(())
    }

    fn drain_queued(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while let Some(QueuedToolCall { order, held }) = self.queued_calls.pop_front() {
            let caller = OpCaller::Tool(held);
            match order {
                ToolOrder::Act(action) => self.act(action, caller, turn)?,
                ToolOrder::Status { head } => self.tell_status(head, caller, turn)?,
            }
        }
        while let Some(action) = self.queued_actions.pop_front() {
            self.act(action, OpCaller::Stage, turn)?;
        }
        Ok(())
    }

    fn act(&mut self, action: StageGitAction, caller: OpCaller, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            StageGitAction::Configure(config) => self.start_configure(&config, caller, turn),
            StageGitAction::Remove { head } => self.start_remove(head, caller, turn),
            StageGitAction::Pull { head, fast_forward_only } => self.start_pull(head, fast_forward_only, caller, turn),
            StageGitAction::Push { head, force } => self.start_push(head, force, caller, turn),
        }
    }

    fn tell_status(&self, head: Symbol, caller: OpCaller, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let outcome = GitRemoteStatusOutcome { head, remote: self.remotes.get(&head).map(GitRemoteRecord::to_status) };
        match to_bytes(&outcome) {
            Ok(bytes) => finish_caller(caller, bytes, turn),
            Err(error) => refuse_caller(caller, &text!("failed to encode status: {error}"), turn),
        }
    }

    fn start_configure(
        &mut self,
        config: &GitRemoteConfig,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let head = config.head;
        let validated = match validate_host_config(config) {
            Ok(valid) => valid,
            Err(reason) => return self.fail_op(head, caller, &reason, turn),
        };
        if self.remotes.get(&head).is_some_and(|record| record.phase != StageGitPhase::Idle) {
            return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
        }

        let mut batch = Batch::new();
        if let Err(error) = batch.event(&GitRemoteConfigured { config: validated.clone() }, Cause::Seed) {
            return self.fail_op(head, caller, &text!("failed to encode git config event: {error}"), turn);
        }
        let mut preview =
            self.remotes.get(&head).cloned().unwrap_or_else(|| GitRemoteRecord::from_config(validated.clone()));
        preview.apply_config(validated.clone());
        let outcome = GitRemoteStatusOutcome { head, remote: Some(preview.to_status()) };
        let (Ok(batch_bytes), Ok(output_bytes)) = (to_bytes(&batch), to_bytes(&outcome)) else {
            return self.fail_op(head, caller, &Str::from_static("failed to encode git config batch"), turn);
        };
        let call = self.next_id();
        self.send_append(call, head, caller, batch_bytes, output_bytes, CommitEffect::Configure(validated), turn)
    }

    fn start_remove(&mut self, head: Symbol, caller: OpCaller, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Err(reason) = check_syncable_head(head) {
            return refuse_caller(caller, &reason, turn);
        }
        if self.remotes.get(&head).is_some_and(|record| record.phase != StageGitPhase::Idle) {
            return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
        }
        if !self.remotes.contains_key(&head) {
            let outcome = GitRemoteRemovedOutcome { head, removed: false };
            return match to_bytes(&outcome) {
                Ok(bytes) => finish_caller(caller, bytes, turn),
                Err(error) => refuse_caller(caller, &text!("failed to encode outcome: {error}"), turn),
            };
        }

        let mut batch = Batch::new();
        if let Err(error) = batch.event(&GitRemoteRemoved { head }, Cause::Seed) {
            return self.fail_op(head, caller, &text!("failed to encode git removal event: {error}"), turn);
        }
        let outcome = GitRemoteRemovedOutcome { head, removed: true };
        let (Ok(batch_bytes), Ok(output_bytes)) = (to_bytes(&batch), to_bytes(&outcome)) else {
            return self.fail_op(head, caller, &Str::from_static("failed to encode git removal batch"), turn);
        };
        let call = self.next_id();
        self.send_append(call, head, caller, batch_bytes, output_bytes, CommitEffect::Remove { head }, turn)
    }

    fn start_pull(
        &mut self,
        head: Symbol,
        fast_forward_only: bool,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.remotes.get_mut(&head) else {
            return refuse_caller(caller, &text!("no Git remote is configured for `{head}`"), turn);
        };
        if record.phase != StageGitPhase::Idle {
            return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
        }
        let config = record.config.clone();
        let remote = match build_remote_target(&config) {
            Ok(target) => target,
            Err(reason) => return self.fail_op(head, caller, &reason, turn),
        };
        let tracking_head = match tracking_head_for(head) {
            Ok(symbol) => symbol,
            Err(reason) => return self.fail_op(head, caller, &reason, turn),
        };

        record.phase = StageGitPhase::Pulling;
        record.last_error = Str::empty();
        self.sync_stage_bus(turn)?;

        let call = self.next_id();
        let fetch = FetchGit {
            remote,
            reference: config.remote_branch.clone(),
            deepen: None,
            head: tracking_head,
            cause: Cause::Seed,
        };
        turn.to(path::<GitRemote>(())).ask(&fetch, &FetchingRemote { call })?;
        self.active.insert(call, PendingOp { caller, work: OpWork::Fetching { head, config, fast_forward_only } });
        Ok(())
    }

    fn start_push(
        &mut self,
        head: Symbol,
        force: bool,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.remotes.get(&head).cloned() else {
            return refuse_caller(caller, &text!("no Git remote is configured for `{head}`"), turn);
        };
        if record.phase != StageGitPhase::Idle {
            return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
        }
        let Some(tip) = self.heads.get(&head).copied() else {
            return self.fail_op(head, caller, &text!("`{head}` has no commits to push"), turn);
        };

        let recorded_at_millis = turn.wall_time().secs().saturating_mul(1000);
        let config = record.config.clone();
        if let Some(live_record) = self.remotes.get_mut(&head) {
            live_record.phase = StageGitPhase::Pushing;
            live_record.last_error = Str::empty();
        }
        self.sync_stage_bus(turn)?;

        let call = self.next_id();
        match (record.last_bloomery_commit, record.last_remote_oid) {
            (Some(last_commit), Some(last_oid)) if last_commit == tip => {
                match build_push_request(&config, Some(tip), tip, Some(last_oid), recorded_at_millis, force) {
                    Ok(request) => {
                        self.send_push(call, head, config, force, recorded_at_millis, tip, &request, caller, turn)
                    }
                    Err(reason) => self.fail_op(head, caller, &reason, turn),
                }
            }
            (Some(last_commit), Some(last_oid)) => {
                let mut cache = Cache::default();
                let initial = vec![tip, last_commit];
                if ask_commits(call, &initial, &mut cache, turn)? {
                    let stage = PushStage::CheckingAncestry {
                        tip,
                        last_synced_commit: last_commit,
                        last_synced_oid: last_oid,
                        frontier: initial,
                        cache,
                    };
                    self.active.insert(
                        call,
                        PendingOp { caller, work: OpWork::Push { head, config, force, recorded_at_millis, stage } },
                    );
                    return Ok(());
                }
                let stage = PushStage::CheckingAncestry {
                    tip,
                    last_synced_commit: last_commit,
                    last_synced_oid: last_oid,
                    frontier: initial,
                    cache,
                };
                let transition = advance_push(call, &config, force, recorded_at_millis, stage, turn)?;
                self.handle_push_transition(call, head, config, force, recorded_at_millis, caller, transition, turn)
            }
            _ => match build_push_request(&config, None, tip, None, recorded_at_millis, force) {
                Ok(request) => {
                    self.send_push(call, head, config, force, recorded_at_millis, tip, &request, caller, turn)
                }
                Err(reason) => self.fail_op(head, caller, &reason, turn),
            },
        }
    }

    #[allow(clippy::too_many_arguments, reason = "state machine handoff carrying validated push parameters")]
    fn send_push(
        &mut self,
        call: u64,
        head: Symbol,
        config: GitRemoteConfig,
        force: bool,
        recorded_at_millis: u64,
        tip: Ref<Commit>,
        request: &PushGit,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<GitRemote>(())).ask(request, &PushingRemote { call })?;
        self.active.insert(
            call,
            PendingOp {
                caller,
                work: OpWork::Push { head, config, force, recorded_at_millis, stage: PushStage::Pushing { tip } },
            },
        );
        Ok(())
    }

    /// Starts a fetched pull from where its head points: a head not set yet is set to the remote's commit, and any other
    /// is walked back from, beside the remote's, to tell a fast-forward from a merge.
    fn start_walk(
        &mut self,
        call: u64,
        pull: Box<FetchedPull>,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let FetchedPull { head, remote, remote_oid, .. } = *pull;
        let last_synced_commit = self.remotes.get(&head).and_then(|record| record.last_bloomery_commit);
        let last_synced_oid = self.remotes.get(&head).and_then(|record| record.last_remote_oid);
        let Some(local) = self.heads.get(&head).copied() else {
            let transition = encode_pull_head_move(head, remote_oid, remote, true, false);
            return self.handle_pull_transition(call, pull, Tip::Unset, caller, transition, turn);
        };

        let already_synced =
            local == remote || (last_synced_oid == Some(remote_oid) && last_synced_commit == Some(local));
        if already_synced {
            let transition = encode_pull_noop(head, remote_oid, local);
            return self.handle_pull_transition(call, pull, Tip::At(local), caller, transition, turn);
        }

        let mut cache = Cache::default();
        let frontier = vec![local, remote];
        ask_commits(call, &frontier, &mut cache, turn)?;
        let stage = PullStage::WalkingHistory {
            local,
            remote,
            remote_oid,
            last_synced_commit,
            last_synced_oid,
            frontier,
            cache,
        };
        self.active.insert(call, PendingOp { caller, work: OpWork::Pull { pull, stage } });

        Ok(())
    }

    /// Steps a pull whose every read is answered.
    fn walk_on(
        &mut self,
        call: u64,
        pull: Box<FetchedPull>,
        stage: PullStage,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let from = Tip::At(stage.local());
        let transition = advance_pull(call, pull.head, &pull.config, pull.fast_forward_only, stage, turn)?;

        self.handle_pull_transition(call, pull, from, caller, transition, turn)
    }

    /// Goes on with a pull as `transition` says, worked out with its head at `from`.
    fn handle_pull_transition(
        &mut self,
        call: u64,
        pull: Box<FetchedPull>,
        from: Tip,
        caller: OpCaller,
        transition: SyncTransition,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let head = pull.head;
        match transition {
            SyncTransition::WaitPull(stage) => {
                self.active.insert(call, PendingOp { caller, work: OpWork::Pull { pull, stage } });
                Ok(())
            }
            SyncTransition::Append { batch, output } => {
                let Some(outcome) = decode_pull_outcome(&output) else {
                    return self.fail_op(head, caller, &Str::from_static("failed to inspect pull outcome"), turn);
                };
                let effect = CommitEffect::Synced {
                    direction: GitSyncDirection::Pull,
                    head,
                    remote_oid: pull.remote_oid,
                    bloomery_commit: outcome.bloomery_commit,
                    updated: outcome.updated,
                    move_head: outcome.updated,
                };
                let landing = Landing::Move { from, pull };
                self.land_folded(call, caller, OpWork::Appending { head, batch, output, effect, landing }, turn)
            }
            SyncTransition::Refuse(reason) => self.fail_op(head, caller, &reason, turn),
            SyncTransition::WaitPush(_) | SyncTransition::SendPush { .. } => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments, reason = "push state transition dispatcher")]
    fn handle_push_transition(
        &mut self,
        call: u64,
        head: Symbol,
        config: GitRemoteConfig,
        force: bool,
        recorded_at_millis: u64,
        caller: OpCaller,
        transition: SyncTransition,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match transition {
            SyncTransition::WaitPush(stage) => {
                self.active.insert(
                    call,
                    PendingOp { caller, work: OpWork::Push { head, config, force, recorded_at_millis, stage } },
                );
                Ok(())
            }
            SyncTransition::SendPush { tip, request } => {
                self.send_push(call, head, config, force, recorded_at_millis, tip, &request, caller, turn)
            }
            SyncTransition::Refuse(reason) => self.fail_op(head, caller, &reason, turn),
            SyncTransition::WaitPull(_) | SyncTransition::Append { .. } => Ok(()),
        }
    }

    fn apply_transition(
        &mut self,
        call: u64,
        head: Symbol,
        caller: OpCaller,
        transition: SyncTransition,
        effect: CommitEffect,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match transition {
            SyncTransition::Append { batch, output } => {
                self.send_append(call, head, caller, batch, output, effect, turn)
            }
            SyncTransition::Refuse(reason) => self.fail_op(head, caller, &reason, turn),
            _ => Ok(()),
        }
    }

    /// Appends a batch of records for the operation `call`, once the log is folded.
    #[allow(clippy::too_many_arguments, reason = "journal append state")]
    fn send_append(
        &mut self,
        call: u64,
        head: Symbol,
        caller: OpCaller,
        batch: Vec<u8>,
        output: Vec<u8>,
        effect: CommitEffect,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let landing = Landing::Records { overtaken: Overtaken::default() };

        self.land_folded(call, caller, OpWork::Appending { head, batch, output, effect, landing }, turn)
    }

    /// Holds the operation `call`, whose `work` has a batch to append, and lands it once the log is folded as far as the
    /// Journal has it.
    fn land_folded(
        &mut self,
        call: u64,
        caller: OpCaller,
        work: OpWork,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.active.insert(call, PendingOp { caller, work });
        self.landing.push_back(call);

        self.follow(turn)
    }

    /// Appends the batch of the operation `call` at the entry the log is folded to, where every head points as the fold
    /// has it: a pull whose head left the commit the batch was made from is walked again from where it points now.
    fn land(&mut self, call: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(PendingOp { caller, work }) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::Appending { head, batch, output, effect, landing } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };
        let landing = match landing {
            Landing::Move { from, pull } if Tip::from(self.heads.get(&head).copied()) != from => {
                return self.start_walk(call, pull, caller, turn);
            }
            landing => landing,
        };

        let Ok(payload) = turn.put(batch.clone()) else {
            return self.fail_op(head, caller, &Str::from_static("engine had no room to stage journal batch"), turn);
        };
        let append = Append { expect_head: self.follower.cursor(), batch: payload };
        turn.to(path::<Journal>(())).ask(&append, &AppendingBatch { call })?;
        self.active
            .insert(call, PendingOp { caller, work: OpWork::Appending { head, batch, output, effect, landing } });

        Ok(())
    }

    fn apply_commit_effect(&mut self, effect: CommitEffect) {
        match effect {
            CommitEffect::Configure(config) => {
                let head = config.head;
                if let Some(record) = self.remotes.get_mut(&head) {
                    record.apply_config(config);
                    record.phase = StageGitPhase::Idle;
                } else {
                    self.remotes.insert(head, GitRemoteRecord::from_config(config));
                }
            }
            CommitEffect::Remove { head } => {
                self.remotes.remove(&head);
            }
            CommitEffect::Synced { direction, head, remote_oid, bloomery_commit, updated, move_head } => {
                if move_head {
                    self.heads.insert(head, bloomery_commit);
                }
                if let Some(record) = self.remotes.get_mut(&head) {
                    record.phase = StageGitPhase::Idle;
                    record.last_direction = Some(direction);
                    record.last_remote_oid = Some(remote_oid);
                    record.last_bloomery_commit = Some(bloomery_commit);
                    record.last_updated = updated;
                    record.last_error = Str::empty();
                }
            }
        }
    }

    fn fail_op(
        &mut self,
        head: Symbol,
        caller: OpCaller,
        reason: &Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(record) = self.remotes.get_mut(&head) {
            record.phase = StageGitPhase::Idle;
            record.last_error = reason.clone();
            self.sync_stage_bus(turn)?;
        }
        refuse_caller(caller, reason, turn)
    }

    fn sync_stage_bus(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let remotes: Vec<StageGitRemoteStatus> = self.remotes.values().map(GitRemoteRecord::to_status).collect();
        turn.to(path::<StageBus>(())).send(&StageGitSync { remotes })?;
        Ok(())
    }
}

fn work_head(work: &OpWork) -> Symbol {
    match work {
        OpWork::Pull { pull, .. } => pull.head,
        OpWork::Fetching { head, .. } | OpWork::Push { head, .. } | OpWork::Appending { head, .. } => *head,
    }
}

fn parse_head(raw: &str) -> Result<Symbol, Str> {
    Symbol::parse(raw.trim()).map_err(|error| text!("invalid head symbol `{raw}`: {error}"))
}

fn decode_pull_outcome(bytes: &[u8]) -> Option<GitPullOutcome> {
    from_bytes::<GitPullOutcome>(bytes, &mut Budget::new(INPUT_BYTES)).ok()
}

fn finish_caller(caller: OpCaller, output: Vec<u8>, turn: &mut Turn<'_, GitBridge>) -> Result<(), Fault> {
    if let OpCaller::Tool(held) = caller {
        let reply = Called::output(turn, output);
        turn.answer(held, &reply)?;
    }
    Ok(())
}

fn refuse_caller(caller: OpCaller, reason: &Str, turn: &mut Turn<'_, GitBridge>) -> Result<(), Fault> {
    if let OpCaller::Tool(held) = caller {
        turn.answer(held, &Called::Refused(reason.clone()))?;
    }
    Ok(())
}
