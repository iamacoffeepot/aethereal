//! Host [`QueueBridge`] connecting Bloomery's journal, Sabi builds, and `submit_patch` to [`StageBus`].
//!
//! `QueueBridge` listens to the journal for live desk turns and Sabi build events so the Queue drawer's `Workers`
//! section reflects real editing/compiling/verifying/failed progress, serves the `enqueue_patch` engine tool called
//! by `SubmitPatchProgram` to compute real merge cleanliness against `engine/main` and push verified diffs into
//! `Ready to Review`, and listens to [`StageQueueAction`] commands forwarded from `Desk` through `StageBus`.

#[cfg(test)]
mod tests;

use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_build::{BuildCompleted, BuildFailed, BuildRequested, StepCompleted, StepFailed};
use aethereal_bloomery_journal::{
    Advanced, ArtifactRead, EntriesRead, Entry, Journal, Listen, ReadArtifact, ReadEntries, Ref, Seq,
};
use aethereal_bloomery_llm::{SessionId, ToolCallSettled, ToolWaveDispatched, TurnCompleted, UserPrompted};
use aethereal_bloomery_programs::{DeployPin, EnqueuePatch, PatchEnqueued};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_stage::{
    MergeStatus, QueuedPatch, StageBus, StageQueueAction, StageQueueSync, SubscribeQueueBridge, WorkerJob, WorkerPhase,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BranchQuery, BranchSnapshot, BranchView, MAIN_SOURCE};
use aethereal_data::{Bound, Budget, Kind, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, ToolSpec, Tooling};
use std::collections::BTreeMap;

/// Maximum input payload bytes accepted for `enqueue_patch`.
const INPUT_BYTES: usize = 1 << 20;

/// Maximum journal entries scanned per page when following live worker/build events.
const SCAN_PAGE_ENTRIES: u32 = 64;

/// Maximum recent steps retained on one active worker card.
const MAX_RECENT_STEPS: usize = 6;

/// Configuration for [`QueueBridge`].
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.config")]
pub struct QueueBridgeConfig;

/// Ask context for journal log scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.scanning")]
pub struct Scanning;

/// Ask context for querying `BranchView` while checking merge cleanliness of an enqueued patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.checking_branches")]
pub struct CheckingBranches {
    call: u64,
}

/// Ask context for reading the submitted patch commit from `Journal` to check whether `engine/main` is its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_bridge.reading_commit")]
pub struct ReadingCommit {
    call: u64,
}

/// Pending `enqueue_patch` tool call held while `QueueBridge` queries `BranchView` and `Journal`.
#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge.pending_enqueue")]
enum PendingEnqueue {
    CheckingBranches { held: Held<Called>, request: EnqueuePatch },
    ReadingCommit { held: Held<Called>, request: EnqueuePatch, main_commit: Option<Ref<Commit>> },
}

/// Internal tracking for one live worker projected into [`StageBus`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.queue_bridge.worker_record")]
struct WorkerRecord {
    id: u64,
    build: Option<Seq>,
    session: Option<SessionId>,
    started_at_millis: u64,
    job: WorkerJob,
}

/// Full metadata for one queued patch awaiting review, preview, merge, or discard.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.queue_bridge.patch_record")]
pub struct PatchRecord {
    pub patch: QueuedPatch,
    pub crate_dir: Str,
    pub commit: Ref<Commit>,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub pin: Option<DeployPin>,
}

/// Host actor bridging journal build/session progress and `enqueue_patch` calls into [`StageBus`].
#[derive(Bound)]
#[kind(name = "bloomery.queue_bridge")]
pub struct QueueBridge {
    scan_cursor: Seq,
    scanning: bool,
    pending_scan: bool,
    next_call: u64,
    next_worker_id: u64,
    next_patch_id: u64,
    calls: BTreeMap<u64, PendingEnqueue>,
    workers: Vec<WorkerRecord>,
    patches: Vec<PatchRecord>,
}

#[actor(parent = Anywhere, depends(Journal, Reactors, StageBus))]
impl QueueBridge {
    fn begin(_: QueueBridgeConfig, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<StageBus>(())).send(&SubscribeQueueBridge)?;
        Ok(Self {
            scan_cursor: Seq::ZERO,
            scanning: false,
            pending_scan: false,
            next_call: 1,
            next_worker_id: 1,
            next_patch_id: 1,
            calls: BTreeMap::new(),
            workers: Vec::new(),
            patches: Vec::new(),
        })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if call.tool.as_str() != <EnqueuePatch as ToolSpec>::NAME {
            return Ok(Reply::Now(Called::Refused(text!("QueueBridge has no tool named `{}`", call.tool))));
        }
        let input = turn.read(&call.input);
        let request = match from_bytes::<EnqueuePatch>(input, &mut Budget::new(INPUT_BYTES)) {
            Ok(request) => request,
            Err(fault) => return Ok(Reply::Now(Called::Refused(text!("the input of `enqueue_patch`: {fault}")))),
        };
        let Ok(query) = turn.put(to_bare(&BranchQuery::All)?) else {
            return Ok(Reply::Now(Called::Refused(text!("the engine had no room to hold the branch query"))));
        };
        let id = self.next_call;
        self.next_call = self.next_call.saturating_add(1);
        turn.to(path::<Reactors>(()))
            .ask(&QueryView { view: BranchView::NAME, query }, &CheckingBranches { call: id })?;
        let (held, later) = turn.hold();
        self.calls.insert(id, PendingEnqueue::CheckingBranches { held, request });
        Ok(Reply::Later(later))
    }

    #[tell]
    fn advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pump_scan(turn)
    }

    #[tell]
    fn queue_action(&mut self, action: StageQueueAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut changed = false;
        match action {
            StageQueueAction::CancelWorker(id) => {
                let before = self.workers.len();
                self.workers.retain(|record| record.id != id);
                changed = self.workers.len() != before;
            }
            StageQueueAction::TogglePreviewPatch(id) => {
                if self.patches.iter().any(|record| record.patch.id == id) {
                    for record in &mut self.patches {
                        if record.patch.id == id {
                            record.patch.previewing = !record.patch.previewing;
                        } else {
                            record.patch.previewing = false;
                        }
                    }
                    changed = true;
                }
            }
            StageQueueAction::DiscardPatch(id) | StageQueueAction::CompletePatch(id) => {
                let before = self.patches.len();
                self.patches.retain(|record| record.patch.id != id);
                changed = self.patches.len() != before;
            }
        }
        if changed {
            self.sync_stage_bus(turn)?;
        }
        Ok(())
    }

    #[answer]
    fn entries_read(
        &mut self,
        (answered, _): (Answered<EntriesRead>, Scanning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.scanning = false;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return Ok(());
        };
        let bytes = turn.read(&entries);
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut Budget::new(bytes.len().saturating_mul(4).max(65_536)))
        else {
            return Ok(());
        };
        let mut dirty = false;
        for entry in &page {
            self.scan_cursor = self.scan_cursor.max(entry.seq);
            if self.apply_entry(entry) {
                dirty = true;
            }
        }
        if dirty {
            self.sync_stage_bus(turn)?;
        }
        if self.scan_cursor < head || self.pending_scan {
            self.pending_scan = false;
            self.pump_scan(turn)?;
        }
        Ok(())
    }

    #[answer]
    fn branches_checked(
        &mut self,
        (answered, context): (Answered<ViewQueried>, CheckingBranches),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingEnqueue::CheckingBranches { held, request }) = self.calls.remove(&context.call) else {
            return Ok(());
        };
        let main_commit = match answered {
            Answered::Yes(ViewQueried::Answer { payload, .. }) => {
                let bytes = turn.read(&payload);
                from_bytes::<BranchSnapshot>(bytes, &mut Budget::new(INPUT_BYTES))
                    .ok()
                    .and_then(|snap| snap.heads.into_iter().find(|head| head.head == MAIN_SOURCE.symbol()))
                    .map(|head| head.commit)
            }
            _ => None,
        };
        let commit_ref = request.commit;
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: commit_ref.digest() }, &ReadingCommit { call: context.call })?;
        self.calls.insert(context.call, PendingEnqueue::ReadingCommit { held, request, main_commit });
        Ok(())
    }

    #[answer]
    fn commit_read(
        &mut self,
        (answered, context): (Answered<ArtifactRead>, ReadingCommit),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingEnqueue::ReadingCommit { held, request, main_commit }) = self.calls.remove(&context.call)
        else {
            return Ok(());
        };
        let clean = match (main_commit, answered) {
            (None, _) => true,
            (Some(main), _) if main == request.commit => true,
            (Some(main), Answered::Yes(ArtifactRead::Found { payload, .. })) => {
                let bytes = turn.read(&payload);
                from_bytes::<Commit>(bytes, &mut Budget::new(INPUT_BYTES))
                    .ok()
                    .is_some_and(|commit| commit.parents.contains(&main))
            }
            (Some(_), _) => false,
        };
        let merge_status = if clean {
            MergeStatus::Clean
        } else {
            MergeStatus::Overlaps
        };

        let patch_id = self.next_patch_id;
        self.next_patch_id = self.next_patch_id.saturating_add(1);

        // Graduate the build worker once its verified patch enters Ready to Review.
        self.workers.retain(|record| record.build != Some(request.build));
        // Replace any older queued patch on the same branch so re-submissions update in place cleanly.
        self.patches.retain(|existing| existing.patch.branch != request.branch);

        let patch = QueuedPatch {
            id: patch_id,
            stage: request.stage.clone(),
            title: request.title,
            summary: request.summary,
            branch: request.branch,
            files_touched: request.files_touched.clone(),
            merge_status,
            previewing: false,
            diff_lines: request.diff_lines,
        };
        self.patches.push(PatchRecord {
            patch,
            crate_dir: request.crate_dir,
            commit: request.commit,
            tree: request.tree,
            build: request.build,
            pin: request.pin,
        });
        self.sync_stage_bus(turn)?;

        let result = PatchEnqueued { patch_id, stage: request.stage, files_touched: request.files_touched, clean };
        let bytes = to_bytes(&result)?;
        let called = Called::output(turn, bytes);
        turn.answer(held, &called)?;
        Ok(())
    }

    fn pump_scan(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.scanning {
            self.pending_scan = true;
            return Ok(());
        }
        self.scanning = true;
        turn.to(path::<Journal>(()))
            .ask(&ReadEntries { since: self.scan_cursor, limit: SCAN_PAGE_ENTRIES }, &Scanning)?;
        Ok(())
    }

    fn sync_stage_bus(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sync = StageQueueSync {
            workers: self.workers.iter().map(|record| record.job.clone()).collect(),
            patches: self.patches.iter().map(|record| record.patch.clone()).collect(),
        };
        turn.to(path::<StageBus>(())).send(&sync)?;
        Ok(())
    }

    fn alloc_worker_id(&mut self) -> u64 {
        let id = self.next_worker_id;
        self.next_worker_id = self.next_worker_id.saturating_add(1);
        id
    }

    fn apply_entry(&mut self, entry: &Entry) -> bool {
        let budget = entry.payload.len().saturating_mul(4).max(4096);
        self.apply_session_entry(entry, budget) || self.apply_build_entry(entry, budget)
    }

    fn apply_session_entry(&mut self, entry: &Entry, budget: usize) -> bool {
        if entry.kind_key == <UserPrompted as Kind>::KEY {
            let Ok(prompted) = from_bytes::<UserPrompted>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let intent = summarize_prompt(prompted.content.as_str());
            if let Some(record) = self.workers.iter_mut().find(|w| w.session.as_ref() == Some(&prompted.session)) {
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
                    build: None,
                    session: Some(prompted.session),
                    started_at_millis: entry.recorded_at_millis,
                    job: WorkerJob {
                        id,
                        stage: Str::from_static("workspace"),
                        intent,
                        phase: WorkerPhase::Editing,
                        detail: Str::from_static("Reading workspace and planning edits"),
                        recent_steps: Vec::new(),
                        stream_preview: Str::empty(),
                        elapsed_seconds: 0,
                    },
                });
            }
            return true;
        }
        if entry.kind_key == <ToolWaveDispatched as Kind>::KEY {
            let Ok(wave) = from_bytes::<ToolWaveDispatched>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let Some(record) = self.workers.iter_mut().find(|w| w.session.as_ref() == Some(&wave.session)) else {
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
            return true;
        }
        if entry.kind_key == <ToolCallSettled as Kind>::KEY {
            let Ok(settled) = from_bytes::<ToolCallSettled>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let Some(record) = self.workers.iter_mut().find(|w| w.session.as_ref() == Some(&settled.session)) else {
                return false;
            };
            if settled.is_error {
                record.job.stream_preview = first_line_preview(settled.content.as_str());
            }
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
            return true;
        }
        if entry.kind_key == <TurnCompleted as Kind>::KEY {
            let Ok(done) = from_bytes::<TurnCompleted>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let before = self.workers.len();
            self.workers.retain(|w| w.session.as_ref() != Some(&done.session) || w.job.phase == WorkerPhase::Failed);
            return self.workers.len() != before;
        }
        false
    }

    fn apply_build_entry(&mut self, entry: &Entry, budget: usize) -> bool {
        if entry.kind_key == <BuildRequested as Kind>::KEY {
            let Ok(req) = from_bytes::<BuildRequested>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let stage = infer_stage_from_target(req.target.as_str());
            if let Some(record) = self
                .workers
                .iter_mut()
                .find(|w| w.build.is_none() && w.session.is_some() && w.job.phase != WorkerPhase::Failed)
            {
                record.build = Some(entry.seq);
                record.job.stage = stage;
                record.job.phase = WorkerPhase::Compiling;
                record.job.detail = text!("Compiling {} via Sabi", req.target);
                push_step(&mut record.job.recent_steps, text!("Build {} (#{})", req.target, entry.seq.value()));
                record.job.stream_preview = text!("Compiling {} (wasm32-unknown-unknown)", req.target);
                record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
            } else {
                let id = self.alloc_worker_id();
                self.workers.push(WorkerRecord {
                    id,
                    build: Some(entry.seq),
                    session: None,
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
            return true;
        }
        if entry.kind_key == <StepCompleted as Kind>::KEY {
            let Ok(step) = from_bytes::<StepCompleted>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let Some(record) = self.workers.iter_mut().find(|w| w.build == Some(step.build)) else {
                return false;
            };
            push_step(&mut record.job.recent_steps, text!("{:?} {}", step.stage, step.crate_name));
            record.job.stream_preview = text!("{:?} {} ({})", step.stage, step.crate_name, step.unit_name);
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
            return true;
        }
        if entry.kind_key == <StepFailed as Kind>::KEY {
            let Ok(step) = from_bytes::<StepFailed>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let Some(record) = self.workers.iter_mut().find(|w| w.build == Some(step.build)) else {
                return false;
            };
            record.job.stream_preview = first_line_preview(step.detail.as_str());
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
            return true;
        }
        if entry.kind_key == <BuildCompleted as Kind>::KEY {
            let Ok(done) = from_bytes::<BuildCompleted>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let Some(record) = self.workers.iter_mut().find(|w| w.build == Some(done.build)) else {
                return false;
            };
            record.job.phase = WorkerPhase::Verifying;
            record.job.detail = text!("Linked {} ({} ran, {} cached)", done.target, done.ran_steps, done.cached_steps);
            push_step(&mut record.job.recent_steps, text!("Linked {}", done.target));
            record.job.stream_preview = text!("Diffing {} against engine/main", done.target);
            record.job.elapsed_seconds = elapsed_seconds(record.started_at_millis, entry.recorded_at_millis);
            return true;
        }
        if entry.kind_key == <BuildFailed as Kind>::KEY {
            let Ok(failed) = from_bytes::<BuildFailed>(&entry.payload, &mut Budget::new(budget)) else {
                return false;
            };
            let Some(record) = self.workers.iter_mut().find(|w| w.build == Some(failed.build)) else {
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
            return true;
        }
        false
    }
}

impl Tool for QueueBridge {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::json_spec::<EnqueuePatch>()]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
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
fn elapsed_seconds(started_at_millis: u64, now_millis: u64) -> u32 {
    let delta_millis = now_millis.saturating_sub(started_at_millis);
    u32::try_from(delta_millis / 1000).unwrap_or(u32::MAX)
}

/// Infers a short stage tag from a compiled guest crate name (for example `aethereal-bloomery-pong` -> `pong`).
fn infer_stage_from_target(target: &str) -> Str {
    let stripped = target.strip_prefix("aethereal-bloomery-").unwrap_or(target);
    if stripped.is_empty() {
        Str::from_static("stage")
    } else {
        Str::copy_str(stripped)
    }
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
fn truncate_utf8(raw: &str, max_bytes: usize) -> Str {
    if raw.len() <= max_bytes {
        return Str::copy_str(raw);
    }
    let mut cut = max_bytes.saturating_sub(3);
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    text!("{}...", &raw[..cut])
}
