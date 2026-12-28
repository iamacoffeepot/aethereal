//! Journal scanning, schema-evolution replay, and pure `aethereal_bloomery_swarm::advance` folding for
//! [`SwarmDirector`](crate::runtime::swarm::SwarmDirector) (Bloomery ADR-0006).

use crate::runtime::swarm::effects::{execute_effects, flush_deferred_effects};
use crate::runtime::swarm::federation;
use crate::runtime::swarm::fences::swarm_slot_session_id;
use crate::runtime::swarm::tools::finish_read_artifact_image;
use crate::runtime::swarm::{
    AppendAck, ArtifactReadContext, MAX_RECENT_SLOT_ACTIVITY, MainSourceState, PendingAppend, PendingEvent,
    ReadingSwarmSchema, ReleaseState, SCAN_PAGE_ENTRIES, ScanState, ScanningJournal, SlotLiveActivity, StartupPhase,
    SwarmDirector, SwarmNotification, SwarmSlotBinding,
};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{
    ArtifactRead, EntriesRead, Entry, HeadIs, HeadMoved, HeadRef, Journal, ReadArtifact, ReadEntries, ReadSchema, Ref,
    SchemaRead, Seq, StageId as WorkspaceStageId, SwarmRunId,
};
use aethereal_bloomery_llm::{MediaType, SessionFaulted, ToolCallSettled, ToolWaveDispatched, TurnCompleted};
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_swarm::{
    InfoFence, NodeKind, NodePhase, PanelVerdict, PauseReason, QuorumRule, RunStatus, SwarmArtifactRequested,
    SwarmBoardPosted, SwarmEffect, SwarmEvent, SwarmGraphMutated, SwarmHeadAdvanced, SwarmNodeTransitioned,
    SwarmRunCompleted, SwarmRunPaused, SwarmRunResumed, SwarmRunStarted, SwarmSlotKey, SwarmState,
    SwarmSuggestionProposed, SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised,
    SwarmVerdictRecorded, TasteForkId, VerdictKind, advance,
};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_views::{MAIN_SOURCE, RELEASE_HEAD, Release, TREE_PROGRAMS_KEY};
use aethereal_data::{Budget, FixedStr, KindId, SchemaNodes, Str, from_bytes, text};
use core::mem;
use std::collections::BTreeMap;

/// Side-effects extracted while folding a batch of journal entries.
struct FoldBatch {
    effects: Vec<(SwarmRunId, Vec<SwarmEffect>)>,
    release_reads: Vec<Ref<Release>>,
    commit_reads: Vec<Ref<Commit>>,
    watcher_head_refs: Vec<HeadRef>,
    follow_up_batches: Vec<Vec<PendingEvent>>,
    completed_runs: Vec<(SwarmRunId, Str)>,
    missing_schemas: Vec<(KindId, Entry, bool)>,
}

impl FoldBatch {
    fn new() -> Self {
        Self {
            effects: Vec::new(),
            release_reads: Vec::new(),
            commit_reads: Vec::new(),
            watcher_head_refs: Vec::new(),
            follow_up_batches: Vec::new(),
            completed_runs: Vec::new(),
            missing_schemas: Vec::new(),
        }
    }
}

impl SwarmDirector {
    pub fn handle_startup_head(&mut self, answered: &Answered<HeadIs>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = *answered else {
            turn.log(Level::Error, format_args!("SwarmDirector could not read startup journal head: {answered:?}"));
            self.startup_phase = StartupPhase::Live { startup: Seq::ZERO };
            return self.pump_scan(turn);
        };
        if head == Seq::ZERO {
            self.startup_phase = StartupPhase::Live { startup: Seq::ZERO };
            return Ok(());
        }
        self.startup_phase = StartupPhase::CatchingUp { startup: head };
        self.pump_scan(turn)
    }

    pub fn pump_scan(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.startup_phase, StartupPhase::ReadingHead) {
            return Ok(());
        }
        match self.scan_state {
            ScanState::Idle => {
                self.scan_state = ScanState::Reading;
                turn.to(path::<Journal>(()))
                    .ask(&ReadEntries { since: self.scan_cursor, limit: SCAN_PAGE_ENTRIES }, &ScanningJournal)?;
            }
            ScanState::Reading => {
                self.scan_state = ScanState::Pending;
            }
            ScanState::Pending => {}
        }
        Ok(())
    }

    pub fn handle_entries_read(
        &mut self,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let needs_rescan = self.scan_state == ScanState::Pending;
        self.scan_state = ScanState::Idle;

        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return Ok(());
        };
        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            return Ok(());
        };

        let mut batch = FoldBatch::new();
        let schemas = mem::take(&mut *self.schemas);
        for entry in &page {
            self.scan_cursor = self.scan_cursor.max(entry.seq);
            let live = self.is_live_entry(entry.seq);
            self.fold_entry_with_schemas(entry, &schemas, live, &mut batch);
        }
        *self.schemas = schemas;

        let just_caught_up = matches!(
            self.startup_phase,
            StartupPhase::CatchingUp { startup } if self.scan_cursor >= startup
        );
        if let StartupPhase::CatchingUp { startup } = self.startup_phase {
            if self.scan_cursor >= startup {
                self.startup_phase = StartupPhase::Live { startup };
            }
        }

        let had_entries = !page.is_empty();
        self.apply_fold_batch(batch, turn)?;
        if just_caught_up {
            self.reap_inactive_replayed_slots(turn)?;
        }
        if had_entries {
            self.publish_stage_swarm_snapshot(turn)?;
        }
        self.flush_waiting_acks(turn)?;

        let has_more = self.scan_cursor < head || needs_rescan;
        if has_more {
            self.pump_scan(turn)?;
        }
        Ok(())
    }

    pub fn handle_schema_read(
        &mut self,
        (answered, ReadingSwarmSchema { kind_id }): (Answered<SchemaRead>, ReadingSwarmSchema),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(buffered) = self.pending_schema_entries.remove(&kind_id) else {
            return Ok(());
        };
        let Answered::Yes(SchemaRead::Found(found)) = answered else {
            return Ok(());
        };
        self.schemas.insert(kind_id, found.schema);

        let had_historical = buffered.iter().any(|(_, live)| !*live);
        let mut batch = FoldBatch::new();
        let schemas = mem::take(&mut *self.schemas);
        for (entry, live) in &buffered {
            self.fold_entry_with_schemas(entry, &schemas, *live, &mut batch);
        }
        *self.schemas = schemas;

        self.apply_fold_batch(batch, turn)?;
        if had_historical && matches!(self.startup_phase, StartupPhase::Live { .. }) {
            self.reap_inactive_replayed_slots(turn)?;
        }
        self.publish_stage_swarm_snapshot(turn)
    }

    pub fn handle_artifact_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ArtifactReadContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            ArtifactReadContext::Release(expected) => {
                let matches_pending = self.release_state == ReleaseState::Reading(expected);
                if !matches_pending {
                    return Ok(());
                }
                let next_state = match answered {
                    Answered::Yes(ArtifactRead::Found { payload, .. }) => unpack::<Release>(turn.read(&payload))
                        .map_or(ReleaseState::Unseen, |release| {
                            let key = FixedStr::<64>::try_from_str(TREE_PROGRAMS_KEY).ok();
                            key.and_then(|k| release.programs.get(&k).copied())
                                .map_or(ReleaseState::Unseen, ReleaseState::Ready)
                        }),
                    _ => ReleaseState::Unseen,
                };
                self.release_state = next_state;
            }
            ArtifactReadContext::MainCommit(expected) => {
                let matches_pending = self.main_source_state == MainSourceState::Reading(expected);
                if !matches_pending {
                    return Ok(());
                }
                let next_state = match answered {
                    Answered::Yes(ArtifactRead::Found { payload, .. }) => {
                        unpack::<Commit>(turn.read(&payload)).map_or(MainSourceState::Unseen, |commit| {
                            MainSourceState::Ready { commit: expected, tree: commit.tree }
                        })
                    }
                    _ => MainSourceState::Unseen,
                };
                self.main_source_state = next_state;
            }
            ArtifactReadContext::ImageTool { read_id, digest } => {
                return finish_read_artifact_image(self, read_id, digest, answered, turn);
            }
        }
        flush_deferred_effects(self, turn)
    }

    fn is_live_entry(&self, seq: Seq) -> bool {
        match self.startup_phase {
            StartupPhase::ReadingHead => false,
            StartupPhase::CatchingUp { startup } | StartupPhase::Live { startup } => seq > startup,
        }
    }

    fn apply_fold_batch(&mut self, batch: FoldBatch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut schemas_to_fetch = Vec::new();
        for (kind_id, entry, live) in batch.missing_schemas {
            let queued = self.pending_schema_entries.entry(kind_id).or_default();
            if queued.is_empty() {
                schemas_to_fetch.push(kind_id);
            }
            queued.push((entry, live));
        }
        for kind_id in schemas_to_fetch {
            turn.to(path::<Journal>(())).ask(&ReadSchema { kind_id }, &ReadingSwarmSchema { kind_id })?;
        }

        for release_ref in batch.release_reads {
            self.release_state = ReleaseState::Reading(release_ref);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: release_ref.digest() }, &ArtifactReadContext::Release(release_ref))?;
        }
        for commit_ref in batch.commit_reads {
            self.main_source_state = MainSourceState::Reading(commit_ref);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: commit_ref.digest() }, &ArtifactReadContext::MainCommit(commit_ref))?;
        }

        for (run_id, effects) in batch.effects {
            execute_effects(self, run_id, effects, turn)?;
        }

        for events in batch.follow_up_batches {
            if !events.is_empty() {
                self.enqueue_append(PendingAppend { events, ack: AppendAck::None }, turn)?;
            }
        }
        for (completed_run_id, summary) in batch.completed_runs {
            federation::maybe_auto_fulfill_completed_run(self, completed_run_id, &summary, turn)?;
        }

        if !batch.watcher_head_refs.is_empty() {
            let now_millis = turn.wall_time().secs().saturating_mul(1000);
            let active_watcher_runs: Vec<SwarmRunId> = self
                .runs
                .iter()
                .filter_map(|(run_id, state)| {
                    let is_running = state.status == RunStatus::Running;
                    let has_watcher =
                        state.graph.nodes.iter().any(|node| matches!(node.kind, NodeKind::Watcher { .. }));
                    if is_running && has_watcher {
                        Some(*run_id)
                    } else {
                        None
                    }
                })
                .collect();
            for head_ref in batch.watcher_head_refs {
                for &run_id in &active_watcher_runs {
                    let event = SwarmHeadAdvanced { run_id, head_ref: head_ref.clone(), now_millis };
                    self.enqueue_append(
                        PendingAppend { events: vec![PendingEvent::HeadAdvanced(event)], ack: AppendAck::None },
                        turn,
                    )?;
                }
            }
        }

        Ok(())
    }

    fn fold_entry_with_schemas(
        &mut self,
        entry: &Entry,
        schemas: &BTreeMap<KindId, SchemaNodes>,
        live: bool,
        batch: &mut FoldBatch,
    ) {
        let outcome = entry
            .dispatch(schemas)
            .on(|event: SwarmRunStarted| self.fold_run_started(event, live, batch))
            .on(|event: SwarmGraphMutated| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::GraphMutated(event), live, batch);
            })
            .on(|event: SwarmNodeTransitioned| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::NodeTransitioned(event), live, batch);
            })
            .on(|event: SwarmBoardPosted| {
                let run_id = event.run_id;
                let next = event.seq.saturating_add(1);
                let counter = self.next_board_seq.entry(run_id).or_insert(1);
                if *counter < next {
                    *counter = next;
                }
                self.fold_swarm_event(run_id, &SwarmEvent::BoardPosted(event), live, batch);
            })
            .on(|event: SwarmVerdictRecorded| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::VerdictRecorded(event), live, batch);
            })
            .on(|event: SwarmSuggestionProposed| {
                let run_id = event.run_id;
                let counter = self.next_suggestion_seq.entry(run_id).or_insert(1);
                *counter = counter.saturating_add(1);
                self.fold_swarm_event(run_id, &SwarmEvent::SuggestionProposed(event), live, batch);
            })
            .on(|event: SwarmSuggestionResolved| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::SuggestionResolved(event), live, batch);
            })
            .on(|event: SwarmTasteForkRaised| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::TasteForkRaised(event), live, batch);
            })
            .on(|event: SwarmTasteForkAnswered| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::TasteForkAnswered(event), live, batch);
            })
            .on(|event: SwarmArtifactRequested| {
                let run_id = event.run_id;
                federation::fold_artifact_requested(self, &event);
                self.fold_swarm_event(run_id, &SwarmEvent::ArtifactRequested(event), live, batch);
            })
            .on(|event: SwarmRunPaused| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::RunPaused(event), live, batch);
            })
            .on(|event: SwarmRunResumed| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::RunResumed(event), live, batch);
            })
            .on(|event: SwarmRunCompleted| {
                let run_id = event.run_id;
                let summary = event.summary.clone();
                self.fold_swarm_event(run_id, &SwarmEvent::RunCompleted(event), live, batch);
                if live {
                    batch.completed_runs.push((run_id, summary));
                }
            })
            .on(|event: SwarmHeadAdvanced| {
                let run_id = event.run_id;
                self.fold_swarm_event(run_id, &SwarmEvent::HeadAdvanced(event), live, batch);
            })
            .on(|moved: HeadMoved| fold_head_moved(&moved, live, batch))
            .on(|dispatched: ToolWaveDispatched| self.fold_tool_wave_dispatched(&dispatched))
            .on(|settled: ToolCallSettled| self.fold_tool_call_settled(&settled))
            .on(|completed: TurnCompleted| self.fold_turn_completed(&completed, live, batch))
            .on(|faulted: SessionFaulted| self.fold_session_faulted(&faulted, live, batch))
            .finish();

        if let Some(kind_id) = outcome.needs_schema() {
            batch.missing_schemas.push((kind_id, entry.clone(), live));
        }
    }

    fn fold_run_started(&mut self, started: SwarmRunStarted, live: bool, batch: &mut FoldBatch) {
        let run_id = started.run_id;
        let mut state = SwarmState::new(started.graph.clone());
        let effects = advance(&mut state, &SwarmEvent::RunStarted(started));
        let bindings = collect_replayed_slot_bindings(run_id, &state);
        for binding in bindings {
            self.record_replayed_slot_binding(binding);
        }
        self.runs.insert(run_id, state);
        self.next_run_seq = self.next_run_seq.max(run_id.next().raw());
        self.next_board_seq.entry(run_id).or_insert(1);
        self.next_suggestion_seq.entry(run_id).or_insert(1);
        if live && !effects.is_empty() {
            batch.effects.push((run_id, effects));
        }
    }

    fn fold_swarm_event(&mut self, run_id: SwarmRunId, event: &SwarmEvent, live: bool, batch: &mut FoldBatch) {
        let Some(state) = self.runs.get_mut(&run_id) else {
            return;
        };
        let effects = advance(state, event);
        let bindings = collect_replayed_slot_bindings(run_id, state);
        for binding in bindings {
            self.record_replayed_slot_binding(binding);
        }
        if live && !effects.is_empty() {
            batch.effects.push((run_id, effects));
        }
    }

    fn fold_tool_wave_dispatched(&mut self, dispatched: &ToolWaveDispatched) {
        let Some(slot_key) = self.session_to_slot.get(&dispatched.session).cloned() else {
            return;
        };
        let Some(last_call) = dispatched.calls.last() else {
            return;
        };
        let activity = self.slot_activity.entry(slot_key).or_default();
        activity.active_tool = Str::copy_str(last_call.tool_name.as_str());
    }

    fn fold_tool_call_settled(&mut self, settled: &ToolCallSettled) {
        let Some(slot_key) = self.session_to_slot.get(&settled.session).cloned() else {
            return;
        };
        let activity = self.slot_activity.entry(slot_key).or_default();
        activity.tool_calls_count = activity.tool_calls_count.saturating_add(1);
        activity.active_tool = Str::empty();
        let status = if settled.is_error {
            "err"
        } else {
            "ok"
        };
        push_recent_activity(activity, text!("{} · {status}", settled.tool_name.as_str()));

        if settled.is_error || settled.tool_name.as_str() != "capture_ui_sandbox" {
            return;
        }
        let bucket = self.session_captured_digests.entry(settled.session.clone()).or_default();
        for media in &settled.attachments {
            if matches!(media.media_type, MediaType::ImagePng | MediaType::ImageJpeg | MediaType::ImageWebp) {
                let digest = media.data.digest();
                if !bucket.contains(&digest) {
                    bucket.push(digest);
                }
            }
        }
    }

    fn running_slot_context(
        &self,
        run_id: SwarmRunId,
        node_id: &aethereal_bloomery_swarm::NodeId,
    ) -> Option<(NodeKind, NodePhase, u32)> {
        let state = self.runs.get(&run_id)?;
        if state.status != RunStatus::Running {
            return None;
        }
        let node = state.graph.node(node_id)?;
        let phase = state.nodes.get(node_id).map_or(NodePhase::Idle, |rt| rt.phase);
        Some((node.kind.clone(), phase, state.total_turns))
    }

    fn fold_turn_completed(&mut self, completed: &TurnCompleted, live: bool, batch: &mut FoldBatch) {
        let Some(slot_key) = self.session_to_slot.get(&completed.session).cloned() else {
            return;
        };
        let run_id = slot_key.run;
        let node_id = slot_key.node.clone();
        let raw_text = completed.assistant_text.as_str().trim();
        let activity = self.slot_activity.entry(slot_key.clone()).or_default();
        activity.active_tool = Str::empty();
        if !raw_text.is_empty() {
            activity.last_output_excerpt = bounded_excerpt(raw_text, 1024);
        }

        if !live {
            return;
        }
        let Some((node_kind, runtime_phase, total_turns)) = self.running_slot_context(run_id, &node_id) else {
            return;
        };

        let is_active = match &node_kind {
            NodeKind::Watcher { .. } => matches!(runtime_phase, NodePhase::Working | NodePhase::Idle),
            NodeKind::Worker { .. } | NodeKind::ExpertGate { .. } => runtime_phase == NodePhase::Working,
            NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => false,
        };
        if !is_active {
            return;
        }

        let branch = self.slot_sessions.get(&slot_key).and_then(|binding| binding.branch.clone());
        let summary = if raw_text.is_empty() {
            Str::from_static("ACP turn completed")
        } else {
            bounded_excerpt(raw_text, 512)
        };
        let artifact_digests = self.take_session_captured_digests(&completed.session);

        let events = match node_kind {
            NodeKind::Worker { .. } => {
                self.build_done_turn_events(run_id, node_id, "handoff", raw_text, branch, summary, artifact_digests)
            }
            NodeKind::Watcher { .. } => {
                self.build_done_turn_events(run_id, node_id, "watcher", raw_text, branch, summary, artifact_digests)
            }
            NodeKind::ExpertGate { card, slot } => self.build_expert_gate_turn_events(
                run_id,
                node_id,
                card.quorum,
                slot.fence,
                total_turns,
                raw_text,
                branch,
                summary,
                artifact_digests,
            ),
            NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => Vec::new(),
        };
        if !events.is_empty() {
            batch.follow_up_batches.push(events);
        }
    }

    #[allow(clippy::too_many_arguments, reason = "turn completion helper bundles validated node state")]
    fn build_done_turn_events(
        &mut self,
        run_id: SwarmRunId,
        node_id: aethereal_bloomery_swarm::NodeId,
        board_kind: &'static str,
        raw_text: &str,
        branch: Option<HeadRef>,
        summary: Str,
        artifact_digests: Vec<aethereal_data::Digest>,
    ) -> Vec<PendingEvent> {
        let mut events = Vec::new();
        if !raw_text.is_empty() {
            let seq = self.alloc_board_seq(run_id);
            events.push(PendingEvent::BoardPosted(SwarmBoardPosted {
                run_id,
                seq,
                author: node_id.0.clone(),
                kind: Str::from_static(board_kind),
                body: bounded_excerpt(raw_text, 2048),
                artifact_digests: artifact_digests.clone(),
            }));
        }
        events.push(PendingEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id,
            node_id,
            phase: NodePhase::Done,
            branch,
            summary,
            artifact_digests,
            metrics: Vec::new(),
        }));
        events
    }

    #[allow(clippy::too_many_arguments, reason = "expert gate turn completion helper bundles validated gate context")]
    fn build_expert_gate_turn_events(
        &mut self,
        run_id: SwarmRunId,
        node_id: aethereal_bloomery_swarm::NodeId,
        quorum: QuorumRule,
        fence: InfoFence,
        total_turns: u32,
        raw_text: &str,
        branch: Option<HeadRef>,
        summary: Str,
        artifact_digests: Vec<aethereal_data::Digest>,
    ) -> Vec<PendingEvent> {
        if fence == InfoFence::CouncilSynthesizer {
            let seq = self.alloc_board_seq(run_id);
            let report_body = if raw_text.is_empty() {
                Str::from_static("Council synthesis completed.")
            } else {
                bounded_excerpt(raw_text, 16_384)
            };
            return vec![
                PendingEvent::BoardPosted(SwarmBoardPosted {
                    run_id,
                    seq,
                    author: node_id.0.clone(),
                    kind: Str::from_static("report"),
                    body: report_body,
                    artifact_digests: artifact_digests.clone(),
                }),
                PendingEvent::NodeTransitioned(SwarmNodeTransitioned {
                    run_id,
                    node_id,
                    phase: NodePhase::Done,
                    branch,
                    summary: summary.clone(),
                    artifact_digests,
                    metrics: Vec::new(),
                }),
                PendingEvent::RunCompleted(SwarmRunCompleted { run_id, summary }),
            ];
        }
        if quorum == QuorumRule::DiagnosticAnalysisOnly {
            let seq = self.alloc_board_seq(run_id);
            let analysis_body = if raw_text.is_empty() {
                Str::from_static("Diagnostic analysis completed.")
            } else {
                bounded_excerpt(raw_text, 8192)
            };
            let verdict = PanelVerdict {
                kind: VerdictKind::Analysis,
                pass_votes: 0,
                rework_votes: 0,
                taste_fork_votes: 0,
                must_fix: Vec::new(),
                do_not_regress: Vec::new(),
            };
            return vec![
                PendingEvent::BoardPosted(SwarmBoardPosted {
                    run_id,
                    seq,
                    author: node_id.0.clone(),
                    kind: Str::from_static("analysis"),
                    body: analysis_body,
                    artifact_digests,
                }),
                PendingEvent::VerdictRecorded(SwarmVerdictRecorded { run_id, gate_id: node_id, verdict }),
            ];
        }
        let mut events = Vec::new();
        if !raw_text.is_empty() {
            let seq = self.alloc_board_seq(run_id);
            events.push(PendingEvent::BoardPosted(SwarmBoardPosted {
                run_id,
                seq,
                author: node_id.0.clone(),
                kind: Str::from_static("gate-note"),
                body: bounded_excerpt(raw_text, 4096),
                artifact_digests: artifact_digests.clone(),
            }));
        }
        events.push(PendingEvent::NodeTransitioned(SwarmNodeTransitioned {
            run_id,
            node_id: node_id.clone(),
            phase: NodePhase::Waiting,
            branch,
            summary: summary.clone(),
            artifact_digests: artifact_digests.clone(),
            metrics: Vec::new(),
        }));
        let fork_id = TasteForkId::new(node_id.clone(), total_turns);
        let prompt = if raw_text.is_empty() {
            text!(
                "Gate `{}` completed without a structured verdict. Choose whether to pass or rework.",
                node_id.as_str()
            )
        } else {
            text!("Gate `{}` completed without a structured verdict: {}", node_id.as_str(), summary.as_str())
        };
        events.push(PendingEvent::TasteForkRaised(SwarmTasteForkRaised {
            run_id,
            fork_id,
            gate_id: node_id,
            prompt,
            options: vec![Str::from_static("Pass & Advance"), Str::from_static("Request Rework")],
            artifact_digests,
        }));
        events
    }

    fn fold_session_faulted(&mut self, faulted: &SessionFaulted, live: bool, batch: &mut FoldBatch) {
        let Some(slot_key) = self.session_to_slot.get(&faulted.session).cloned() else {
            return;
        };
        let run_id = slot_key.run;
        let node_id = slot_key.node.clone();
        let detail = if faulted.detail.as_str().trim().is_empty() {
            Str::from_static("ACP session faulted")
        } else {
            faulted.detail.clone()
        };
        let activity = self.slot_activity.entry(slot_key.clone()).or_default();
        activity.active_tool = Str::empty();
        activity.last_output_excerpt = bounded_excerpt(detail.as_str().trim(), 512);
        push_recent_activity(activity, text!("fault · {}", bounded_excerpt(detail.as_str().trim(), 96).as_str()));

        if !live {
            return;
        }
        let stage = self.runs.get(&run_id).map_or(WorkspaceStageId::Void, |state| state.stage);
        self.notifications.push(SwarmNotification {
            run_id,
            stage,
            title: text!("Swarm slot `{}` faulted", node_id.as_str()),
            detail: detail.clone(),
        });

        let should_fail_slot = self.runs.get(&run_id).is_some_and(|state| {
            state.status == RunStatus::Running
                && state.nodes.get(&node_id).is_some_and(|rt| !matches!(rt.phase, NodePhase::Done | NodePhase::Failed))
        });
        if !should_fail_slot {
            return;
        }

        let seq = self.alloc_board_seq(run_id);
        let branch = self.slot_sessions.get(&slot_key).and_then(|binding| binding.branch.clone());
        let events = vec![
            PendingEvent::BoardPosted(SwarmBoardPosted {
                run_id,
                seq,
                author: node_id.0.clone(),
                kind: Str::from_static("fault"),
                body: detail.clone(),
                artifact_digests: Vec::new(),
            }),
            PendingEvent::NodeTransitioned(SwarmNodeTransitioned {
                run_id,
                node_id,
                phase: NodePhase::Failed,
                branch,
                summary: detail,
                artifact_digests: Vec::new(),
                metrics: Vec::new(),
            }),
            PendingEvent::RunPaused(SwarmRunPaused { run_id, reason: PauseReason::OwnerRequested }),
        ];
        batch.follow_up_batches.push(events);
    }

    fn record_replayed_slot_binding(&mut self, binding: SwarmSlotBinding) {
        let key = SwarmSlotKey::new(binding.run_id, binding.node_id.clone());
        let session = binding.session.clone();
        let branch = binding.branch.clone();
        let entry = self.slot_sessions.entry(key.clone()).or_insert(binding);
        if entry.branch.is_none() && branch.is_some() {
            entry.branch = branch;
        }
        self.session_to_slot.entry(session).or_insert(key);
    }
}

fn push_recent_activity(activity: &mut SlotLiveActivity, line: Str) {
    activity.recent_activity.push(line);
    if activity.recent_activity.len() > MAX_RECENT_SLOT_ACTIVITY {
        let excess = activity.recent_activity.len() - MAX_RECENT_SLOT_ACTIVITY;
        activity.recent_activity.drain(0..excess);
    }
}

fn bounded_excerpt(raw: &str, max_bytes: usize) -> Str {
    if raw.len() <= max_bytes {
        return Str::copy_str(raw);
    }
    let mut cut = max_bytes.saturating_sub(3);
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    text!("{}...", &raw[..cut])
}

fn fold_head_moved(moved: &HeadMoved, live: bool, batch: &mut FoldBatch) {
    if moved.symbol == RELEASE_HEAD.symbol() {
        if let Some(release_ref) = moved.to.typed::<Release>() {
            batch.release_reads.push(release_ref);
        }
        return;
    }
    if moved.symbol == MAIN_SOURCE.symbol() {
        if let Some(commit_ref) = moved.to.typed::<Commit>() {
            batch.commit_reads.push(commit_ref);
            if live {
                batch.watcher_head_refs.push(HeadRef::EngineMain);
            }
        }
    }
}

fn collect_replayed_slot_bindings(run_id: SwarmRunId, state: &SwarmState) -> Vec<SwarmSlotBinding> {
    let mut bindings = Vec::new();
    for node in &state.graph.nodes {
        let (fence, remote_endpoint) = match &node.kind {
            NodeKind::Worker { slot, .. } | NodeKind::ExpertGate { slot, .. } | NodeKind::Watcher { slot, .. } => {
                let remote = match &slot.transport {
                    aethereal_bloomery_swarm::SlotTransport::RemoteHttp { endpoint, .. } => Some(endpoint.clone()),
                    aethereal_bloomery_swarm::SlotTransport::LocalProfile { .. } => None,
                };
                (slot.fence, remote)
            }
            NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => continue,
        };
        let runtime = state.nodes.get(&node.id);
        let was_spawned = state.spawned_slots.contains(&node.id)
            || runtime.is_some_and(|rt| rt.turns_run > 0 || !matches!(rt.phase, NodePhase::Idle | NodePhase::Queued));
        if !was_spawned {
            continue;
        }
        if let Ok(session) = swarm_slot_session_id(&SwarmSlotKey::new(run_id, node.id.clone())) {
            let branch = runtime.and_then(|rt| rt.branch.clone());
            bindings.push(SwarmSlotBinding {
                run_id,
                node_id: node.id.clone(),
                session,
                fence,
                branch,
                remote_endpoint,
            });
        }
    }
    bindings
}
