//! Host [`Viewers`] re-exports from [`aethereal_bloomery_stage`] and end-to-end integration tests
//! (Bloomery ADR-0003, ADR-0004).

#[cfg(all(test, feature = "bundled"))]
mod tests;

pub use aethereal_bloomery_stage::{
    AwaitStageSet, PrefsPath, StageSetSettled, StandaloneViewers, Viewers, ViewersConfig, ViewersSettings, inspect,
    prefs, registry, watch,
};
