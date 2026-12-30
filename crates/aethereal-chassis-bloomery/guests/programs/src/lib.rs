//! Bloomery's genesis tools bundle (ADR-0064, ADR-0068, ADR-0069, ADR-0071):
//! - Shared core verb-first tools (11): `list_tree`, `search_tree`, `read_file`, `edit_file`, `diff_trees`,
//!   `submit_patch`, `inspect_screen`, `test_screen`, `read_diagnostics`, `read_history`, and
//!   `describe_sabi_base`, which lists the crates packed for guests.
//! - `Main` orchestrator tools (+3): `manage_board`, `manage_agents`, and `manage_git_links`.
//! - Plus swarm-fenced internal programs and shared host tool specs.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(not(feature = "bundle"))]
extern crate std;

mod agent;
mod board;
mod branch;
mod build;
mod deploy;
mod history;
mod inspect;
mod links;
mod list;
mod reactors;
mod read;
mod sabi_base;
mod sandbox;
mod search;
mod steer;
mod submit;
mod swarm;

pub use aethereal_bloomery_views::{
    BranchLinks, LinkBranch, LinkRemoved, LinkStatus, LinkUpdated, ListLinks, ListedLink, SyncLink, SyncLinksOutcome,
    SyncedLink, UnlinkBranch,
};
pub use agent::{
    AgentAction, AgentOutput, AgentSnapshotList, AgentSpawned, AgentToolSnapshot, AgentTranscript,
    AgentTranscriptEntry, ListAgents, ManageAgentsInput, ManageAgentsProgram, ReadAgentTranscript, SpawnAgent,
};
pub use board::{BoardAction, BoardOutput, ManageBoardInput, ManageBoardProgram};
pub use branch::{
    BranchMerged, CommitWorkspace, CommitWorkspaceInput, CommitWorkspaceProgram, CreateBranch, ListBranches,
    MergeBranch, MergeHow, WorkspaceCommitted,
};
pub use build::{
    BuildPublished, BuildQueued, BuildStatus, BuildStatusProgram, DeployTarget, PlanCrateGraph, PublishBuild,
    RequestBuild, RequestBuildProgram, WaitForBuild, WaitForBuildProgram,
};
pub use deploy::{CrateDeployed, DeployCrate, DeployCrateProgram, DeployPin};
pub use history::{HistoryOutput, HistoryQuery, ReadHistoryInput, ReadHistoryProgram};
pub use inspect::{
    DiagnosticsOutput, DiagnosticsQuery, InspectScreenInput, InspectScreenProgram, InspectScreenReport, InspectTarget,
    ReadDiagnosticsInput, ReadDiagnosticsProgram,
};
pub use links::{GitLinkAction, GitLinkOutput, ManageGitLinksInput, ManageGitLinksProgram};
pub use list::ListTreeProgram;
pub use reactors::{DeployReactors, InspectReactorsTool, ReactorsDeployed};
pub use read::ReadFileProgram;
pub use sabi_base::{DescribeSabiBaseInput, DescribeSabiBaseOutput, DescribeSabiBaseProgram, PackedCrate};
pub use sandbox::{
    CaptureUiSandboxProgram, ControlStageActorTool, InspectUiSandboxProgram, OpenBuildUiSandbox,
    OpenBuildUiSandboxProgram, PointerTarget, SandboxStageCommand, ScreenTestStep, ScreenTestStepOutcome,
    ScreenTestTarget, TestScreenInput, TestScreenProgram, TestScreenReport,
};
pub use search::{NativeSearchTree, SearchTreeProgram};
pub use steer::{
    CheckSteeringCadence, EditSteeringOutcome, EvaluateBuildSteering, SteeredEditFileOutput, SteeredEditFileProgram,
    SteeringCadenceChecked,
};
pub use submit::{
    ApplyTreeEdits, AttentionDischargeInput, EnqueuePatch, FilePatch, PatchEnqueued, PatchSubmitted, SubmitMode,
    SubmitPatch, SubmitPatchOutput, SubmitPatchProgram, TreeEditsApplied,
};
pub use swarm::{
    ReadArtifactImage, ReadArtifactImageOutput, ReadArtifactImageProgram, SwarmBoardAck, SwarmBoardSlice,
    SwarmPostBoard, SwarmPostBoardProgram, SwarmProposeSuggestion, SwarmProposeSuggestionProgram, SwarmPublishReport,
    SwarmPublishReportProgram, SwarmReadBoard, SwarmReadBoardProgram, SwarmReportAck, SwarmRequestArtifact,
    SwarmRequestArtifactAck, SwarmRequestArtifactProgram, SwarmSubmissionAck, SwarmSubmitArtifact,
    SwarmSubmitArtifactProgram, SwarmSubmitVerdict, SwarmSubmitVerdictProgram, SwarmSuggestionAck, SwarmVerdictAck,
};

#[cfg(feature = "bundle")]
aethereal_bloomery_program::bundle!(
    ListTreeProgram,
    ReadFileProgram,
    aethereal_bloomery_tree::programs::EditFile,
    SteeredEditFileProgram,
    aethereal_bloomery_tree::programs::DiffTrees,
    SearchTreeProgram,
    SubmitPatchProgram,
    InspectScreenProgram,
    TestScreenProgram,
    ReadDiagnosticsProgram,
    ReadHistoryProgram,
    DescribeSabiBaseProgram,
    ManageBoardProgram,
    ManageAgentsProgram,
    ManageGitLinksProgram,
    RequestBuildProgram,
    WaitForBuildProgram,
    BuildStatusProgram,
    DeployCrateProgram,
    CommitWorkspaceProgram,
    OpenBuildUiSandboxProgram,
    InspectUiSandboxProgram,
    CaptureUiSandboxProgram,
    SwarmReadBoardProgram,
    SwarmPostBoardProgram,
    SwarmSubmitArtifactProgram,
    SwarmSubmitVerdictProgram,
    SwarmProposeSuggestionProgram,
    SwarmPublishReportProgram,
    SwarmRequestArtifactProgram,
    ReadArtifactImageProgram
);
