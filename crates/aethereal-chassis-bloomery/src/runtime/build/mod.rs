//! Bloomery's Sabi build (ADR-0071), as its runtime stands it up: the WASI root and the build driver beside the
//! journal, [`SabiSeed`], which lays Sabi's toolchain and a base layer down as a launch begins (and incrementally
//! self-repacks stale prebuilt base bundles when launched against a local workspace), and [`BuildTools`],
//! the engine's `request_build` and `build_status`, which an agent calls to build a crate graph and read how it went
//! through `BuildView`. The modules a build linked go live through `publish_build`, a deploy of the commit they were
//! built from, which [`SourceTools`](crate::runtime::SourceTools) serves.
//!
//! ```text
//! SabiSeed ─ toolchain, base, heads ─> Journal ─> BuildView (Reactors)
//! BuildTools ─ BuildRequested ───────> Journal ─> BuildDriver ─ RunWasi ─> Wasi
//!                                              <─ StepCompleted, BuildCompleted / BuildFailed
//! SourceTools ─ PublishBytes { every deployed build's .wasm } ─> Library ─> live actors move onto them
//! ```

mod plan;
mod seed;
mod steering;
#[cfg(test)]
pub use seed::tests as seed_tests;
#[cfg(test)]
mod tests;
mod tools;

pub use seed::{
    AbiStamp, Appending as SeedAppending, BaseFreshness, BaseRepackOutcome, BaseRepackProgress, BaseRepacker,
    BaseRepackerConfig, BaseSource, BaseSourcesRef, Bundle, CheckBaseFreshness, FreshnessSource, HOST_ABI, Keeping,
    Laid, MOST_UNPACKED_BYTES, Paging, PrepareSabiSeed, Preparing, Programs, ProgramsFile, RepackSabiBase, Repacking,
    RunBaseRepack, SabiSeed, SabiSeedConfig, SabiSeedPrepared, SabiSeedReady, SabiSeedSettings, SeedBaseMetadata,
    SeedOutcome, SeedSource, SeedStage, Seeded, SetSource, ToolchainSource, WaitSabiSeed, gunzip, load,
    load_with_health, seeded, seeded_with_metadata,
};
pub use tools::{Appending, BuildTools, BuildToolsConfig, Querying, Reading};
