//! [`GitBridge`]: Bloomery runtime Git Smart HTTP bridge and engine tools (`configure_git_remote`,
//! `remove_git_remote`, `git_remote_status`, `pull_git_remote`, `push_git_remote`) wired to
//! `aethereal-bloomery-tree::git::remote::GitRemote`, `Journal`, and `StageBus` (ADR-0068).

mod fold;
mod sync;
#[cfg(test)]
mod tests;

use super::asked::Asked;
use super::source::Cache;
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{
    Advanced, Append, Appended, ArtifactRead, Batch, Cause, EntriesRead, Entry, Journal, Listen, ReadEntries,
    ReadSchema, Ref, SchemaRead, Seq, Symbol,
};
use aethereal_bloomery_stage::{
    ConfigureGitRemote, GitPullOutcome, GitRemoteConfig, GitRemoteConfigured, GitRemoteRemoved,
    GitRemoteRemovedOutcome, GitRemoteStatus, GitRemoteStatusOutcome, GitSyncDirection, PullGitRemote, PushGitRemote,
    RemoveGitRemote, StageBus, StageGitAction, StageGitPhase, StageGitRemoteStatus, StageGitSync, SubscribeGitBridge,
};
use aethereal_bloomery_tree::git::GitOid;
use aethereal_bloomery_tree::git::remote::{FetchGit, FetchedGit, GitRemote, PushGit, PushedGit};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{Bound, Budget, Ephemeral, KindId, Plain, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use core::mem;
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

/// Maximum Journal entries read per catchup scan page.
const SCAN_PAGE_ENTRIES: u32 = 64;

/// Maximum automatic retries when `Journal::Append` reports `HeadMoved`.
const MAX_APPEND_RETRIES: u8 = 4;

/// Configuration for [`GitBridge`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.config")]
pub struct GitBridgeConfig;

/// Current Journal catchup scan state of [`GitBridge`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.scan_state")]
enum ScanState {
    #[default]
    Idle,
    Scanning,
    ScanningDirty,
}

/// Ask context for Journal entry scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.scanning")]
pub struct ScanningLog;

/// Ask context for fetching a missing Journal event schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.reading_schema")]
pub struct ReadingSchema {
    kind_id: KindId,
}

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

/// Active work tracked per operation id.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.work")]
enum OpWork {
    Pull { head: Symbol, config: GitRemoteConfig, fast_forward_only: bool, stage: PullStage },
    Push { head: Symbol, config: GitRemoteConfig, force: bool, recorded_at_millis: u64, stage: PushStage },
    Appending { head: Symbol, batch: Vec<u8>, output: Vec<u8>, effect: CommitEffect, retries: u8 },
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

/// One tool call queued until the Journal catchup scan settles.
#[derive(Bound)]
struct QueuedToolCall {
    tool: Str,
    input_bytes: Vec<u8>,
    held: Held<Called>,
}

/// Toolbox worker and `StageBus` bridge serving Bloomery's Git Smart HTTP remote configuration and pull/push sync.
#[derive(Bound)]
#[kind(name = "bloomery.git_bridge")]
pub struct GitBridge {
    remotes: BTreeMap<Symbol, GitRemoteRecord>,
    heads: BTreeMap<Symbol, Ref<Commit>>,
    scan_cursor: Seq,
    journal_head: Seq,
    scan_state: ScanState,
    schemas: Ephemeral<BTreeMap<KindId, SchemaNodes>>,
    pending_schema_entries: Ephemeral<BTreeMap<KindId, Vec<Entry>>>,
    queued_calls: VecDeque<QueuedToolCall>,
    queued_actions: VecDeque<StageGitAction>,
    active: BTreeMap<u64, PendingOp>,
    next_call: u64,
}

impl Tool for GitBridge {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json_spec::<ConfigureGitRemote>(),
            ToolSheet::json_spec::<RemoveGitRemote>(),
            ToolSheet::json_spec::<GitRemoteStatus>(),
            ToolSheet::json_spec::<PullGitRemote>(),
            ToolSheet::json_spec::<PushGitRemote>(),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

#[actor(parent = Anywhere, depends(Journal, GitRemote, StageBus))]
impl GitBridge {
    fn begin(_: GitBridgeConfig, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<StageBus>(())).send(&SubscribeGitBridge)?;
        turn.to(path::<Journal>(())).ask(&ReadEntries { since: Seq::ZERO, limit: SCAN_PAGE_ENTRIES }, &ScanningLog)?;

        Ok(Self {
            remotes: BTreeMap::new(),
            heads: BTreeMap::new(),
            scan_cursor: Seq::ZERO,
            journal_head: Seq::ZERO,
            scan_state: ScanState::Scanning,
            schemas: Ephemeral::default(),
            pending_schema_entries: Ephemeral::default(),
            queued_calls: VecDeque::new(),
            queued_actions: VecDeque::new(),
            active: BTreeMap::new(),
            next_call: 1,
        })
    }

    #[tell]
    fn journal_advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_scan(turn)
    }

    #[tell]
    fn stage_action(&mut self, action: StageGitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.queued_actions.push_back(action);
        self.request_scan(turn)
    }

    #[request]
    fn call(&mut self, Call { tool, input, .. }: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input_bytes = turn.read(&input).to_vec();
        let (held, later) = turn.hold();
        self.queued_calls.push_back(QueuedToolCall { tool, input_bytes, held });
        self.request_scan(turn)?;
        Ok(Reply::Later(later))
    }

    #[answer]
    fn entries_read(
        &mut self,
        (answered, ScanningLog): (Answered<EntriesRead>, ScanningLog),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let dirty_again = self.scan_state == ScanState::ScanningDirty;
        self.scan_state = ScanState::Idle;

        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            self.drain_queued(turn)?;
            return Ok(());
        };
        self.journal_head = self.journal_head.max(head);

        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            self.drain_queued(turn)?;
            return Ok(());
        };

        let mut changed = false;
        let mut schemas_to_fetch = Vec::new();
        let schemas = mem::take(&mut *self.schemas);
        for entry in &page {
            self.scan_cursor = self.scan_cursor.max(entry.seq);
            let (entry_changed, missing) = apply_entry(&mut self.remotes, &mut self.heads, entry, &schemas);
            if entry_changed {
                changed = true;
            }
            if let Some(kind_id) = missing {
                let queued = self.pending_schema_entries.entry(kind_id).or_default();
                if queued.is_empty() {
                    schemas_to_fetch.push(kind_id);
                }
                queued.push(entry.clone());
            }
        }
        *self.schemas = schemas;

        for kind_id in schemas_to_fetch {
            turn.to(path::<Journal>(())).ask(&ReadSchema { kind_id }, &ReadingSchema { kind_id })?;
        }
        if changed {
            self.sync_stage_bus(turn)?;
        }

        if self.scan_cursor < head || dirty_again {
            self.request_scan(turn)?;
            return Ok(());
        }

        if self.pending_schema_entries.is_empty() {
            self.drain_queued(turn)?;
        }
        Ok(())
    }

    #[answer]
    fn schema_read(
        &mut self,
        (answered, ReadingSchema { kind_id }): (Answered<SchemaRead>, ReadingSchema),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let pending = self.pending_schema_entries.remove(&kind_id).unwrap_or_default();
        if let Answered::Yes(SchemaRead::Found(found)) = answered {
            self.schemas.insert(kind_id, found.schema);
            let schemas = mem::take(&mut *self.schemas);
            let mut changed = false;
            for entry in &pending {
                let (entry_changed, _) = apply_entry(&mut self.remotes, &mut self.heads, entry, &schemas);
                if entry_changed {
                    changed = true;
                }
            }
            *self.schemas = schemas;
            if changed {
                self.sync_stage_bus(turn)?;
            }
        }
        if self.scan_state == ScanState::Idle && self.pending_schema_entries.is_empty() {
            self.drain_queued(turn)?;
        }
        Ok(())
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
        let OpWork::Pull { head, config, fast_forward_only, .. } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };

        let (remote_oid, remote_commit) = match answered {
            Answered::Yes(FetchedGit::Ok { git_oid, commit, journal_head, .. }) => {
                self.journal_head = self.journal_head.max(journal_head);
                (git_oid, commit)
            }
            Answered::Yes(FetchedGit::Err(error)) => {
                return self.fail_op(head, caller, &text!("git pull failed: {error}"), turn);
            }
            Answered::No(why) => {
                return self.fail_op(head, caller, &text!("git remote did not answer fetch: {why:?}"), turn);
            }
        };

        let last_synced_commit = self.remotes.get(&head).and_then(|record| record.last_bloomery_commit);
        let last_synced_oid = self.remotes.get(&head).and_then(|record| record.last_remote_oid);
        let Some(local_commit) = self.heads.get(&head).copied() else {
            let transition = encode_pull_head_move(head, remote_oid, remote_commit, true, false);
            let effect = CommitEffect::Synced {
                direction: GitSyncDirection::Pull,
                head,
                remote_oid,
                bloomery_commit: remote_commit,
                updated: true,
                move_head: true,
            };
            return self.apply_transition(call, head, caller, transition, effect, turn);
        };

        let already_synced = local_commit == remote_commit
            || (last_synced_oid == Some(remote_oid) && last_synced_commit == Some(local_commit));
        if already_synced {
            let transition = encode_pull_noop(head, remote_oid, local_commit);
            let effect = CommitEffect::Synced {
                direction: GitSyncDirection::Pull,
                head,
                remote_oid,
                bloomery_commit: local_commit,
                updated: false,
                move_head: false,
            };
            return self.apply_transition(call, head, caller, transition, effect, turn);
        }

        let mut cache = Cache::default();
        let initial = vec![local_commit, remote_commit];
        if ask_commits(call, &initial, &mut cache, turn)? {
            let stage = PullStage::WalkingHistory {
                local: local_commit,
                remote: remote_commit,
                remote_oid,
                last_synced_commit,
                last_synced_oid,
                frontier: initial,
                cache,
            };
            self.active
                .insert(call, PendingOp { caller, work: OpWork::Pull { head, config, fast_forward_only, stage } });
            return Ok(());
        }

        let stage = PullStage::WalkingHistory {
            local: local_commit,
            remote: remote_commit,
            remote_oid,
            last_synced_commit,
            last_synced_oid,
            frontier: initial,
            cache,
        };
        let transition = advance_pull(call, head, &config, fast_forward_only, stage, turn)?;
        self.handle_pull_transition(call, head, config, fast_forward_only, remote_oid, caller, transition, turn)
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
            OpWork::Pull { head, config, fast_forward_only, stage } => {
                let remote_oid = match &stage {
                    PullStage::WalkingHistory { remote_oid, .. } | PullStage::MergingTrees { remote_oid, .. } => {
                        *remote_oid
                    }
                    PullStage::Fetching => GitOid::ZERO,
                };
                let transition = advance_pull(call, head, &config, fast_forward_only, stage, turn)?;
                self.handle_pull_transition(
                    call,
                    head,
                    config,
                    fast_forward_only,
                    remote_oid,
                    pending.caller,
                    transition,
                    turn,
                )
            }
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
            other @ OpWork::Appending { .. } => {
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
        let OpWork::Appending { head, batch, output, effect, retries } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };

        match answered {
            Answered::Yes(Appended::Committed { head: committed_head, .. }) => {
                self.journal_head = self.journal_head.max(committed_head);
                self.apply_commit_effect(effect);
                self.sync_stage_bus(turn)?;
                finish_caller(caller, output, turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) if retries < MAX_APPEND_RETRIES => {
                self.journal_head = actual;
                self.send_append(call, head, caller, batch, output, effect, retries + 1, turn)
            }
            refused => self.fail_op(head, caller, &text!("journal append refused: {refused:?}"), turn),
        }
    }
}

impl GitBridge {
    fn next_id(&mut self) -> u64 {
        let id = self.next_call;
        self.next_call = self.next_call.saturating_add(1);
        id
    }

    fn request_scan(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.scan_state {
            ScanState::Idle => {
                self.scan_state = ScanState::Scanning;
                turn.to(path::<Journal>(()))
                    .ask(&ReadEntries { since: self.scan_cursor, limit: SCAN_PAGE_ENTRIES }, &ScanningLog)?;
            }
            ScanState::Scanning => {
                self.scan_state = ScanState::ScanningDirty;
            }
            ScanState::ScanningDirty => {}
        }
        Ok(())
    }

    fn drain_queued(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while let Some(call) = self.queued_calls.pop_front() {
            self.dispatch_tool_call(call, turn)?;
        }
        while let Some(action) = self.queued_actions.pop_front() {
            self.dispatch_stage_action(action, turn)?;
        }
        Ok(())
    }

    fn dispatch_tool_call(&mut self, queued: QueuedToolCall, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match queued.tool.as_str() {
            ConfigureGitRemote::NAME => {
                let input = match decode_tool_input::<ConfigureGitRemote>(&queued.input_bytes) {
                    Ok(input) => input,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                let head = match parse_head(input.head.as_str()) {
                    Ok(head) => head,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                let config = GitRemoteConfig {
                    head,
                    url: input.url,
                    remote_branch: input.remote_branch,
                    secret_name: input.secret_name,
                    author_name: input.author_name,
                    author_email: input.author_email,
                    link_policy: input.link_policy,
                };
                self.start_configure(&config, OpCaller::Tool(queued.held), turn)
            }
            RemoveGitRemote::NAME => {
                let input = match decode_tool_input::<RemoveGitRemote>(&queued.input_bytes) {
                    Ok(input) => input,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                let head = match parse_head(input.head.as_str()) {
                    Ok(head) => head,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                self.start_remove(head, OpCaller::Tool(queued.held), turn)
            }
            GitRemoteStatus::NAME => {
                let input = match decode_tool_input::<GitRemoteStatus>(&queued.input_bytes) {
                    Ok(input) => input,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                let head = match parse_head(input.head.as_str()) {
                    Ok(head) => head,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                let outcome =
                    GitRemoteStatusOutcome { head, remote: self.remotes.get(&head).map(GitRemoteRecord::to_status) };
                match to_bytes(&outcome) {
                    Ok(bytes) => finish_caller(OpCaller::Tool(queued.held), bytes, turn),
                    Err(error) => {
                        refuse_caller(OpCaller::Tool(queued.held), &text!("failed to encode status: {error}"), turn)
                    }
                }
            }
            PullGitRemote::NAME => {
                let input = match decode_tool_input::<PullGitRemote>(&queued.input_bytes) {
                    Ok(input) => input,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                let head = match parse_head(input.head.as_str()) {
                    Ok(head) => head,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                self.start_pull(head, input.fast_forward_only, OpCaller::Tool(queued.held), turn)
            }
            PushGitRemote::NAME => {
                let input = match decode_tool_input::<PushGitRemote>(&queued.input_bytes) {
                    Ok(input) => input,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                let head = match parse_head(input.head.as_str()) {
                    Ok(head) => head,
                    Err(reason) => return refuse_caller(OpCaller::Tool(queued.held), &reason, turn),
                };
                self.start_push(head, input.force, OpCaller::Tool(queued.held), turn)
            }
            other => refuse_caller(OpCaller::Tool(queued.held), &text!("unknown git tool `{other}`"), turn),
        }
    }

    fn dispatch_stage_action(&mut self, action: StageGitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            StageGitAction::Configure(config) => self.start_configure(&config, OpCaller::Stage, turn),
            StageGitAction::Remove { head } => self.start_remove(head, OpCaller::Stage, turn),
            StageGitAction::Pull { head, fast_forward_only } => {
                self.start_pull(head, fast_forward_only, OpCaller::Stage, turn)
            }
            StageGitAction::Push { head, force } => self.start_push(head, force, OpCaller::Stage, turn),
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
        self.send_append(call, head, caller, batch_bytes, output_bytes, CommitEffect::Configure(validated), 0, turn)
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
        self.send_append(call, head, caller, batch_bytes, output_bytes, CommitEffect::Remove { head }, 0, turn)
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
        self.active.insert(
            call,
            PendingOp { caller, work: OpWork::Pull { head, config, fast_forward_only, stage: PullStage::Fetching } },
        );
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

    #[allow(clippy::too_many_arguments, reason = "pull state transition dispatcher")]
    fn handle_pull_transition(
        &mut self,
        call: u64,
        head: Symbol,
        config: GitRemoteConfig,
        fast_forward_only: bool,
        remote_oid: GitOid,
        caller: OpCaller,
        transition: SyncTransition,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match transition {
            SyncTransition::WaitPull(stage) => {
                self.active
                    .insert(call, PendingOp { caller, work: OpWork::Pull { head, config, fast_forward_only, stage } });
                Ok(())
            }
            SyncTransition::Append { batch, output } => {
                let Some(outcome) = decode_pull_outcome(&output) else {
                    return self.fail_op(head, caller, &Str::from_static("failed to inspect pull outcome"), turn);
                };
                let effect = CommitEffect::Synced {
                    direction: GitSyncDirection::Pull,
                    head,
                    remote_oid,
                    bloomery_commit: outcome.bloomery_commit,
                    updated: outcome.updated,
                    move_head: outcome.updated,
                };
                self.send_append(call, head, caller, batch, output, effect, 0, turn)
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
                self.send_append(call, head, caller, batch, output, effect, 0, turn)
            }
            SyncTransition::Refuse(reason) => self.fail_op(head, caller, &reason, turn),
            _ => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments, reason = "journal append retry state")]
    fn send_append(
        &mut self,
        call: u64,
        head: Symbol,
        caller: OpCaller,
        batch: Vec<u8>,
        output: Vec<u8>,
        effect: CommitEffect,
        retries: u8,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(payload) = turn.put(batch.clone()) else {
            return self.fail_op(head, caller, &Str::from_static("engine had no room to stage journal batch"), turn);
        };
        turn.to(path::<Journal>(()))
            .ask(&Append { expect_head: self.journal_head, batch: payload }, &AppendingBatch { call })?;
        self.active
            .insert(call, PendingOp { caller, work: OpWork::Appending { head, batch, output, effect, retries } });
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
        OpWork::Pull { head, .. } | OpWork::Push { head, .. } | OpWork::Appending { head, .. } => *head,
    }
}

fn parse_head(raw: &str) -> Result<Symbol, Str> {
    Symbol::parse(raw.trim()).map_err(|error| text!("invalid head symbol `{raw}`: {error}"))
}

fn decode_tool_input<T: ToolSpec<Input = T> + Plain>(bytes: &[u8]) -> Result<T, Str> {
    from_bytes::<T>(bytes, &mut Budget::new(INPUT_BYTES))
        .map_err(|error| text!("invalid input for `{}`: {error}", T::NAME))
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
