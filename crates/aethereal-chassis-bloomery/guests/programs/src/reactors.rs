//! Tool specifications for live reactor/view introspection (`inspect_reactors`) and hot-deploying rebuilt
//! `views.wasm`, `reactors.wasm`, and `programs.wasm` bundles (`deploy_reactors`).

use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_reactor::{ReactorName, ReactorSet, ReactorsSnapshot, ViewName};
use aethereal_bloomery_views::Release;
use aethereal_data::Plain;
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Inspects Bloomery's live `Reactors` root: active `ReactorSet`, journal read/barrier positions, deployed views
/// (folded sequence, lag, serving version, and shadow-warming cutover state), deployed reactors (readiness and
/// pending cutover views), and any in-flight reactions.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.inspect_reactors")]
#[tool(name = "inspect_reactors", output = ReactorsSnapshot)]
pub struct InspectReactorsTool {}

/// Hot-deploys rebuilt `views`, `reactors`, and/or `programs` `.wasm` bundles from completed Sabi build positions
/// into Bloomery's live `reactors/active` (`ReactorSet`) and `bloomery/release` (`Release`) heads.
///
/// Validates each bundle's manifest (`bloomery.views`, `bloomery.reactors`, or `bloomery.programs`) before committing
/// a single atomic journal batch so `Reactors` shadow-warms new views and atomically swaps with zero downtime, and
/// live sessions upgrade to the new `programs` bundle via `ProgramBundleUpgraded`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.deploy_reactors")]
#[tool(output = ReactorsDeployed)]
pub struct DeployReactors {
    /// Completed Sabi build sequence whose linked `.wasm` is a `views` bundle (`bloomery.views`).
    pub views_build: Option<u64>,
    /// Completed Sabi build sequence whose linked `.wasm` is a `reactors` bundle (`bloomery.reactors`).
    pub reactors_build: Option<u64>,
    /// Completed Sabi build sequence whose linked `.wasm` is a `programs` bundle (`bloomery.programs`).
    pub programs_build: Option<u64>,
}

/// Outcome of a committed `deploy_reactors` batch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactors_deployed")]
pub struct ReactorsDeployed {
    /// First journal entry sequence of the committed deploy batch.
    pub seq: Seq,
    /// Views updated in `ReactorSet::views` (shadow-warming / swapping asynchronously in `Reactors`).
    pub views_updated: Vec<ViewName>,
    /// Reactors updated in `ReactorSet::reactors`.
    pub reactors_updated: Vec<ReactorName>,
    /// Whether `Release::programs["tree"]` was updated and `ProgramBundleUpgraded` emitted.
    pub programs_updated: bool,
    /// New `ReactorSet` artifact ref written to `reactors/active`, if views or reactors were updated.
    pub reactors_set: Option<Ref<ReactorSet>>,
    /// New `Release` artifact ref written to `bloomery/release`, if a `Release` head existed and changed.
    pub release: Option<Ref<Release>>,
}
