//! Journal scanning, schema-evolution replay, and pure `aethereal_bloomery_swarm::advance` folding for
//! [`SwarmDirector`](crate::runtime::swarm::SwarmDirector) (Bloomery ADR-0006).

use crate::runtime::swarm::effects::{execute_effects, flush_deferred_effects};
use crate::runtime::swarm::federation;
use crate::runtime::swarm::fences::swarm_slot_session_id;
use crate::runtime::swarm::tools::finish_read_artifact_image;
use crate::runtime::swarm::{
    AppendAck, ArtifactReadContext, MainSourceState, PendingAppend, PendingEvent, ReadingSwarmSchema, ReleaseState,
    SCAN_PAGE_ENTRIES, ScanState, ScanningJournal, StartupPhase, SwarmDirector, SwarmNotification, SwarmSlotBinding,
};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{
    ArtifactRead, EntriesRead, Entry, HeadIs, HeadMoved, Journal, ReadArtifact, ReadEntries, ReadSchema, Ref,
    SchemaRead, Seq,
};
use aethereal_bloomery_llm::{MediaType, SessionFaulted, ToolCallSettled, TurnCompleted};
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_swarm::{
    NodeKind, NodePhase, RunStatus, SwarmArtifactRequested, SwarmBoardPosted, SwarmEffect, SwarmEvent,
    SwarmGraphMutated, SwarmHeadAdvanced, SwarmNodeTransitioned, SwarmRunCompleted, SwarmRunPaused, SwarmRunResumed,
    SwarmRunStarted, SwarmState, SwarmSuggestionProposed, SwarmSuggestionResolved, SwarmTasteForkAnswered,
    SwarmTasteForkRaised, SwarmVerdictRecorded, advance,
};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_views::{MAIN_SOURCE, RELEASE_HEAD, Release, TREE_PROGRAMS_KEY};
use aethereal_data::{Budget, FixedStr, KindId, SchemaNodes, Str, from_bytes, text};
use core::mem;
use std::collections::BTreeMap;

/// Side-effects extracted while folding a batch of journal entries.
struct FoldBatch {
    effects: Vec<(Str, Vec<SwarmEffect>)>,
    release_reads: Vec<Ref<Release>>,
    commit_reads: Vec<Ref<Commit>>,
    watcher_head_refs: Vec<Str>,
    turn_completions: Vec<SwarmNodeTransitioned>,
    completed_runs: Vec<(Str, Str)>,
    missing_schemas: Vec<(KindId, Entry, bool)>,
}

impl FoldBatch {
    fn new() -> Self {
        Self {
            effects: Vec::new(),
            release_reads: Vec::new(),
            commit_reads: Vec::new(),
            watcher_head_refs: Vec::new(),
            turn_completions: Vec::new(),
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

        if let StartupPhase::CatchingUp { startup } = self.startup_phase {
            if self.scan_cursor >= startup {
                self.startup_phase = StartupPhase::Live { startup };
            }
        }

        let had_entries = !page.is_empty();
        self.apply_fold_batch(batch, turn)?;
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

        let mut batch = FoldBatch::new();
        let schemas = mem::take(&mut *self.schemas);
        for (entry, live) in &buffered {
            self.fold_entry_with_schemas(entry, &schemas, *live, &mut batch);
        }
        *self.schemas = schemas;

        self.apply_fold_batch(batch, turn)?;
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
            execute_effects(self, &run_id, effects, turn)?;
        }

        for transition in batch.turn_completions {
            self.enqueue_append(
                PendingAppend { events: vec![PendingEvent::NodeTransitioned(transition)], ack: AppendAck::None },
                turn,
            )?;
        }
        for (completed_run_id, summary) in batch.completed_runs {
            federation::maybe_auto_fulfill_completed_run(self, &completed_run_id, &summary, turn)?;
        }

        if !batch.watcher_head_refs.is_empty() {
            let now_millis = turn.wall_time().secs().saturating_mul(1000);
            let active_watcher_runs: Vec<Str> = self
                .runs
                .iter()
                .filter_map(|(run_id, state)| {
                    let is_running = state.status == RunStatus::Running;
                    let has_watcher =
                        state.graph.nodes.iter().any(|node| matches!(node.kind, NodeKind::Watcher { .. }));
                    if is_running && has_watcher {
                        Some(run_id.clone())
                    } else {
                        None
                    }
                })
                .collect();
            for head_ref in batch.watcher_head_refs {
                for run_id in &active_watcher_runs {
                    let event = SwarmHeadAdvanced { run_id: run_id.clone(), head_ref: head_ref.clone(), now_millis };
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
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::GraphMutated(event), live, batch);
            })
            .on(|event: SwarmNodeTransitioned| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::NodeTransitioned(event), live, batch);
            })
            .on(|event: SwarmBoardPosted| {
                let run_id = event.run_id.clone();
                let next = event.seq.saturating_add(1);
                let counter = self.next_board_seq.entry(run_id.clone()).or_insert(1);
                if *counter < next {
                    *counter = next;
                }
                self.fold_swarm_event(&run_id, &SwarmEvent::BoardPosted(event), live, batch);
            })
            .on(|event: SwarmVerdictRecorded| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::VerdictRecorded(event), live, batch);
            })
            .on(|event: SwarmSuggestionProposed| {
                let run_id = event.run_id.clone();
                let counter = self.next_suggestion_seq.entry(run_id.clone()).or_insert(1);
                *counter = counter.saturating_add(1);
                self.fold_swarm_event(&run_id, &SwarmEvent::SuggestionProposed(event), live, batch);
            })
            .on(|event: SwarmSuggestionResolved| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::SuggestionResolved(event), live, batch);
            })
            .on(|event: SwarmTasteForkRaised| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::TasteForkRaised(event), live, batch);
            })
            .on(|event: SwarmTasteForkAnswered| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::TasteForkAnswered(event), live, batch);
            })
            .on(|event: SwarmArtifactRequested| {
                let run_id = event.run_id.clone();
                federation::fold_artifact_requested(self, &event);
                self.fold_swarm_event(&run_id, &SwarmEvent::ArtifactRequested(event), live, batch);
            })
            .on(|event: SwarmRunPaused| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::RunPaused(event), live, batch);
            })
            .on(|event: SwarmRunResumed| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::RunResumed(event), live, batch);
            })
            .on(|event: SwarmRunCompleted| {
                let run_id = event.run_id.clone();
                let summary = event.summary.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::RunCompleted(event), live, batch);
                if live {
                    batch.completed_runs.push((run_id, summary));
                }
            })
            .on(|event: SwarmHeadAdvanced| {
                let run_id = event.run_id.clone();
                self.fold_swarm_event(&run_id, &SwarmEvent::HeadAdvanced(event), live, batch);
            })
            .on(|moved: HeadMoved| fold_head_moved(&moved, live, batch))
            .on(|settled: ToolCallSettled| self.fold_tool_call_settled(&settled))
            .on(|completed: TurnCompleted| self.fold_turn_completed(&completed, live, batch))
            .on(|faulted: SessionFaulted| self.fold_session_faulted(&faulted, live))
            .finish();

        if let Some(kind_id) = outcome.needs_schema() {
            batch.missing_schemas.push((kind_id, entry.clone(), live));
        }
    }

    fn fold_run_started(&mut self, started: SwarmRunStarted, live: bool, batch: &mut FoldBatch) {
        let run_id = started.run_id.clone();
        let mut state = SwarmState::new(started.graph.clone());
        let effects = advance(&mut state, &SwarmEvent::RunStarted(started));
        self.register_replayed_slots(&run_id, &state);
        self.runs.insert(run_id.clone(), state);
        self.next_board_seq.entry(run_id.clone()).or_insert(1);
        self.next_suggestion_seq.entry(run_id.clone()).or_insert(1);
        if live && !effects.is_empty() {
            batch.effects.push((run_id, effects));
        }
    }

    fn fold_swarm_event(&mut self, run_id: &Str, event: &SwarmEvent, live: bool, batch: &mut FoldBatch) {
        let Some(state) = self.runs.get_mut(run_id) else {
            return;
        };
        let effects = advance(state, event);
        if live && !effects.is_empty() {
            batch.effects.push((run_id.clone(), effects));
        }
    }

    fn fold_tool_call_settled(&mut self, settled: &ToolCallSettled) {
        if settled.is_error || settled.tool_name.as_str() != "capture_ui_sandbox" {
            return;
        }
        if !self.session_to_slot.contains_key(&settled.session) {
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

    fn fold_turn_completed(&mut self, completed: &TurnCompleted, live: bool, batch: &mut FoldBatch) {
        if !live {
            return;
        }
        let Some((run_id, node_id)) = self.session_to_slot.get(&completed.session) else {
            return;
        };
        let Some(state) = self.runs.get(run_id) else {
            return;
        };
        if state.status != RunStatus::Running {
            return;
        }
        let is_worker = state.graph.node(node_id).is_some_and(|node| matches!(node.kind, NodeKind::Worker { .. }));
        let is_working = state.nodes.get(node_id).is_some_and(|runtime| runtime.phase == NodePhase::Working);
        if !is_worker || !is_working {
            return;
        }
        let branch =
            self.slot_sessions.get(&(run_id.clone(), node_id.clone())).and_then(|binding| binding.branch.clone());
        let summary = if completed.assistant_text.as_str().trim().is_empty() {
            Str::from_static("ACP turn completed")
        } else {
            completed.assistant_text.clone()
        };
        batch.turn_completions.push(SwarmNodeTransitioned {
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            phase: NodePhase::Done,
            branch,
            summary,
            artifact_digests: self.take_session_captured_digests(&completed.session),
        });
    }

    fn fold_session_faulted(&mut self, faulted: &SessionFaulted, live: bool) {
        if !live {
            return;
        }
        let Some((run_id, node_id)) = self.session_to_slot.get(&faulted.session).cloned() else {
            return;
        };
        let project_id = self.runs.get(&run_id).map_or_else(|| Str::from_static(""), |state| state.project_id.clone());
        self.notifications.push(SwarmNotification {
            run_id,
            project_id,
            title: text!("Swarm slot `{}` faulted", node_id.as_str()),
            detail: faulted.detail.clone(),
        });
    }

    fn register_replayed_slots(&mut self, run_id: &Str, state: &SwarmState) {
        for node_id in &state.spawned_slots {
            let Some(node) = state.graph.node(node_id) else {
                continue;
            };
            let fence = match &node.kind {
                NodeKind::Worker { slot, .. } | NodeKind::ExpertGate { slot, .. } | NodeKind::Watcher { slot, .. } => {
                    slot.fence
                }
                NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => continue,
            };
            if let Ok(session) = swarm_slot_session_id(run_id.as_str(), node_id) {
                let branch = state.nodes.get(node_id).and_then(|runtime| runtime.branch.clone());
                let key = (run_id.clone(), node_id.clone());
                let remote_endpoint = match &node.kind {
                    NodeKind::Worker { slot, .. }
                    | NodeKind::ExpertGate { slot, .. }
                    | NodeKind::Watcher { slot, .. } => match &slot.transport {
                        aethereal_bloomery_swarm::SlotTransport::RemoteHttp { endpoint, .. } => Some(endpoint.clone()),
                        aethereal_bloomery_swarm::SlotTransport::LocalProfile { .. } => None,
                    },
                    NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => None,
                };
                self.slot_sessions.entry(key).or_insert_with(|| SwarmSlotBinding {
                    run_id: run_id.clone(),
                    node_id: node_id.clone(),
                    session: session.clone(),
                    fence,
                    branch,
                    remote_endpoint,
                });
                self.session_to_slot.entry(session).or_insert_with(|| (run_id.clone(), node_id.clone()));
            }
        }
    }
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
                batch.watcher_head_refs.push(text!("{}", commit_ref.digest()));
            }
        }
    }
}
