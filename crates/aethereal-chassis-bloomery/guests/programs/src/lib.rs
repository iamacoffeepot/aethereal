//! Bloomery's genesis tools bundle (ADR-0064, ADR-0068, ADR-0069, ADR-0071):
//! - Shared core verb-first tools (12): `list_tree`, `search_tree`, `read_file`, `edit_file`, `diff_trees`,
//!   `sync_branch`, `build`, `inspect_screen`, `test_screen`, `read_diagnostics`, `read_history`, and
//!   `describe_sabi_base`, which lists the crates packed for guests.
//! - `Main` orchestrator tools (+3): `manage_board`, `manage_agents`, and `manage_git_links`.
//! - Plus shared host tool specs.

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
mod environment;
mod history;
mod inspect;
mod links;
mod list;
mod reactors;
mod read;
mod sabi_base;
mod search;
mod steer;
mod test;

pub use aethereal_bloomery_test::{
    IgnorePolicy, ListTests, RunTests, TestCaseOutcome, TestCaseRecord, TestItemMeta, TestList, TestReport,
};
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
    MergeBranch, MergeConflictInfo, MergeConflictKind, MergeConflictPolicy, MergeHow, SyncBranchInput,
    SyncBranchOutput, SyncBranchProgram, SyncBranchStatus, SyncFrom, WorkspaceCommitted,
};
pub use build::{
    ApplyTreeEdits, BuildBranch, BuildCrate, BuildCrateOutcome, BuildCrateOutput, BuildCrateTarget, BuildProgram,
    BuildPublished, BuildQueued, BuildStatus, BuildStatusProgram, BuildTimeout, DeployTarget, FilePatch,
    PlanCrateGraph, PlanMode, PublishBuild, RequestBuild, RequestBuildProgram, TreeEditsApplied, WaitForBuild,
    WaitForBuildProgram,
};
pub use deploy::{CrateDeployed, DeployCrate, DeployCrateProgram, DeployPin};
pub use environment::{
    CaptureEnvironmentImage, CaptureEnvironmentProgram, CaptureLongest, CloseEnvironmentInput, ClosedEnvironmentOutput,
    ControlEnvironmentStage, ControlStageActorTool, DEFAULT_ENVIRONMENT_HEIGHT_PIXELS, DEFAULT_ENVIRONMENT_SCALE,
    DEFAULT_ENVIRONMENT_WIDTH_PIXELS, DriveEnvironmentScreen, EnvironmentActorLogs, EnvironmentPinSelection,
    EnvironmentScreenInfo, EnvironmentStageCommand, InspectEnvironment, InspectEnvironmentProgram, InspectFocus,
    ListEnvironmentsInput, OpenBuildEnvironment, OpenBuildEnvironmentProgram, OpenScreenEnvironment, PointerTarget,
    ReadEnvironmentLogs, ScreenActorRef, ScreenTestStep, ScreenTestStepOutcome, ScreenTestTarget, TestScreenInput,
    TestScreenProgram, TestScreenReport, ToolOverlayFile,
};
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
pub use search::{NativeSearchTree, SearchTreeProgram};
pub use steer::{
    CheckSteeringCadence, EditSteeringOutcome, EvaluateBuildSteering, SteeredEditFileOutput, SteeredEditFileProgram,
    SteeringCadenceChecked,
};

pub use test::{
    ProofSeq, RunPolicy, RunTestsInput, RunTestsOutcome, RunTestsOutput, RunTestsProgram, TestBranch,
    TestFailureDetail, TestFilter, TestSuiteTarget, TestTimeout,
};

#[cfg(feature = "bundle")]
aethereal_bloomery_program::bundle!(
    ListTreeProgram,
    ReadFileProgram,
    aethereal_bloomery_tree::programs::EditFile,
    SteeredEditFileProgram,
    aethereal_bloomery_tree::programs::DiffTrees,
    SearchTreeProgram,
    BuildProgram,
    RunTestsProgram,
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
    SyncBranchProgram,
    OpenBuildEnvironmentProgram,
    InspectEnvironmentProgram,
    CaptureEnvironmentProgram
);
