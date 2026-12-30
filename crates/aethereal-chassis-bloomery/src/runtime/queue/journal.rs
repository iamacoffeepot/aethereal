//! Journal scanning, schema/view/artifact answer handlers, and `enqueue_patch` completion for [`QueueBridge`].

use super::artifacts::{
    BuildSabiArtifacts, PendingOutputReads, SabiOutputSlot, decode_sabi_blob_text, plan_output_reads,
};
use super::fold::{extract_runtime_fault, needs_build_sabi_artifacts};
use super::sabi::SabiEvaluation;
use super::{
    ArtifactContext, INPUT_BYTES, JournalHead, MAX_ANCESTRY_HOPS, PatchRecord, PendingEnqueue, ProfilesQuery,
    QueueBridge, ViewCheck, actions, agents, diff, review,
};
use aethereal_acp::ProfileList;
use aethereal_actor::{Answered, Fault, Held, Level, Turn, path};
use aethereal_bloomery_journal::{
    ArtifactRead, DispatchOutcome, Followed, HeadRef, Journal, ReadArtifact, Ref, Seq, StageId, Unfollowed,
};
use aethereal_bloomery_programs::{EnqueuePatch, PatchEnqueued};
use aethereal_bloomery_reactor::ViewQueried;
use aethereal_bloomery_stage::{MergeStatus, PatchDiffStats, QueuedPatch, StageBus};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BranchSnapshot, MAIN_SOURCE};
use aethereal_data::{Budget, Str, from_bytes, to_bytes};
use aethereal_tools::Called;
use core::mem;

impl QueueBridge {
    /// The journal answered a read of the log: what it brought is folded, and the log is read on.
    pub fn handle_read(&mut self, read: Result<(), Unfollowed>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Err(error) = read {
            turn.log(Level::Error, format_args!("the queue bridge cannot follow the log: {error}"));
        }

        let mut dirty = false;
        let mut live_faults = Vec::new();
        let mut follower = mem::take(&mut self.follower);
        let passed = follower.fold(|Followed { entry, schemas, is_live }| {
            if is_live {
                match extract_runtime_fault(entry, schemas) {
                    DispatchOutcome::Unmatched => {}
                    DispatchOutcome::Handled(fault) => live_faults.push(fault),
                    DispatchOutcome::NeedsSchema(kind_id) => return DispatchOutcome::NeedsSchema(kind_id),
                    DispatchOutcome::Fault(error) => return DispatchOutcome::Fault(error),
                }
            }
            let outcome = self.apply_entry_with_schemas(entry, schemas);
            dirty |= matches!(outcome, DispatchOutcome::Handled(true));
            outcome
        });
        self.follower = follower;

        for entry in passed {
            turn.log(Level::Error, format_args!("the queue bridge cannot fold the log: {entry}"));
        }
        if dirty {
            self.sync_stage_bus(turn)?;
        }
        for fault in live_faults {
            turn.to(path::<StageBus>(())).send(&fault)?;
        }

        self.follow(turn)
    }

    pub fn handle_view_queried(
        &mut self,
        (answered, context): (Answered<ViewQueried>, ViewCheck),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ViewCheck::Baseline => actions::on_baseline_read(self, answered, turn),
            ViewCheck::Branches { call } => {
                let Some(PendingEnqueue::CheckingBranches { held, request }) = self.calls.remove(&call) else {
                    return Ok(());
                };
                let main_head = match answered {
                    Answered::Yes(ViewQueried::Answer { payload, .. }) => {
                        let bytes = turn.read(&payload);
                        from_bytes::<BranchSnapshot>(bytes, &mut Budget::new(INPUT_BYTES))
                            .ok()
                            .and_then(|snap| snap.heads.into_iter().find(|head| head.head == MAIN_SOURCE.symbol()))
                    }
                    _ => None,
                };
                let main_commit = main_head.as_ref().map(|head| head.commit).or_else(|| self.main_commit.commit());
                let base_tree = main_head.map(|head| head.tree);
                let commit_ref = request.commit;
                turn.to(path::<Journal>(()))
                    .ask(&ReadArtifact { digest: commit_ref.digest() }, &ArtifactContext::Commit { call })?;
                self.calls.insert(
                    call,
                    PendingEnqueue::ReadingCommit {
                        held,
                        request,
                        main_commit,
                        base_tree,
                        ancestors: Vec::new(),
                        frontier: Vec::new(),
                        hops_left: MAX_ANCESTRY_HOPS,
                    },
                );
                Ok(())
            }
        }
    }

    pub fn handle_artifact_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ArtifactContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let call = match context {
            ArtifactContext::Commit { call } => call,
            ArtifactContext::AnalyseResult { call } => {
                return self.on_analyse_result_read(answered, call, turn);
            }
            ArtifactContext::OutputBlob { call, slot } => {
                return self.on_output_blob_read(answered, call, slot, turn);
            }
            ArtifactContext::ReviewAudio { blob } => {
                review::on_review_audio_blob_read(self, answered, blob, turn);
                return Ok(());
            }
            ArtifactContext::PatchDiffBaseCommit { request_id } => {
                return diff::on_base_commit_read(self, answered, request_id, turn);
            }
            ArtifactContext::PatchDiffTree { request_id, is_target } => {
                return diff::on_tree_read(self, answered, request_id, is_target, turn);
            }
            ArtifactContext::PatchDiffBlob { request_id, is_target } => {
                return diff::on_blob_read(self, answered, request_id, is_target, turn);
            }
        };
        if let Some(PendingEnqueue::ReadingCommit {
            held,
            request,
            main_commit,
            base_tree,
            mut ancestors,
            mut frontier,
            hops_left,
        }) = self.calls.remove(&call)
        {
            let parents = match answered {
                Answered::Yes(ArtifactRead::Found { payload, .. }) => {
                    let bytes = turn.read(&payload);
                    from_bytes::<Commit>(bytes, &mut Budget::new(INPUT_BYTES))
                        .ok()
                        .map(|commit| commit.parents)
                        .unwrap_or_default()
                }
                _ => Vec::new(),
            };
            for parent in parents {
                if !ancestors.contains(&parent) {
                    ancestors.push(parent);
                    frontier.push(parent);
                }
            }
            let clean = match main_commit {
                None => true,
                Some(main) => main == request.commit || ancestors.contains(&main),
            };
            let next_hops = hops_left.saturating_sub(1);
            if !clean && next_hops > 0 {
                if let Some(next_commit) = frontier.pop() {
                    turn.to(path::<Journal>(()))
                        .ask(&ReadArtifact { digest: next_commit.digest() }, &ArtifactContext::Commit { call })?;
                    self.calls.insert(
                        call,
                        PendingEnqueue::ReadingCommit {
                            held,
                            request,
                            main_commit,
                            base_tree,
                            ancestors,
                            frontier,
                            hops_left: next_hops,
                        },
                    );
                    return Ok(());
                }
            }
            if needs_build_sabi_artifacts(&request) {
                let build = request.build;
                let pending =
                    PendingEnqueue::LoadingEnqueueArtifacts { held, request, parents: ancestors, base_tree, clean };
                return self.begin_build_artifact_load(call, build, pending, turn);
            }

            return self.finish_enqueue_patch(held, request, ancestors, base_tree, clean, turn);
        }
        Ok(())
    }

    /// Goes on with each call whose build's analysis is folded, and once the log is read as far as it goes, with those
    /// whose build has none.
    fn resume_analyses(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for call in mem::take(&mut self.analyses_awaited) {
            let Some(build) = self.calls.get(&call).and_then(PendingEnqueue::build_seq) else {
                continue;
            };
            if let Some(step) = self.sabi.analyse_step(build) {
                let req = ReadArtifact { digest: step.result.digest() };
                turn.to(path::<Journal>(())).ask(&req, &ArtifactContext::AnalyseResult { call })?;
                continue;
            }
            if !self.follower.is_rested() {
                self.analyses_awaited.push(call);
                continue;
            }
            if let Some(pending) = self.calls.remove(&call) {
                let empty = BuildSabiArtifacts::default();
                self.sabi.cache_build_artifacts(build, empty.clone());
                self.finish_call_with_artifacts(pending, &empty, turn)?;
            }
        }

        Ok(())
    }

    fn on_analyse_result_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        call: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Some(build) = pending.build_seq() else {
            return Ok(());
        };
        let reads = match (answered, self.sabi.analyse_step(build)) {
            (Answered::Yes(ArtifactRead::Found { payload, .. }), Some(step)) => {
                let bytes = turn.read(&payload);
                plan_output_reads(bytes, &step.staged)
            }
            _ => Vec::new(),
        };
        if reads.is_empty() {
            let empty = BuildSabiArtifacts::default();
            self.sabi.cache_build_artifacts(build, empty.clone());
            return self.finish_call_with_artifacts(pending, &empty, turn);
        }
        let mut pending_reads = PendingOutputReads { remaining: reads, collected: BuildSabiArtifacts::default() };
        let (slot, digest) = pending_reads.remaining.remove(0);
        self.sabi.start_output_reads(call, pending_reads);
        self.calls.insert(call, pending);
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &ArtifactContext::OutputBlob { call, slot })?;
        Ok(())
    }

    fn on_output_blob_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        call: u64,
        slot: SabiOutputSlot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered {
            let decoded = decode_sabi_blob_text(turn.read(&payload));
            if let Some(state) = self.sabi.pending_reads_mut(call) {
                match slot {
                    SabiOutputSlot::CostLedger => state.collected.cost_ledger_text = decoded,
                    SabiOutputSlot::CostSurvey => state.collected.cost_survey_text = decoded,
                    SabiOutputSlot::AttentionReport => state.collected.attention_report_json = decoded,
                }
            }
        }
        let next_read = self.sabi.pending_reads_mut(call).and_then(|state| {
            if state.remaining.is_empty() {
                None
            } else {
                Some(state.remaining.remove(0))
            }
        });
        if let Some((next_slot, digest)) = next_read {
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest }, &ArtifactContext::OutputBlob { call, slot: next_slot })?;
            return Ok(());
        }
        let artifacts = self.sabi.take_pending_reads(call).map(|state| state.collected).unwrap_or_default();
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        if let Some(build) = pending.build_seq() {
            self.sabi.cache_build_artifacts(build, artifacts.clone());
        }
        self.finish_call_with_artifacts(pending, &artifacts, turn)
    }

    pub fn begin_build_artifact_load(
        &mut self,
        call: u64,
        build: Seq,
        pending: PendingEnqueue,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(cached) = self.sabi.cached_build_artifacts(build) {
            return self.finish_call_with_artifacts(pending, &cached, turn);
        }

        self.calls.insert(call, pending);
        self.analyses_awaited.push(call);
        self.follower.check();
        self.follow(turn)
    }

    fn finish_call_with_artifacts(
        &mut self,
        pending: PendingEnqueue,
        artifacts: &BuildSabiArtifacts,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match pending {
            PendingEnqueue::LoadingEnqueueArtifacts { held, mut request, parents, base_tree, clean } => {
                if request.cost_ledger_text.is_none() {
                    request.cost_ledger_text.clone_from(&artifacts.cost_ledger_text);
                }
                if request.cost_survey_text.is_none() {
                    request.cost_survey_text.clone_from(&artifacts.cost_survey_text);
                }
                if request.attention_report_json.is_none() {
                    request.attention_report_json.clone_from(&artifacts.attention_report_json);
                }
                self.finish_enqueue_patch(held, request, parents, base_tree, clean, turn)
            }
            PendingEnqueue::LoadingSteerArtifacts { held, request } => {
                let stage = request.stage.unwrap_or_else(|| {
                    self.sabi
                        .build_target(request.build)
                        .and_then(|target| self.stage_for_build_target(target))
                        .map_or(StageId::Void, StageId::Project)
                });
                let outcome = self.sabi.evaluate_build_steering(stage, artifacts);
                let bytes = to_bytes(&outcome)?;
                let called = Called::output(turn, bytes);
                turn.answer(held, &called)?;
                Ok(())
            }
            PendingEnqueue::CheckingBranches { .. } | PendingEnqueue::ReadingCommit { .. } => Ok(()),
        }
    }

    fn resolve_enqueue_stage(&self, branch: &HeadRef, request: &EnqueuePatch) -> StageId {
        let crate_leaf = request
            .crate_dir
            .as_str()
            .trim()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|segment| !segment.is_empty());
        self.agent_view
            .agent_by_branch(branch)
            .and_then(|agent_id| self.agent_view.detail(agent_id, 0))
            .map(|detail| match detail.summary.scope {
                aethereal_bloomery_views::AgentScope::General => StageId::Void,
                aethereal_bloomery_views::AgentScope::Project(project) => StageId::Project(project),
            })
            .filter(|resolved| !resolved.is_void())
            .or(request.stage)
            .or_else(|| {
                self.sabi
                    .build_target(request.build)
                    .or(crate_leaf)
                    .and_then(|target| self.stage_for_build_target(target))
                    .map(StageId::Project)
            })
            .unwrap_or(StageId::Void)
    }

    fn finish_enqueue_patch(
        &mut self,
        held: Held<Called>,
        request: EnqueuePatch,
        parents: Vec<Ref<Commit>>,
        base_tree: Option<Ref<Tree>>,
        clean: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let merge_status = if clean {
            MergeStatus::Clean
        } else {
            MergeStatus::Overlaps
        };

        let branch = parse_head_ref_boundary(request.branch.as_str());
        let stage = self.resolve_enqueue_stage(&branch, &request);
        let commit_sha = format!("{}", request.commit.digest());
        let evaluation = self.sabi.evaluate_enqueue(&request, stage, &commit_sha);
        let (cost, attention, tracked_frames) = match evaluation {
            SabiEvaluation::Ready { cost, attention, tracked_frames } => (cost, attention, tracked_frames),
            SabiEvaluation::NeedsAttention { open_defects, open_hotspots, findings_card } => {
                let result = PatchEnqueued::NeedsAttention { open_defects, open_hotspots, findings_card };
                let bytes = to_bytes(&result)?;
                let called = Called::output(turn, bytes);
                turn.answer(held, &called)?;
                return Ok(());
            }
        };

        let patch_id = self.next_patch_id;
        self.next_patch_id = self.next_patch_id.saturating_add(1);

        // Graduate the build worker once its verified patch enters Ready to Review.
        let branch_name = branch.to_ref_name();
        self.workers.retain(|record| !record.origin.has_build(request.build) && !record.origin.has_branch(&branch));
        // Replace any older queued patch on the same branch so re-submissions update in place cleanly.
        for existing in &self.patches {
            if existing.patch.branch == branch || existing.patch.branch.to_ref_name() == branch_name {
                self.sabi.forget_patch(existing.patch.id);
            }
        }
        self.patches
            .retain(|existing| existing.patch.branch != branch && existing.patch.branch.to_ref_name() != branch_name);

        let open_hotspots = attention.open_hotspots;
        let discharged_count = attention.discharged_count;
        let review_cards = self.review_store.cards_for(&branch, Some(patch_id));
        let patch = QueuedPatch {
            id: patch_id,
            stage,
            title: request.title,
            summary: request.summary,
            branch,
            files_touched: request.files_touched.clone(),
            merge_status,
            merge_error: Str::empty(),
            previewing: false,
            diff_stats: PatchDiffStats {
                files: request.files_changed,
                added: request.added_lines,
                removed: request.removed_lines,
            },
            diff_lines: request.diff_lines,
            cost,
            attention,
            review_cards,
        };
        self.sabi.register_patch_frames(patch_id, tracked_frames);
        self.sabi.register_patch_attention_report(patch_id, stage, request.attention_report_json);
        let patch_title = patch.title.clone();
        let patch_branch = patch.branch.clone();
        let base_commit = self.main_commit.commit().or_else(|| parents.first().copied());
        self.patches.push(PatchRecord {
            patch,
            crate_dir: request.crate_dir,
            commit: request.commit,
            parents,
            base_commit,
            base_tree,
            tree: request.tree,
            build: request.build,
            pin: request.pin,
        });
        agents::link_patch_to_agent(self, patch_id, &patch_title, &patch_branch, turn)?;
        self.sync_stage_bus(turn)?;

        let result = PatchEnqueued::Queued {
            patch_id,
            stage,
            files_touched: request.files_touched,
            clean,
            open_hotspots,
            discharged_count,
        };
        let bytes = to_bytes(&result)?;
        let called = Called::output(turn, bytes);
        turn.answer(held, &called)?;
        Ok(())
    }

    /// Asks for what the follower reads next, and goes on with the calls that waited for what it folded.
    pub fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(next) = self.follower.next_read() {
            next.ask(&mut turn.to(path::<Journal>(())), &JournalHead::Startup)?;
        }

        self.resume_analyses(turn)
    }

    pub fn handle_profiles_listed(
        &mut self,
        (answered, _): (Answered<ProfileList>, ProfilesQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(list) = answered {
            self.available_profiles = list.profiles.into_iter().map(|name| Str::copy_str(name.as_str())).collect();
            self.sync_stage_bus(turn)?;
        }
        Ok(())
    }
}

fn parse_head_ref_boundary(raw: &str) -> HeadRef {
    match raw.trim() {
        "engine/main" | "" => HeadRef::EngineMain,
        "engine/deployed" => HeadRef::EngineDeployed,
        "engine/upstream" => HeadRef::EngineUpstream,
        other => HeadRef::Branch(Str::copy_str(other)),
    }
}
