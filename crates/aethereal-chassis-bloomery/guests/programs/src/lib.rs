//! Bloomery's genesis tools bundle: the tree tools `list_tree`, `read_file`, `edit_file`, `diff_trees`, and
//! `search_tree`
//! (ADR-0064, ADR-0068); the board's `list_screens`, `pin_screen`, `unpin_screen`, and `reorder_screen`
//! ([`BoardScreens`], [`PinScreenProgram`], [`UnpinScreenProgram`], [`ReorderScreenProgram`]), called through the
//! engine's tools effect; the build's `plan_crate_graph`, `request_build`, `build_status`, and `publish_build`
//! ([`PlanCrateGraphProgram`], [`RequestBuildProgram`], [`BuildStatusProgram`], [`PublishBuildProgram`]); and the
//! branches' `list_branches`, `create_branch`, `commit_workspace`, and `merge_branch` ([`ListBranchesProgram`],
//! [`CreateBranchProgram`], [`CommitWorkspaceProgram`], [`MergeBranchProgram`]), called the same way (ADR-0071).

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
    AgentSnapshotList, AgentSpawned, AgentToolSnapshot, AgentTranscript, AgentTranscriptEntry, ListAgents,
    ListAgentsProgram, ReadAgentTranscript, ReadAgentTranscriptProgram, SpawnAgent, SpawnAgentProgram,
};
pub use board::{BoardScreens, InspectScreenProgram, PinScreenProgram, ReorderScreenProgram, UnpinScreenProgram};
pub use branch::{
    BranchMerged, CommitWorkspace, CommitWorkspaceProgram, CreateBranch, CreateBranchProgram, ListBranches,
    ListBranchesProgram, MergeBranch, MergeBranchProgram, MergeHow, WorkspaceCommitted,
};
pub use build::{
    BuildPublished, BuildQueued, BuildStatus, BuildStatusProgram, DeployTarget, PlanCrateGraph, PlanCrateGraphProgram,
    PublishBuild, PublishBuildProgram, RequestBuild, RequestBuildProgram, WaitForBuild, WaitForBuildProgram,
};
pub use deploy::{CrateDeployed, DeployCrate, DeployCrateProgram, DeployPin};
pub use history::{
    CommitLogProgram, HistoryCommitLogInput, HistoryReadFileAtInput, HistoryShowCommitInput, ReadFileAtProgram,
    ShowCommitProgram,
};
pub use inspect::{
    ActorLogsProgram, CaptureFrameProgram, EngineStatsProgram, ReadRecentProgram, RecentStallsProgram,
    RenderStatsProgram,
};
pub use links::{LinkBranchProgram, ListLinksProgram, SyncLinkProgram, UnlinkBranchProgram};
pub use sandbox::{
    CaptureUiSandboxProgram, CloseUiSandboxProgram, DriveUiSandboxProgram, InspectUiSandboxProgram,
    ListUiSandboxesProgram, OpenBuildUiSandbox, OpenBuildUiSandboxProgram, OpenUiSandboxProgram,
};
pub use search::{NativeSearchTree, SearchTreeProgram};
pub use steer::{
    CheckSteeringCadence, EditSteeringOutcome, EvaluateBuildSteering, SteeredEditFileOutput, SteeredEditFileProgram,
    SteeringCadenceChecked,
};
pub use submit::{
    ApplyTreeEdits, AttentionDischargeInput, EditAndPreview, EditAndPreviewOutput, EditAndPreviewProgram, EnqueuePatch,
    FilePatch, PatchEnqueued, PatchSubmitted, SubmitPatch, SubmitPatchProgram, TreeEditsApplied,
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
    aethereal_bloomery_tree::programs::ListTree,
    aethereal_bloomery_tree::programs::ReadFile,
    aethereal_bloomery_tree::programs::EditFile,
    SteeredEditFileProgram,
    aethereal_bloomery_tree::programs::DiffTrees,
    SearchTreeProgram,
    BoardScreens,
    InspectScreenProgram,
    PinScreenProgram,
    UnpinScreenProgram,
    ReorderScreenProgram,
    PlanCrateGraphProgram,
    RequestBuildProgram,
    WaitForBuildProgram,
    BuildStatusProgram,
    PublishBuildProgram,
    DeployCrateProgram,
    SubmitPatchProgram,
    EditAndPreviewProgram,
    ListBranchesProgram,
    CreateBranchProgram,
    CommitWorkspaceProgram,
    MergeBranchProgram,
    ListLinksProgram,
    LinkBranchProgram,
    SyncLinkProgram,
    UnlinkBranchProgram,
    CommitLogProgram,
    ShowCommitProgram,
    ReadFileAtProgram,
    ReadRecentProgram,
    ActorLogsProgram,
    CaptureFrameProgram,
    EngineStatsProgram,
    RenderStatsProgram,
    RecentStallsProgram,
    OpenUiSandboxProgram,
    OpenBuildUiSandboxProgram,
    InspectUiSandboxProgram,
    DriveUiSandboxProgram,
    CaptureUiSandboxProgram,
    CloseUiSandboxProgram,
    ListUiSandboxesProgram,
    SpawnAgentProgram,
    ListAgentsProgram,
    ReadAgentTranscriptProgram,
    SwarmReadBoardProgram,
    SwarmPostBoardProgram,
    SwarmSubmitArtifactProgram,
    SwarmSubmitVerdictProgram,
    SwarmProposeSuggestionProgram,
    SwarmPublishReportProgram,
    SwarmRequestArtifactProgram,
    ReadArtifactImageProgram
);
