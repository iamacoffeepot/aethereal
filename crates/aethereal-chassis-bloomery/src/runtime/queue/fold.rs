//! Pure journal entry folding into [`QueueBridge`] worker/patch state and preview formatting helpers.

use super::artifacts::BuildAnalyseStep;
use super::{MAX_RECENT_STEPS, MainCommitHead, QueueBridge, WorkerOrigin, WorkerRecord, review};
use crate::runtime::swarm::swarm_slot_session_id;
use aethereal_bloomery_build::{BuildCompleted, BuildFailed, BuildRequested, BuildStage, StepCompleted, StepFailed};
use aethereal_bloomery_journal::{DispatchOutcome, Entry, HeadMoved, ProjectId, Ref, StageId};
use aethereal_bloomery_llm::{
    SessionCancelled, SessionFaulted, ToolCallInput, ToolCallSettled, ToolWaveDispatched, TurnCompleted, UserPrompted,
};
use aethereal_bloomery_programs::EnqueuePatch;
use aethereal_bloomery_reactor::{ReactorFault, ViewFault};
use aethereal_bloomery_stage::{DomainReviewAttached, MergeStatus, StageRuntimeFault, WorkerJob, WorkerPhase};
use aethereal_bloomery_swarm::{
    SwarmGraphMutated, SwarmGraphOp, SwarmNodeTransitioned, SwarmRunStarted, SwarmSlotKey, SwarmTasteForkAnswered,
    SwarmTasteForkRaised, SwarmVerdictRecorded,
};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_views::{AgentCreated, AgentScope, MAIN_SOURCE, StagePinned};
use aethereal_data::{KindId, SchemaNodes, Str, text};
use std::collections::BTreeMap;

impl QueueBridge {
    pub fn apply_entry_with_schemas(
        &mut self,
        entry: &Entry,
        schemas: &BTreeMap<KindId, SchemaNodes>,
    ) -> (bool, Option<KindId>) {
        let agent_outcome = self.agent_view.fold_entry_with_schemas(entry, schemas);
        let agent_missing = agent_outcome.needs_schema();
        let agent_changed = agent_outcome.into_handled().unwrap_or(false);
        let worker_outcome = entry
            .dispatch(schemas)
            .on(|event: AgentCreated| self.on_agent_created(entry, event))
            .on(|event: UserPrompted| self.on_user_prompted(entry, event))
            .on(|event: ToolWaveDispatched| self.on_tool_wave(entry, &event))
            .on(|event: ToolCallSettled| self.on_tool_settled(entry, &event))
            .on(|event: TurnCompleted| self.on_turn_completed(entry, &event))
            .on(|event: SessionFaulted| self.on_session_faulted(entry, &event))
            .on(|event: SessionCancelled| self.on_session_cancelled(&event))
            .on(|event: BuildRequested| self.on_build_requested(entry, &event))
            .on(|event: StepCompleted| self.on_step_completed(entry, &event))
            .on(|event: StepFailed| self.on_step_failed(entry, &event))
            .on(|event: BuildCompleted| self.on_build_completed(entry, &event))
            .on(|event: BuildFailed| self.on_build_failed(entry, &event))
            .on(|event: HeadMoved| self.on_head_moved(&event))
            .on(|event: StagePinned| {
                self.stage_pins.insert(event.stage, event);
                false
            })
            .on(|event: DomainReviewAttached| review::apply_domain_review_attached(self, &event))
            .on(|event: SwarmRunStarted| {
                for node in &event.graph.nodes {
                    if let Ok(session) = swarm_slot_session_id(&SwarmSlotKey::new(event.run_id, node.id.clone())) {
                        self.swarm_sessions.insert(session);
                    }
                }
                self.review_store.record_swarm_run(&event);
                false
            })
            .on(|event: SwarmGraphMutated| {
                for op in &event.ops {
                    if let SwarmGraphOp::AddNode(node) | SwarmGraphOp::InsertGateOnEdge { gate: node, .. } = op {
                        if let Ok(session) = swarm_slot_session_id(&SwarmSlotKey::new(event.run_id, node.id.clone())) {
                            self.swarm_sessions.insert(session);
                        }
                    }
                }
                self.review_store.record_swarm_mutation(&event);
                false
            })
            .on(|event: SwarmNodeTransitioned| {
                self.review_store.record_swarm_transition(&event);
                false
            })
            .on(|event: SwarmVerdictRecorded| review::apply_swarm_verdict_recorded(self, &event))
            .on(|event: SwarmTasteForkRaised| review::apply_swarm_taste_fork_raised(self, &event))
            .on(|event: SwarmTasteForkAnswered| {
                self.review_store.record_swarm_taste_fork_answered(&event);
                false
            })
            .finish();
        let missing = agent_missing.or_else(|| worker_outcome.needs_schema());
        let worker_changed = worker_outcome.into_handled().unwrap_or(false);
        (agent_changed || worker_changed, missing)
    }

    fn on_agent_created(&mut self, entry: &Entry, created: AgentCreated) -> bool {
        let worker_id = u64::from(created.agent_id.raw());
        self.next_worker_id = self.next_worker_id.max(worker_id.saturating_add(1));
        if created.initial_prompt.is_none() {
            return false;
        }
        if let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&created.session)) {
            record.started_at_millis = entry.recorded_at_millis;
            return false;
        }
        let stage = match created.scope {
            AgentScope::General => StageId::Void,
            AgentScope::Project(project) => StageId::Project(project),
        };
        self.workers.push(WorkerRecord {
            id: worker_id,
            origin: WorkerOrigin::Agent {
                agent_id: created.agent_id,
                session: created.session,
                branch: created.branch.clone(),
            },
            started_at_millis: entry.recorded_at_millis,
            job: WorkerJob {
                id: worker_id,
                stage,
                intent: created.title,
                phase: WorkerPhase::Editing,
                detail: text!("Starting on {}", created.branch),
                recent_steps: vec![text!("Dispatched agent ({})", created.branch)],
                stream_preview: Str::from_static("Opening isolated ACP session"),
                elapsed_seconds: 0,
            },
        });
        true
    }

    fn on_user_prompted(&mut self, entry: &Entry, prompted: UserPrompted) -> bool {
        if self.swarm_sessions.contains(&prompted.session) {
            return false;
        }
        if self.agent_view.has_session(&prompted.session) {
            if let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&prompted.session)) {
                record.started_at_millis = entry.recorded_at_millis;
                record.job.phase = WorkerPhase::Editing;
                record.job.detail = Str::from_static("Running in isolated branch");
                record.job.stream_preview = Str::from_static("Analyzing task and workspace");
                record.job.elapsed_seconds = 0;
                return true;
            }
        }
        let intent = summarize_prompt(prompted.content.as_str());
        if let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&prompted.session)) {
            record.started_at_millis = entry.recorded_at_millis;
            record.job.intent = intent;
            record.job.phase = WorkerPhase::Editing;
            record.job.detail = Str::from_static("Reading workspace and planning edits");
            record.job.recent_steps.clear();
            record.job.stream_preview = Str::empty();
            record.job.elapsed_seconds = 0;
        } else {
            let id = self.alloc_worker_id();
            self.workers.push(WorkerRecord {
                id,
                origin: WorkerOrigin::Session(prompted.session),
                started_at_millis: entry.recorded_at_millis,
                job: WorkerJob {
                    id,
                    stage: StageId::Void,
                    intent,
                    phase: WorkerPhase::Editing,
                    detail: Str::from_static("Reading workspace and planning edits"),
                    recent_steps: Vec::new(),
                    stream_preview: Str::empty(),
                    elapsed_seconds: 0,
                },
            });
        }
        true
    }

    fn on_tool_wave(&mut self, entry: &Entry, wave: &ToolWaveDispatched) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&wave.session)) else {
            return false;
        };
        for call in &wave.calls {
            push_step(&mut record.job.recent_steps, text!("Call {}", call.tool_name.as_str()));
            if call.tool_name.as_str() == "submit_patch" {
                record.job.phase = WorkerPhase::Compiling;
                record.job.detail = Str::from_static("Building & verifying patch via Sabi");
            }
        }
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_tool_settled(&mut self, entry: &Entry, settled: &ToolCallSettled) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&settled.session)) else {
            return false;
        };
        let tool = settled.tool_name.as_str();
        let target = tool_input_hint(&settled.input);
        let label = target.as_deref().map_or_else(|| Str::copy_str(tool), |hint| text!("{tool} {hint}"));
        if settled.is_error {
            push_step(&mut record.job.recent_steps, text!("✗ {label}"));
            record.job.detail = text!("Tool {label} returned an error");
            record.job.stream_preview = first_line_preview(settled.content.as_str());
        } else {
            push_step(&mut record.job.recent_steps, text!("✓ {label}"));
            record.job.detail = text!("Completed {label}");
            record.job.stream_preview = text!("✓ {label}");
            if tool == "submit_patch" {
                record.job.phase = WorkerPhase::Verifying;
            }
        }
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_turn_completed(&mut self, entry: &Entry, done: &TurnCompleted) -> bool {
        if let Some(record) =
            self.workers.iter_mut().find(|w| w.origin.has_session(&done.session) && w.origin.is_background())
        {
            if record.job.phase != WorkerPhase::Failed {
                record.job.phase = WorkerPhase::Done;
                record.job.detail = Str::from_static("Completed — click × to dismiss");
                push_step(&mut record.job.recent_steps, Str::from_static("Completed"));
            }
            if !done.assistant_text.as_str().trim().is_empty() {
                record.job.stream_preview = first_line_preview(done.assistant_text.as_str());
            }
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
            return true;
        }
        let before = self.workers.len();
        self.workers.retain(|w| !w.origin.has_session(&done.session) || w.job.phase == WorkerPhase::Failed);
        self.workers.len() != before
    }

    fn on_session_faulted(&mut self, entry: &Entry, faulted: &SessionFaulted) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_session(&faulted.session)) else {
            return false;
        };
        record.job.phase = WorkerPhase::Failed;
        record.job.detail = Str::from_static("Worker session faulted");
        record.job.stream_preview = first_line_preview(faulted.detail.as_str());
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_session_cancelled(&mut self, cancelled: &SessionCancelled) -> bool {
        let before = self.workers.len();
        self.workers.retain(|w| !w.origin.has_session(&cancelled.session));
        self.workers.len() != before
    }

    fn on_build_requested(&mut self, entry: &Entry, req: &BuildRequested) -> bool {
        self.sabi.record_build_target(entry.seq, req.target.clone());
        let stage = self.stage_for_kind_hint(req.target.as_str()).map_or(StageId::Void, StageId::Project);
        let target_idx = self
            .workers
            .iter()
            .position(|w| w.origin.is_background() && w.job.phase != WorkerPhase::Done)
            .or_else(|| self.workers.iter().position(|w| w.origin.is_session()));
        if let Some(record) = target_idx.and_then(|idx| self.workers.get_mut(idx)) {
            record.origin.attach_build(entry.seq);
            if record.job.stage.is_void() && !stage.is_void() {
                record.job.stage = stage;
            }
            record.job.phase = WorkerPhase::Compiling;
            record.job.detail = text!("Compiling {} via Sabi", req.target);
            push_step(&mut record.job.recent_steps, text!("Build {} (#{})", req.target, entry.seq.value()));
            record.job.stream_preview = text!("Compiling {} (wasm32-unknown-unknown)", req.target);
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        } else {
            self.workers.retain(|w| {
                !(matches!(w.origin, WorkerOrigin::StandaloneBuild(_))
                    && w.job.stage == stage
                    && w.job.phase == WorkerPhase::Failed)
            });
            let id = self.alloc_worker_id();
            self.workers.push(WorkerRecord {
                id,
                origin: WorkerOrigin::StandaloneBuild(entry.seq),
                started_at_millis: entry.recorded_at_millis,
                job: WorkerJob {
                    id,
                    stage,
                    intent: text!("Build {}", req.target),
                    phase: WorkerPhase::Compiling,
                    detail: text!("Compiling {} via Sabi", req.target),
                    recent_steps: vec![text!("Queued build #{}", entry.seq.value())],
                    stream_preview: text!("Compiling {} (wasm32-unknown-unknown)", req.target),
                    elapsed_seconds: 0,
                },
            });
        }
        true
    }

    fn on_step_completed(&mut self, entry: &Entry, step: &StepCompleted) -> bool {
        if step.stage == BuildStage::Analyse {
            let output = BuildAnalyseStep { result: step.result, staged: step.staged.clone() };
            self.sabi.record_analyse_step(step.build, step.crate_name.as_str(), output);
        }
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(step.build)) else {
            return false;
        };
        push_step(&mut record.job.recent_steps, text!("{:?} {}", step.stage, step.crate_name));
        record.job.stream_preview = text!("{:?} {} ({})", step.stage, step.crate_name, step.unit_name);
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_step_failed(&mut self, entry: &Entry, step: &StepFailed) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(step.build)) else {
            return false;
        };
        record.job.stream_preview = first_line_preview(step.detail.as_str());
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_build_completed(&mut self, entry: &Entry, done: &BuildCompleted) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(done.build)) else {
            return false;
        };
        record.job.phase = WorkerPhase::Verifying;
        record.job.detail = text!("Linked {} ({} ran, {} cached)", done.target, done.ran_steps, done.cached_steps);
        push_step(&mut record.job.recent_steps, text!("Linked {}", done.target));
        record.job.stream_preview = text!("Diffing {} against engine/main", done.target);
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_build_failed(&mut self, entry: &Entry, failed: &BuildFailed) -> bool {
        let Some(record) = self.workers.iter_mut().find(|w| w.origin.has_build(failed.build)) else {
            return false;
        };
        record.job.phase = WorkerPhase::Failed;
        record.job.detail = text!("{} failed: {}", failed.failed_crate, failed.detail);
        let snippet = if failed.diagnostics.is_empty() {
            failed.detail.as_str()
        } else {
            failed.diagnostics.as_str()
        };
        record.job.stream_preview = first_line_preview(snippet);
        record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
        true
    }

    fn on_head_moved(&mut self, moved: &HeadMoved) -> bool {
        if moved.symbol != MAIN_SOURCE.symbol() {
            return false;
        }
        let Some(new_main) = moved.to.typed::<Commit>() else {
            return false;
        };
        self.main_commit = MainCommitHead::At(new_main);
        self.recheck_patches_against_main(new_main)
    }

    pub fn recheck_patches_against_main(&mut self, main_commit: Ref<Commit>) -> bool {
        let mut changed = false;
        for record in &mut self.patches {
            let next = if record.commit == main_commit || record.parents.contains(&main_commit) {
                MergeStatus::Clean
            } else {
                MergeStatus::Overlaps
            };
            if record.patch.merge_status != next {
                record.patch.merge_status = next;
                changed = true;
            }
        }
        changed
    }
}

/// Pushes a step onto a bounded worker step list, keeping the latest [`MAX_RECENT_STEPS`] entries.
fn push_step(steps: &mut Vec<Str>, label: Str) {
    if steps.last().is_some_and(|last| last == &label) {
        return;
    }
    if steps.len() >= MAX_RECENT_STEPS {
        steps.remove(0);
    }
    steps.push(label);
}

/// Computes elapsed whole seconds between two journal timestamps.
pub fn elapsed_seconds(started_at_millis: u64, now_millis: u64) -> u32 {
    let delta_millis = now_millis.saturating_sub(started_at_millis);
    u32::try_from(delta_millis / 1000).unwrap_or(u32::MAX)
}

impl QueueBridge {
    /// Dynamically resolves a kind/crate hint (such as `bloomery.pong` or `aethereal-bloomery-pong`) against the
    /// journal's durable [`StagePinned`] records, never assuming hardcoded project IDs.
    #[must_use]
    pub fn stage_for_kind_hint(&self, raw: &str) -> Option<ProjectId> {
        let normalized = normalize_kind_token(raw);
        if normalized.is_empty() {
            return None;
        }
        self.stage_pins.values().find_map(|pinned| {
            let full = pinned.kind.as_str();
            let suffix = full.rsplit('.').next().unwrap_or(full);
            (normalize_kind_token(full) == normalized || normalize_kind_token(suffix) == normalized)
                .then_some(pinned.stage)
        })
    }

    /// Resolves an external wire stage string (`"1"`, `"42"`, `"void"`, or a dynamically pinned stage kind) without
    /// hardcoded magic project numbers.
    #[must_use]
    pub fn resolve_stage_boundary(&self, raw: &str) -> StageId {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("void") || trimmed.eq_ignore_ascii_case("general") {
            return StageId::Void;
        }
        if let Ok(number) = trimmed.parse::<u32>() {
            if number > 0 {
                return StageId::Project(ProjectId::new(number));
            }
        }
        self.stage_for_kind_hint(trimmed).map_or(StageId::Void, StageId::Project)
    }

    /// Allocates the next unused [`ProjectId`] strictly above every project known to this bridge.
    #[must_use]
    pub fn next_unused_project_id(&self) -> ProjectId {
        let mut next = ProjectId::new(1);
        let bump = |project: ProjectId, acc: &mut ProjectId| {
            *acc = (*acc).max(project.next());
        };
        for &project in self.stage_pins.keys() {
            bump(project, &mut next);
        }
        for record in &self.patches {
            if let Some(project) = record.patch.stage.project() {
                bump(project, &mut next);
            }
        }
        for record in &self.workers {
            if let Some(project) = record.job.stage.project() {
                bump(project, &mut next);
            }
        }
        next
    }
}

fn normalize_kind_token(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix("aethereal-bloomery-").unwrap_or(trimmed);
    stripped
        .chars()
        .map(|ch| {
            if ch == '-' {
                '_'
            } else {
                ch.to_ascii_lowercase()
            }
        })
        .collect()
}

/// Extracts a concise single-line title from a user prompt for the active worker card.
fn summarize_prompt(prompt: &str) -> Str {
    let line = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("Desk edit").trim();
    truncate_utf8(line, 64)
}

/// Extracts a concise single-line diagnostic/stream preview snippet.
fn first_line_preview(raw: &str) -> Str {
    let line = raw.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    truncate_utf8(line, 96)
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 boundary, appending an ellipsis when trimmed.
#[must_use]
pub fn truncate_utf8(raw: &str, max_bytes: usize) -> Str {
    if raw.len() <= max_bytes {
        return Str::copy_str(raw);
    }
    let mut cut = max_bytes.saturating_sub(3);
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    text!("{}...", &raw[..cut])
}

pub fn needs_build_sabi_artifacts(request: &EnqueuePatch) -> bool {
    request.cost_ledger_text.is_none() || request.cost_survey_text.is_none() || request.attention_report_json.is_none()
}

/// Extracts a concise target hint (`path`, `query`, `branch`, `crate_dir`, `target`, or `name`) from settled tool
/// arguments so live agent step lists and previews show what each tool acted on (works even on truncated previews).
fn tool_input_hint(input: &ToolCallInput) -> Option<String> {
    let raw = match input {
        ToolCallInput::Recorded(json) => json.as_str(),
        ToolCallInput::Truncated { preview, .. } => preview.as_str(),
        ToolCallInput::Omitted => return None,
    };
    for key in ["path", "query", "crate_dir", "branch", "target", "name"] {
        let Some(val) = extract_json_string_field(raw, key) else {
            continue;
        };
        let trimmed = val.trim();
        if trimmed.is_empty() {
            continue;
        }
        let compact = if key == "path" || key == "crate_dir" {
            trimmed.rsplit_once('/').map_or(trimmed, |(_, tail)| tail)
        } else {
            trimmed
        };
        let mut out = String::new();
        for ch in compact.chars().take(40) {
            out.push(ch);
        }
        if compact.chars().count() > 40 {
            out.push('…');
        }
        return Some(out);
    }
    None
}

fn extract_json_string_field<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let after_key = raw.find(&needle).map(|pos| &raw[pos + needle.len()..])?;
    let after_colon = after_key.trim_start().strip_prefix(':')?.trim_start();
    let rest = after_colon.strip_prefix('"')?;
    let mut escaped = false;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            return Some(&rest[..idx]);
        }
    }
    None
}

pub fn extract_runtime_fault(
    entry: &Entry,
    schemas: &BTreeMap<KindId, SchemaNodes>,
) -> DispatchOutcome<StageRuntimeFault> {
    entry
        .dispatch(schemas)
        .on(|fault: ReactorFault| {
            let detail = if fault.detail.is_empty() {
                text!("{:?}", fault.reason)
            } else {
                fault.detail
            };
            StageRuntimeFault { seq: entry.seq.value(), source: text!("reactor {}", fault.reactor), detail }
        })
        .on(|fault: ViewFault| {
            let detail = if fault.detail.is_empty() {
                text!("{:?}", fault.reason)
            } else {
                fault.detail
            };
            StageRuntimeFault { seq: entry.seq.value(), source: text!("view {}", fault.view), detail }
        })
        .finish()
}
