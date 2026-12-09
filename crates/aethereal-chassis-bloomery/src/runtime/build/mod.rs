//! Bloomery's Sabi build (ADR-0071), as its runtime stands it up: the WASI root and the build driver beside the
//! journal, [`SabiSeed`], which lays Sabi's toolchain and a base layer down as a launch begins, and [`BuildTools`],
//! the engine's `request_build` and `build_status`, which an agent calls to build a crate graph and read how it went
//! through `BuildView`.
//!
//! ```text
//! SabiSeed ─ toolchain, base, heads ─> Journal ─> BuildView (Reactors)
//! BuildTools ─ BuildRequested ───────> Journal ─> BuildDriver ─ RunWasi ─> Wasi
//!                                              <─ StepCompleted, BuildCompleted / BuildFailed
//! ```

mod seed;
#[cfg(test)]
mod tests;
mod tools;

pub use seed::{
    Appending as SeedAppending, BaseSource, Keeping, Laid, LaidBase, Paging, PrepareSabiSeed, Preparing, Programs,
    ProgramsFile, SabiSeed, SabiSeedConfig, SabiSeedPrepared, SabiSeedSettings, SeedOutcome, SeedSource, SeedStage,
    Seeded, SysrootBundle, ToolchainSource, lay_base, load, seeded,
};
pub use tools::{Appending, BuildTools, BuildToolsConfig, Querying};
