//! Host runtime implementation of [`GitBridge`]: linearizable `GitView` queries via `Reactors`, `GitRemote`
//! orchestration, direct [`GitActivitySnapshot`] subscriptions, engine tool handlers, and [`Bootstrap`].

use super::sync::{
    SyncTransition, advance_pull, advance_push, ask_commits, build_push_request, build_remote_target,
    encode_pull_head_move, encode_pull_noop, encode_push_synced, fetch_naming, validate_host_config,
};
use super::{
    AppendingBatch, Fetched, FetchedPull, FetchingRemote, GettingHead, GitBridge, GitBridgeConfig, InspectingReactors,
    Landing, OfferingTools, OpCaller, OpOrder, OpWork, Overtaken, PendingOp, PullStage, PushAncestry, PushStage,
    PushingRemote, QueryMode, QueryingView, ReadingArtifact, ViewPurpose, WantedArtifact,
};
use crate::types::{
    ConfigureGitRemote, GIT_VIEW_NAME, GitAction, GitActivitySnapshot, GitAnswer, GitErrorState, GitHeadActivity,
    GitHeadState, GitHeadTip, GitPhase, GitRemoteBinding, GitRemoteConfig, GitRemoteConfigured, GitRemoteRecord,
    GitRemoteRemoved, GitRemoteRemovedOutcome, GitRemoteStatus, GitRemoteStatusEntry, GitRemoteStatusOutcome,
    GitRemoteSummary, GitSyncState, PullGitRemote, PushGitRemote, RemoveGitRemote, SyncedNames,
};
use crate::validate::{check_syncable_head, tracking_head_for};
use aethereal_actor::{Answered, Beginning, Ended, Ending, Fault, Level, Reply, Speaks, Subscribers, Turn, path};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Cause, GetHead, HeadIs, Journal, Ref, Seq, Symbol,
};
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_reactor::{
    InspectReactors, QueryView, ReactorRootPhase, ReactorRootStep, Reactors, ReactorsSnapshot, ViewDeploymentStatus,
    ViewQueried, ViewWarmStatus, from_bare, to_bare,
};
use aethereal_bloomery_tree::git::remote::{FetchGit, FetchedGit, GitRemote, PushGit, PushedGit};
use aethereal_bloomery_tree::git::{GitNames, NamedCommit};
use aethereal_bloomery_tree::{Commit, Tree, TreeCache};
use aethereal_data::{Digest, Kind, KindId, Plain, Str, text, to_bytes};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Called, Offer, Offered, Tooling, Tools, Withdraw, tools};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// Maximum input bytes decoded for one Git bridge tool call.
const INPUT_BYTES: usize = 64 * 1024;

/// Safety cap on consecutive `InspectReactors` polls while `bloomery.git` catches up in `Feeding` phase.
const MAX_INSPECT_POLLS: u32 = 4096;

#[tools(async)]
impl GitBridge {
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn configure_git_remote(
        &mut self,
        input: ConfigureGitRemote,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let ConfigureGitRemote { head, url, remote_branch, secret_name, author_name, author_email, link_policy } =
            input;
        self.start_tool_order(
            &head,
            |head| {
                OpOrder::Configure(GitRemoteConfig {
                    head,
                    url,
                    remote_branch,
                    secret_name,
                    author_name,
                    author_email,
                    link_policy,
                })
            },
            turn,
        )
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn remove_git_remote(&mut self, input: RemoveGitRemote, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start_tool_order(&input.head, |head| OpOrder::Remove { head }, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn git_remote_status(&mut self, input: GitRemoteStatus, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.start_tool_order(&input.head, |head| OpOrder::Status { head }, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn pull_git_remote(&mut self, input: PullGitRemote, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let PullGitRemote { head, fast_forward_only } = input;
        self.start_tool_order(&head, |head| OpOrder::Pull { head, fast_forward_only }, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn push_git_remote(&mut self, input: PushGitRemote, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let PushGitRemote { head, force } = input;
        self.start_tool_order(&head, |head| OpOrder::Push { head, force }, turn)
    }
}

impl GitBridge {
    fn handle_begin(_: GitBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let worker = turn.me().protocol::<Tooling>();
        let tools = Self::tool_sheets();
        let offered = tools.iter().map(|sheet| Withdraw { tool: sheet.name.clone(), worker }).collect();
        turn.to(path::<Tools>(())).ask(&Offer { tools, worker }, &OfferingTools)?;

        Ok(Self {
            activity: BTreeMap::new(),
            subscribers: Subscribers::default(),
            offered,
            active: BTreeMap::new(),
            next_call: 1,
        })
    }

    fn handle_end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        for withdraw in &self.offered {
            turn.to(path::<Tools>(())).send(withdraw)?;
        }
        Ok(())
    }

    fn handle_tools_offered(
        &mut self,
        (answered, OfferingTools): (Answered<Offered>, OfferingTools),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered == Answered::Yes(Offered::Yes) {
            return Ok(());
        }
        turn.log(Level::Error, format_args!("`GitBridge` tools offer was refused, stopping engine: {answered:?}"));
        turn.quit();
        Ok(())
    }

    fn handle_subscribe_activity(
        &mut self,
        turn: &mut Turn<'_, Self, Speaks<(GitActivitySnapshot,)>>,
    ) -> Result<(), Fault> {
        let subscriber = *turn.from();
        self.subscribers.subscribe(turn, subscriber);
        let snapshot = self.activity_snapshot();
        turn.to(subscriber).send(&snapshot)?;
        Ok(())
    }

    fn handle_unsubscribe_activity(&mut self, turn: &mut Turn<'_, Self>) {
        self.subscribers.unsubscribe(turn.sender());
    }

    fn handle_subscriber_ended(&mut self, ended: &Ended) {
        self.subscribers.ended(ended);
    }

    fn handle_git_action(&mut self, action: GitAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let order = match action {
            GitAction::Configure(config) => OpOrder::Configure(config),
            GitAction::Remove { head } => OpOrder::Remove { head },
            GitAction::Pull { head, fast_forward_only } => OpOrder::Pull { head, fast_forward_only },
            GitAction::Push { head, force } => OpOrder::Push { head, force },
        };
        self.start_order(order, OpCaller::Direct, turn)
    }

    fn handle_head_is(
        &mut self,
        (answered, GettingHead { call }): (Answered<HeadIs>, GettingHead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::AwaitingView { head, purpose } = pending.work else {
            self.active.insert(call, pending);
            return Ok(());
        };
        let target_seq = match answered {
            Answered::Yes(HeadIs { head: target_seq }) => target_seq,
            Answered::No(why) => {
                return self.fail_op(head, pending.caller, &text!("journal did not answer GetHead: {why:?}"), turn);
            }
        };
        self.await_view_at(call, head, target_seq, purpose, pending.caller, turn)
    }

    fn handle_reactors_inspected(
        &mut self,
        (answered, InspectingReactors { call, target_seq, attempts }): (Answered<ReactorsSnapshot>, InspectingReactors),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::AwaitingView { head, purpose } = pending.work else {
            self.active.insert(call, pending);
            return Ok(());
        };
        let snapshot = match answered {
            Answered::Yes(snapshot) => snapshot,
            Answered::No(why) => {
                return self.fail_op(
                    head,
                    pending.caller,
                    &text!("Reactors did not answer InspectReactors: {why:?}"),
                    turn,
                );
            }
        };

        if snapshot.phase == ReactorRootPhase::Stopping {
            return self.fail_op(head, pending.caller, &Str::from_static("reactors are stopping"), turn);
        }
        if snapshot.phase == ReactorRootPhase::Folding {
            // Reactors holds `QueryView` until initial replay completes, avoiding spin loops during startup.
            return self.query_git_view(
                call,
                head,
                QueryMode::AwaitReplay { target_seq },
                purpose,
                pending.caller,
                turn,
            );
        }

        let git_view = snapshot.views.iter().find(|view| view.name == GIT_VIEW_NAME);
        match git_view {
            Some(view) if matches!(view.deployed, ViewDeploymentStatus::Retired) => {
                self.fail_op(head, pending.caller, &Str::from_static("bloomery.git is retired"), turn)
            }
            Some(view) if view.reached_seq >= target_seq && view.serving.is_some() => self.query_git_view(
                call,
                head,
                QueryMode::AtSeq { seq: view.reached_seq },
                purpose,
                pending.caller,
                turn,
            ),
            Some(view)
                if view.reached_seq >= target_seq
                    && view.serving.is_none()
                    && snapshot.step == ReactorRootStep::Idle
                    && matches!(view.warm, ViewWarmStatus::Settled) =>
            {
                self.query_git_view(
                    call,
                    head,
                    QueryMode::AtSeq { seq: view.reached_seq },
                    purpose,
                    pending.caller,
                    turn,
                )
            }
            None if snapshot.step == ReactorRootStep::Idle
                && snapshot.read_seq >= target_seq
                && snapshot.barrier_seq >= target_seq =>
            {
                self.fail_op(
                    head,
                    pending.caller,
                    &Str::from_static("bloomery.git is not deployed in the active reactor set"),
                    turn,
                )
            }
            _ => {
                if attempts >= MAX_INSPECT_POLLS {
                    return self.fail_op(
                        head,
                        pending.caller,
                        &Str::from_static("timed out waiting for bloomery.git view to catch up to journal head"),
                        turn,
                    );
                }
                self.active
                    .insert(call, PendingOp { caller: pending.caller, work: OpWork::AwaitingView { head, purpose } });
                turn.to(path::<Reactors>(()))
                    .ask(&InspectReactors, &InspectingReactors { call, target_seq, attempts: attempts + 1 })?;
                Ok(())
            }
        }
    }

    fn handle_view_queried(
        &mut self,
        (answered, QueryingView { call, mode }): (Answered<ViewQueried>, QueryingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::AwaitingView { head, purpose } = pending.work else {
            self.active.insert(call, pending);
            return Ok(());
        };
        let answer = match decode_git_answer(answered, turn) {
            Ok(answer) => answer,
            Err(reason) => return self.fail_op(head, pending.caller, &reason, turn),
        };
        let GitAnswer::Head(state) = answer else {
            return self.fail_op(
                head,
                pending.caller,
                &Str::from_static("bloomery.git answered All to a Head query"),
                turn,
            );
        };

        match mode {
            QueryMode::AwaitReplay { target_seq } => {
                self.await_view_at(call, head, target_seq, purpose, pending.caller, turn)
            }
            QueryMode::AtSeq { seq: at_seq } => {
                self.resume_with_view(call, *state, at_seq, purpose, pending.caller, turn)
            }
        }
    }

    fn handle_fetched(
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
            Answered::Yes(FetchedGit::Ok { git_oid, commit, journal_head, names }) => {
                let overtaken = Overtaken::default();
                let names = names.map_or(SyncedNames::Known, SyncedNames::New);
                let fetched = Fetched { commit, oid: git_oid, names };
                let pull = FetchedPull { head, config: *config, fast_forward_only, fetched, overtaken };
                self.await_view_at(call, head, journal_head, ViewPurpose::StartPullWalk(Box::new(pull)), caller, turn)
            }
            Answered::Yes(FetchedGit::Err(error)) => {
                self.fail_op(head, caller, &text!("git pull failed: {error}"), turn)
            }
            Answered::No(why) => self.fail_op(head, caller, &text!("git remote did not answer fetch: {why:?}"), turn),
        }
    }

    fn handle_pushed(
        &mut self,
        (answered, PushingRemote { call }): (Answered<PushedGit>, PushingRemote),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOp { caller, work }) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::Push { head, stage: PushStage::Pushing { tip, at_seq }, .. } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };

        match answered {
            Answered::Yes(PushedGit::Ok { old_oid, new_oid, names }) => {
                let names = unpack::<GitNames>(turn.read(&names));
                if let Err(error) = &names {
                    turn.log(Level::Error, format_args!("the git names of a push of `{head}` do not read: {error}"));
                }
                let transition = encode_push_synced(head, old_oid, new_oid, tip, names.ok());
                self.apply_transition(call, head, at_seq, caller, transition, turn)
            }
            Answered::Yes(PushedGit::Err(error)) => {
                self.fail_op(head, caller, &text!("git push failed: {error}"), turn)
            }
            Answered::No(why) => self.fail_op(head, caller, &text!("git remote did not answer push: {why:?}"), turn),
        }
    }

    fn handle_artifact_read(
        &mut self,
        (answered, ReadingArtifact { call, wanted }): (Answered<ArtifactRead>, ReadingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.active.remove(&call) else {
            return Ok(());
        };
        let Some(cache) = work_cache_mut(&mut pending.work) else {
            self.active.insert(call, pending);
            return Ok(());
        };

        let kept = match wanted {
            WantedArtifact::Commit(commit) => {
                decode_artifact::<Commit>(commit.digest(), answered, turn).map(|read| cache.keep_commit(commit, read))
            }
            WantedArtifact::Tree(tree) => {
                decode_artifact::<Tree>(tree.digest(), answered, turn).map(|read| cache.keep_tree(tree, read))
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
                    *config,
                    force,
                    recorded_at_millis,
                    pending.caller,
                    transition,
                    turn,
                )
            }
            other @ (OpWork::AwaitingView { .. } | OpWork::Fetching { .. } | OpWork::Appending { .. }) => {
                self.active.insert(call, PendingOp { caller: pending.caller, work: other });
                Ok(())
            }
        }
    }

    fn handle_appended(
        &mut self,
        (answered, AppendingBatch { call }): (Answered<Appended>, AppendingBatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOp { caller, work }) = self.active.remove(&call) else {
            return Ok(());
        };
        let OpWork::Appending { head, batch, output, landing } = work else {
            self.active.insert(call, PendingOp { caller, work });
            return Ok(());
        };

        match answered {
            Answered::Yes(Appended::Committed { .. }) => {
                self.clear_activity(head, turn)?;
                finish_caller(caller, output, turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => match landing {
                Landing::Records { mut overtaken } => {
                    if let Err(why) = overtaken.again() {
                        return self.fail_op(head, caller, &why, turn);
                    }
                    self.send_append(call, head, actual, caller, batch, output, Landing::Records { overtaken }, turn)
                }
                Landing::Move { from, mut pull } => {
                    if let Err(why) = pull.overtaken.again() {
                        return self.fail_op(head, caller, &why, turn);
                    }
                    self.await_view_at(
                        call,
                        head,
                        actual,
                        ViewPurpose::RelandPull { batch, output, from, pull },
                        caller,
                        turn,
                    )
                }
            },
            refused => self.fail_op(head, caller, &text!("journal append refused: {refused:?}"), turn),
        }
    }

    fn start_tool_order(
        &mut self,
        raw: &str,
        order: impl FnOnce(Symbol) -> OpOrder,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let order = match parse_head(raw) {
            Ok(head) => order(head),
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };
        let (held, later) = turn.hold();
        self.start_order(order, OpCaller::Tool(held), turn)?;
        Ok(Reply::Later(later))
    }

    fn start_order(&mut self, order: OpOrder, caller: OpCaller, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (head, order) = match order {
            OpOrder::Configure(config) => {
                let head = config.head;
                let validated = match validate_host_config(&config) {
                    Ok(valid) => valid,
                    Err(reason) => return self.fail_op(head, caller, &reason, turn),
                };
                if self.is_sync_in_flight(head) {
                    return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
                }
                (head, OpOrder::Configure(validated))
            }
            OpOrder::Remove { head } => {
                if let Err(reason) = check_syncable_head(head) {
                    return refuse_caller(caller, &reason, turn);
                }
                if self.is_sync_in_flight(head) {
                    return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
                }
                (head, OpOrder::Remove { head })
            }
            OpOrder::Status { head } => (head, OpOrder::Status { head }),
            OpOrder::Pull { head, fast_forward_only } => {
                if self.is_sync_in_flight(head) {
                    return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
                }
                (head, OpOrder::Pull { head, fast_forward_only })
            }
            OpOrder::Push { head, force } => {
                if self.is_sync_in_flight(head) {
                    return refuse_caller(caller, &text!("a git sync is already in flight for `{head}`"), turn);
                }
                (head, OpOrder::Push { head, force })
            }
        };

        let call = self.next_id();
        self.active.insert(
            call,
            PendingOp { caller, work: OpWork::AwaitingView { head, purpose: ViewPurpose::Start(Box::new(order)) } },
        );
        turn.to(path::<Journal>(())).ask(&GetHead, &GettingHead { call })?;
        Ok(())
    }

    fn await_view_at(
        &mut self,
        call: u64,
        head: Symbol,
        target_seq: Seq,
        purpose: ViewPurpose,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.active.insert(call, PendingOp { caller, work: OpWork::AwaitingView { head, purpose } });
        turn.to(path::<Reactors>(())).ask(&InspectReactors, &InspectingReactors { call, target_seq, attempts: 0 })?;
        Ok(())
    }

    fn query_git_view(
        &mut self,
        call: u64,
        head: Symbol,
        mode: QueryMode,
        purpose: ViewPurpose,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let query_bytes = match to_bare(&crate::types::GitQuery::Head(head)) {
            Ok(bytes) => bytes,
            Err(error) => return self.fail_op(head, caller, &text!("failed to encode GitView query: {error}"), turn),
        };
        let Ok(query) = turn.put(query_bytes) else {
            return self.fail_op(head, caller, &Str::from_static("engine had no room to stage GitView query"), turn);
        };
        self.active.insert(call, PendingOp { caller, work: OpWork::AwaitingView { head, purpose } });
        turn.to(path::<Reactors>(())).ask(&QueryView { view: GIT_VIEW_NAME, query }, &QueryingView { call, mode })?;
        Ok(())
    }

    fn resume_with_view(
        &mut self,
        call: u64,
        state: GitHeadState,
        at_seq: Seq,
        purpose: ViewPurpose,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match purpose {
            ViewPurpose::Start(order) => match *order {
                OpOrder::Status { head } => self.tell_status(head, &state.remote, caller, turn),
                OpOrder::Configure(validated) => {
                    self.start_configure(call, validated, &state.remote, at_seq, caller, turn)
                }
                OpOrder::Remove { head } => self.start_remove(call, head, &state.remote, at_seq, caller, turn),
                OpOrder::Pull { head, fast_forward_only } => {
                    self.start_pull(call, head, fast_forward_only, &state, caller, turn)
                }
                OpOrder::Push { force, .. } => self.start_push(call, force, state, at_seq, caller, turn),
            },
            ViewPurpose::StartPullWalk(pull) => self.start_walk(call, pull, &state, at_seq, caller, turn),
            ViewPurpose::RelandPull { batch, output, from, pull } => {
                let head = pull.head;
                if state.tip != from {
                    return self.start_walk(call, pull, &state, at_seq, caller, turn);
                }
                self.send_append(call, head, at_seq, caller, batch, output, Landing::Move { from, pull }, turn)
            }
        }
    }

    fn tell_status(
        &self,
        head: Symbol,
        binding: &GitRemoteBinding,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let activity = self.activity.get(&head);
        let status = match binding {
            GitRemoteBinding::Unconfigured => GitRemoteStatusEntry::Unconfigured,
            GitRemoteBinding::Configured(record) => {
                GitRemoteStatusEntry::Configured(Box::new(GitRemoteSummary::from_record(record, activity)))
            }
        };
        let outcome = GitRemoteStatusOutcome { head, status };
        match to_bytes(&outcome) {
            Ok(bytes) => finish_caller(caller, bytes, turn),
            Err(error) => refuse_caller(caller, &text!("failed to encode status: {error}"), turn),
        }
    }

    fn start_configure(
        &mut self,
        call: u64,
        validated: GitRemoteConfig,
        existing: &GitRemoteBinding,
        at_seq: Seq,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let head = validated.head;
        let mut batch = Batch::new();
        if let Err(error) = batch.event(&GitRemoteConfigured { config: validated.clone() }, Cause::Seed) {
            return self.fail_op(head, caller, &text!("failed to encode git config event: {error}"), turn);
        }
        let mut preview = existing.record().cloned().unwrap_or_else(|| GitRemoteRecord::from_config(validated.clone()));
        preview.apply_config(validated);
        let outcome = GitRemoteStatusOutcome {
            head,
            status: GitRemoteStatusEntry::Configured(Box::new(GitRemoteSummary::from_record(&preview, None))),
        };
        let (Ok(batch_bytes), Ok(output_bytes)) = (to_bytes(&batch), to_bytes(&outcome)) else {
            return self.fail_op(head, caller, &Str::from_static("failed to encode git config batch"), turn);
        };
        self.send_append(
            call,
            head,
            at_seq,
            caller,
            batch_bytes,
            output_bytes,
            Landing::Records { overtaken: Overtaken::default() },
            turn,
        )
    }

    fn start_remove(
        &mut self,
        call: u64,
        head: Symbol,
        existing: &GitRemoteBinding,
        at_seq: Seq,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(existing, GitRemoteBinding::Unconfigured) {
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
        self.send_append(
            call,
            head,
            at_seq,
            caller,
            batch_bytes,
            output_bytes,
            Landing::Records { overtaken: Overtaken::default() },
            turn,
        )
    }

    fn start_pull(
        &mut self,
        call: u64,
        head: Symbol,
        fast_forward_only: bool,
        state: &GitHeadState,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = state.remote.record() else {
            return refuse_caller(caller, &text!("no Git remote is configured for `{head}`"), turn);
        };
        let config = record.config.clone();
        let remote = match build_remote_target(&config) {
            Ok(target) => target,
            Err(reason) => return self.fail_op(head, caller, &reason, turn),
        };
        let tracking_head = match tracking_head_for(head) {
            Ok(symbol) => symbol,
            Err(reason) => return self.fail_op(head, caller, &reason, turn),
        };

        self.set_phase(head, GitPhase::Pulling, turn)?;

        let naming = fetch_naming(state.names.reach);
        let names = GitNames { commits: state.names.iter().collect() };
        let Ok(names) = turn.put(to_bytes(&names)?) else {
            return self.fail_op(
                head,
                caller,
                &Str::from_static("engine had no room for the names of its commits"),
                turn,
            );
        };
        let fetch = FetchGit {
            remote,
            reference: config.remote_branch.clone(),
            deepen: None,
            head: tracking_head,
            cause: Cause::Seed,
            names,
            naming,
        };
        turn.to(path::<GitRemote>(())).ask(&fetch, &FetchingRemote { call })?;
        self.active.insert(
            call,
            PendingOp { caller, work: OpWork::Fetching { head, config: Box::new(config), fast_forward_only } },
        );
        Ok(())
    }

    fn start_push(
        &mut self,
        call: u64,
        force: bool,
        state: GitHeadState,
        at_seq: Seq,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let head = state.head;
        let GitRemoteBinding::Configured(record) = state.remote else {
            return refuse_caller(caller, &text!("no Git remote is configured for `{head}`"), turn);
        };
        let Some(tip) = state.tip.commit() else {
            return self.fail_op(head, caller, &text!("`{head}` has no commits to push"), turn);
        };

        let recorded_at_millis = turn.wall_time().secs().saturating_mul(1000);
        let config = record.config;
        self.set_phase(head, GitPhase::Pushing, turn)?;

        let last_remote_oid = match record.sync {
            GitSyncState::NeverSynced => None,
            GitSyncState::Synced { remote_oid, .. } => Some(remote_oid),
        };
        let named: Vec<Ref<Commit>> = last_remote_oid.into_iter().flat_map(|oid| state.names.named(oid)).collect();
        let base = match last_remote_oid {
            Some(oid) if named.contains(&tip) => Some(NamedCommit { commit: tip, oid }),
            Some(last_synced_oid) => {
                let mut cache = TreeCache::default();
                let frontier = vec![tip];
                ask_commits(call, &frontier, &mut cache, turn)?;
                let stage = PushStage::CheckingAncestry(Box::new(PushAncestry {
                    tip,
                    named,
                    last_synced_oid,
                    frontier,
                    cache,
                    names: state.names,
                    at_seq,
                }));
                let work = OpWork::Push { head, config: Box::new(config), force, recorded_at_millis, stage };
                self.active.insert(call, PendingOp { caller, work });
                return Ok(());
            }
            None => None,
        };

        match build_push_request(&config, base, Vec::new(), tip, recorded_at_millis, force) {
            Ok(request) => {
                self.send_push(call, head, config, force, recorded_at_millis, tip, at_seq, &request, caller, turn)
            }
            Err(reason) => self.fail_op(head, caller, &reason, turn),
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
        at_seq: Seq,
        request: &PushGit,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<GitRemote>(())).ask(request, &PushingRemote { call })?;
        self.active.insert(
            call,
            PendingOp {
                caller,
                work: OpWork::Push {
                    head,
                    config: Box::new(config),
                    force,
                    recorded_at_millis,
                    stage: PushStage::Pushing { tip, at_seq },
                },
            },
        );
        Ok(())
    }

    fn start_walk(
        &mut self,
        call: u64,
        pull: Box<FetchedPull>,
        state: &GitHeadState,
        at_seq: Seq,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let FetchedPull { head, fetched, .. } = *pull;
        let Some(local) = state.tip.commit() else {
            let transition = encode_pull_head_move(head, fetched);
            return self.handle_pull_transition(call, pull, GitHeadTip::Unset, at_seq, caller, transition, turn);
        };

        let mut named = vec![fetched.commit];
        named.extend(state.names.named(fetched.oid));
        if named.contains(&local) {
            let transition = encode_pull_noop(head, Fetched { commit: local, ..fetched }, local);
            return self.handle_pull_transition(call, pull, GitHeadTip::At(local), at_seq, caller, transition, turn);
        }

        let mut cache = TreeCache::default();
        let frontier = vec![local, fetched.commit];
        ask_commits(call, &frontier, &mut cache, turn)?;
        let stage = PullStage::WalkingHistory { local, fetched, named, frontier, cache, at_seq };
        self.active.insert(call, PendingOp { caller, work: OpWork::Pull { pull, stage } });
        Ok(())
    }

    fn walk_on(
        &mut self,
        call: u64,
        pull: Box<FetchedPull>,
        stage: PullStage,
        caller: OpCaller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (local, at_seq) = match &stage {
            PullStage::WalkingHistory { local, at_seq, .. } | PullStage::MergingTrees { local, at_seq, .. } => {
                (*local, *at_seq)
            }
        };
        let transition = advance_pull(call, pull.head, &pull.config, pull.fast_forward_only, stage, turn)?;
        self.handle_pull_transition(call, pull, GitHeadTip::At(local), at_seq, caller, transition, turn)
    }

    #[allow(clippy::too_many_arguments, reason = "pull transition state handoff")]
    fn handle_pull_transition(
        &mut self,
        call: u64,
        pull: Box<FetchedPull>,
        from: GitHeadTip,
        at_seq: Seq,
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
                self.send_append(call, head, at_seq, caller, batch, output, Landing::Move { from, pull }, turn)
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
                    PendingOp {
                        caller,
                        work: OpWork::Push { head, config: Box::new(config), force, recorded_at_millis, stage },
                    },
                );
                Ok(())
            }
            SyncTransition::SendPush { tip, at_seq, request } => {
                self.send_push(call, head, config, force, recorded_at_millis, tip, at_seq, &request, caller, turn)
            }
            SyncTransition::Refuse(reason) => self.fail_op(head, caller, &reason, turn),
            SyncTransition::WaitPull(_) | SyncTransition::Append { .. } => Ok(()),
        }
    }

    fn apply_transition(
        &mut self,
        call: u64,
        head: Symbol,
        at_seq: Seq,
        caller: OpCaller,
        transition: SyncTransition,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match transition {
            SyncTransition::Append { batch, output } => self.send_append(
                call,
                head,
                at_seq,
                caller,
                batch,
                output,
                Landing::Records { overtaken: Overtaken::default() },
                turn,
            ),
            SyncTransition::Refuse(reason) => self.fail_op(head, caller, &reason, turn),
            SyncTransition::WaitPull(_) | SyncTransition::WaitPush(_) | SyncTransition::SendPush { .. } => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments, reason = "journal append staging state")]
    fn send_append(
        &mut self,
        call: u64,
        head: Symbol,
        expect_head: Seq,
        caller: OpCaller,
        batch: Vec<u8>,
        output: Vec<u8>,
        landing: Landing,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(payload) = turn.put(batch.clone()) else {
            return self.fail_op(head, caller, &Str::from_static("engine had no room to stage journal batch"), turn);
        };
        let append = Append { expect_head, batch: payload };
        turn.to(path::<Journal>(())).ask(&append, &AppendingBatch { call })?;
        self.active.insert(call, PendingOp { caller, work: OpWork::Appending { head, batch, output, landing } });
        Ok(())
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_call;
        self.next_call = self.next_call.saturating_add(1);
        id
    }

    fn is_sync_in_flight(&self, head: Symbol) -> bool {
        if self.activity.get(&head).is_some_and(|live| live.phase != GitPhase::Idle) {
            return true;
        }
        self.active.values().any(|pending| work_is_sync_for(&pending.work, head))
    }

    fn set_phase(&mut self, head: Symbol, phase: GitPhase, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let entry = GitHeadActivity { head, phase, error: GitErrorState::None };
        let changed = self.activity.get(&head) != Some(&entry);
        self.activity.insert(head, entry);
        if changed {
            self.broadcast_activity(turn)?;
        }
        Ok(())
    }

    fn clear_activity(&mut self, head: Symbol, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.activity.remove(&head).is_some() {
            self.broadcast_activity(turn)?;
        }
        Ok(())
    }

    fn fail_op(
        &mut self,
        head: Symbol,
        caller: OpCaller,
        reason: &Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let entry = GitHeadActivity { head, phase: GitPhase::Idle, error: GitErrorState::Failed(reason.clone()) };
        let changed = self.activity.get(&head) != Some(&entry);
        self.activity.insert(head, entry);
        if changed {
            self.broadcast_activity(turn)?;
        }
        refuse_caller(caller, reason, turn)
    }

    fn activity_snapshot(&self) -> GitActivitySnapshot {
        GitActivitySnapshot { heads: self.activity.values().cloned().collect() }
    }

    fn broadcast_activity(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let snapshot = self.activity_snapshot();
        for &subscriber in self.subscribers.references() {
            turn.to(subscriber).send(&snapshot)?;
        }
        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for GitBridge {
    const SECTION: &'static str = "git_bridge";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), GitBridgeConfig)?;
        Ok(())
    }
}

fn work_cache_mut(work: &mut OpWork) -> Option<&mut TreeCache> {
    match work {
        OpWork::Pull {
            stage: PullStage::WalkingHistory { cache, .. } | PullStage::MergingTrees { cache, .. }, ..
        } => Some(cache),
        OpWork::Push { stage: PushStage::CheckingAncestry(ancestry), .. } => Some(&mut ancestry.cache),
        OpWork::AwaitingView { .. }
        | OpWork::Fetching { .. }
        | OpWork::Push { stage: PushStage::Pushing { .. }, .. }
        | OpWork::Appending { .. } => None,
    }
}

fn work_head(work: &OpWork) -> Symbol {
    match work {
        OpWork::Pull { pull, .. } => pull.head,
        OpWork::AwaitingView { head, .. }
        | OpWork::Fetching { head, .. }
        | OpWork::Push { head, .. }
        | OpWork::Appending { head, .. } => *head,
    }
}

fn work_is_sync_for(work: &OpWork, head: Symbol) -> bool {
    match work {
        OpWork::AwaitingView { head: target, purpose } if *target == head => match purpose {
            ViewPurpose::Start(order) => matches!(order.as_ref(), OpOrder::Pull { .. } | OpOrder::Push { .. }),
            ViewPurpose::StartPullWalk(_) | ViewPurpose::RelandPull { .. } => true,
        },
        OpWork::Fetching { head: target, .. } | OpWork::Push { head: target, .. } => *target == head,
        OpWork::Pull { pull, .. } => pull.head == head,
        OpWork::Appending { head: target, landing: Landing::Move { .. }, .. } => *target == head,
        OpWork::AwaitingView { .. } | OpWork::Appending { .. } => false,
    }
}

fn decode_git_answer(answered: Answered<ViewQueried>, turn: &Turn<'_, GitBridge>) -> Result<GitAnswer, Str> {
    match answered {
        Answered::Yes(ViewQueried::Answer { kind_id, payload, .. }) if kind_id == KindId::of::<GitAnswer>() => {
            from_bare::<GitAnswer>(turn.read(&payload)).map_err(|error| text!("bloomery.git answer: {error}"))
        }
        Answered::Yes(ViewQueried::Answer { .. }) => Err(Str::from_static("bloomery.git answered in another layout")),
        Answered::Yes(ViewQueried::Fault { detail }) => Err(text!("bloomery.git refused: {}", turn.read_utf8(&detail))),
        Answered::Yes(ViewQueried::NotDeployed) => {
            Err(Str::from_static("bloomery.git is not deployed in the active reactor set"))
        }
        Answered::Yes(ViewQueried::Faulted) => Err(Str::from_static("bloomery.git faulted")),
        Answered::No(why) => Err(text!("bloomery.git did not answer: {why:?}")),
    }
}

fn decode_artifact<K: Kind + Plain>(
    digest: Digest,
    answered: Answered<ArtifactRead>,
    turn: &Turn<'_, GitBridge>,
) -> Result<K, Str> {
    let (kind_key, kind_id, payload) = match answered {
        Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload }) => (kind_key, kind_id, payload),
        Answered::Yes(ArtifactRead::Missing) => return Err(text!("the journal keeps no artifact {digest}")),
        Answered::Yes(ArtifactRead::Corrupt) => return Err(text!("the journal's artifact {digest} is corrupt")),
        Answered::Yes(ArtifactRead::Failed) => {
            return Err(text!("the journal could not read the artifact {digest}"));
        }
        Answered::No(why) => return Err(text!("the journal did not answer a read of {digest}: {why:?}")),
    };
    if kind_key != K::KEY || kind_id != KindId::of::<K>() {
        return Err(text!("the journal's artifact {digest} is no {}", K::NAME));
    }
    unpack::<K>(turn.read(&payload)).map_err(|error| text!("the journal's artifact {digest} does not read: {error}"))
}

fn parse_head(raw: &str) -> Result<Symbol, Str> {
    Symbol::parse(raw.trim()).map_err(|error| text!("invalid head symbol `{raw}`: {error}"))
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

pub fn handle_begin(config: GitBridgeConfig, turn: &mut Beginning<'_, GitBridge>) -> Result<GitBridge, Fault> {
    GitBridge::handle_begin(config, turn)
}

pub fn handle_end(bridge: GitBridge, turn: &mut Ending<'_, GitBridge>) -> Result<(), Fault> {
    bridge.handle_end(turn)
}

pub fn handle_tools_offered(
    bridge: &mut GitBridge,
    answered: (Answered<Offered>, OfferingTools),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_tools_offered(answered, turn)
}

pub fn handle_subscribe_activity(
    bridge: &mut GitBridge,
    turn: &mut Turn<'_, GitBridge, Speaks<(GitActivitySnapshot,)>>,
) -> Result<(), Fault> {
    bridge.handle_subscribe_activity(turn)
}

pub fn handle_unsubscribe_activity(bridge: &mut GitBridge, turn: &mut Turn<'_, GitBridge>) {
    bridge.handle_unsubscribe_activity(turn);
}

pub fn handle_subscriber_ended(bridge: &mut GitBridge, ended: &Ended) {
    bridge.handle_subscriber_ended(ended);
}

pub fn handle_git_action(
    bridge: &mut GitBridge,
    action: GitAction,
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_git_action(action, turn)
}

pub fn handle_head_is(
    bridge: &mut GitBridge,
    answered: (Answered<HeadIs>, GettingHead),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_head_is(answered, turn)
}

pub fn handle_reactors_inspected(
    bridge: &mut GitBridge,
    answered: (Answered<ReactorsSnapshot>, InspectingReactors),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_reactors_inspected(answered, turn)
}

pub fn handle_view_queried(
    bridge: &mut GitBridge,
    answered: (Answered<ViewQueried>, QueryingView),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_view_queried(answered, turn)
}

pub fn handle_fetched(
    bridge: &mut GitBridge,
    answered: (Answered<FetchedGit>, FetchingRemote),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_fetched(answered, turn)
}

pub fn handle_pushed(
    bridge: &mut GitBridge,
    answered: (Answered<PushedGit>, PushingRemote),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_pushed(answered, turn)
}

pub fn handle_artifact_read(
    bridge: &mut GitBridge,
    answered: (Answered<ArtifactRead>, ReadingArtifact),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_artifact_read(answered, turn)
}

pub fn handle_appended(
    bridge: &mut GitBridge,
    answered: (Answered<Appended>, AppendingBatch),
    turn: &mut Turn<'_, GitBridge>,
) -> Result<(), Fault> {
    bridge.handle_appended(answered, turn)
}
