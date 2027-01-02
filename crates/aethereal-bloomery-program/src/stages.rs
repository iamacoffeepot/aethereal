//! Deployed stage bundle set and journal head shared across Bloomery views, stages, and host runtimes
//! (Bloomery ADR-0003).

use aethereal_bloomery_journal::{Blob, Head, Ref, Symbol};
use aethereal_data::{FixedStr, Plain};
use alloc::collections::BTreeMap;

/// Journal head pointing to the deployed [`StageSet`] (mirroring `reactors/active` for `ReactorSet`).
pub const ACTIVE_STAGES: Head<StageSet> = Head::new(Symbol::new("stages/active"));

/// Deployed stage `.wasm` bundles at [`ACTIVE_STAGES`] (Bloomery ADR-0003).
///
/// Stores only content-addressed `.wasm` [`Ref<Blob>`] entries; stage metadata is parsed directly from each module's
/// `bloomery.stages` and `aethereal.declared` custom sections so the set can never drift from its binaries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_set")]
pub struct StageSet {
    /// Deployed stage `.wasm` bundles keyed by crate or bundle identifier.
    pub bundles: BTreeMap<FixedStr<64>, Ref<Blob>>,
}
