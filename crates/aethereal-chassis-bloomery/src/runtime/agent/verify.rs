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

use super::hotswap::{CompletedBuildRecord, FailedBuildRecord, TreeCrateKey, normalize_crate_key};
use super::{AgentBridge, BridgeToolCallContext};
use crate::runtime::agent::patch_diff::ShownDiff;
use crate::runtime::queue::artifacts::{
    BuildAnalyseStep, BuildSabiArtifacts, SabiOutputSlot, decode_sabi_blob_text, plan_output_reads,
};
use crate::runtime::queue::sabi::{SabiEvaluation, SabiEvaluator, SabiPatchInput};
use aethereal_actor::{Answered, Fault, Job, Level, Runner, Running, Turn, path};
use aethereal_bloomery_agent::{
    AgentBus, AgentId, DataLinkPatch, DeliverPatchVerified, HeadRef, Patch, PatchId, PatchPreviewWasm, PatchProposal,
    PatchTestSummary, PatchVerificationOutcome, PatchVerified, ProposalBase, ProposalBuildRef, ProposalCrateTarget,
    ProposalTree, is_human_actor_path,
};
use aethereal_bloomery_build::BuildGraph;
use aethereal_bloomery_journal::{Batch, Blob, Found, Ref, Seq, StageId, Vault, stage_batch};
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_programs::{BuildQueued, PlanCrateGraph, PlanMode, RequestBuild};
use aethereal_bloomery_stage::{
    AttentionSummary, CostSummary, LoadPatch, PatchCommitRef, PatchTreeRef, StageBus, VerifiedPatchPin,
    VerifiedPatchRegistration,
};
use aethereal_bloomery_test::{IgnorePolicy, ListTests, RunTests, TestCaseOutcome, TestList, TestReport};
use aethereal_bloomery_tree::programs::{
    EntryKind, diff_trees_in_vault, dir_has_package_manifest_in_vault, find_edited_crate_dirs_in_vault,
    resolve_guest_crate_dir_in_vault,
};
use aethereal_bloomery_tree::{Commit, Tree, TreePath};
use aethereal_data::{ActorPath, Budget, Kind, KindId, Plain, Str, from_bytes, text, to_bytes, verify_framed};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Tools};

/// Maximum commit-parent hops walked when checking merge cleanliness against `target_branch`.
const MAX_ANCESTRY_HOPS: u32 = 64;

/// Decode budget for vault commits and tool outputs during patch verification.
const VERIFY_DECODE_BUDGET_BYTES: usize = 2 << 20;

/// Maximum UTF-8 bytes included in bounced test or test-build failure diagnostics.
const MAX_TEST_DIAGNOSTIC_BYTES: usize = 4096;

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

/// State carried across sequential WASM unit-test verification of one or more edited crates.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test_verification_state")]
pub struct TestVerificationState {
    pub guest_build: CompletedBuildRecord,
    pub revision: u64,
    pub current_crate_dir: Str,
    pub remaining_crate_dirs: Vec<Str>,
    pub passed: u32,
    pub ignored: u32,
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
    /// Listing `Tools` after the guest build passed to verify WASM unit-test tools are registered.
    ListingTestTools { guest_build: CompletedBuildRecord },
    /// Detecting edited workspace package crate(s) from `Vault` diff for WASM unit-test execution.
    DetectingTestCrates { guest_build: CompletedBuildRecord, revision: u64 },
    /// Calling `plan_crate_graph(PlanMode::UnitTests)` for the current edited crate.
    PlanningTestBuild { state: TestVerificationState },
    /// Calling `request_build` for the current edited crate's unit-test `.wasm`.
    RequestingTestBuild { state: TestVerificationState },
    /// Waiting on `Journal` for `BuildCompleted` or `BuildFailed` matching the unit-test `build`.
    AwaitingTestBuild { state: TestVerificationState, build: Seq },
    /// Calling `list_tests` on the compiled unit-test `.wasm`.
    ListingWasmTests { state: TestVerificationState, wasm: Ref<Blob> },
    /// Calling `run_test_batch` on the discovered non-bench unit tests.
    RunningWasmTests { state: TestVerificationState, skipped_ignored: u32 },
    /// Running `VerifyPatchJob` over `Vault` (diff, merge cleanliness, Sabi evaluation, artifact staging).
    RunningJob { head_tree: Ref<Tree>, build: Seq, wasm: Ref<Blob>, crate_target: Str, test_summary: PatchTestSummary },
}

/// Durable metadata for one active `VerifyPatchProposal` request, separated from its mutable [`VerifyPhase`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.verify_request_meta")]
pub struct VerifyRequestMeta {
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
}

/// Durable host tracking entry for one active `VerifyPatchProposal` request.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.pending_verification")]
pub struct PendingVerification {
    pub meta: VerifyRequestMeta,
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

/// Job context for [`DetectTestCratesJob`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.detect_test_crates_ctx")]
pub struct DetectTestCratesCtx {
    pub verify_id: u64,
}

/// I/O job finding every edited workspace package crate directory from `(base_tree, head_tree)` in `Vault`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.detect_test_crates_job")]
pub struct DetectTestCratesJob {
    pub base_tree: PatchTreeRef,
    pub head_tree: Ref<Tree>,
    pub fallback_crate_target: ProposalCrateTarget,
}

/// Outcome of [`DetectTestCratesJob`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.detect_test_crates_done")]
pub enum DetectTestCratesDone {
    Crates(Vec<Str>),
    Skipped(Str),
}

impl DetectTestCratesJob {
    /// Diffs `base_tree` against `head_tree` in `vault` and returns every edited package crate directory, falling back
    /// to `fallback_crate_target` when it names a real package directory in `head_tree`.
    async fn resolve_in_vault(self, vault: &dyn Vault) -> DetectTestCratesDone {
        let mut edited_crates = Vec::new();
        if let Some(base) = self.base_tree.tree()
            && base != self.head_tree
        {
            match diff_trees_in_vault(vault, Some(base), self.head_tree, None, Some(false), Some(0), None).await {
                Ok(diff) => {
                    let changed_paths: Vec<TreePath> = diff
                        .files
                        .into_iter()
                        .filter(|file| file.kind != EntryKind::Directory)
                        .map(|file| file.path)
                        .collect();
                    if let Ok(found) = find_edited_crate_dirs_in_vault(vault, self.head_tree, &changed_paths).await {
                        edited_crates = found;
                    }
                }
                Err(error) => {
                    return DetectTestCratesDone::Skipped(text!("diff failed while detecting test crates: {error}"));
                }
            }
        }

        if edited_crates.is_empty()
            && let Some(dir) = self.fallback_crate_target.as_str()
            && dir_has_package_manifest_in_vault(vault, self.head_tree, dir).await.unwrap_or(false)
        {
            edited_crates.push(Str::copy_str(dir.trim_matches('/')));
        }

        DetectTestCratesDone::Crates(edited_crates)
    }
}

impl Job for DetectTestCratesJob {
    type Done = DetectTestCratesDone;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<DetectTestCratesDone, Fault> {
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(DetectTestCratesDone::Skipped(Str::from_static(
                "journal vault unavailable to detect edited test crates",
            )));
        };

        Ok(self.resolve_in_vault(vault).await)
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
    pub test_summary: PatchTestSummary,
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
    pub test_summary: PatchTestSummary,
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
        let Some(vault) = job.service::<dyn Vault>() else {
            return Ok(self.failed(text!("the journal's vault is unavailable to verify the patch")));
        };
        let verified = self.verify(vault).await;

        Ok(verified.unwrap_or_else(|diagnostic| self.failed(diagnostic)))
    }
}

impl VerifyPatchJob {
    /// That the patch is not verified, as `diagnostic` tells its sender.
    const fn failed(&self, diagnostic: Str) -> VerifyPatchJobDone {
        VerifyPatchJobDone::Failed { diagnostic, occurred_at_millis: self.verified_at_millis }
    }

    /// What the patch comes to over `vault`, or why it could not be verified: a patch is told as verified only with the
    /// diff its reviewer reads, and once the vault keeps all it cites.
    async fn verify(&self, vault: &dyn Vault) -> Result<VerifyPatchJobDone, Str> {
        let diff = diff_trees_in_vault(
            vault,
            self.base_tree.tree(),
            self.head_tree,
            None,
            Some(true),
            Some(3),
            Some(48 * 1024),
        )
        .await
        .map_err(|error| text!("the patch's diff could not be made: {error}"))?;
        let shown = ShownDiff::of(&diff.files);

        let (merge_clean, parents) = match self.head_commit.commit() {
            Some(head_commit) => check_merge_cleanliness(vault, head_commit, self.base_commit.commit()).await,
            None => (true, Vec::new()),
        };

        let sabi_artifacts = match &self.analyse_step {
            VerifyAnalyseStep::Recorded { result, staged } => {
                load_sabi_artifacts_from_vault(vault, *result, staged).await
            }
            VerifyAnalyseStep::Absent => BuildSabiArtifacts::default(),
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
        let unwritten = |error| text!("the patch's artifacts do not encode: {error}");
        let diff_blob = batch.stage(&Blob(shown.text.as_str().as_bytes().to_vec())).map_err(unwritten)?;
        let mut sabi_evidence = Vec::new();
        for evidence in [&sabi_artifacts.cost_ledger_text, &sabi_artifacts.attention_report_json].into_iter().flatten()
        {
            let staged = batch.stage(&Blob(evidence.as_str().as_bytes().to_vec())).map_err(unwritten)?;
            sabi_evidence.push(staged.erase());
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
        let patch_ref = DataLinkPatch::Patch(batch.stage(&patch).map_err(unwritten)?);
        stage_batch(vault, batch, self.verified_at_millis)
            .await
            .map_err(|error| text!("the patch was not kept: {error}"))?;

        let test_clause = format_test_summary_clause(&self.test_summary);
        let verification_summary = text!("{}, build #{} passed{test_clause}", shown.summary(), self.build.value());
        let attention_report_json = sabi_artifacts.attention_report_json.unwrap_or_else(Str::empty);

        Ok(VerifyPatchJobDone::Verified(Box::new(VerifiedPatchJobOutput {
            patch_ref,
            patch,
            files_touched: shown.files_touched(),
            files_changed: shown.files,
            added_lines: shown.added_lines,
            removed_lines: shown.removed_lines,
            diff_text: shown.text,
            diff_lines: shown.lines,
            merge_clean,
            parents,
            cost,
            attention,
            attention_report_json,
            verification_summary,
            test_summary: self.test_summary.clone(),
            verified_at_millis: self.verified_at_millis,
        })))
    }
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
    let Ok(framed_result) = unpack::<Blob>(payload) else {
        return collected;
    };
    let reads = plan_output_reads(&framed_result, staged);
    for (slot, digest) in reads {
        let Ok(Found::Found(blob_stored)) = vault.read_artifact(digest).await else {
            continue;
        };
        let Ok(blob_payload) = verify_framed(&blob_stored.framed, digest, Blob::KEY, KindId::of::<Blob>()) else {
            continue;
        };
        let Ok(framed) = unpack::<Blob>(blob_payload) else {
            continue;
        };
        let decoded = decode_sabi_blob_text(&framed);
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
                    return self.begin_test_verification(
                        requester,
                        request_id,
                        sender,
                        proposal,
                        author,
                        stage,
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
                        meta: VerifyRequestMeta {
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
                        },
                        phase: VerifyPhase::AwaitingBuild { head_tree, crate_dir: requested.target, build: seq },
                    },
                );
                return Ok(());
            }
        }

        // 2. Check cached passing build for `(head_tree, crate_target)` in `Journal`.
        if let Some(completed) = self.find_completed_for_proposal(head_tree, &proposal.crate_target) {
            return self.begin_test_verification(
                requester,
                request_id,
                sender,
                proposal,
                author,
                stage,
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
                    meta: VerifyRequestMeta {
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
                    },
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
                        meta: VerifyRequestMeta {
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
                        },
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
                        meta: VerifyRequestMeta {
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
                        },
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
        let Some(PendingVerification { meta, phase }) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let VerifyPhase::DetectingCrate { head_tree } = phase else {
            self.pending_verifications.insert(verify_id, PendingVerification { meta, phase });
            return Ok(());
        };
        match answered {
            Answered::Yes(DetectCrateDirDone::Found(crate_dir)) => {
                self.pending_verifications.insert(
                    verify_id,
                    PendingVerification { meta, phase: VerifyPhase::ListingTools { head_tree, crate_dir } },
                );
                turn.to(path::<Tools>(())).ask(&ListTools, &VerifyToolsListCtx { verify_id })?;
                Ok(())
            }
            Answered::Yes(DetectCrateDirDone::Unavailable(diagnostic)) => self.deliver_compile_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                Str::from_static("auto"),
                diagnostic,
                Self::now_millis(turn),
                turn,
            ),
            Answered::No(_) => self.deliver_compile_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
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
        let Some(PendingVerification { meta, phase }) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let (head_tree, crate_dir) = match phase {
            VerifyPhase::ListingTools { head_tree, crate_dir } => (head_tree, crate_dir),
            VerifyPhase::ListingTestTools { guest_build } => {
                return self.on_verify_test_tools_listed(verify_id, meta, guest_build, answered, turn);
            }
            other => {
                self.pending_verifications.insert(verify_id, PendingVerification { meta, phase: other });
                return Ok(());
            }
        };
        let Answered::Yes(Sheets { revision, tools }) = answered else {
            return self.deliver_compile_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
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
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                crate_dir,
                Str::from_static("no passing Sabi build found for tree and build tools are not registered"),
                Self::now_millis(turn),
                turn,
            );
        }
        let plan_req = PlanCrateGraph { tree: head_tree, crate_dir: crate_dir.clone(), mode: PlanMode::Guest };
        let Ok(input_bytes) = to_bytes(&plan_req) else {
            return self.deliver_compile_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                crate_dir,
                Str::from_static("failed to encode plan_crate_graph request"),
                Self::now_millis(turn),
                turn,
            );
        };
        let Ok(input) = turn.put(input_bytes) else {
            return self.deliver_compile_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                crate_dir,
                Str::from_static("engine had no room to buffer plan_crate_graph input"),
                Self::now_millis(turn),
                turn,
            );
        };
        self.pending_verifications.insert(
            verify_id,
            PendingVerification { meta, phase: VerifyPhase::PlanningBuild { head_tree, crate_dir, revision } },
        );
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
        let Some(PendingVerification { meta, phase }) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let now_millis = Self::now_millis(turn);
        match phase {
            VerifyPhase::PlanningBuild { head_tree, crate_dir, revision } => {
                let graph: BuildGraph = match answered {
                    Answered::Yes(Called::Output(bytes)) => {
                        match from_bytes(turn.read(&bytes), &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) {
                            Ok(graph) => graph,
                            Err(error) => {
                                return self.deliver_compile_failed(
                                    meta.requester,
                                    meta.request_id,
                                    meta.sender,
                                    meta.proposal.branch,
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
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            crate_dir,
                            reason,
                            now_millis,
                            turn,
                        );
                    }
                    other => {
                        return self.deliver_compile_failed(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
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
                        meta.requester,
                        meta.request_id,
                        meta.sender,
                        meta.proposal.branch,
                        crate_dir,
                        Str::from_static("failed to encode request_build input"),
                        now_millis,
                        turn,
                    );
                };
                let Ok(input) = turn.put(input_bytes) else {
                    return self.deliver_compile_failed(
                        meta.requester,
                        meta.request_id,
                        meta.sender,
                        meta.proposal.branch,
                        crate_dir,
                        Str::from_static("engine had no room to buffer request_build input"),
                        now_millis,
                        turn,
                    );
                };
                self.pending_verifications.insert(
                    verify_id,
                    PendingVerification {
                        meta,
                        phase: VerifyPhase::RequestingBuild { head_tree, crate_dir, revision },
                    },
                );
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
                                    meta.requester,
                                    meta.request_id,
                                    meta.sender,
                                    meta.proposal.branch,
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
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            crate_dir,
                            reason,
                            now_millis,
                            turn,
                        );
                    }
                    other => {
                        return self.deliver_compile_failed(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            crate_dir,
                            text!("request_build failed: {other:?}"),
                            now_millis,
                            turn,
                        );
                    }
                };
                let build = queued.build;
                if let Some(completed) = self.completed_by_seq.get(&build).cloned() {
                    return self.begin_test_verification(
                        meta.requester,
                        meta.request_id,
                        meta.sender,
                        meta.proposal,
                        meta.author,
                        meta.stage,
                        meta.head_commit,
                        meta.base_commit,
                        meta.base_tree,
                        completed,
                        turn,
                    );
                }
                if let Some(failed) = self.failed_builds.get(&build).cloned() {
                    return self.deliver_compile_failed(
                        meta.requester,
                        meta.request_id,
                        meta.sender,
                        meta.proposal.branch,
                        failed.failed_crate,
                        failed.detail,
                        now_millis,
                        turn,
                    );
                }
                self.pending_verifications.insert(
                    verify_id,
                    PendingVerification { meta, phase: VerifyPhase::AwaitingBuild { head_tree, crate_dir, build } },
                );
                self.start_head_scan(turn)
            }
            VerifyPhase::PlanningTestBuild { state } => {
                self.on_test_plan_answered(verify_id, meta, state, answered, turn)
            }
            VerifyPhase::RequestingTestBuild { state } => {
                self.on_test_request_answered(verify_id, meta, state, answered, turn)
            }
            VerifyPhase::ListingWasmTests { state, wasm } => {
                self.on_list_wasm_tests_answered(verify_id, meta, state, wasm, answered, turn)
            }
            VerifyPhase::RunningWasmTests { state, skipped_ignored } => {
                self.on_run_wasm_tests_answered(verify_id, meta, state, skipped_ignored, answered, turn)
            }
            other => {
                self.pending_verifications.insert(verify_id, PendingVerification { meta, phase: other });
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
                VerifyPhase::AwaitingBuild { build, .. } | VerifyPhase::AwaitingTestBuild { build, .. }
                    if self.completed_by_seq.contains_key(build) || self.failed_builds.contains_key(build) =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect();

        for verify_id in ready_ids {
            let Some(PendingVerification { meta, phase }) = self.pending_verifications.remove(&verify_id) else {
                continue;
            };
            match phase {
                VerifyPhase::AwaitingBuild { build, .. } => {
                    if let Some(completed) = self.completed_by_seq.get(&build).cloned() {
                        self.begin_test_verification(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal,
                            meta.author,
                            meta.stage,
                            meta.head_commit,
                            meta.base_commit,
                            meta.base_tree,
                            completed,
                            turn,
                        )?;
                    } else if let Some(failed) = self.failed_builds.get(&build).cloned() {
                        self.deliver_compile_failed(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            failed.failed_crate,
                            failed.detail,
                            Self::now_millis(turn),
                            turn,
                        )?;
                    }
                }
                VerifyPhase::AwaitingTestBuild { state, build } => {
                    if let Some(completed) = self.completed_by_seq.get(&build).cloned() {
                        let key = TreeCrateKey::new(state.guest_build.tree, completed.target.as_str());
                        self.completed_test_by_tree.insert(key, completed.clone());
                        self.start_list_wasm_tests(verify_id, meta, state, completed.wasm, turn)?;
                    } else if let Some(failed) = self.failed_builds.get(&build).cloned() {
                        self.handle_test_build_failed(meta, state, failed, turn)?;
                    }
                }
                other => {
                    self.pending_verifications.insert(verify_id, PendingVerification { meta, phase: other });
                }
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
        let Some(PendingVerification { meta, phase }) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let VerifyPhase::RunningJob { head_tree, build, crate_target, .. } = phase else {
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
                    test_summary,
                    verified_at_millis,
                } = *output;
                let open_hotspots = attention.open_hotspots;
                let discharged_count = attention.discharged_count;
                let verified = PatchVerified {
                    request_id: meta.request_id,
                    sender: meta.sender,
                    outcome: PatchVerificationOutcome::Verified {
                        patch_ref,
                        patch: Box::new(patch.clone()),
                        diff_text: diff_text.clone(),
                        verification_summary,
                        open_hotspots,
                        discharged_count,
                        merge_clean,
                        test_summary,
                        verified_at_millis,
                    },
                };

                if is_human_actor_path(&meta.requester) {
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

                    let crate_dir = meta.proposal.crate_target.as_str().map_or(crate_target, Str::copy_str);
                    let registration = VerifiedPatchRegistration {
                        patch_id: patch_id.raw(),
                        stage: meta.stage,
                        title: patch.summary.clone(),
                        summary: meta.proposal.summary,
                        branch: patch.source_branch.clone(),
                        crate_dir,
                        commit: meta.head_commit,
                        parents,
                        base_commit: meta.base_commit,
                        base_tree: meta.base_tree,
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

                turn.to(path::<AgentBus>(())).send(&DeliverPatchVerified { target: meta.requester, verified })?;
                Ok(())
            }
            Answered::Yes(VerifyPatchJobDone::NeedsAttention {
                open_defects,
                open_hotspots,
                findings_card,
                occurred_at_millis,
            }) => {
                let verified = PatchVerified {
                    request_id: meta.request_id,
                    sender: meta.sender,
                    outcome: PatchVerificationOutcome::NeedsAttention {
                        branch: meta.proposal.branch,
                        open_defects,
                        open_hotspots,
                        findings_card,
                        occurred_at_millis,
                    },
                };
                turn.to(path::<AgentBus>(())).send(&DeliverPatchVerified { target: meta.requester, verified })?;
                Ok(())
            }
            Answered::Yes(VerifyPatchJobDone::Failed { diagnostic, occurred_at_millis }) => self
                .deliver_compile_failed(
                    meta.requester,
                    meta.request_id,
                    meta.sender,
                    meta.proposal.branch,
                    crate_target,
                    diagnostic,
                    occurred_at_millis,
                    turn,
                ),
            Answered::No(_) => {
                turn.log(Level::Warn, format_args!("patch verification job {verify_id} did not answer"));
                self.deliver_compile_failed(
                    meta.requester,
                    meta.request_id,
                    meta.sender,
                    meta.proposal.branch,
                    crate_target,
                    Str::from_static("patch verification job failed unexpectedly"),
                    now_millis,
                    turn,
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "internal helper entering WASM unit-test verification after build")]
    fn begin_test_verification(
        &mut self,
        requester: ActorPath,
        request_id: u64,
        sender: ActorPath,
        proposal: PatchProposal,
        author: AgentId,
        stage: StageId,
        head_commit: PatchCommitRef,
        base_commit: PatchCommitRef,
        base_tree: PatchTreeRef,
        completed: CompletedBuildRecord,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let verify_id = self.alloc_verify_id();
        self.pending_verifications.insert(
            verify_id,
            PendingVerification {
                meta: VerifyRequestMeta {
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
                },
                phase: VerifyPhase::ListingTestTools { guest_build: completed },
            },
        );
        turn.to(path::<Tools>(())).ask(&ListTools, &VerifyToolsListCtx { verify_id })?;
        Ok(())
    }

    fn on_verify_test_tools_listed(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        guest_build: CompletedBuildRecord,
        answered: Answered<Sheets>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Sheets { revision, tools }) = answered else {
            return self.launch_verify_patch_job(
                meta,
                guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("test tools unavailable") },
                turn,
            );
        };

        let has_plan = tools.iter().any(|t| t.name.as_str() == <PlanCrateGraph as ToolSpec>::NAME);
        let has_build = tools.iter().any(|t| t.name.as_str() == <RequestBuild as ToolSpec>::NAME);
        let has_list = tools.iter().any(|t| t.name.as_str() == <ListTests as ToolSpec>::NAME);
        let has_run = tools.iter().any(|t| t.name.as_str() == <RunTests as ToolSpec>::NAME);
        if !has_plan || !has_build || !has_list || !has_run {
            return self.launch_verify_patch_job(
                meta,
                guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("test runner or build tools are not registered") },
                turn,
            );
        }

        let job = DetectTestCratesJob {
            base_tree: meta.base_tree,
            head_tree: guest_build.tree,
            fallback_crate_target: meta.proposal.crate_target.clone(),
        };
        self.pending_verifications.insert(
            verify_id,
            PendingVerification { meta, phase: VerifyPhase::DetectingTestCrates { guest_build, revision } },
        );
        turn.run(&job, &DetectTestCratesCtx { verify_id })?;
        Ok(())
    }

    pub(super) fn on_detect_test_crates_done(
        &mut self,
        verify_id: u64,
        answered: Answered<DetectTestCratesDone>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingVerification { meta, phase }) = self.pending_verifications.remove(&verify_id) else {
            return Ok(());
        };
        let VerifyPhase::DetectingTestCrates { guest_build, revision } = phase else {
            self.pending_verifications.insert(verify_id, PendingVerification { meta, phase });
            return Ok(());
        };

        match answered {
            Answered::Yes(DetectTestCratesDone::Crates(mut dirs)) => {
                if dirs.is_empty() {
                    return self.launch_verify_patch_job(meta, guest_build, PatchTestSummary::NoTests, turn);
                }
                let current_crate_dir = dirs.remove(0);
                let state = TestVerificationState {
                    guest_build,
                    revision,
                    current_crate_dir,
                    remaining_crate_dirs: dirs,
                    passed: 0,
                    ignored: 0,
                };
                self.start_next_crate_test_plan(verify_id, meta, state, turn)
            }
            Answered::Yes(DetectTestCratesDone::Skipped(reason)) => {
                self.launch_verify_patch_job(meta, guest_build, PatchTestSummary::Skipped { reason }, turn)
            }
            Answered::No(_) => self.launch_verify_patch_job(
                meta,
                guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("edited crate detection job was cancelled") },
                turn,
            ),
        }
    }

    fn start_next_crate_test_plan(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        state: TestVerificationState,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let plan_req = PlanCrateGraph {
            tree: state.guest_build.tree,
            crate_dir: state.current_crate_dir.clone(),
            mode: PlanMode::UnitTests,
        };
        let revision = state.revision;
        let Ok(input_bytes) = to_bytes(&plan_req) else {
            return self.launch_verify_patch_job(
                meta,
                state.guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("failed to encode unit-test plan request") },
                turn,
            );
        };
        let Ok(input) = turn.put(input_bytes) else {
            return self.launch_verify_patch_job(
                meta,
                state.guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("engine buffer full for unit-test plan") },
                turn,
            );
        };
        self.pending_verifications
            .insert(verify_id, PendingVerification { meta, phase: VerifyPhase::PlanningTestBuild { state } });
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

    fn on_test_plan_answered(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        state: TestVerificationState,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        let graph: BuildGraph = match answered {
            Answered::Yes(Called::Output(bytes)) => {
                match from_bytes(turn.read(&bytes), &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) {
                    Ok(graph) => graph,
                    Err(error) => {
                        return self.deliver_tests_failed(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            state.current_crate_dir,
                            state.passed,
                            0,
                            text!("failed to decode unit-test build graph: {error}"),
                            now_millis,
                            turn,
                        );
                    }
                }
            }
            Answered::Yes(Called::Refused(reason)) => {
                if is_unseeded_build_env_error(reason.as_str()) {
                    return self.launch_verify_patch_job(
                        meta,
                        state.guest_build,
                        PatchTestSummary::Skipped { reason },
                        turn,
                    );
                }
                return self.deliver_tests_failed(
                    meta.requester,
                    meta.request_id,
                    meta.sender,
                    meta.proposal.branch,
                    state.current_crate_dir,
                    state.passed,
                    0,
                    reason,
                    now_millis,
                    turn,
                );
            }
            other => {
                return self.launch_verify_patch_job(
                    meta,
                    state.guest_build,
                    PatchTestSummary::Skipped { reason: text!("unit-test plan tool unavailable: {other:?}") },
                    turn,
                );
            }
        };

        let cache_key = TreeCrateKey::new(state.guest_build.tree, graph.target.as_str());
        if let Some(cached) = self.completed_test_by_tree.get(&cache_key).cloned() {
            return self.start_list_wasm_tests(verify_id, meta, state, cached.wasm, turn);
        }
        if let Some(inflight_seq) = self.find_inflight_test_build(state.guest_build.tree, graph.target.as_str()) {
            self.pending_verifications.insert(
                verify_id,
                PendingVerification { meta, phase: VerifyPhase::AwaitingTestBuild { state, build: inflight_seq } },
            );
            return self.start_head_scan(turn);
        }

        let revision = state.revision;
        let req = RequestBuild { tree: state.guest_build.tree, graph };
        let Ok(input_bytes) = to_bytes(&req) else {
            return self.deliver_tests_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                state.current_crate_dir,
                state.passed,
                0,
                Str::from_static("failed to encode unit-test request_build input"),
                now_millis,
                turn,
            );
        };
        let Ok(input) = turn.put(input_bytes) else {
            return self.deliver_tests_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                state.current_crate_dir,
                state.passed,
                0,
                Str::from_static("engine had no room to buffer unit-test request_build input"),
                now_millis,
                turn,
            );
        };
        self.pending_verifications
            .insert(verify_id, PendingVerification { meta, phase: VerifyPhase::RequestingTestBuild { state } });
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

    fn on_test_request_answered(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        state: TestVerificationState,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        let queued: BuildQueued = match answered {
            Answered::Yes(Called::Output(bytes)) => {
                match from_bytes(turn.read(&bytes), &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) {
                    Ok(queued) => queued,
                    Err(error) => {
                        return self.deliver_tests_failed(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            state.current_crate_dir,
                            state.passed,
                            0,
                            text!("failed to decode unit-test request_build output: {error}"),
                            now_millis,
                            turn,
                        );
                    }
                }
            }
            Answered::Yes(Called::Refused(reason)) => {
                if is_unseeded_build_env_error(reason.as_str()) {
                    return self.launch_verify_patch_job(
                        meta,
                        state.guest_build,
                        PatchTestSummary::Skipped { reason },
                        turn,
                    );
                }
                return self.deliver_tests_failed(
                    meta.requester,
                    meta.request_id,
                    meta.sender,
                    meta.proposal.branch,
                    state.current_crate_dir,
                    state.passed,
                    0,
                    reason,
                    now_millis,
                    turn,
                );
            }
            other => {
                return self.launch_verify_patch_job(
                    meta,
                    state.guest_build,
                    PatchTestSummary::Skipped { reason: text!("unit-test build tool unavailable: {other:?}") },
                    turn,
                );
            }
        };

        let build = queued.build;
        self.test_build_seqs.insert(build);
        let guest_key = TreeCrateKey::new(state.guest_build.tree, state.guest_build.target.as_str());
        self.completed_by_tree.insert(guest_key, state.guest_build.clone());

        if let Some(completed) = self.completed_by_seq.get(&build).cloned() {
            let test_key = TreeCrateKey::new(state.guest_build.tree, completed.target.as_str());
            self.completed_test_by_tree.insert(test_key, completed.clone());
            return self.start_list_wasm_tests(verify_id, meta, state, completed.wasm, turn);
        }
        if let Some(failed) = self.failed_builds.get(&build).cloned() {
            return self.handle_test_build_failed(meta, state, failed, turn);
        }

        self.pending_verifications
            .insert(verify_id, PendingVerification { meta, phase: VerifyPhase::AwaitingTestBuild { state, build } });
        self.start_head_scan(turn)
    }

    fn handle_test_build_failed(
        &mut self,
        meta: VerifyRequestMeta,
        state: TestVerificationState,
        failed: FailedBuildRecord,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if is_missing_test_harness_error(failed.detail.as_str()) {
            return self.launch_verify_patch_job(
                meta,
                state.guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("base layer has no wasm32 test harness") },
                turn,
            );
        }

        let diagnostic = format_failed_build_diagnostic(&failed);
        self.deliver_tests_failed(
            meta.requester,
            meta.request_id,
            meta.sender,
            meta.proposal.branch,
            state.current_crate_dir,
            state.passed,
            0,
            diagnostic,
            Self::now_millis(turn),
            turn,
        )
    }

    fn start_list_wasm_tests(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        state: TestVerificationState,
        wasm: Ref<Blob>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let revision = state.revision;
        let Ok(input_bytes) = to_bytes(&ListTests { wasm }) else {
            return self.launch_verify_patch_job(
                meta,
                state.guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("failed to encode list_tests input") },
                turn,
            );
        };
        let Ok(input) = turn.put(input_bytes) else {
            return self.launch_verify_patch_job(
                meta,
                state.guest_build,
                PatchTestSummary::Skipped { reason: Str::from_static("engine buffer full for list_tests") },
                turn,
            );
        };
        self.pending_verifications
            .insert(verify_id, PendingVerification { meta, phase: VerifyPhase::ListingWasmTests { state, wasm } });
        turn.to(path::<Tools>(())).ask(
            &CallTool { revision, tool: Str::from_static(<ListTests as ToolSpec>::NAME), input, caller: Caller::Owner },
            &BridgeToolCallContext::VerifyBuild { verify_id },
        )?;
        Ok(())
    }

    fn on_list_wasm_tests_answered(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        mut state: TestVerificationState,
        wasm: Ref<Blob>,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        let manifest: TestList = match answered {
            Answered::Yes(Called::Output(bytes)) => {
                match from_bytes(turn.read(&bytes), &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) {
                    Ok(list) => list,
                    Err(error) => {
                        return self.deliver_tests_failed(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            state.current_crate_dir,
                            state.passed,
                            0,
                            text!("failed to decode list_tests output: {error}"),
                            now_millis,
                            turn,
                        );
                    }
                }
            }
            Answered::Yes(Called::Refused(reason)) => {
                if is_unhosted_test_runner_error(reason.as_str()) {
                    return self.launch_verify_patch_job(
                        meta,
                        state.guest_build,
                        PatchTestSummary::Skipped { reason },
                        turn,
                    );
                }
                return self.deliver_tests_failed(
                    meta.requester,
                    meta.request_id,
                    meta.sender,
                    meta.proposal.branch,
                    state.current_crate_dir,
                    state.passed,
                    0,
                    reason,
                    now_millis,
                    turn,
                );
            }
            other => {
                return self.launch_verify_patch_job(
                    meta,
                    state.guest_build,
                    PatchTestSummary::Skipped { reason: text!("list_tests unavailable: {other:?}") },
                    turn,
                );
            }
        };

        let mut runnable_indices = Vec::new();
        let mut skipped_ignored = 0u32;
        for item in manifest.tests {
            if item.is_bench {
                continue;
            }
            if item.ignore.is_ignored() {
                skipped_ignored = skipped_ignored.saturating_add(1);
            } else {
                runnable_indices.push(item.index);
            }
        }

        if runnable_indices.is_empty() {
            state.ignored = state.ignored.saturating_add(skipped_ignored);
            return self.advance_test_verification(verify_id, meta, state, turn);
        }

        let revision = state.revision;
        let run_req = RunTests {
            wasm,
            tests: runnable_indices,
            ignore_policy: IgnorePolicy::SkipIgnored,
            timeout_millis: 0,
            memory_limit_bytes: 0,
        };
        let Ok(input_bytes) = to_bytes(&run_req) else {
            return self.deliver_tests_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                state.current_crate_dir,
                state.passed,
                0,
                Str::from_static("failed to encode run_test_batch input"),
                now_millis,
                turn,
            );
        };
        let Ok(input) = turn.put(input_bytes) else {
            return self.deliver_tests_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                state.current_crate_dir,
                state.passed,
                0,
                Str::from_static("engine had no room to buffer run_test_batch input"),
                now_millis,
                turn,
            );
        };
        self.pending_verifications.insert(
            verify_id,
            PendingVerification { meta, phase: VerifyPhase::RunningWasmTests { state, skipped_ignored } },
        );
        turn.to(path::<Tools>(())).ask(
            &CallTool { revision, tool: Str::from_static(<RunTests as ToolSpec>::NAME), input, caller: Caller::Owner },
            &BridgeToolCallContext::VerifyBuild { verify_id },
        )?;
        Ok(())
    }

    fn on_run_wasm_tests_answered(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        mut state: TestVerificationState,
        skipped_ignored: u32,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_millis = Self::now_millis(turn);
        let report: TestReport = match answered {
            Answered::Yes(Called::Output(bytes)) => {
                match from_bytes(turn.read(&bytes), &mut Budget::new(VERIFY_DECODE_BUDGET_BYTES)) {
                    Ok(report) => report,
                    Err(error) => {
                        return self.deliver_tests_failed(
                            meta.requester,
                            meta.request_id,
                            meta.sender,
                            meta.proposal.branch,
                            state.current_crate_dir,
                            state.passed,
                            0,
                            text!("failed to decode run_test_batch output: {error}"),
                            now_millis,
                            turn,
                        );
                    }
                }
            }
            Answered::Yes(Called::Refused(reason)) => {
                if is_unhosted_test_runner_error(reason.as_str()) {
                    return self.launch_verify_patch_job(
                        meta,
                        state.guest_build,
                        PatchTestSummary::Skipped { reason },
                        turn,
                    );
                }
                return self.deliver_tests_failed(
                    meta.requester,
                    meta.request_id,
                    meta.sender,
                    meta.proposal.branch,
                    state.current_crate_dir,
                    state.passed,
                    0,
                    reason,
                    now_millis,
                    turn,
                );
            }
            other => {
                return self.launch_verify_patch_job(
                    meta,
                    state.guest_build,
                    PatchTestSummary::Skipped { reason: text!("run_test_batch unavailable: {other:?}") },
                    turn,
                );
            }
        };

        let (batch_passed, batch_ignored, batch_failed, diagnostic) = summarize_test_report(&report);
        if batch_failed > 0 {
            return self.deliver_tests_failed(
                meta.requester,
                meta.request_id,
                meta.sender,
                meta.proposal.branch,
                state.current_crate_dir,
                state.passed.saturating_add(batch_passed),
                batch_failed,
                diagnostic,
                now_millis,
                turn,
            );
        }

        state.passed = state.passed.saturating_add(batch_passed);
        state.ignored = state.ignored.saturating_add(skipped_ignored).saturating_add(batch_ignored);
        self.advance_test_verification(verify_id, meta, state, turn)
    }

    fn advance_test_verification(
        &mut self,
        verify_id: u64,
        meta: VerifyRequestMeta,
        mut state: TestVerificationState,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !state.remaining_crate_dirs.is_empty() {
            state.current_crate_dir = state.remaining_crate_dirs.remove(0);
            return self.start_next_crate_test_plan(verify_id, meta, state, turn);
        }

        let summary = if state.passed > 0 || state.ignored > 0 {
            PatchTestSummary::Passed { passed: state.passed, ignored: state.ignored }
        } else {
            PatchTestSummary::NoTests
        };
        self.launch_verify_patch_job(meta, state.guest_build, summary, turn)
    }

    fn launch_verify_patch_job(
        &mut self,
        mut meta: VerifyRequestMeta,
        completed: CompletedBuildRecord,
        test_summary: PatchTestSummary,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let verify_id = self.alloc_verify_id();
        meta.verify_id = verify_id;
        let patch_id = self.alloc_patch_id();
        let analyse_step = VerifyAnalyseStep::from_step(self.analyse_steps.get(&completed.build));
        let head_tree = completed.tree;
        let job = VerifyPatchJob {
            patch_id,
            author: meta.author,
            stage: meta.stage,
            proposal: meta.proposal.clone(),
            head_tree,
            head_commit: meta.head_commit,
            base_tree: meta.base_tree,
            base_commit: meta.base_commit,
            build: completed.build,
            wasm: completed.wasm,
            crate_target: completed.target.clone(),
            analyse_step,
            test_summary: test_summary.clone(),
            verified_at_millis: Self::now_millis(turn),
        };
        self.pending_verifications.insert(
            verify_id,
            PendingVerification {
                meta,
                phase: VerifyPhase::RunningJob {
                    head_tree,
                    build: completed.build,
                    wasm: completed.wasm,
                    crate_target: completed.target,
                    test_summary,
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

    #[allow(clippy::too_many_arguments, reason = "internal helper delivering TestsFailed over AgentBus")]
    fn deliver_tests_failed(
        &self,
        requester: ActorPath,
        request_id: u64,
        sender: ActorPath,
        branch: HeadRef,
        crate_dir: Str,
        passed: u32,
        failed: u32,
        diagnostic: Str,
        occurred_at_millis: u64,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let verified = PatchVerified {
            request_id,
            sender,
            outcome: PatchVerificationOutcome::TestsFailed {
                branch,
                crate_dir,
                passed,
                failed,
                diagnostic,
                occurred_at_millis,
            },
        };
        turn.to(path::<AgentBus>(())).send(&DeliverPatchVerified { target: requester, verified })?;

        Ok(())
    }

    fn find_inflight_test_build(&self, tree: Ref<Tree>, target: &str) -> Option<Seq> {
        let want_key = normalize_crate_key(target);
        for &seq in self.test_build_seqs.iter().rev() {
            if self.completed_by_seq.contains_key(&seq) || self.failed_builds.contains_key(&seq) {
                continue;
            }
            let Some(req) = self.requested_builds.get(&seq) else {
                continue;
            };
            if req.tree == tree && normalize_crate_key(req.target.as_str()) == want_key {
                return Some(seq);
            }
        }

        None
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
            if req.tree != tree || self.test_build_seqs.contains(&seq) {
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
            if req.tree != tree
                || self.test_build_seqs.contains(&seq)
                || self.completed_by_seq.contains_key(&seq)
                || self.failed_builds.contains_key(&seq)
            {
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

fn is_missing_test_harness_error(detail: &str) -> bool {
    detail.contains("no wasm32 test harness")
}

fn is_unhosted_test_runner_error(reason: &str) -> bool {
    reason.contains("no TestExecutor")
}

fn is_unseeded_build_env_error(reason: &str) -> bool {
    reason.contains("no base layer") || reason.contains("no toolchain") || reason.contains("no wasm32 test harness")
}

fn format_failed_build_diagnostic(failed: &FailedBuildRecord) -> Str {
    if failed.diagnostics.as_str().trim().is_empty() {
        return cap_text_bytes(failed.detail.as_str(), MAX_TEST_DIAGNOSTIC_BYTES);
    }
    let combined = format!("{}\n{}", failed.detail, failed.diagnostics);

    cap_text_bytes(&combined, MAX_TEST_DIAGNOSTIC_BYTES)
}

fn summarize_test_report(report: &TestReport) -> (u32, u32, u32, Str) {
    let mut passed = 0u32;
    let mut ignored = 0u32;
    let mut failed = 0u32;
    let mut failures = String::new();

    for case in &report.cases {
        match &case.outcome {
            TestCaseOutcome::Passed => passed = passed.saturating_add(1),
            TestCaseOutcome::Ignored { .. } => ignored = ignored.saturating_add(1),
            TestCaseOutcome::Failed { message } => {
                failed = failed.saturating_add(1);
                push_failure_line(
                    &mut failures,
                    case.name.as_str(),
                    case.source_file.as_str(),
                    case.source_line,
                    message.as_str(),
                );
            }
            TestCaseOutcome::TimedOut => {
                failed = failed.saturating_add(1);
                push_failure_line(
                    &mut failures,
                    case.name.as_str(),
                    case.source_file.as_str(),
                    case.source_line,
                    "timed out",
                );
            }
            TestCaseOutcome::OutOfMemory => {
                failed = failed.saturating_add(1);
                push_failure_line(
                    &mut failures,
                    case.name.as_str(),
                    case.source_file.as_str(),
                    case.source_line,
                    "out of memory",
                );
            }
            TestCaseOutcome::Trapped { message } => {
                failed = failed.saturating_add(1);
                let detail = format!("trapped ({message})");
                push_failure_line(
                    &mut failures,
                    case.name.as_str(),
                    case.source_file.as_str(),
                    case.source_line,
                    &detail,
                );
            }
        }
    }

    (passed, ignored, failed, cap_text_bytes(&failures, MAX_TEST_DIAGNOSTIC_BYTES))
}

fn push_failure_line(out: &mut String, name: &str, file: &str, line: u32, message: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    let _ = core::fmt::Write::write_fmt(out, format_args!("{name} ({file}:{line}): {message}"));
}

fn format_test_summary_clause(summary: &PatchTestSummary) -> Str {
    match summary {
        PatchTestSummary::NoTests => Str::empty(),
        PatchTestSummary::Passed { passed: 1, ignored: 0 } => Str::from_static(", 1 test passed"),
        PatchTestSummary::Passed { passed, ignored: 0 } => text!(", {passed} tests passed"),
        PatchTestSummary::Passed { passed: 1, ignored } => text!(", 1 test passed ({ignored} ignored)"),
        PatchTestSummary::Passed { passed, ignored } => text!(", {passed} tests passed ({ignored} ignored)"),
        PatchTestSummary::Skipped { .. } => Str::from_static(", tests skipped"),
    }
}

fn cap_text_bytes(input: &str, max_bytes: usize) -> Str {
    if input.len() <= max_bytes {
        return Str::copy_str(input);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }

    text!("{}...(truncated)", &input[..end])
}

#[cfg(test)]
mod tests {
    use super::{
        DetectCrateDirDone, DetectCrateDirJob, DetectTestCratesDone, DetectTestCratesJob, VerifyAnalyseStep,
        VerifyPatchJob, VerifyPatchJobDone,
    };
    use aethereal_bloomery_agent::{AgentId, HeadRef, PatchId, PatchProposal, PatchTestSummary, ProposalCrateTarget};
    use aethereal_bloomery_journal::memory::{Broken, Memory};
    use aethereal_bloomery_journal::{Batch, Blob, Ref, Seq, StageId, Vault, stage_batch};
    use aethereal_bloomery_stage::{PatchCommitRef, PatchTreeRef};
    use aethereal_bloomery_tree::{Name, Node, Tree};
    use aethereal_data::{EncodeError, Str, text};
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

        let test_job = DetectTestCratesJob {
            base_tree: PatchTreeRef::At(base_tree),
            head_tree: shared_head,
            fallback_crate_target: ProposalCrateTarget::AutoDetect,
        };
        assert_eq!(
            block_ready(test_job.resolve_in_vault(&vault)),
            DetectTestCratesDone::Crates(vec![text!("crates/shared-ui")]),
            "unit-test discovery must target the edited library crate even when guest build targets downstream cdylib"
        );

        let fallback_job = DetectTestCratesJob {
            base_tree: PatchTreeRef::Absent,
            head_tree: shared_head,
            fallback_crate_target: ProposalCrateTarget::CrateDir(text!("crates/desk-guest")),
        };
        assert_eq!(
            block_ready(fallback_job.resolve_in_vault(&vault)),
            DetectTestCratesDone::Crates(vec![text!("crates/desk-guest")]),
            "absent base tree should fall back to explicit CrateDir when it holds a package manifest"
        );
    }

    /// A tree of the one file `lib.rs`, of `contents`.
    fn tree_of(batch: &mut Batch, contents: &str) -> Result<Ref<Tree>, EncodeError> {
        let file = batch.stage(&Blob(contents.as_bytes().to_vec()))?;
        let mut tree = Tree::empty();
        let name = Name::parse("lib.rs").unwrap_or_else(|error| panic!("`lib.rs` is a name: {error:?}"));
        tree.entries.insert(name, Node::File(file));

        batch.stage(&tree)
    }

    /// The verifying, over `vault`, of a patch that makes `head` of `base`.
    fn verify(vault: &dyn Vault, base: Ref<Tree>, head: Ref<Tree>) -> Result<VerifyPatchJobDone, Str> {
        let wasm = Batch::new().stage(&Blob(Vec::new())).map_err(|error| text!("{error}"))?;
        let job = VerifyPatchJob {
            patch_id: PatchId::new(1),
            author: AgentId::new(1),
            stage: StageId::Void,
            proposal: PatchProposal::new(HeadRef::DeskAgent(AgentId::new(1)), text!("Speed")),
            head_tree: head,
            head_commit: PatchCommitRef::Absent,
            base_tree: PatchTreeRef::At(base),
            base_commit: PatchCommitRef::Absent,
            build: Seq::new(1),
            wasm,
            crate_target: text!("demo"),
            analyse_step: VerifyAnalyseStep::Absent,
            test_summary: PatchTestSummary::NoTests,
            verified_at_millis: 1,
        };

        pollster::block_on(job.verify(vault))
    }

    #[test]
    fn a_patch_of_a_file_too_large_to_diff_is_verified_and_says_so() -> Result<(), EncodeError> {
        // Catches a file the diff shows no line of refused outright, so a patch that adds one is never verified.
        let mut batch = Batch::new();
        let (base, head) = (tree_of(&mut batch, "one\n")?, tree_of(&mut batch, &"x".repeat(17 << 20))?);
        let vault = Memory::default();
        assert_eq!(pollster::block_on(stage_batch(&vault, batch, 0)), Ok(()));

        let verified = verify(&vault, base, head);
        let Ok(VerifyPatchJobDone::Verified(output)) = verified else {
            panic!("the patch is verified: {verified:?}");
        };
        let note = "diff --git a/lib.rs b/lib.rs\n@@ -0,0 +0,0 @@ binary or oversized file changed\n";
        assert_eq!(output.diff_text.as_str(), note);

        Ok(())
    }

    #[test]
    fn a_patch_is_verified_only_with_its_diff_and_once_it_is_kept() -> Result<(), EncodeError> {
        // Catches a diff that could not be made told as one of no file, and a patch the vault did not keep told as
        // verified, each of which a person then approves.
        let mut batch = Batch::new();
        let (base, head) = (tree_of(&mut batch, "one\n")?, tree_of(&mut batch, "two\n")?);
        let vault = Memory::default();

        let undiffed = verify(&vault, base, head);
        assert!(undiffed.as_ref().is_err_and(|why| why.starts_with("the patch's diff")), "{undiffed:?}");
        // Nothing is read for the diff of a tree with itself, so only the keeping of the patch fails.
        let unkept = verify(&Broken, base, base);
        assert!(unkept.as_ref().is_err_and(|why| why.starts_with("the patch was not kept")), "{unkept:?}");

        assert_eq!(pollster::block_on(stage_batch(&vault, batch, 0)), Ok(()));
        let verified = verify(&vault, base, head);
        let Ok(VerifyPatchJobDone::Verified(output)) = verified else {
            panic!("the patch is verified: {verified:?}");
        };
        assert_eq!(output.verification_summary.as_str(), "1 file changed (+1/-1), build #1 passed");

        Ok(())
    }
}
