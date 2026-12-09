//! Bloomery's Sabi build (ADR-0071), as its runtime stands it up: the WASI root and the build driver beside the
//! journal, [`SabiSeed`], which lays Sabi's toolchain and a base layer down as a launch begins, and [`BuildTools`],
//! the engine's `request_build`, `build_status`, and `publish_build`, which an agent calls to build a crate graph, read
//! how it went through `BuildView`, and hot-reload the module it linked through the library.
//!
//! ```text
//! SabiSeed ─ toolchain, base, heads ─> Journal ─> BuildView (Reactors)
//! BuildTools ─ BuildRequested ───────> Journal ─> BuildDriver ─ RunWasi ─> Wasi
//!                                              <─ StepCompleted, BuildCompleted / BuildFailed
//! BuildTools ─ PublishBytes { the completed build's .wasm } ─> Library ─> live actors move onto it
//! ```

mod seed;
#[cfg(test)]
mod tests;
mod tools;

pub use seed::{
    Appending as SeedAppending, BaseSource, Keeping, Laid, MOST_UNPACKED_BYTES, Paging, PrepareSabiSeed, Preparing,
    Programs, ProgramsFile, SabiSeed, SabiSeedConfig, SabiSeedPrepared, SabiSeedSettings, SeedOutcome, SeedSource,
    SeedStage, Seeded, SysrootBundle, ToolchainSource, gunzip, load, seeded,
};
pub use tools::{Appending, BuildTools, BuildToolsConfig, Fetching, Publishing, Querying};
