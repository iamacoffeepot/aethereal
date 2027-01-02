//! What a build is recorded in the journal as: the toolchain and the frozen base layer it is built with, the crate graph
//! it builds, and the events of each build and its steps (ADR-0063, ADR-0071).

mod base;
mod events;
mod graph;
mod review;
mod steering;
mod toolchain;

pub use base::{
    BaseCrateDigest, BaseHealth, BaseLayer, BaseSources, PrebuiltLibrary, TEST_HARNESS_CRATE_NAME, TestHarness,
};
pub use events::{BuildCompleted, BuildFailed, BuildRequested, BuildStage, StepCompleted, StepFailed};
pub use graph::{BuildGraph, CrateDep, CrateNode, CrateType, DepTarget, EnvVar, GraphError, Order};
pub use review::{
    AudioComparison, CritiqueVerdict, DomainReviewAttached, DomainReviewCard, MetricStatus, PatchCommitRef,
    PatchDeployLayer, PatchDeployPin, PatchDiffStats, PatchPinKind, PatchTreeRef, ProjectRosterChanged,
    ProjectRosterState, ReviewCritique, ReviewDomain, ReviewMetric, VisualComparison, blob_ref_from_digest,
};
pub use steering::{
    AttentionFrameId, AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict,
    AttentionVerdictRecorded, CostEntrySummary, CostProofTier, CostSummary, EditSteeringOutcome, SteeringCadence,
    SteeringCadenceChanged, TrajectoryPhase,
};
pub use toolchain::{SabiBlob, SabiToolchain};
