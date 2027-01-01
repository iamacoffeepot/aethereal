//! Unified patch build, offscreen preview audit, and Review Queue submission program (`submit_patch`): applies optional
//! inline file edits, auto-infers `crate_dir` when omitted, commits onto the session feature branch, compiles via Sabi,
//! and according to [`SubmitMode`] either returns build diagnostics (`CheckOnly`), runs an offscreen layout/contrast
//! audit (`Preview`), or diffs against `engine/main` and enqueues into Ready to Review (`Submit`) without mutating
//! `engine/main` or `engine/deployed`.

use crate::branch::{CommitWorkspace, ListBranches, WorkspaceCommitted};
use crate::build::{PlanCrateGraph, RequestBuild, WaitForBuild};
use crate::deploy::{DeployPin, cap_diagnostics};
use crate::sandbox::OpenBuildUiSandbox;
use aethereal_bloomery_build::BuildStatus;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Ref, Seq, StageId, Symbol};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::TreePath;
use aethereal_bloomery_tree::programs::{DiffFile, EntryKind, FileEdit, diff_trees_in, find_enclosing_crate_dir};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BranchSnapshot, MAIN_SOURCE, OwnedBranch};
use aethereal_data::{KindName, Plain, Str, text};
use aethereal_tools::ToolSpec;
use aethereal_ui::{CloseUiSandbox, InspectUiSandbox, ScreenInspected};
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
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.queue.enqueue_patch")]
#[tool(
    output = PatchEnqueued,
    doc = "Queues a compiled branch patch and its unified diff against `engine/main` \
           into                                Bloomery's Ready to Review queue without publishing live or mutating \
           `engine/main`.",
)]
pub struct EnqueuePatch {
    /// Optional target stage identifier; resolved from the session's agent scope or build target when omitted.
    pub stage: Option<StageId>,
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
        /// Resolved target stage identifier for the queued patch.
        stage: StageId,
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

/// One file edit inside [`SubmitPatch`] or [`ApplyTreeEdits`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.file_patch")]
pub struct FilePatch {
    /// Path of the file to edit from the tree's root.
    pub path: TreePath,
    /// Edit operation (`Write`, `Replace`, `ReplaceLines`, `Batch`, `Move`, `Delete`).
    pub edit: FileEdit,
}

/// Host `SourceTools` request applying batched file edits over `Vault` and committing the resulting Merkle tree
/// artifacts into `Journal` so subsequent build/diff calls in the same compound turn can read them immediately.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.source_tools.apply_tree_edits")]
#[tool(
    output = TreeEditsApplied,
    doc = "Applies batched file edits onto a Merkle tree directly via the host Vault and \
           commits                                the new tree artifacts into the Journal.",
)]
pub struct ApplyTreeEdits {
    /// Base workspace tree to apply `edits` onto.
    pub tree: Ref<Tree>,
    /// Ordered file edits to apply.
    pub edits: Vec<FilePatch>,
}

/// Result of [`ApplyTreeEdits`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.tree_edits_applied")]
pub struct TreeEditsApplied {
    /// New Merkle tree root after applying `edits`, durably staged in `Journal`.
    pub new_tree: Ref<Tree>,
    /// Number of edits applied.
    pub edits_applied: u32,
    /// Nearest enclosing crate directory containing `Cargo.toml` for the edited files, if found.
    pub inferred_crate_dir: Option<Str>,
}

/// Execution mode for `submit_patch`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.submit_mode")]
pub enum SubmitMode {
    /// Compile via Sabi and return diagnostics and build sequence number without enqueuing to Review Queue.
    CheckOnly,
    /// Compile via Sabi and run an offscreen layout/contrast audit without enqueuing to Review Queue.
    Preview,
    /// Compile via Sabi, diff against `engine/main`, and enqueue into Ready to Review (default).
    #[default]
    Submit,
}

/// Input of `submit_patch`: apply optional inline `edits`, auto-infer `crate_dir` when omitted, commit onto `branch`,
/// compile via Sabi, and check, preview-audit, or enqueue into Ready to Review.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.submit_patch")]
pub struct SubmitPatch {
    /// Workspace tree to edit, commit, and build (bound automatically to the session's workspace slot).
    pub tree: Ref<Tree>,
    /// Unforgeable actor branch ownership (bound automatically to `owned_branch`, hidden from the model).
    pub owned_branch: Ref<OwnedBranch>,
    /// Feature branch to commit onto (`branch/<name>`, never `engine/main`).
    pub branch: Str,
    /// Optional ordered file edits to apply before committing and building.
    pub edits: Option<Vec<FilePatch>>,
    /// Optional crate directory holding `Cargo.toml`; auto-inferred from edited files or branch diff when omitted.
    pub crate_dir: Option<Str>,
    /// Execution mode (`CheckOnly`, `Preview`, or `Submit`; defaults to `Submit`).
    pub mode: Option<SubmitMode>,
    /// Optional short patch title for Ready to Review; defaults to `Update <crate>`.
    pub title: Option<Str>,
    /// Optional executive summary for Full-Stage Review.
    pub summary: Option<Str>,
    /// Optional target stage identifier; resolved from the session's agent scope or build target when omitted.
    pub stage: Option<StageId>,
    /// Optional board pin to apply when the user previews or merges a new screen crate.
    pub pin: Option<DeployPin>,
    /// Optional actor kind name for `Preview` offscreen audit (inferred from `pin.kind` or `bloomery.<crate>` when omitted).
    pub preview_kind: Option<KindName>,
    /// Optional offscreen viewport width in pixels for `Preview` (defaults to 1280).
    pub preview_width: Option<u32>,
    /// Optional offscreen viewport height in pixels for `Preview` (defaults to 720).
    pub preview_height: Option<u32>,
    /// Maximum milliseconds to wait for Sabi (`1..=240_000`; defaults to `120_000`).
    pub timeout_millis: Option<u32>,
    /// Optional pre-built completed Sabi build sequence number to reuse (skips re-planning and re-compiling).
    pub build: Option<Seq>,
    /// Optional explicit semantic-fingerprint discharges when keeping flagged `sabi-attention` findings intentionally.
    pub attention_discharges: Option<Vec<AttentionDischargeInput>>,
}

/// Outcome of `submit_patch`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.build_tools.patch_submitted")]
pub enum PatchSubmitted {
    /// `CheckOnly`: crate committed and compiled cleanly; nothing was enqueued.
    Checked {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        cached_steps: u32,
        ran_steps: u32,
        diagnostics: Str,
    },
    /// `Preview`: crate compiled cleanly and ran an offscreen layout/contrast audit; nothing was enqueued.
    Previewed {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        cached_steps: u32,
        ran_steps: u32,
        diagnostics: Str,
        preview_kind: KindName,
        audit: ScreenInspected,
    },
    /// `Submit`: crate committed, compiled cleanly, diffed against `engine/main`, and entered Ready to Review.
    Queued {
        patch_id: u64,
        stage: StageId,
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
    /// Sabi compilation failed; nothing was queued. Inline edits remain in the workspace for retry.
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
    /// The build did not finish within `timeout_millis`; re-call `submit_patch` with `build` to continue waiting.
    TimedOut { commit: Ref<Commit>, tree: Ref<Tree>, changed: bool, build: Seq },
}

/// Result of `submit_patch`: always returns `new_tree` (bound back to the workspace slot so `BuildFailed` retries
/// preserve inline edits) alongside `edits_applied`, resolved `crate_dir`, and the [`PatchSubmitted`] outcome.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.build_tools.submit_patch_output")]
pub struct SubmitPatchOutput {
    /// Workspace tree after applying any inline `edits` (bound back to the session's workspace slot).
    pub new_tree: Ref<Tree>,
    /// Number of files modified by inline `edits` in this call.
    pub edits_applied: u32,
    /// Resolved crate directory built by Sabi.
    pub crate_dir: Str,
    /// Compilation, preview audit, or Ready-to-Review queue outcome.
    pub outcome: PatchSubmitted,
}

/// Unified build, offscreen preview audit, and Review Queue submission program (`submit_patch`).
#[derive(Debug, Clone, Copy, Default)]
pub struct SubmitPatchProgram;

impl Program for SubmitPatchProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.submit_patch");
    const DOC: &'static str = "Apply optional inline `edits`, infer `crate_dir` when omitted, commit to `branch`, \
                               compile via Sabi, and by `mode` check compile diagnostics (`CheckOnly`), run an \
                               offscreen layout/contrast audit (`Preview`), or diff against `engine/main` and enqueue \
                               into Ready to Review (`Submit`, default). Never mutates `engine/main`; keeps edits in \
                               the workspace on `BuildFailed` for retry. `edits` is a JSON array (never a \
                               JSON-encoded string) of `path` and `edit`, each `edit` shaped as in `edit_file`: \
                               `Write`, `Replace`, `ReplaceLines`, `Batch`, `Move`, or the bare string `\"Delete\"`. \
                               Examples: \
                               `{\"branch\":\"branch/fix\",\"mode\":\"CheckOnly\",\"edits\":[{\"path\":\"src/lib.rs\",\"edit\":{\"Replace\":{\"old\":\"a\",\"new\":\"b\",\"replace_all\":false}}}]}`; \
                               `{\"branch\":\"branch/fix\",\"edits\":[{\"path\":\"src/new.rs\",\"edit\":{\"Write\":{\"content\":\"...\"}}},{\"path\":\"src/old.rs\",\"edit\":\"Delete\"}]}`.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SubmitPatch;
    type Result = SubmitPatchOutput;

    async fn run(&self, input: &SubmitPatch, env: &mut Env<Self::Mode>) -> Result<SubmitPatchOutput, FaultError> {
        let owned = env.read(input.owned_branch).await?;
        let target_branch = Symbol::parse(input.branch.as_str())
            .map_err(|error| FaultError::new(text!("invalid branch `{}`: {error}", input.branch)))?;
        owned.check_write(target_branch).map_err(FaultError::new)?;

        let (current_tree, edits_applied, crate_dir) =
            apply_edits_and_resolve_crate_dir(input.tree, input.edits.as_deref(), input.crate_dir.as_ref(), owned, env)
                .await?;

        let outcome = run_submit_patch(input, owned, current_tree, &crate_dir, env).await?;
        Ok(SubmitPatchOutput { new_tree: current_tree, edits_applied, crate_dir, outcome })
    }
}

/// Applies optional inline `edits` to `tree` and resolves the target `crate_dir` (explicit, inferred from edits, or
/// inferred from the branch diff against `owned.base` / `engine/main`).
pub(crate) async fn apply_edits_and_resolve_crate_dir(
    tree: Ref<Tree>,
    edits: Option<&[FilePatch]>,
    explicit_crate_dir: Option<&Str>,
    owned: OwnedBranch,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<(Ref<Tree>, u32, Str), FaultError> {
    let pending_edits = edits.unwrap_or(&[]);
    let (current_tree, edits_applied, inferred_crate_dir) = if pending_edits.is_empty() {
        (tree, 0, None)
    } else {
        let apply_req = ApplyTreeEdits { tree, edits: pending_edits.to_vec() };
        let applied: TreeEditsApplied = env.call_typed(&apply_req).await?;
        (applied.new_tree, applied.edits_applied, applied.inferred_crate_dir)
    };

    let explicit_or_inferred =
        explicit_crate_dir.and_then(clean_non_empty).or_else(|| inferred_crate_dir.as_ref().and_then(clean_non_empty));
    let crate_dir = match explicit_or_inferred {
        Some(dir) => dir,
        None => infer_crate_dir_from_diff(env, current_tree, owned).await?,
    };

    Ok((current_tree, edits_applied, crate_dir))
}

/// Infers the enclosing crate directory from the first changed file against `engine/main`.
async fn infer_crate_dir_from_diff(
    env: &mut Env<Sampled<(CallToolRequest,)>>,
    tree: Ref<Tree>,
    owned: OwnedBranch,
) -> Result<Str, FaultError> {
    let branches: BranchSnapshot = env.call_typed(&ListBranches).await?;
    let base_symbol = owned.base;
    let main_tree = branches
        .heads
        .iter()
        .find(|head| head.head == base_symbol)
        .or_else(|| branches.heads.iter().find(|head| head.head == MAIN_SOURCE.symbol()))
        .map(|head| head.tree);
    let diff = diff_trees_in(env, main_tree, tree, None, Some(false), Some(0), None).await?;
    for file in &diff.files {
        if file.kind == EntryKind::Directory {
            continue;
        }
        if let Some(dir) = find_enclosing_crate_dir(env, tree, &file.path).await? {
            return Ok(dir);
        }
    }

    Err(FaultError::new(Str::from_static("could not infer `crate_dir` from edited files: pass `crate_dir` explicitly")))
}

async fn run_submit_patch(
    input: &SubmitPatch,
    owned: OwnedBranch,
    tree: Ref<Tree>,
    crate_dir: &Str,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<PatchSubmitted, FaultError> {
    let mode = input.mode.unwrap_or_default();
    let title =
        input.title.as_ref().and_then(clean_non_empty).unwrap_or_else(|| text!("Update {}", crate_dir_leaf(crate_dir)));
    let summary = input
        .summary
        .as_ref()
        .and_then(clean_non_empty)
        .unwrap_or_else(|| text!("Compiled {} on {} and queued for review.", crate_dir, input.branch));

    let commit_req =
        CommitWorkspace { branch: input.branch.clone(), tree, message: title.clone(), owned_branch: Some(owned) };
    let committed: WorkspaceCommitted = env.call_typed(&commit_req).await?;
    let build = match input.build {
        Some(existing) => existing,
        None => {
            let plan_req = PlanCrateGraph { tree: committed.tree, crate_dir: crate_dir.clone() };
            let graph = env.call_typed(&plan_req).await?;
            let build_req = RequestBuild { tree: committed.tree, graph };
            env.call_typed(&build_req).await?.build
        }
    };
    let wait_req = WaitForBuild { build, timeout_millis: input.timeout_millis };
    let snapshot = env.call_typed(&wait_req).await?;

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

    if mode == SubmitMode::CheckOnly {
        return Ok(PatchSubmitted::Checked {
            commit: committed.commit,
            tree: committed.tree,
            changed: committed.changed,
            build,
            cached_steps,
            ran_steps,
            diagnostics,
        });
    }

    if mode == SubmitMode::Preview {
        let preview_kind = input
            .preview_kind
            .clone()
            .or_else(|| input.pin.as_ref().and_then(|pin| pin.kind.clone()))
            .unwrap_or_else(|| infer_kind_name(crate_dir));
        let open_req = OpenBuildUiSandbox {
            build: build.value(),
            kind: preview_kind.clone(),
            width: input.preview_width,
            height: input.preview_height,
            scale: None,
            name: None,
        };
        let info = env.call_typed(&open_req).await?;
        let inspect_req =
            InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) };
        let inspected = env.call_typed(&inspect_req).await;
        let close_req = CloseUiSandbox { sandbox_id: info.sandbox_id };
        let _ = env.call_typed(&close_req).await;
        let audit = inspected?;

        return Ok(PatchSubmitted::Previewed {
            commit: committed.commit,
            tree: committed.tree,
            changed: committed.changed,
            build,
            cached_steps,
            ran_steps,
            diagnostics,
            preview_kind,
            audit,
        });
    }

    let branches: BranchSnapshot = env.call_typed(&ListBranches).await?;
    let main_tree = branches.heads.iter().find(|head| head.head == MAIN_SOURCE.symbol()).map(|head| head.tree);
    let diff = diff_trees_in(env, main_tree, committed.tree, None, Some(true), Some(3), None).await?;
    let changed_files: Vec<&DiffFile> = diff.files.iter().filter(|file| file.kind != EntryKind::Directory).collect();
    let files_changed = u32::try_from(changed_files.len()).unwrap_or(u32::MAX);
    let added_lines = changed_files.iter().fold(0u32, |total, file| total.saturating_add(file.added_lines));
    let removed_lines = changed_files.iter().fold(0u32, |total, file| total.saturating_add(file.removed_lines));
    let files_touched = format_files_touched(changed_files.len());
    let diff_lines = format_unified_diff(&changed_files);

    let enqueue_req = EnqueuePatch {
        stage: input.stage,
        title,
        summary,
        branch: input.branch.clone(),
        crate_dir: crate_dir.clone(),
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
    };
    let enqueued: PatchEnqueued = env.call_typed(&enqueue_req).await?;

    let submitted = match enqueued {
        PatchEnqueued::Queued { patch_id, stage, files_touched, clean, .. } => PatchSubmitted::Queued {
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
        },
        PatchEnqueued::NeedsAttention { open_defects, open_hotspots, findings_card } => {
            PatchSubmitted::NeedsAttention {
                commit: committed.commit,
                tree: committed.tree,
                changed: committed.changed,
                build,
                open_defects,
                open_hotspots,
                findings_card,
            }
        }
    };

    Ok(submitted)
}

/// Returns a trimmed copy when `value` contains non-whitespace text.
pub(crate) fn clean_non_empty(value: &Str) -> Option<Str> {
    let trimmed = value.as_str().trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(Str::copy_str(trimmed))
    }
}

/// Extracts the trailing crate directory name for default human-readable patch titles.
pub(crate) fn crate_dir_leaf(crate_dir: &Str) -> Str {
    let trimmed = crate_dir.as_str().trim().trim_end_matches('/');
    let leaf = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if leaf.is_empty() {
        Str::from_static("crate")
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

fn infer_kind_name(crate_dir: &Str) -> KindName {
    let leaf: alloc::string::String = crate_dir_leaf(crate_dir)
        .chars()
        .map(|ch| match ch {
            'a'..='z' | '0'..='9' | '_' => ch,
            'A'..='Z' => ch.to_ascii_lowercase(),
            _ => '_',
        })
        .collect();
    let candidate = text!("bloomery.{leaf}");
    KindName::parse(candidate.as_str()).unwrap_or_else(|| KindName::new("bloomery.stage"))
}
