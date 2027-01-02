//! Typed [`PatchProposal`] mail payload and receiver-owned verification protocol types (Bloomery ADR-0006 §2.3).
//!
//! Sending a patch is ordinary typed colony mail ([`crate::AgentMail`] carrying [`crate::MailPayload::PatchProposal`])
//! addressed to any reviewer actor (`.../human`, a child verifier like `.../human/patch-gate`, or a supervising parent
//! agent). The receiving actor requests host verification via `agent::verify_patch` (`AgentGuest::VerifyPatchProposal`)
//! and enforces its own acceptance or bounce policy in `Agent::on_patch_verified` at `0` LLM tokens.

use crate::{DataLink, DataLinkPatch, Patch, PatchReviewCard};
use aethereal_bloomery_journal::{HeadRef, Ref, Seq};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{ActorPath, Migrate, Plain, Str};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// Candidate Merkle tree snapshot selector on a [`PatchProposal`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.proposal_tree")]
pub enum ProposalTree {
    /// Resolve the candidate tree from the current tip of `proposal.branch`.
    #[default]
    BranchHead,
    /// Verify this exact content-addressed Merkle tree snapshot.
    Exact(Ref<Tree>),
}

impl ProposalTree {
    /// Returns the explicit tree reference when [`Self::Exact`].
    #[must_use]
    pub const fn exact_tree(self) -> Option<Ref<Tree>> {
        match self {
            Self::BranchHead => None,
            Self::Exact(tree) => Some(tree),
        }
    }
}

/// Base tree snapshot selector for diffing and verifying a [`PatchProposal`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.proposal_base")]
pub enum ProposalBase {
    /// Resolve the base tree from the current tip of `proposal.target_branch`.
    #[default]
    TargetBranchHead,
    /// Diff and verify against this exact base Merkle tree snapshot.
    ExactTree(Ref<Tree>),
}

impl ProposalBase {
    /// Returns the explicit base tree reference when [`Self::ExactTree`].
    #[must_use]
    pub const fn exact_tree(self) -> Option<Ref<Tree>> {
        match self {
            Self::TargetBranchHead => None,
            Self::ExactTree(tree) => Some(tree),
        }
    }
}

/// Target crate selector for verifying a [`PatchProposal`] with Sabi.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.proposal_crate_target")]
pub enum ProposalCrateTarget {
    /// Infer the target crate directory from changed files or existing `(tree, crate)` builds.
    #[default]
    AutoDetect,
    /// Verify the crate at this explicit workspace-relative directory or package target name.
    CrateDir(Str),
}

impl ProposalCrateTarget {
    /// Returns the explicit crate directory/name when [`Self::CrateDir`].
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::AutoDetect => None,
            Self::CrateDir(dir) if !dir.as_str().trim().is_empty() => Some(dir.as_str().trim()),
            Self::CrateDir(_) => None,
        }
    }
}

/// Pre-existing Sabi build reference attached to a [`PatchProposal`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.proposal_build_ref")]
pub enum ProposalBuildRef {
    /// No pre-existing build cited; receiver verification checks `BuildView` or triggers Sabi if unbuilt.
    #[default]
    Unbuilt,
    /// Author already ran Sabi `build` at this journal request sequence number.
    Completed(Seq),
}

impl ProposalBuildRef {
    /// Returns the cited build sequence number when [`Self::Completed`].
    #[must_use]
    pub const fn seq(self) -> Option<Seq> {
        match self {
            Self::Unbuilt => None,
            Self::Completed(seq) => Some(seq),
        }
    }
}

/// Explicit semantic-fingerprint discharge justification supplied by an agent keeping a flagged `sabi-attention` frame.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.attention_discharge")]
pub struct AttentionDischarge {
    /// Stable `sabi-attention` frame identifier (for example `disk:my_crate::write_tmp`).
    pub frame_id: Str,
    /// Deterministic semantic fingerprint emitted with the frame.
    pub fingerprint: Str,
    /// Author stated rationale for keeping the flagged pattern (surfaced in Review).
    pub reason: Str,
}

/// Typed patch proposal carried inside [`crate::AgentMail`] (`MailPayload::PatchProposal`) from an authoring agent to
/// any reviewer actor (`.../human`, `.../human/patch-gate`, or a supervising parent agent) (Bloomery ADR-0006 §2.3).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.patch_proposal")]
pub struct PatchProposal {
    /// Source branch holding the candidate commits (for example `HeadRef::DeskAgent(id)` or `HeadRef::Branch(...)`).
    pub branch: HeadRef,
    /// Candidate Merkle tree snapshot to verify (`BranchHead` resolves from `branch`).
    pub head_tree: ProposalTree,
    /// Target branch to diff and merge against (typically `HeadRef::EngineMain` or a parent code branch).
    pub target_branch: HeadRef,
    /// Base tree to diff against (`TargetBranchHead` resolves from `target_branch`).
    pub base_tree: ProposalBase,
    /// Concise human-readable title or summary of the proposed change.
    pub summary: Str,
    /// Target crate directory or auto-detect hint for Sabi verification.
    pub crate_target: ProposalCrateTarget,
    /// Completed Sabi build reference (`Unbuilt` or `Completed(Seq)`).
    pub build_ref: ProposalBuildRef,
    /// Attached `DomainReviewCard` (`bloomery.review.domain_card`) reference (`Absent` or `Attached`).
    pub review_card: PatchReviewCard,
    /// Additional typed ADR-0063 evidence links attached by the author.
    pub evidence: Vec<DataLink>,
    /// Explicit `sabi-attention` discharges supplied by the author if keeping flagged frames intentionally.
    pub discharges: Vec<AttentionDischarge>,
}

impl PatchProposal {
    /// Constructs a minimal patch proposal targeting `engine/main` with `BranchHead` / `AutoDetect` / `Unbuilt`.
    #[must_use]
    pub const fn new(branch: HeadRef, summary: Str) -> Self {
        Self {
            branch,
            head_tree: ProposalTree::BranchHead,
            target_branch: HeadRef::EngineMain,
            base_tree: ProposalBase::TargetBranchHead,
            summary,
            crate_target: ProposalCrateTarget::AutoDetect,
            build_ref: ProposalBuildRef::Unbuilt,
            review_card: PatchReviewCard::Absent,
            evidence: Vec::new(),
            discharges: Vec::new(),
        }
    }

    /// Sets an exact candidate Merkle tree snapshot.
    #[must_use]
    pub const fn with_head_tree(mut self, tree: Ref<Tree>) -> Self {
        self.head_tree = ProposalTree::Exact(tree);
        self
    }

    /// Sets an explicit target branch (default is `HeadRef::EngineMain`).
    #[must_use]
    pub fn with_target_branch(mut self, target_branch: HeadRef) -> Self {
        self.target_branch = target_branch;
        self
    }

    /// Sets an exact base Merkle tree snapshot.
    #[must_use]
    pub const fn with_base_tree(mut self, base_tree: Ref<Tree>) -> Self {
        self.base_tree = ProposalBase::ExactTree(base_tree);
        self
    }

    /// Sets an explicit workspace-relative crate directory or target name.
    #[must_use]
    pub fn with_crate_dir(mut self, crate_dir: Str) -> Self {
        self.crate_target = ProposalCrateTarget::CrateDir(crate_dir);
        self
    }

    /// Cites a completed Sabi build sequence number.
    #[must_use]
    pub const fn with_build(mut self, build: Seq) -> Self {
        self.build_ref = ProposalBuildRef::Completed(build);
        self
    }

    /// Attaches one typed ADR-0063 evidence link.
    #[must_use]
    pub fn with_evidence(mut self, link: DataLink) -> Self {
        self.evidence.push(link);
        self
    }
}

/// Outcome of running WASM unit tests for the crate(s) edited by a verified [`PatchProposal`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.patch_test_summary")]
pub enum PatchTestSummary {
    /// No runnable WASM unit tests existed in the edited crate(s).
    #[default]
    NoTests,
    /// WASM unit tests compiled and passed cleanly across the edited crate(s).
    Passed {
        /// Total passing unit tests executed.
        passed: u32,
        /// Total `#[ignore]` unit tests skipped.
        ignored: u32,
    },
    /// Unit test execution was skipped because the test runner or base-layer test harness was unavailable.
    Skipped {
        /// Concise reason unit tests could not run.
        reason: Str,
    },
}

/// Whether a patch merges into the branch it is for, as the merge that applying it makes tells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.patch.merge_status")]
pub enum MergeStatus {
    /// It cannot be told: the patch's commit or the branch's does not read, or they have no one commit to merge from.
    #[default]
    Unknown,
    /// It is being worked out.
    Checking,
    /// It merges, whether or not the branch moved on since the patch was made.
    Clean,
    /// Both changed one path differently.
    Overlaps,
}

/// Result of host verification for one [`PatchProposal`] delivered back to the requesting `#[agent]` actor in
/// [`PatchVerified`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.patch_verification_outcome")]
pub enum PatchVerificationOutcome {
    /// Verification succeeded: Sabi build passed, WASM unit tests passed (when available), unified diff and Sabi
    /// evidence were collected, and the enriched [`Patch`] artifact was staged in `Journal`.
    Verified {
        /// Content-addressed journal reference to the staged [`Patch`] artifact.
        patch_ref: DataLinkPatch,
        /// Full enriched [`Patch`] metadata carrying `diff_blob`, `build_ids`, `review_card`, `sabi_evidence`, and
        /// `preview_wasm`.
        patch: Box<Patch>,
        /// Compact unified diff text (full diff is stored in `patch.diff_blob`).
        diff_text: Str,
        /// Concise verification summary (files changed, line stats, merge cleanliness, Sabi and test status).
        verification_summary: Str,
        /// Number of open Sabi Attention hotspots surfaced for human review.
        open_hotspots: u32,
        /// Number of explicitly discharged Sabi Attention items.
        discharged_count: u32,
        /// Whether `branch` merges into `target_branch`, as both stood when the patch was verified.
        #[migrate(default)]
        merge_status: MergeStatus,
        /// Structured summary of WASM unit-test verification across the edited crate(s).
        #[migrate(default)]
        test_summary: PatchTestSummary,
        /// Verification completion timestamp in milliseconds.
        verified_at_millis: u64,
    },
    /// Candidate failed Sabi compilation or could not be resolved/built cleanly.
    CompileFailed {
        /// Source branch from the proposal.
        branch: HeadRef,
        /// Target crate directory or package name that failed.
        crate_target: Str,
        /// Concise compiler or verification diagnostic suitable for bouncing straight back to the sender.
        diagnostic: Str,
        /// Failure timestamp in milliseconds.
        occurred_at_millis: u64,
    },
    /// Candidate guest build succeeded, but WASM unit tests failed to compile or reported failing test cases.
    TestsFailed {
        /// Source branch from the proposal.
        branch: HeadRef,
        /// Edited crate directory whose unit tests failed.
        crate_dir: Str,
        /// Number of unit tests that passed before or alongside the failure.
        passed: u32,
        /// Number of failing unit tests (`0` when the test module failed to compile).
        failed: u32,
        /// Concise test failure or test compilation diagnostic suitable for bouncing straight back to the sender.
        diagnostic: Str,
        /// Failure timestamp in milliseconds.
        occurred_at_millis: u64,
    },
    /// Candidate compiled cleanly, but Sabi Attention surfaced actionable open `Defect` frames.
    NeedsAttention {
        /// Source branch from the proposal.
        branch: HeadRef,
        /// Number of blocking unacknowledged `Defect` frames.
        open_defects: u32,
        /// Number of open `Hotspot` frames also present on the patch.
        open_hotspots: u32,
        /// Compact findings card guiding the author to fix or explicitly discharge flagged frames.
        findings_card: Str,
        /// Verification timestamp in milliseconds.
        occurred_at_millis: u64,
    },
}

/// Inbound [`crate::AgentActor`] message delivering the host verification outcome of a [`PatchProposal`] back to the
/// requesting reviewer `#[agent]` actor (Bloomery ADR-0006 §2.3).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.patch_verified")]
pub struct PatchVerified {
    /// Caller-supplied correlation identifier from `VerifyPatchProposal`.
    pub request_id: u64,
    /// Logical [`ActorPath`] of the authoring agent that sent the proposal.
    pub sender: ActorPath,
    /// Structured verification outcome.
    pub outcome: PatchVerificationOutcome,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::{AgentId, Batch};
    use aethereal_data::{Budget, from_bytes, to_bytes};

    #[test]
    fn patch_proposal_and_verified_outcome_roundtrip_cleanly() {
        // Catches broken Plain encoding or lost typed enum variants across PatchProposal / PatchVerified boundaries.
        let mut batch = Batch::new();
        let tree: Ref<Tree> = batch.stage(&Tree::default()).expect("stage tree");
        let proposal = PatchProposal::new(HeadRef::DeskAgent(AgentId::new(3)), Str::from_static("Refactor audio"))
            .with_head_tree(tree)
            .with_crate_dir(Str::from_static("crates/demo-agent"))
            .with_build(Seq::new(42));

        let bytes = to_bytes(&proposal).expect("encode proposal");
        let decoded: PatchProposal = from_bytes(&bytes, &mut Budget::new(8192)).expect("decode proposal");
        assert_eq!(decoded, proposal);

        let verified = PatchVerified {
            request_id: 9,
            sender: ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:3"),
            outcome: PatchVerificationOutcome::CompileFailed {
                branch: HeadRef::DeskAgent(AgentId::new(3)),
                crate_target: Str::from_static("aethereal-bloomery-agents"),
                diagnostic: Str::from_static("error[E0308]: mismatched types"),
                occurred_at_millis: 55_000,
            },
        };
        let vbytes = to_bytes(&verified).expect("encode verified");
        let vdecoded: PatchVerified = from_bytes(&vbytes, &mut Budget::new(8192)).expect("decode verified");
        assert_eq!(vdecoded, verified);

        let tests_failed = PatchVerified {
            request_id: 10,
            sender: ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:3"),
            outcome: PatchVerificationOutcome::TestsFailed {
                branch: HeadRef::DeskAgent(AgentId::new(3)),
                crate_dir: Str::from_static("crates/demo-agent"),
                passed: 4,
                failed: 1,
                diagnostic: Str::from_static("math::adds (src/lib.rs:12): assertion failed"),
                occurred_at_millis: 56_000,
            },
        };
        let tbytes = to_bytes(&tests_failed).expect("encode tests failed");
        let tdecoded: PatchVerified = from_bytes(&tbytes, &mut Budget::new(8192)).expect("decode tests failed");
        assert_eq!(tdecoded, tests_failed);

        for summary in [
            PatchTestSummary::NoTests,
            PatchTestSummary::Passed { passed: 5, ignored: 1 },
            PatchTestSummary::Skipped { reason: Str::from_static("no test harness") },
        ] {
            let sbytes = to_bytes(&summary).expect("encode test summary");
            let sdecoded: PatchTestSummary = from_bytes(&sbytes, &mut Budget::new(4096)).expect("decode test summary");
            assert_eq!(sdecoded, summary);
        }
    }
}
