//! Bloomery's Sabi build (ADR-0071): a crate graph compiled to a module by Sabi's `analyse.wasm`, `emit.wasm`, and
//! `link.wasm`, each run through the WASI root, and each run's answer memoized in the journal by the digests of its
//! module and its input.
//!
//! A build is requested by journaling a [`BuildRequested`]: the [`Tree`](aethereal_bloomery_tree::Tree) its sources are
//! read from, the [`SabiToolchain`] it runs, the [`BaseLayer`] of prebuilt crates it compiles against, and the
//! [`BuildGraph`] of crates it compiles. Each step it runs or takes from the journal is recorded as a
//! [`StepCompleted`] or [`StepFailed`], and the build ends as a [`BuildCompleted`] holding the linked module's `.wasm`,
//! or a [`BuildFailed`] holding the diagnostics that say why.
//!
//! The crate's core is pure and `#![no_std]`: the journal vocabulary; [`BuildMemo`] and [`BuildProgress`], folds of
//! the log from `&Entry` alone; Sabi's framing, in [`sabi`], byte for byte as `sabi_contracts` writes it; `WRB1`
//! library bundles in [`bundle`]; incremental base-bundle self-repack planning in [`repack`]; the [`Plan`] of one
//! build, a state machine over its crate graph that hands out each step as it is ready and reads each result;
//! [`gather`], which reads a request's inputs from the journal's artifacts; and [`lay_base`], which lays a
//! [`BaseLayer`] out from the sysroot's `LibrarySet`. The optional `sidecar` feature adds `.sources.toml` and
//! `Cargo.lock` parsing/rendering in [`sidecar`]. The default `host` feature adds [`BuildDriver`], the root that
//! follows the journal and runs each requested build's steps through the WASI root. Without it the crate depends on
//! neither the actor runtime nor the substrate, so a guest's view of a build reads it.

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(feature = "host"),
    allow(rustdoc::broken_intra_doc_links, reason = "the driver, named above, is the `host` feature's")
)]

extern crate alloc;
#[cfg(any(test, feature = "host", feature = "sidecar"))]
extern crate std;

pub mod bundle;
mod fold;
#[cfg(feature = "host")]
mod host;
mod lay;
mod load;
mod plan;
pub mod repack;
pub mod sabi;
#[cfg(test)]
mod samples;
#[cfg(feature = "sidecar")]
pub mod sidecar;
mod vocabulary;

pub use bundle::{BUNDLE_MAGIC, Bundle};
pub use fold::{BuildMemo, BuildProgress, BuildRecord, BuildStatus, CachedStep, FailedStep, StepKey};
#[cfg(feature = "host")]
pub use host::{
    BuildDriver, BuildDriverSettings, SabiDischarge, SabiEvaluation, SabiEvaluator, SabiPatchInput,
    TrackedFrameFeatures, Unfit,
};
pub use lay::{LaidBase, lay_base};
pub use load::{Artifact, Gathered, Modules, Ready, gather};
pub use plan::{Advanced, Compiled, Crate, CrateStage, Failure, Inputs, Outcome, Plan, Programs, Step, Unit};
pub use sabi::{
    BuildAnalyseStep, BuildSabiArtifacts, PendingOutputReads, SabiOutputSlot, decode_sabi_blob_text, plan_output_reads,
};
pub use vocabulary::{
    AttentionFrameId, AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict,
    AttentionVerdictRecorded, AudioComparison, BaseCrateDigest, BaseHealth, BaseLayer, BaseSources, BuildCompleted,
    BuildFailed, BuildGraph, BuildRequested, BuildStage, CostEntrySummary, CostProofTier, CostSummary, CrateDep,
    CrateNode, CrateType, CritiqueVerdict, DepTarget, DomainReviewAttached, DomainReviewCard, EditSteeringOutcome,
    EnvVar, GraphError, MetricStatus, Order, PatchCommitRef, PatchDeployLayer, PatchDeployPin, PatchDiffStats,
    PatchPinKind, PatchTreeRef, PrebuiltLibrary, ProjectRosterChanged, ProjectRosterState, ReviewCritique,
    ReviewDomain, ReviewMetric, SabiBlob, SabiToolchain, SteeringCadence, SteeringCadenceChanged, StepCompleted,
    StepFailed, TEST_HARNESS_CRATE_NAME, TestHarness, TrajectoryPhase, VisualComparison, blob_ref_from_digest,
};

use aethereal_bloomery_journal::BYTES_PER_WRITTEN;
use aethereal_data::{Budget, DecodeError, Plain, from_bytes};

/// The `T` that the plain bytes `bytes` are, read within the journal's budget for what a value read back allocates.
///
/// # Errors
///
/// Why the bytes do not read as a `T`, or would allocate past the budget.
pub(crate) fn unpack<T: Plain>(bytes: &[u8]) -> Result<T, DecodeError> {
    from_bytes::<T>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
}
