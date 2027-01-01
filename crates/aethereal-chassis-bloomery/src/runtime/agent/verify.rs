//! General receiver-owned [`PatchProposal`] verification mechanics for [`AgentBridge`] (Bloomery ADR-0006 §2.3).
//!
//! Executes strictly pure host mechanics for ANY requesting `#[agent]` actor (`HumanActor`, `.../human/patch-gate`,
//! or a supervising parent agent):
//! 1. Checks `AgentBridge`'s `(tree, crate)` Sabi build index (reusing a cached build in `0`ms, failing fast on a known
//!    `BuildFailed`, waiting for an in-flight build, or triggering `plan_crate_graph` + `request_build` via `Tools`).
//! 2. Runs an asynchronous [`VerifyPatchJob`] over `dyn Vault` computing unified diff hunks (`diff_trees_in_vault`),
//!    commit-ancestry merge cleanliness, and `sabi-cost` / `sabi-attention` evidence evaluation, staging the enriched
//!    [`Patch`] and diff [`Blob`] artifacts into `Vault`.
//! 3. Delivers typed [`PatchVerified`] back to the requesting actor over `AgentBus`, and when the requester is
//!    `HumanActor`, projects [`LoadPatch`] + [`VerifiedPatchRegistration`] through [`StageBus`] so `PatchStage`
//!    (`Apply to main`, `Live Preview`, `Dismiss`, `LoadPatchFileDiff`, `RecordAttentionVerdict`) works seamlessly.

use super::hotswap::{CompletedBuildRecord, FailedBuildRecord, normalize_crate_key};
use super::{AgentBridge, BridgeToolCallContext};
use crate::runtime::queue::artifacts::{
    BuildAnalyseStep, BuildSabiArtifacts, SabiOutputSlot, decode_sabi_blob_text, plan_output_reads,
};
use crate::runtime::queue::sabi::{SabiEvaluation, SabiEvaluator, SabiPatchInput};
use aethereal_actor::{Answered, Fault, Job, Level, Runner, Running, Turn, path};
use aethereal_bloomery_agent::{
    AgentBus, AgentId, DataLinkPatch, DeliverPatchVerified, HeadRef, Patch, PatchId, PatchPreviewWasm, PatchProposal,
    PatchVerificationOutcome, PatchVerified, ProposalBase, ProposalBuildRef, ProposalCrateTarget, ProposalTree,
    is_human_actor_path,
};
use aethereal_bloomery_build::BuildGraph;
use aethereal_bloomery_journal::{Batch, Blob, Found, KindSchema, Ref, Seq, StageId, Vault};
use aethereal_bloomery_programs::{BuildQueued, PlanCrateGraph, PlanMode, RequestBuild};
use aethereal_bloomery_stage::{
    AttentionSummary, CostSummary, LoadPatch, PatchCommitRef, PatchTreeRef, StageBus, VerifiedPatchPin,
    VerifiedPatchRegistration,
};
use aethereal_bloomery_tree::programs::{DiffFile, EntryKind, diff_trees_in_vault, resolve_guest_crate_dir_in_vault};
use aethereal_bloomery_tree::{Commit, Tree, TreePath};
use aethereal_data::{ActorPath, Budget, Kind, KindId, Plain, Str, from_bytes, text, to_bytes, verify_framed};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Tools};
use std::collections::BTreeMap;

/// Maximum unified diff display lines carried on a registered patch.
const MAX_DISPLAY_DIFF_LINES: usize = 600;

/// Maximum commit-parent hops walked when checking merge cleanliness against `target_branch`.
const MAX_ANCESTRY_HOPS: u32 = 64;

/// Decode budget for vault commits and tool outputs during patch verification.
const VERIFY_DECODE_BUDGET_BYTES: usize = 2 << 20;

/// Optional `BuildAnalyseStep` passed into [`VerifyPatchJob`] without `Option<T>`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verify_analyse_ref")]
pub enum VerifyAnalyseStep {
    #[default]
    Absent,
    Recorded {
        result: Ref<Blob>,
        staged: Vec<aethereal_bloomery_build::SabiBlob>,
    },
}

impl VerifyAnalyseStep {
    fn from_step(step: Option<&BuildAnalyseStep>) -> Self {
        match step {
            None => Self::Absent,
            Some(recorded) => Self::Recorded { result: recorded.result, staged: recorded.staged.clone() },
        }
    }
}

/// Asynchronous phase of one in-flight host patch verification owned by [`AgentBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verify_phase")]
pub enum VerifyPhase {
    /// Detecting target crate directory from `Vault` diff when `AutoDetect` arrived with an unbuilt tree.
    DetectingCrate { head_tree: Ref<Tree> },
    /// Listing `Tools` revision before calling `plan_crate_graph` for an unbuilt `(head_tree, crate_dir)`.
    ListingTools { head_tree: Ref<Tree>, crate_dir: Str },
    /// Calling `plan_crate_graph` via `Tools`.
    PlanningBuild { head_tree: Ref<Tree>, crate_dir: Str, revision: u64 },
    /// Calling `request_build` via `Tools`.
    RequestingBuild { head_tree: Ref<Tree>, crate_dir: Str, revision: u64 },
    /// Waiting on `Journal` for `BuildCompleted` or `BuildFailed` matching `build`.
    AwaitingBuild { head_tree: Ref<Tree>, crate_dir: Str, build: Seq },
    /// Running `VerifyPatchJob` over `Vault` (diff, merge cleanliness, Sabi evaluation, artifact staging).
    RunningJob { head_tree: Ref<Tree>, build: Seq, wasm: Ref<Blob>, crate_target: Str },
}

/// Durable host tracking entry for one active `VerifyPatchProposal` request.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.pending_verification")]
pub struct PendingVerification {
    pub verify_id: u64,
    pub requester: ActorPath,
    pub request_id: u64,
    pub sender: ActorPath,
    pub proposal: PatchProposal,
    pub author: AgentId,
    pub stage: StageId,
    pub head_commit: PatchCommitRef,
    pub base_commit: PatchCommitRef,
    pub base_tree: PatchTreeRef,
    pub phase: VerifyPhase,
}

/// Ask context for `Tools::List` while triggering a missing Sabi build for patch verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verify_tools_list_ctx")]
pub struct VerifyToolsListCtx {
    pub verify_id: u64,
}

/// Job context for `DetectCrateDirJob`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.detect_crate_ctx")]
pub struct DetectCrateCtx {
    pub verify_id: u64,
}

/// I/O job inferring the enclosing `crate_dir` from the `Vault` diff of an unbuilt `AutoDetect` proposal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.detect_crate_job")]
pub struct DetectCrateDirJob {
    pub base_tree: PatchTreeRef,
    pub head_tree: Ref<Tree>,
}

/// Outcome of [`DetectCrateDirJob`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.detect_crate_done")]
pub enum DetectCrateDirDone {
    Found(Str),
    Unavailable(Str),
}

impl DetectCrateDirJob {
    /// Diffs `base_tree` against `head_tree` in `vault` and resolves the edited crate(s) to a guest `cdylib` target.
    async fn resolve_in_vault(self, vault: &dyn Vault) -> DetectCrateDirDone {
        let diff =
            match diff_trees_in_vault(vault, self.base_tree.tree(), self.head_tree, None, Some(false), Some(0), None)
                .await
            {
                Ok(diff) => diff,
                Err(error) => {
                    return DetectCrateDirDone::Unavailable(text!("diff failed while detecting crate: {error}"));
                }
            };
        let changed_paths: Vec<TreePath> =
            diff.files.into_iter().filter(|file| file.kind != EntryKind::Directory).map(|file| file.path).collect();
        let resolution = match resolve_guest_crate_dir_in_vault(vault, self.head_tree, &changed_paths).await {
            Ok(resolution) => resolution,
            Err(error) => {
                return DetectCrateDirDone::Unavailable(text!("failed resolving guest crate directory: {error}"));
            }
        };

        match resolution.into_target_dir() {
            Ok(dir) => DetectCrateDirDone::Found(dir),
            Err(error) => DetectCrateDirDone::Unavailable(error.detail().clone()),
        }
    }
}

impl Job for DetectCrateDirJob {
    type Done = DetectCrateDirDone;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<DetectCrateDirDone, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(DetectCrateDirDone::Unavailable(Str::from_static(
                "journal vault unavailable to auto-detect crate directory",
            )));
        };

        let outcome = self.resolve_in_vault(vault).await;

        Ok(outcome)
    }
}

/// Job context for [`VerifyPatchJob`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verify_patch_ctx")]
pub struct VerifyPatchCtx {
    pub verify_id: u64,
}

/// I/O job computing unified diff, commit-ancestry merge cleanliness, Sabi cost/attention evaluation, and staging the
/// enriched [`Patch`] and diff [`Blob`] directly into `Vault`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verify_patch_job")]
pub struct VerifyPatchJob {
    pub patch_id: PatchId,
    pub author: AgentId,
    pub stage: StageId,
    pub proposal: PatchProposal,
    pub head_tree: Ref<Tree>,
    pub head_commit: PatchCommitRef,
    pub base_tree: PatchTreeRef,
    pub base_commit: PatchCommitRef,
    pub build: Seq,
    pub wasm: Ref<Blob>,
    pub crate_target: Str,
    pub analyse_step: VerifyAnalyseStep,
    pub verified_at_millis: u64,
}

/// Verified payload boxed inside [`VerifyPatchJobDone::Verified`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verified_patch_job_output")]
pub struct VerifiedPatchJobOutput {
    pub patch_ref: DataLinkPatch,
    pub patch: Patch,
    pub diff_text: Str,
    pub diff_lines: Vec<Str>,
    pub files_touched: Str,
    pub files_changed: u32,
    pub added_lines: u32,
    pub removed_lines: u32,
    pub merge_clean: bool,
    pub parents: Vec<Ref<Commit>>,
    pub cost: CostSummary,
    pub attention: AttentionSummary,
    pub attention_report_json: Str,
    pub verification_summary: Str,
    pub verified_at_millis: u64,
}

/// Outcome of [`VerifyPatchJob`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verify_patch_job_done")]
pub enum VerifyPatchJobDone {
    Verified(Box<VerifiedPatchJobOutput>),
    NeedsAttention { open_defects: u32, open_hotspots: u32, findings_card: Str, occurred_at_millis: u64 },
    Failed { diagnostic: Str, occurred_at_millis: u64 },
}

impl Job for VerifyPatchJob {
    type Done = VerifyPatchJobDone;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<VerifyPatchJobDone, Fault> {
        let vault = job.service::<dyn Vault>();

        let (diff_lines, diff_text, files_changed, added_lines, removed_lines) = if let Some(vault) = vault {
            match diff_trees_in_vault(
                vault,
                self.base_tree.tree(),
                self.head_tree,
                None,
                Some(true),
                Some(3),
                Some(48 * 1024),
            )
            .await
            {
                Ok(diff_out) => format_diff_output(&diff_out.files),
                Err(_) => (Vec::new(), Str::empty(), 0, 0, 0),
            }
        } else {
            (Vec::new(), Str::empty(), 0, 0, 0)
        };

        let (merge_clean, parents) = match (vault, self.head_commit.commit()) {
            (Some(vault), Some(head_commit)) => {
                check_merge_cleanliness(vault, head_commit, self.base_commit.commit()).await
            }
            _ => (true, Vec::new()),
        };

        let sabi_artifacts = match (vault, &self.analyse_step) {
            (Some(vault), VerifyAnalyseStep::Recorded { result, staged }) => {
                load_sabi_artifacts_from_vault(vault, *result, staged).await
            }
            _ => BuildSabiArtifacts::default(),
        };

        let commit_sha = match self.head_commit.commit() {
            Some(commit) => format!("{}", commit.digest()),
            None => format!("{}", self.head_tree.digest()),
        };
        let evaluator = SabiEvaluator::default();
        let eval_input = SabiPatchInput {
            cost_ledger_text: sabi_artifacts.cost_ledger_text.as_ref(),
            cost_survey_text: sabi_artifacts.cost_survey_text.as_ref(),
            attention_report_json: sabi_artifacts.attention_report_json.as_ref(),
            baseline_attention_json: None,
            discharge_ledger_json: None,
            attention_config_toml: None,
            discharges: &self.proposal.discharges,
        };
        let (cost, attention) = match evaluator.evaluate_patch(&eval_input, self.stage, &commit_sha) {
            SabiEvaluation::Ready { cost, attention, .. } => (cost, attention),
            SabiEvaluation::NeedsAttention { open_defects, open_hotspots, findings_card } => {
                return Ok(VerifyPatchJobDone::NeedsAttention {
                    open_defects,
                    open_hotspots,
                    findings_card,
                    occurred_at_millis: self.verified_at_millis,
                });
            }
        };

        let mut batch = Batch::new();
        let diff_blob_payload = Blob(diff_text.as_str().as_bytes().to_vec());
        let Ok(diff_blob) = batch.stage(&diff_blob_payload) else {
            return Ok(VerifyPatchJobDone::Failed {
                diagnostic: Str::from_static("failed to stage patch diff blob"),
                occurred_at_millis: self.verified_at_millis,
            });
        };

        let mut sabi_evidence = Vec::new();
        if let Some(ledger) = &sabi_artifacts.cost_ledger_text
            && let Ok(blob_ref) = batch.stage(&Blob(ledger.as_str().as_bytes().to_vec()))
        {
            sabi_evidence.push(blob_ref.erase());
        }
        if let Some(report) = &sabi_artifacts.attention_report_json
            && let Ok(blob_ref) = batch.stage(&Blob(report.as_str().as_bytes().to_vec()))
        {
            sabi_evidence.push(blob_ref.erase());
        }

        let summary = if self.proposal.summary.as_str().trim().is_empty() {
            text!("Update {}", self.crate_target)
        } else {
            self.proposal.summary.clone()
        };
        let patch = Patch {
            patch_id: self.patch_id,
            author: self.author,
            source_branch: self.proposal.branch.clone(),
            target_branch: self.proposal.target_branch.clone(),
            summary,
            diff_blob,
            build_ids: vec![self.build],
            review_card: self.proposal.review_card,
            sabi_evidence,
            preview_wasm: PatchPreviewWasm::Blob(self.wasm),
        };
        let patch_ref = batch.stage(&patch).map_or(DataLinkPatch::None, DataLinkPatch::Patch);

        if let Some(vault) = vault {
            let (artifacts, _, schemas) = batch.into_parts();
            let schema_by_id: BTreeMap<KindId, KindSchema> =
                schemas.into_iter().map(|schema| (schema.kind_id, schema)).collect();
            for artifact in artifacts {
                let reference = artifact.reference();
                if let Some(schema) = schema_by_id.get(&reference.kind_id()) {
                    let _ = vault.stage(schema.clone(), artifact.payload().to_vec(), self.verified_at_millis).await;
                }
            }
        }

        let files_touched = if files_changed == 1 {
            Str::from_static("1 file")
        } else {
            text!("{files_changed} files")
        };
        let verification_summary =
            text!("{files_touched} changed (+{added_lines}/-{removed_lines}), build #{} passed", self.build.value());
        let attention_report_json = sabi_artifacts.attention_report_json.unwrap_or_else(Str::empty);

        Ok(VerifyPatchJobDone::Verified(Box::new(VerifiedPatchJobOutput {
            patch_ref,
            patch,
            diff_text,
            diff_lines,
            files_touched,
            files_changed,
            added_lines,
            removed_lines,
            merge_clean,
            parents,
            cost,
            attention,
            attention_report_json,
            verification_summary,
            verified_at_millis: self.verified_at_millis,
        })))
    }
}

fn format_diff_output(files: &[DiffFile]) -> (Vec<Str>, Str, u32, u32, u32) {
    let mut lines = Vec::new();
    let mut full = String::new();
    let mut files_changed: u32 = 0;
    let mut added_lines: u32 = 0;
    let mut removed_lines: u32 = 0;
    let mut hunk_lines_used: usize = 0;

    for file in files {
        if file.kind == EntryKind::Directory {
            continue;
        }
        files_changed = files_changed.saturating_add(1);
        added_lines = added_lines.saturating_add(file.added_lines);
        removed_lines = removed_lines.saturating_add(file.removed_lines);
        let path = file.path.as_str();
        let header = text!("diff --git a/{path} b/{path}");
        full.push_str(header.as_str());
        full.push('\n');
        lines.push(header);
        if file.binary {
            let line = Str::from_static("@@ -0,0 +0,0 @@ binary file changed");
            full.push_str(line.as_str());
            full.push('\n');
            lines.push(line);
            continue;
        }
        if let Some(patch) = &file.patch {
            for line in patch.as_str().lines() {
                full.push_str(line);
                full.push('\n');
                if hunk_lines_used < MAX_DISPLAY_DIFF_LINES {
                    lines.push(Str::copy_str(line));
                    hunk_lines_used = hunk_lines_used.saturating_add(1);
                }
            }
        }
    }
    (lines, Str::from_owned(full), files_changed, added_lines, removed_lines)
}

async fn check_merge_cleanliness(
    vault: &dyn Vault,
    head_commit: Ref<Commit>,
    base_commit: Option<Ref<Commit>>,
) -> (bool, Vec<Ref<Commit>>) {
    let Some(target) = base_commit else {
        return (true, Vec::new());
    };
    if head_commit == target {
        return (true, Vec::new());
    }
    let mut ancestors = Vec::new();
    let mut frontier = vec![head_commit];
    let mut hops_left = MAX_ANCESTRY_HOPS;
    while hops_left > 0 {
        let Some(current) = frontier.pop() else {
            break;
        };
        hops_left = hops_left.saturating_sub(1);
        let Ok(Found::Found(stored)) = vault.read_artifact(current.digest()).await else {
            continue;
        };
        let Ok(payload) = verify_framed(&stored.framed, current.digest(), Commit::KEY, KindId::of::<Commit>()) else {
            continue;
        };
        let Ok(commit) = from_bytes::<Commit>(payload, &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) else {
            continue;
        };
        for parent in commit.parents {
            if parent == target {
                if !ancestors.contains(&parent) {
                    ancestors.push(parent);
                }
                return (true, ancestors);
            }
            if !ancestors.contains(&parent) {
                ancestors.push(parent);
                frontier.push(parent);
            }
        }
    }
    (false, ancestors)
}

async fn load_sabi_artifacts_from_vault(
    vault: &dyn Vault,
    result_blob: Ref<Blob>,
    staged: &[aethereal_bloomery_build::SabiBlob],
) -> BuildSabiArtifacts {
    let mut collected = BuildSabiArtifacts::default();
    let Ok(Found::Found(stored)) = vault.read_artifact(result_blob.digest()).await else {
        return collected;
    };
    let Ok(payload) = verify_framed(&stored.framed, result_blob.digest(), Blob::KEY, KindId::of::<Blob>()) else {
        return collected;
    };
    let reads = plan_output_reads(payload, staged);
    for (slot, digest) in reads {
        let Ok(Found::Found(blob_stored)) = vault.read_artifact(digest).await else {
            continue;
        };
        let Ok(blob_payload) = verify_framed(&blob_stored.framed, digest, Blob::KEY, KindId::of::<Blob>()) else {
            continue;
        };
        let decoded = decode_sabi_blob_text(blob_payload);
        match slot {
            SabiOutputSlot::CostLedger => collected.cost_ledger_text = decoded,
            SabiOutputSlot::CostSurvey => collected.cost_survey_text = decoded,
            SabiOutputSlot::AttentionReport => collected.attention_report_json = decoded,
        }
    }
    collected
}

impl AgentBridge {
    /// Starts host-side verification for a [`PatchProposal`] requested by any live `#[agent]` actor.
    pub(super) fn start_patch_verification(
        &mut self,
        requester: ActorPath,
        request_id: u64,
        sender: ActorPath,
        proposal: PatchProposal,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        let branch_symbol = match proposal.branch.to_symbol() {
            Ok(symbol) => symbol,
            Err(error) => {
                return self.deliver_compile_failed(
                    requester,
                    request_id,
                    sender,
                    proposal.branch.clone(),
                    Str::from_static("unknown"),
                    text!("invalid branch `{}`: {error}", proposal.branch),
                    now_millis,
                    turn,
                );
            }
        };

        let head_commit =
            self.branch_commits.get(&branch_symbol).copied().map_or(PatchCommitRef::Absent, PatchCommitRef::At);
        let head_tree = match proposal.head_tree {
            ProposalTree::Exact(tree) => Some(tree),
            ProposalTree::BranchHead => self.branch_trees.get(&branch_symbol).copied(),
        };
        let Some(head_tree) = head_tree else {
            let crate_hint = proposal.crate_target.as_str().map_or_else(|| Str::from_static("unknown"), Str::copy_str);
            return self.deliver_compile_failed(
                requester,
                request_id,
                sender,
                proposal.branch.clone(),
                crate_hint,
                text!("branch `{}` has no known committed tree to verify", proposal.branch),
                now_millis,
                turn,
            );
        };

        let target_symbol = proposal.target_branch.to_symbol().ok();
        let base_commit = target_symbol
            .and_then(|sym| self.branch_commits.get(&sym).copied())
            .map_or(PatchCommitRef::Absent, PatchCommitRef::At);
        let base_tree = match proposal.base_tree {
            ProposalBase::ExactTree(tree) => PatchTreeRef::At(tree),
            ProposalBase::TargetBranchHead => target_symbol
                .and_then(|sym| self.branch_trees.get(&sym).copied())
                .map_or(PatchTreeRef::Absent, PatchTreeRef::At),
        };

        let author = self.roster.find_by_actor_path(&sender).unwrap_or_else(|| AgentId::new(0));
        let stage = self.project_by_agent.get(&author).copied().unwrap_or(StageId::Void);

        // 1. Check explicit cited build_ref first.
        if let ProposalBuildRef::Completed(seq) = proposal.build_ref {
            if let Some(failed) = self.failed_builds.get(&seq).cloned() {
                return self.deliver_compile_failed(
                    requester,
                    request_id,
                    sender,
                    proposal.branch,
                    failed.failed_crate,
                    failed.detail,
                    now_millis,
                    turn,
                );
            }
            if let Some(completed) = self.completed_by_seq.get(&seq).cloned() {
                if completed.tree == head_tree {
                    return self.launch_verify_patch_job(
                        requester,
                        request_id,
                        sender,
                        proposal,
                        author,
                        stage,
                        head_tree,
                        head_commit,
                        base_commit,
                        base_tree,
                        completed,
                        turn,
                    );
                }
                return self.deliver_compile_failed(
                    requester,
                    request_id,
                    sender,
                    proposal.branch,
                    completed.target,
                    text!(
                        "cited build #{} compiled tree {}, not proposal head tree {}",
                        seq.value(),
                        completed.tree.digest(),
                        head_tree.digest()
                    ),
                    now_millis,
                    turn,
                );
            }
            if let Some(requested) = self.requested_builds.get(&seq).cloned() {
                let verify_id = self.alloc_verify_id();
                self.pending_verifications.insert(
                    verify_id,
                    PendingVerification {
                        verify_id,
                        requester,
                        request_id,
                        sender,
                        proposal,
                        author,
                        stage,
                        head_commit,
                        base_commit,
                        base_tree,
                        phase: VerifyPhase::AwaitingBuild { head_tree, crate_dir: requested.target, build: seq },
                    },
                );
                return Ok(());
            }
        }

        // 2. Check cached passing build for `(head_tree, crate_target)` in `Journal`.
        if let Some(completed) = self.find_completed_for_proposal(head_tree, &proposal.crate_target) {
            return self.launch_verify_patch_job(
                requester,
                request_id,
                sender,
                proposal,
                author,
                stage,
                head_tree,
                head_commit,
                base_commit,
                base_tree,
                completed,
                turn,
            );
        }

        // 3. Check known failed build for `(head_tree, crate_target)`.
        if let Some(failed) = self.find_failed_for_proposal(head_tree, &proposal.crate_target) {
            return self.deliver_compile_failed(
                requester,
                request_id,
                sender,
                proposal.branch,
                failed.failed_crate,
                failed.detail,
                now_millis,
                turn,
            );
        }

        // 4. Check in-flight build for `(head_tree, crate_target)`.
        if let Some((seq, target)) = self.find_inflight_for_proposal(head_tree, &proposal.crate_target) {
            let verify_id = self.alloc_verify_id();
            self.pending_verifications.insert(
                verify_id,
                PendingVerification {
                    verify_id,
                    requester,
                    request_id,
                    sender,
                    proposal,
                    author,
                    stage,
                    head_commit,
                    base_commit,
                    base_tree,
                    phase: VerifyPhase::AwaitingBuild { head_tree, crate_dir: target, build: seq },
                },
            );
            return Ok(());
        }

        // 5. Unbuilt tree: trigger `plan_crate_graph` + `request_build` via `Tools` (auto-detecting `crate_dir` first if needed).
        let verify_id = self.alloc_verify_id();
        match proposal.crate_target.as_str() {
            Some(dir) => {
                let crate_dir = Str::copy_str(dir);
                self.pending_verifications.insert(
                    verify_id,
                    PendingVerification {
                        verify_id,
                        requester,
                        request_id,
                        sender,
                        proposal,
                        author,
                        stage,
                        head_commit,
                        base_commit,
                        base_tree,
                        phase: VerifyPhase::ListingTools { head_tree, crate_dir },
                    },
                );
                turn.to(path::<Tools>(())).ask(&ListTools, &VerifyToolsListCtx { verify_id })?;
                Ok(())
            }
            None => {
                self.pending_verifications.insert(
                    verify_id,
                    PendingVerification {
                        verify_id,
                        requester,
                        request_id,
                        sender,
                        proposal,
                        author,
                        stage,
                        head_commit,
                        base_commit,
                        base_tree,
                        phase: VerifyPhase::DetectingCrate { head_tree },
                    },
                );
                turn.run(&DetectCrateDirJob { base_tree, head_tree }, &DetectCrateCtx { verify_id })?;
                Ok(())
            }
        }
    }

    pub(super) fn on_detect_crate_done(
        &mut self,
        verify_id: u64,
        answered: Answered<DetectCrateDirDone>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let VerifyPhase::DetectingCrate { head_tree } = pending.phase else {
            self.pending_verifications.insert(verify_id, pending);
            return Ok(());
        };
        match answered {
            Answered::Yes(DetectCrateDirDone::Found(crate_dir)) => {
                pending.phase = VerifyPhase::ListingTools { head_tree, crate_dir };
                self.pending_verifications.insert(verify_id, pending);
                turn.to(path::<Tools>(())).ask(&ListTools, &VerifyToolsListCtx { verify_id })?;
                Ok(())
            }
            Answered::Yes(DetectCrateDirDone::Unavailable(diagnostic)) => self.deliver_compile_failed(
                pending.requester,
                pending.request_id,
                pending.sender,
                pending.proposal.branch,
                Str::from_static("auto"),
                diagnostic,
                Self::now_millis(turn),
                turn,
            ),
            Answered::No(_) => self.deliver_compile_failed(
                pending.requester,
                pending.request_id,
                pending.sender,
                pending.proposal.branch,
                Str::from_static("auto"),
                Str::from_static("crate auto-detection job was cancelled"),
                Self::now_millis(turn),
                turn,
            ),
        }
    }

    pub(super) fn on_verify_tools_listed(
        &mut self,
        verify_id: u64,
        answered: Answered<Sheets>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let VerifyPhase::ListingTools { head_tree, crate_dir } = pending.phase else {
            self.pending_verifications.insert(verify_id, pending);
            return Ok(());
        };
        let Answered::Yes(Sheets { revision, tools }) = answered else {
            return self.deliver_compile_failed(
                pending.requester,
                pending.request_id,
                pending.sender,
                pending.proposal.branch,
                crate_dir,
                Str::from_static("build tools are unavailable to verify unbuilt proposal"),
                Self::now_millis(turn),
                turn,
            );
        };
        let has_plan = tools.iter().any(|t| t.name.as_str() == <PlanCrateGraph as ToolSpec>::NAME);
        let has_build = tools.iter().any(|t| t.name.as_str() == <RequestBuild as ToolSpec>::NAME);
        if !has_plan || !has_build {
            return self.deliver_compile_failed(
                pending.requester,
                pending.request_id,
                pending.sender,
                pending.proposal.branch,
                crate_dir,
                Str::from_static("no passing Sabi build found for tree and build tools are not registered"),
                Self::now_millis(turn),
                turn,
            );
        }
        let plan_req = PlanCrateGraph { tree: head_tree, crate_dir: crate_dir.clone(), mode: PlanMode::Guest };
        let Ok(input_bytes) = to_bytes(&plan_req) else {
            return self.deliver_compile_failed(
                pending.requester,
                pending.request_id,
                pending.sender,
                pending.proposal.branch,
                crate_dir,
                Str::from_static("failed to encode plan_crate_graph request"),
                Self::now_millis(turn),
                turn,
            );
        };
        let Ok(input) = turn.put(input_bytes) else {
            return self.deliver_compile_failed(
                pending.requester,
                pending.request_id,
                pending.sender,
                pending.proposal.branch,
                crate_dir,
                Str::from_static("engine had no room to buffer plan_crate_graph input"),
                Self::now_millis(turn),
                turn,
            );
        };
        pending.phase = VerifyPhase::PlanningBuild { head_tree, crate_dir, revision };
        self.pending_verifications.insert(verify_id, pending);
        turn.to(path::<Tools>(())).ask(
            &CallTool {
                revision,
                tool: Str::from_static(<PlanCrateGraph as ToolSpec>::NAME),
                input,
                caller: Caller::Owner,
            },
            &BridgeToolCallContext::VerifyBuild { verify_id },
        )?;
        Ok(())
    }

    pub(super) fn on_verify_build_tool_answered(
        &mut self,
        verify_id: u64,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let now_millis = Self::now_millis(turn);
        match pending.phase {
            VerifyPhase::PlanningBuild { head_tree, crate_dir, revision } => {
                let graph: BuildGraph = match answered {
                    Answered::Yes(Called::Output(bytes)) => {
                        match from_bytes(turn.read(&bytes), &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) {
                            Ok(graph) => graph,
                            Err(error) => {
                                return self.deliver_compile_failed(
                                    pending.requester,
                                    pending.request_id,
                                    pending.sender,
                                    pending.proposal.branch,
                                    crate_dir,
                                    text!("failed to decode crate build graph: {error}"),
                                    now_millis,
                                    turn,
                                );
                            }
                        }
                    }
                    Answered::Yes(Called::Refused(reason)) => {
                        return self.deliver_compile_failed(
                            pending.requester,
                            pending.request_id,
                            pending.sender,
                            pending.proposal.branch,
                            crate_dir,
                            reason,
                            now_millis,
                            turn,
                        );
                    }
                    other => {
                        return self.deliver_compile_failed(
                            pending.requester,
                            pending.request_id,
                            pending.sender,
                            pending.proposal.branch,
                            crate_dir,
                            text!("plan_crate_graph failed: {other:?}"),
                            now_millis,
                            turn,
                        );
                    }
                };
                let req = RequestBuild { tree: head_tree, graph };
                let Ok(input_bytes) = to_bytes(&req) else {
                    return self.deliver_compile_failed(
                        pending.requester,
                        pending.request_id,
                        pending.sender,
                        pending.proposal.branch,
                        crate_dir,
                        Str::from_static("failed to encode request_build input"),
                        now_millis,
                        turn,
                    );
                };
                let Ok(input) = turn.put(input_bytes) else {
                    return self.deliver_compile_failed(
                        pending.requester,
                        pending.request_id,
                        pending.sender,
                        pending.proposal.branch,
                        crate_dir,
                        Str::from_static("engine had no room to buffer request_build input"),
                        now_millis,
                        turn,
                    );
                };
                pending.phase = VerifyPhase::RequestingBuild { head_tree, crate_dir, revision };
                self.pending_verifications.insert(verify_id, pending);
                turn.to(path::<Tools>(())).ask(
                    &CallTool {
                        revision,
                        tool: Str::from_static(<RequestBuild as ToolSpec>::NAME),
                        input,
                        caller: Caller::Owner,
                    },
                    &BridgeToolCallContext::VerifyBuild { verify_id },
                )?;
                Ok(())
            }
            VerifyPhase::RequestingBuild { head_tree, crate_dir, .. } => {
                let queued: BuildQueued = match answered {
                    Answered::Yes(Called::Output(bytes)) => {
                        match from_bytes(turn.read(&bytes), &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) {
                            Ok(queued) => queued,
                            Err(error) => {
                                return self.deliver_compile_failed(
                                    pending.requester,
                                    pending.request_id,
                                    pending.sender,
                                    pending.proposal.branch,
                                    crate_dir,
                                    text!("failed to decode request_build output: {error}"),
                                    now_millis,
                                    turn,
                                );
                            }
                        }
                    }
                    Answered::Yes(Called::Refused(reason)) => {
                        return self.deliver_compile_failed(
                            pending.requester,
                            pending.request_id,
                            pending.sender,
                            pending.proposal.branch,
                            crate_dir,
                            reason,
                            now_millis,
                            turn,
                        );
                    }
                    other => {
                        return self.deliver_compile_failed(
                            pending.requester,
                            pending.request_id,
                            pending.sender,
                            pending.proposal.branch,
                            crate_dir,
                            text!("request_build failed: {other:?}"),
                            now_millis,
                            turn,
                        );
                    }
                };
                let build = queued.build;
                if let Some(completed) = self.completed_by_seq.get(&build).cloned() {
                    return self.launch_verify_patch_job(
                        pending.requester,
                        pending.request_id,
                        pending.sender,
                        pending.proposal,
                        pending.author,
                        pending.stage,
                        head_tree,
                        pending.head_commit,
                        pending.base_commit,
                        pending.base_tree,
                        completed,
                        turn,
                    );
                }
                if let Some(failed) = self.failed_builds.get(&build).cloned() {
                    return self.deliver_compile_failed(
                        pending.requester,
                        pending.request_id,
                        pending.sender,
                        pending.proposal.branch,
                        failed.failed_crate,
                        failed.detail,
                        now_millis,
                        turn,
                    );
                }
                pending.phase = VerifyPhase::AwaitingBuild { head_tree, crate_dir, build };
                self.pending_verifications.insert(verify_id, pending);
                self.start_head_scan(turn)
            }
            other => {
                pending.phase = other;
                self.pending_verifications.insert(verify_id, pending);
                Ok(())
            }
        }
    }

    /// Resumes any pending patch verifications waiting on `BuildCompleted` or `BuildFailed`.
    pub(super) fn resume_pending_verifications_for_builds(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ready_ids: Vec<u64> = self
            .pending_verifications
            .iter()
            .filter_map(|(&id, pending)| match &pending.phase {
                VerifyPhase::AwaitingBuild { build, .. }
                    if self.completed_by_seq.contains_key(build) || self.failed_builds.contains_key(build) =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect();

        for verify_id in ready_ids {
            let Some(pending) = self.pending_verifications.remove(&verify_id) else {
                continue;
            };
            let VerifyPhase::AwaitingBuild { head_tree, build, .. } = pending.phase else {
                self.pending_verifications.insert(verify_id, pending);
                continue;
            };
            if let Some(completed) = self.completed_by_seq.get(&build).cloned() {
                self.launch_verify_patch_job(
                    pending.requester,
                    pending.request_id,
                    pending.sender,
                    pending.proposal,
                    pending.author,
                    pending.stage,
                    head_tree,
                    pending.head_commit,
                    pending.base_commit,
                    pending.base_tree,
                    completed,
                    turn,
                )?;
            } else if let Some(failed) = self.failed_builds.get(&build).cloned() {
                self.deliver_compile_failed(
                    pending.requester,
                    pending.request_id,
                    pending.sender,
                    pending.proposal.branch,
                    failed.failed_crate,
                    failed.detail,
                    Self::now_millis(turn),
                    turn,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn on_verify_patch_job_done(
        &mut self,
        verify_id: u64,
        answered: Answered<VerifyPatchJobDone>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let VerifyPhase::RunningJob { head_tree, build, crate_target, .. } = pending.phase else {
            return Ok(());
        };
        let now_millis = Self::now_millis(turn);

        match answered {
            Answered::Yes(VerifyPatchJobDone::Verified(output)) => {
                let VerifiedPatchJobOutput {
                    patch_ref,
                    patch,
                    diff_text,
                    diff_lines,
                    files_touched,
                    files_changed,
                    added_lines,
                    removed_lines,
                    merge_clean,
                    parents,
                    cost,
                    attention,
                    attention_report_json,
                    verification_summary,
                    verified_at_millis,
                } = *output;
                let open_hotspots = attention.open_hotspots;
                let discharged_count = attention.discharged_count;
                let verified = PatchVerified {
                    request_id: pending.request_id,
                    sender: pending.sender,
                    outcome: PatchVerificationOutcome::Verified {
                        patch_ref,
                        patch: Box::new(patch.clone()),
                        diff_text: diff_text.clone(),
                        verification_summary,
                        open_hotspots,
                        discharged_count,
                        merge_clean,
                        verified_at_millis,
                    },
                };

                if is_human_actor_path(&pending.requester) {
                    let patch_id = patch.patch_id;
                    let load_patch = LoadPatch {
                        patch: patch.clone(),
                        diff_text,
                        cost: Some(cost.clone()),
                        attention: Some(attention.clone()),
                        review_cards: Vec::new(),
                    };
                    self.patches.retain(|existing| existing.patch.patch_id != patch_id);
                    self.patches.push(load_patch);

                    let crate_dir = pending.proposal.crate_target.as_str().map_or(crate_target, Str::copy_str);
                    let registration = VerifiedPatchRegistration {
                        patch_id: patch_id.raw(),
                        stage: pending.stage,
                        title: patch.summary.clone(),
                        summary: pending.proposal.summary,
                        branch: patch.source_branch.clone(),
                        crate_dir,
                        commit: pending.head_commit,
                        parents,
                        base_commit: pending.base_commit,
                        base_tree: pending.base_tree,
                        tree: head_tree,
                        build,
                        pin: VerifiedPatchPin::Absent,
                        files_touched,
                        files_changed,
                        added_lines,
                        removed_lines,
                        diff_lines,
                        merge_clean,
                        cost,
                        attention,
                        attention_report_json,
                    };
                    turn.to(path::<StageBus>(())).send(&registration)?;
                    self.publish_colony_snapshot(turn)?;
                }

                turn.to(path::<AgentBus>(())).send(&DeliverPatchVerified { target: pending.requester, verified })?;
                Ok(())
            }
            Answered::Yes(VerifyPatchJobDone::NeedsAttention {
                open_defects,
                open_hotspots,
                findings_card,
                occurred_at_millis,
            }) => {
                let verified = PatchVerified {
                    request_id: pending.request_id,
                    sender: pending.sender,
                    outcome: PatchVerificationOutcome::NeedsAttention {
                        branch: pending.proposal.branch,
                        open_defects,
                        open_hotspots,
                        findings_card,
                        occurred_at_millis,
                    },
                };
                turn.to(path::<AgentBus>(())).send(&DeliverPatchVerified { target: pending.requester, verified })?;
                Ok(())
            }
            Answered::Yes(VerifyPatchJobDone::Failed { diagnostic, occurred_at_millis }) => self
                .deliver_compile_failed(
                    pending.requester,
                    pending.request_id,
                    pending.sender,
                    pending.proposal.branch,
                    crate_target,
                    diagnostic,
                    occurred_at_millis,
                    turn,
                ),
            Answered::No(_) => {
                turn.log(Level::Warn, format_args!("patch verification job {verify_id} did not answer"));
                self.deliver_compile_failed(
                    pending.requester,
                    pending.request_id,
                    pending.sender,
                    pending.proposal.branch,
                    crate_target,
                    Str::from_static("patch verification job failed unexpectedly"),
                    now_millis,
                    turn,
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "internal helper launching one verified patch job")]
    fn launch_verify_patch_job(
        &mut self,
        requester: ActorPath,
        request_id: u64,
        sender: ActorPath,
        proposal: PatchProposal,
        author: AgentId,
        stage: StageId,
        head_tree: Ref<Tree>,
        head_commit: PatchCommitRef,
        base_commit: PatchCommitRef,
        base_tree: PatchTreeRef,
        completed: CompletedBuildRecord,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let verify_id = self.alloc_verify_id();
        let patch_id = self.alloc_patch_id();
        let analyse_step = VerifyAnalyseStep::from_step(self.analyse_steps.get(&completed.build));
        let job = VerifyPatchJob {
            patch_id,
            author,
            stage,
            proposal: proposal.clone(),
            head_tree,
            head_commit,
            base_tree,
            base_commit,
            build: completed.build,
            wasm: completed.wasm,
            crate_target: completed.target.clone(),
            analyse_step,
            verified_at_millis: Self::now_millis(turn),
        };
        self.pending_verifications.insert(
            verify_id,
            PendingVerification {
                verify_id,
                requester,
                request_id,
                sender,
                proposal,
                author,
                stage,
                head_commit,
                base_commit,
                base_tree,
                phase: VerifyPhase::RunningJob {
                    head_tree,
                    build: completed.build,
                    wasm: completed.wasm,
                    crate_target: completed.target,
                },
            },
        );
        turn.run(&job, &VerifyPatchCtx { verify_id })?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments, reason = "internal helper delivering CompileFailed over AgentBus")]
    fn deliver_compile_failed(
        &self,
        requester: ActorPath,
        request_id: u64,
        sender: ActorPath,
        branch: HeadRef,
        crate_target: Str,
        diagnostic: Str,
        occurred_at_millis: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let verified = PatchVerified {
            request_id,
            sender,
            outcome: PatchVerificationOutcome::CompileFailed { branch, crate_target, diagnostic, occurred_at_millis },
        };
        turn.to(path::<AgentBus>(())).send(&DeliverPatchVerified { target: requester, verified })?;
        Ok(())
    }

    fn alloc_verify_id(&mut self) -> u64 {
        let id = self.next_verify_id;
        self.next_verify_id = id.saturating_add(1);
        id
    }

    fn find_completed_for_proposal(
        &self,
        tree: Ref<Tree>,
        crate_target: &ProposalCrateTarget,
    ) -> Option<CompletedBuildRecord> {
        match crate_target.as_str() {
            Some(dir) => {
                if let Some(found) = self.find_completed_build(tree, dir) {
                    return Some(found);
                }
                let leaf = dir.trim_end_matches('/').rsplit('/').next().unwrap_or(dir);
                self.find_completed_build(tree, leaf)
            }
            None => self.completed_by_tree.values().find(|rec| rec.tree == tree).cloned(),
        }
    }

    fn find_failed_for_proposal(
        &self,
        tree: Ref<Tree>,
        crate_target: &ProposalCrateTarget,
    ) -> Option<FailedBuildRecord> {
        let want_key = crate_target.as_str().map(|dir| {
            let leaf = dir.trim_end_matches('/').rsplit('/').next().unwrap_or(dir);
            normalize_crate_key(leaf)
        });
        for (&seq, req) in self.requested_builds.iter().rev() {
            if req.tree != tree {
                continue;
            }
            let Some(failed) = self.failed_builds.get(&seq) else {
                continue;
            };
            if let Some(want) = &want_key {
                if normalize_crate_key(req.target.as_str()) != *want
                    && normalize_crate_key(failed.target.as_str()) != *want
                {
                    continue;
                }
            }
            return Some(failed.clone());
        }
        None
    }

    fn find_inflight_for_proposal(&self, tree: Ref<Tree>, crate_target: &ProposalCrateTarget) -> Option<(Seq, Str)> {
        let want_key = crate_target.as_str().map(|dir| {
            let leaf = dir.trim_end_matches('/').rsplit('/').next().unwrap_or(dir);
            normalize_crate_key(leaf)
        });
        for (&seq, req) in self.requested_builds.iter().rev() {
            if req.tree != tree || self.completed_by_seq.contains_key(&seq) || self.failed_builds.contains_key(&seq) {
                continue;
            }
            if let Some(want) = &want_key
                && normalize_crate_key(req.target.as_str()) != *want
            {
                continue;
            }
            return Some((seq, req.target.clone()));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{DetectCrateDirDone, DetectCrateDirJob};
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Batch, Blob, Ref, Seq, Vault};
    use aethereal_bloomery_stage::PatchTreeRef;
    use aethereal_bloomery_tree::{Name, Node, Tree};
    use aethereal_data::text;
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    use std::collections::BTreeMap;

    fn block_ready<F: Future>(future: F) -> F::Output {
        let mut context = Context::from_waker(Waker::noop());
        match pin!(future).poll(&mut context) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("Memory vault future unexpectedly yielded Pending"),
        }
    }

    fn stage_dir<const N: usize>(batch: &mut Batch, entries: [(&str, Node); N]) -> Ref<Tree> {
        let map: BTreeMap<Name, Node> =
            entries.into_iter().map(|(label, node)| (Name::parse(label).expect("valid name"), node)).collect();
        batch.stage(&Tree::new(map)).expect("tree stages")
    }

    fn stage_file(batch: &mut Batch, bytes: &[u8]) -> Node {
        Node::File(batch.stage(&Blob(bytes.to_vec())).expect("blob stages"))
    }

    #[test]
    fn detect_crate_dir_job_maps_edited_library_to_downstream_cdylib() {
        // Catches `send_patch` with `AutoDetect` selecting an edited `rlib` instead of its downstream `cdylib` guest.
        let mut batch = Batch::new();

        let root_manifest = stage_file(
            &mut batch,
            b"[workspace]\nmembers = [\"crates/shared-ui\", \"crates/host-only\", \"crates/desk-guest\"]\n",
        );
        let shared_manifest = stage_file(&mut batch, b"[package]\nname = \"shared-ui\"\n");
        let shared_v1_file = stage_file(&mut batch, b"pub fn color() -> u32 { 1 }\n");
        let shared_src_v1 = stage_dir(&mut batch, [("lib.rs", shared_v1_file)]);
        let shared_v2_file = stage_file(&mut batch, b"pub fn color() -> u32 { 2 }\n");
        let shared_src_v2 = stage_dir(&mut batch, [("lib.rs", shared_v2_file)]);
        let shared_dir_v1 =
            stage_dir(&mut batch, [("Cargo.toml", shared_manifest.clone()), ("src", Node::Directory(shared_src_v1))]);
        let shared_dir_v2 =
            stage_dir(&mut batch, [("Cargo.toml", shared_manifest), ("src", Node::Directory(shared_src_v2))]);

        let host_manifest = stage_file(&mut batch, b"[package]\nname = \"host-only\"\n");
        let host_v1_file = stage_file(&mut batch, b"pub fn host() -> u32 { 1 }\n");
        let host_src_v1 = stage_dir(&mut batch, [("lib.rs", host_v1_file)]);
        let host_v2_file = stage_file(&mut batch, b"pub fn host() -> u32 { 2 }\n");
        let host_src_v2 = stage_dir(&mut batch, [("lib.rs", host_v2_file)]);
        let host_dir_v1 =
            stage_dir(&mut batch, [("Cargo.toml", host_manifest.clone()), ("src", Node::Directory(host_src_v1))]);
        let host_dir_v2 = stage_dir(&mut batch, [("Cargo.toml", host_manifest), ("src", Node::Directory(host_src_v2))]);

        let guest_manifest = stage_file(
            &mut batch,
            b"[package]\nname = \"desk-guest\"\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n[dependencies]\nshared-ui = { path = \"../shared-ui\" }\n",
        );
        let guest_file = stage_file(&mut batch, b"pub fn render() {}\n");
        let guest_src = stage_dir(&mut batch, [("lib.rs", guest_file)]);
        let guest_dir = stage_dir(&mut batch, [("Cargo.toml", guest_manifest), ("src", Node::Directory(guest_src))]);

        let crates_v1 = stage_dir(
            &mut batch,
            [
                ("desk-guest", Node::Directory(guest_dir)),
                ("host-only", Node::Directory(host_dir_v1)),
                ("shared-ui", Node::Directory(shared_dir_v1)),
            ],
        );
        let crates_v2_shared = stage_dir(
            &mut batch,
            [
                ("desk-guest", Node::Directory(guest_dir)),
                ("host-only", Node::Directory(host_dir_v1)),
                ("shared-ui", Node::Directory(shared_dir_v2)),
            ],
        );
        let crates_v2_host = stage_dir(
            &mut batch,
            [
                ("desk-guest", Node::Directory(guest_dir)),
                ("host-only", Node::Directory(host_dir_v2)),
                ("shared-ui", Node::Directory(shared_dir_v1)),
            ],
        );

        let base_tree =
            stage_dir(&mut batch, [("Cargo.toml", root_manifest.clone()), ("crates", Node::Directory(crates_v1))]);
        let shared_head = stage_dir(
            &mut batch,
            [("Cargo.toml", root_manifest.clone()), ("crates", Node::Directory(crates_v2_shared))],
        );
        let host_head =
            stage_dir(&mut batch, [("Cargo.toml", root_manifest), ("crates", Node::Directory(crates_v2_host))]);

        let vault = Memory::default();
        let _ = block_ready(vault.open()).expect("vault opens");
        let (artifacts, events, schemas) = batch.into_parts();
        let _ = block_ready(vault.append(Seq::ZERO, 1, events, artifacts, schemas)).expect("seed appends");

        let shared_job = DetectCrateDirJob { base_tree: PatchTreeRef::At(base_tree), head_tree: shared_head };
        let shared_done = block_ready(shared_job.resolve_in_vault(&vault));
        assert_eq!(shared_done, DetectCrateDirDone::Found(text!("crates/desk-guest")));

        let host_job = DetectCrateDirJob { base_tree: PatchTreeRef::At(base_tree), head_tree: host_head };
        let host_done = block_ready(host_job.resolve_in_vault(&vault));
        match host_done {
            DetectCrateDirDone::Unavailable(detail) => {
                assert!(detail.contains("crates/host-only"), "expected edited crate in detail: {detail}");
                assert!(detail.contains("run_tests"), "expected run_tests hint in detail: {detail}");
            }
            other @ DetectCrateDirDone::Found(_) => panic!("expected Unavailable for host-only library, got {other:?}"),
        }
    }
}
