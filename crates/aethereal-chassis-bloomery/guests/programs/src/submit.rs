//! Gated patch submission program (`submit_patch`): commits the workspace onto the session feature branch, plans and
//! compiles `crate_dir` via Sabi, diffs the committed tree against `engine/main`, and hands the built patch to the host
//! `QueueBridge` via `enqueue_patch` so it enters Ready to Review without mutating `engine/main` or `engine/deployed`.

use crate::branch::{CommitWorkspace, ListBranches, WorkspaceCommitted};
use crate::build::{PlanCrateGraph, RequestBuild, WaitForBuild};
use crate::deploy::{DeployPin, cap_diagnostics};
use aethereal_bloomery_build::BuildStatus;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::programs::{DiffFile, EntryKind, diff_trees_in};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BranchSnapshot, MAIN_SOURCE};
use aethereal_data::{Plain, Str, text};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Maximum unified diff lines carried per queued patch into the Review UI.
const MAX_QUEUED_DIFF_LINES: usize = 600;

/// Explicit semantic-fingerprint discharge justification supplied by an agent keeping a flagged Attention frame.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.attention_discharge_input")]
pub struct AttentionDischargeInput {
    /// Stable `sabi-attention` frame identifier (for example `disk:my_crate::write_tmp`).
    pub frame_id: Str,
    /// Deterministic semantic fingerprint emitted with the frame.
    pub fingerprint: Str,
    /// Agent's stated rationale for keeping the flagged pattern (surfaced as an override alert in Review).
    pub reason: Str,
}

/// Host tool input handing a compiled branch patch and its unified diff against `engine/main` to `QueueBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.enqueue_patch")]
pub struct EnqueuePatch {
    /// Target stage identifier (for example `pong`, `sandbox`, `scratchpad`).
    pub stage: Str,
    /// Short PR-style patch title shown in the Queue drawer and Review header.
    pub title: Str,
    /// Concise summary rendered in the Full-Stage Review executive card.
    pub summary: Str,
    /// Feature branch holding `commit` (for example `branch/desk-...`).
    pub branch: Str,
    /// Crate directory compiled by Sabi.
    pub crate_dir: Str,
    /// Committed snapshot built for this patch.
    pub commit: Ref<Commit>,
    /// Tree held by `commit`.
    pub tree: Ref<Tree>,
    /// Completed Sabi build sequence number whose linked `.wasm` belongs to `commit`.
    pub build: Seq,
    /// Optional board pin to apply when this patch is previewed or merged.
    pub pin: Option<DeployPin>,
    /// Concise touched-file label (for example `2 files`).
    pub files_touched: Str,
    /// Exact number of touched files computed before display truncation.
    pub files_changed: u32,
    /// Exact added line count across all touched files computed before display truncation.
    pub added_lines: u32,
    /// Exact removed line count across all touched files computed before display truncation.
    pub removed_lines: u32,
    /// Unified diff lines (`diff --git ...` + `@@` hunks) against `engine/main`.
    pub diff_lines: Vec<Str>,
    /// Optional `sabi-cost-ledger v1` text emitted by `analyse.wasm`.
    pub cost_ledger_text: Option<Str>,
    /// Optional `.cost.survey` text listing `UNPROVED` entries from `sabi-cost`.
    pub cost_survey_text: Option<Str>,
    /// Optional `sabi-attention.json` report emitted for this build.
    pub attention_report_json: Option<Str>,
    /// Optional baseline `sabi-attention.json` report from before this session's edits.
    pub baseline_attention_json: Option<Str>,
    /// Optional persisted `.sabi-attention-ledger.json` contents from the workspace tree.
    pub discharge_ledger_json: Option<Str>,
    /// Optional `.sabi-attention.toml` configuration (seam budgets and cadence).
    pub attention_config_toml: Option<Str>,
    /// Explicit per-frame discharge justifications submitted with this patch.
    pub discharges: Vec<AttentionDischargeInput>,
}

/// Host tool result indicating whether a patch entered Ready to Review or was held for open `Defect` findings.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.patch_enqueued")]
pub enum PatchEnqueued {
    /// Patch passed Attention gating and entered Ready to Review.
    Queued {
        /// Stable Queue identifier assigned by `QueueBridge`.
        patch_id: u64,
        /// Target stage identifier displayed on the Queue card.
        stage: Str,
        /// Touched-file count summary.
        files_touched: Str,
        /// True when the patch fast-forwards or merges cleanly against `engine/main`.
        clean: bool,
        /// Count of open `Hotspot` review surfaces attached to this patch.
        open_hotspots: u32,
        /// Count of explicitly overridden/discharged findings (surfaces an alert in Review when non-zero).
        discharged_count: u32,
    },
    /// One or more actionable `Defect` frames remain open; patch was held back for in-flight steering.
    NeedsAttention {
        /// Number of unacknowledged `Defect` frames blocking submission.
        open_defects: u32,
        /// Number of open `Hotspot` surfaces also present on the patch.
        open_hotspots: u32,
        /// Compact token-budgeted `sabi-attention` card guiding the agent to fix or explicitly discharge.
        findings_card: Str,
    },
}

impl ToolSpec for EnqueuePatch {
    const NAME: &'static str = "enqueue_patch";
    const DOC: &'static str = "Queues a compiled branch patch and its unified diff against `engine/main` into Bloomery's Ready to Review queue without publishing live or mutating `engine/main`.";
    type Input = Self;
    type Output = PatchEnqueued;
}

/// Input of `submit_patch`: commit the workspace onto `branch`, compile `crate_dir` via Sabi, diff against
/// `engine/main`, and enqueue the verified patch for user review.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.submit_patch")]
pub struct SubmitPatch {
    /// The workspace tree to commit and build (bound automatically to the session's workspace slot).
    pub tree: Ref<Tree>,
    /// Feature branch to commit onto (`branch/<name>`, never `engine/main`).
    pub branch: Str,
    /// Crate directory in the tree holding its `Cargo.toml` (for example
    /// `crates/aethereal-chassis-bloomery/guests/my_screen`).
    pub crate_dir: Str,
    /// Short title describing this patch in the Queue drawer and Full-Stage Review header.
    pub title: Str,
    /// Optional summary shown in the Full-Stage Review executive summary card.
    pub summary: Option<Str>,
    /// Optional stage identifier (`pong`, `sandbox`, `scratchpad`); inferred from `crate_dir` when omitted.
    pub stage: Option<Str>,
    /// Optional board pin to apply when the user previews or merges a new screen crate.
    pub pin: Option<DeployPin>,
    /// Maximum milliseconds to wait for Sabi (`1..=240_000`; defaults to `120_000`).
    pub timeout_millis: Option<u32>,
    /// Optional pre-built completed Sabi build sequence number to queue directly (skips re-planning and re-compiling).
    pub build: Option<Seq>,
    /// Optional explicit semantic-fingerprint discharges when keeping flagged `sabi-attention` findings intentionally.
    pub attention_discharges: Option<Vec<AttentionDischargeInput>>,
}

/// Outcome of `submit_patch`: queued for review, failed during Sabi compilation with full diagnostics, or timed out.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.patch_submitted")]
pub enum PatchSubmitted {
    /// The crate committed, compiled cleanly, diffed against `engine/main`, and entered Ready to Review.
    Queued {
        patch_id: u64,
        stage: Str,
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        cached_steps: u32,
        ran_steps: u32,
        diagnostics: Str,
        files_touched: Str,
        clean: bool,
    },
    /// Sabi compilation failed; nothing was queued. Fix the crate and call `submit_patch` again.
    BuildFailed {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        failed_crate: Str,
        detail: Str,
        diagnostics: Str,
    },
    /// One or more `sabi-attention` `Defect` frames remain open; fix them or re-submit with explicit discharges.
    NeedsAttention {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        open_defects: u32,
        open_hotspots: u32,
        findings_card: Str,
    },
    /// The build did not finish within `timeout_millis`; call `wait_for_build` with `build` to continue waiting.
    TimedOut { commit: Ref<Commit>, tree: Ref<Tree>, changed: bool, build: Seq },
}

/// `submit_patch`, the gated compound program offered to Desk coding sessions in place of unrestricted live deploy.
#[derive(Debug, Clone, Copy, Default)]
pub struct SubmitPatchProgram;

impl Program for SubmitPatchProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.submit_patch");
    const DOC: &'static str = "Commits the workspace onto `branch`, plans `crate_dir` as a guest crate graph, compiles it via Sabi, diffs against `engine/main`, and places the verified patch into Bloomery's Ready to Review queue for the user to inspect, live-preview, and merge. Never mutates `engine/main` or `engine/deployed` directly. When Sabi compilation fails, nothing is queued and `BuildFailed` returns the exact `failed_crate`, `detail`, and compiler `diagnostics` so you can fix the code and call `submit_patch` again.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SubmitPatch;
    type Result = PatchSubmitted;

    async fn run(&self, input: &SubmitPatch, env: &mut Env<Self::Mode>) -> Result<PatchSubmitted, FaultError> {
        let title = clean_non_empty(&input.title).unwrap_or_else(|| text!("Update {}", infer_stage(&input.crate_dir)));
        let summary = input
            .summary
            .as_ref()
            .and_then(clean_non_empty)
            .unwrap_or_else(|| text!("Compiled {} on {} and queued for review.", input.crate_dir, input.branch));
        let stage = input.stage.as_ref().and_then(clean_non_empty).unwrap_or_else(|| infer_stage(&input.crate_dir));

        let committed: WorkspaceCommitted = env
            .call_typed(&CommitWorkspace { branch: input.branch.clone(), tree: input.tree, message: title.clone() })
            .await?;
        let build = match input.build {
            Some(existing) => existing,
            None => {
                let graph = env
                    .call_typed(&PlanCrateGraph { tree: committed.tree, crate_dir: input.crate_dir.clone() })
                    .await?;
                env.call_typed(&RequestBuild { tree: committed.tree, graph }).await?.build
            }
        };
        let snapshot = env.call_typed(&WaitForBuild { build, timeout_millis: input.timeout_millis }).await?;

        let status = snapshot
            .ended
            .into_iter()
            .chain(snapshot.active)
            .chain(snapshot.queued)
            .find(|entry| entry.build == build)
            .map(|entry| entry.record.status);

        let (cached_steps, ran_steps, diagnostics) = match status {
            Some(BuildStatus::Completed { cached_steps, ran_steps, diagnostics, .. }) => {
                (cached_steps, ran_steps, cap_diagnostics(diagnostics))
            }
            Some(BuildStatus::Failed { failed_crate, detail, diagnostics }) => {
                return Ok(PatchSubmitted::BuildFailed {
                    commit: committed.commit,
                    tree: committed.tree,
                    changed: committed.changed,
                    build,
                    failed_crate,
                    detail,
                    diagnostics: cap_diagnostics(diagnostics),
                });
            }
            Some(BuildStatus::Running) | None => {
                return Ok(PatchSubmitted::TimedOut {
                    commit: committed.commit,
                    tree: committed.tree,
                    changed: committed.changed,
                    build,
                });
            }
        };

        let branches: BranchSnapshot = env.call_typed(&ListBranches).await?;
        let main_tree = branches.heads.iter().find(|head| head.head == MAIN_SOURCE.symbol()).map(|head| head.tree);
        let diff = diff_trees_in(env, main_tree, committed.tree, None, Some(true), Some(3), None).await?;
        let changed_files: Vec<&DiffFile> =
            diff.files.iter().filter(|file| file.kind != EntryKind::Directory).collect();
        let files_changed = u32::try_from(changed_files.len()).unwrap_or(u32::MAX);
        let added_lines = changed_files.iter().fold(0u32, |total, file| total.saturating_add(file.added_lines));
        let removed_lines = changed_files.iter().fold(0u32, |total, file| total.saturating_add(file.removed_lines));
        let files_touched = format_files_touched(changed_files.len());
        let diff_lines = format_unified_diff(&changed_files);

        let enqueued: PatchEnqueued = env
            .call_typed(&EnqueuePatch {
                stage: stage.clone(),
                title,
                summary,
                branch: input.branch.clone(),
                crate_dir: input.crate_dir.clone(),
                commit: committed.commit,
                tree: committed.tree,
                build,
                pin: input.pin.clone(),
                files_touched,
                files_changed,
                added_lines,
                removed_lines,
                diff_lines,
                cost_ledger_text: None,
                cost_survey_text: None,
                attention_report_json: None,
                baseline_attention_json: None,
                discharge_ledger_json: None,
                attention_config_toml: None,
                discharges: input.attention_discharges.clone().unwrap_or_default(),
            })
            .await?;

        match enqueued {
            PatchEnqueued::Queued { patch_id, stage, files_touched, clean, .. } => Ok(PatchSubmitted::Queued {
                patch_id,
                stage,
                commit: committed.commit,
                tree: committed.tree,
                changed: committed.changed,
                build,
                cached_steps,
                ran_steps,
                diagnostics,
                files_touched,
                clean,
            }),
            PatchEnqueued::NeedsAttention { open_defects, open_hotspots, findings_card } => {
                Ok(PatchSubmitted::NeedsAttention {
                    commit: committed.commit,
                    tree: committed.tree,
                    changed: committed.changed,
                    build,
                    open_defects,
                    open_hotspots,
                    findings_card,
                })
            }
        }
    }
}

/// Returns a trimmed copy when `value` contains non-whitespace text.
fn clean_non_empty(value: &Str) -> Option<Str> {
    let trimmed = value.as_str().trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(Str::copy_str(trimmed))
    }
}

/// Infers a short stage identifier from the trailing path segment of `crate_dir`.
fn infer_stage(crate_dir: &Str) -> Str {
    let trimmed = crate_dir.as_str().trim().trim_end_matches('/');
    let leaf = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if leaf.is_empty() {
        Str::from_static("stage")
    } else {
        Str::copy_str(leaf)
    }
}

/// Formats a concise touched-file count label (`0 files`, `1 file`, `N files`).
fn format_files_touched(count: usize) -> Str {
    if count == 1 {
        Str::from_static("1 file")
    } else {
        text!("{count} files")
    }
}

/// Converts [`DiffFile`] entries from `diff_trees_in` into `diff --git` + unified hunk lines for Review rendering,
/// keeping a header and summary marker for every touched file even when display hunk lines hit the line or byte cap.
fn format_unified_diff(files: &[&DiffFile]) -> Vec<Str> {
    let mut lines = Vec::new();
    let mut hunk_lines_used = 0usize;
    for file in files {
        let path = file.path.as_str();
        lines.push(text!("diff --git a/{path} b/{path}"));
        if file.binary {
            lines.push(Str::from_static("@@ -0,0 +0,0 @@ binary file changed"));
            continue;
        }
        if let Some(patch) = file.patch.as_ref().filter(|_| hunk_lines_used < MAX_QUEUED_DIFF_LINES) {
            let mut truncated_file = false;
            let mut emitted_added = 0u32;
            let mut emitted_removed = 0u32;
            for line in patch.as_str().lines() {
                if hunk_lines_used >= MAX_QUEUED_DIFF_LINES {
                    truncated_file = true;
                    break;
                }
                if line.starts_with('+') && !line.starts_with("+++ ") {
                    emitted_added = emitted_added.saturating_add(1);
                } else if line.starts_with('-') && !line.starts_with("--- ") {
                    emitted_removed = emitted_removed.saturating_add(1);
                }
                lines.push(Str::copy_str(line));
                hunk_lines_used += 1;
            }
            if truncated_file || emitted_added < file.added_lines || emitted_removed < file.removed_lines {
                lines.push(text!(
                    "@@ -0,0 +0,0 @@ (+{} -{} total lines — diff truncated for display)",
                    file.added_lines,
                    file.removed_lines
                ));
            }
            continue;
        }
        lines.push(text!(
            "@@ -0,0 +0,0 @@ (+{} -{} lines — diff omitted for size)",
            file.added_lines,
            file.removed_lines
        ));
    }
    lines
}
