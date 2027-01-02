//! Bloomery's genesis vocabulary and views bundle: [`Release`], [`ReleaseVersion`], [`DeskRequested`],
//! [`GenesisView`], [`BuildView`], [`BranchView`], [`AgentView`], [`ProofView`], and `SessionView` (ADR-0065, ADR-0069, ADR-0071).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod agent;
mod branch;
mod build;
mod desk;
mod git;
mod links;
mod proof;
mod release;
mod review;
mod version;
mod view;

pub use aethereal_bloomery_git::{
    ConfigureGitRemote, GIT_VIEW_NAME, GitAction, GitActivitySnapshot, GitAnswer, GitErrorState, GitHeadActivity,
    GitHeadState, GitHeadTip, GitLinkPolicy, GitPhase, GitPullOutcome, GitPushOutcome, GitQuery, GitRemoteBinding,
    GitRemoteConfig, GitRemoteConfigured, GitRemoteRecord, GitRemoteRemoved, GitRemoteRemovedOutcome, GitRemoteStatus,
    GitRemoteStatusEntry, GitRemoteStatusOutcome, GitRemoteSummary, GitSecretBinding, GitSyncDirection, GitSyncState,
    GitSynced, HEADS_REF_PREFIX, HeadNames, NameReach, ParsedGitUrl, PullGitRemote, PushGitRemote, RemoveGitRemote,
    SubscribeGitActivity, SyncedNames, UnsubscribeGitActivity, check_syncable_head, is_syncable_head, is_tracking_head,
    normalize_remote_branch, parse_remote_url, tracking_head_for, validate_author_identity, validate_remote_config,
    validate_secret_name,
};
pub use aethereal_bloomery_program::{ACTIVE_STAGES, StageSet};
pub use agent::{
    AgentAnswer, AgentColonyEntry, AgentColonySnapshot, AgentConfig, AgentConfigChanged, AgentCreated, AgentDetail,
    AgentGeneration, AgentGenerationOpened, AgentId, AgentLastTurn, AgentModelChoice, AgentPatchClosed,
    AgentPatchLinked, AgentPhase, AgentPinned, AgentPrompted, AgentQuery, AgentRenamed, AgentRescoped, AgentRole,
    AgentRosterChanged, AgentRosterSnapshot, AgentRosterState, AgentSavedState, AgentScope, AgentSessionId,
    AgentSummary, AgentThoughtLevel, AgentTimelineItem, AgentView, DEFAULT_ACTIVE_LRU_CAP, HeadRef, LinkedPatch,
    ProjectId, StageId, SwarmRunId, agent_wire_session_id,
};
pub use branch::{
    BranchHead, BranchQuery, BranchSnapshot, BranchView, OWNED_BRANCH_SLOT, OwnedBranch, desk_branch, is_source_head,
};
pub use build::{
    BASE_LAYER, BASE_SOURCES, BuildAnalyseOutput, BuildDeployed, BuildEntry, BuildQuery, BuildSnapshot, BuildView,
    Deployment, SABI_TOOLCHAIN, StagePinLayer, StagePinned,
};
pub use desk::{
    BASELINE_SLOT, DeskId, DeskLife, DeskPrewarm, DeskRequested, DeskSession, DeskSessions, ElementSource,
    InspectedElement, PickPin, PinSource, PinTarget, PinViewer, ScreenOf, Stroke, ViewerPin, WORKSPACE_SLOT,
    format_attachment_badge, format_desk_prompt, format_desk_prompt_with_snippets, format_markup_prompt,
};
pub use git::GitView;
pub use links::{
    BranchLinks, LinkBranch, LinkRemoved, LinkStatus, LinkUpdated, ListLinks, ListedLink, SyncLink, SyncLinksOutcome,
    SyncedLink, UnlinkBranch,
};
pub use proof::{
    ProofCommitted, ProofQuery, ProofQueryOutput, ProofRequirementCheck, ProofTarget, ProofView, QueryProofs,
    RecordProof,
};
pub use release::{
    ACTIVE_REACTORS, BACKDROP_SCREEN, BRANCH_PREFIX, COLONY_PANEL_SCREEN, DEFAULT_SHELL_SCREEN, DEPLOYED_SOURCE,
    HISTORY_PANEL_SCREEN, MAIN_SOURCE, PROJECT_PREFIX, RELEASE_HEAD, Release, SETTINGS_PANEL_SCREEN, TREE_PROGRAMS_KEY,
    UPSTREAM_SOURCE,
};
pub use review::{
    PatchCloseOutcome, PatchClosed, PatchMergeChecked, PatchQueued, ReviewAnswer, ReviewCounts, ReviewFault,
    ReviewMainHead, ReviewPatchDetail, ReviewPatchLookup, ReviewPatchSummary, ReviewQuery, ReviewStagePin,
    ReviewSummary, ReviewView,
};
pub use version::{ReleaseVersion, VersionError};
pub use view::{ActiveAgentsHead, ActiveStagesHead, GenesisQuery, GenesisSnapshot, GenesisView};

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::views!(
    aethereal_bloomery_llm::SessionView,
    GenesisView,
    BuildView,
    BranchView,
    AgentView,
    ProofView,
    GitView,
    ReviewView
);
