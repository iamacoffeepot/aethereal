//! The frozen base layer a build compiles against: the standard library's crates and third-party crates, compiled
//! once and laid down as Sabi artifacts in the journal (ADR-0071).

use crate::SabiBlob;
use crate::repack::{RepackProcMacro, RepackRefusal};
use aethereal_bloomery_journal::Ref;
use aethereal_data::{Digest, Migrate, Plain, Str};
use alloc::vec::Vec;

/// Rustc crate name of Bloomery's drop-in `wasm32` test harness packed in a base bundle and substituted for the
/// sysroot's `test` crate on [`CrateType::Test`](crate::CrateType::Test) builds.
pub const TEST_HARNESS_CRATE_NAME: &str = "test";

/// Whether a [`BaseLayer`] carries Bloomery's drop-in `wasm32` `test` harness library.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.test_harness")]
pub enum TestHarness {
    /// No custom test harness is packed in this base layer.
    #[default]
    Absent,
    /// The drop-in `--crate-name test` library, packed as a one-library Sabi `LibrarySet`.
    Present(PrebuiltLibrary),
}

/// One prebuilt crate: its name, and the Sabi `LibrarySet` holding it alone.
///
/// Sabi's `Library` is no artifact of its own, only an element of a set, so a prebuilt crate is named by the set of one
/// library that holds it, as Sabi's own tools pack a crate they compiled.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.prebuilt_library")]
pub struct PrebuiltLibrary {
    /// The crate's name as its metadata states it, which a graph's [`DepTarget::Prebuilt`](crate::DepTarget) names.
    pub crate_name: Str,
    /// The Sabi digest of the framed `LibrarySet` holding exactly this crate.
    pub set: Digest,
}

/// The crates every build of one target compiles against, and every framed Sabi artifact they reach.
///
/// Every crate of a build is compiled against the whole base layer: each crate of the sysroot and each prebuilt
/// library, the ones it names directly given the names it uses for them, so rustc finds the rest as it resolves what
/// they depend on.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build.base_layer")]
pub struct BaseLayer {
    /// The target triple the base layer was compiled for, and every crate of a build with it is.
    pub triple: Str,
    /// The standard library's crates (`core`, `alloc`, `compiler_builtins`, ...), as they were packed.
    pub sysroot_libraries: Vec<PrebuiltLibrary>,
    /// Third-party crates a graph's crates name by [`DepTarget::Prebuilt`](crate::DepTarget).
    pub libraries: Vec<PrebuiltLibrary>,
    /// Optional drop-in `wasm32` `--crate-name test` harness library, kept separate from [`Self::libraries`] so
    /// non-test builds never see or link it.
    #[migrate(default)]
    pub test_harness: TestHarness,
    /// Every framed Sabi artifact the libraries' sets reach, their sets among them, so a build lays any of them out
    /// from the journal.
    pub artifacts: Vec<SabiBlob>,
}

impl BaseLayer {
    /// The name of each crate of the standard library it holds, as packed.
    #[must_use]
    pub fn sysroot_crate_names(&self) -> Vec<Str> {
        self.sysroot_libraries.iter().map(|library| library.crate_name.clone()).collect()
    }

    /// The name of each prebuilt third-party crate it holds, as a graph's
    /// [`DepTarget::Prebuilt`](crate::DepTarget) names it.
    #[must_use]
    pub fn prebuilt_crate_names(&self) -> Vec<Str> {
        self.libraries.iter().map(|library| library.crate_name.clone()).collect()
    }
}

/// One workspace crate's Merkle subtree digest recorded in a seeded base bundle's `.sources.toml` sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.base_crate_digest")]
pub struct BaseCrateDigest {
    /// Workspace-relative crate directory (forward slashes, e.g. `"crates/example-actor"`).
    pub path: Str,
    /// BLAKE3 Merkle subtree digest of the crate directory as packed in the base bundle.
    pub tree: Digest,
}

/// Health of the seeded Sabi base layer relative to the local workspace at startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.base_health")]
pub enum BaseHealth {
    /// The seeded base layer matches its packed workspace sources (or was seeded without a local workspace).
    #[default]
    Healthy,
    /// Incremental self-repack could not refresh the base bundle (for example because one or more workspace
    /// procedural macro crates changed on disk), so builds hitting stale crates require `cargo xtask pack-sabi-base`.
    Degraded {
        /// Structured refusal reason reported by incremental self-repack.
        refusal: RepackRefusal,
        /// Actionable detail explaining what changed and how to refresh the bundle.
        detail: Str,
    },
    /// Incremental self-repack failed at runtime and fell back to the existing ABI-compatible base bundle.
    RepackFailed {
        /// Error detail from the failed repack attempt.
        detail: Str,
    },
}

impl BaseHealth {
    /// Whether the seeded base layer is healthy.
    #[must_use]
    pub const fn is_healthy(&self) -> bool {
        matches!(self, Self::Healthy)
    }

    /// Stale workspace procedural macro directories reported by a degraded repack refusal, if any.
    #[must_use]
    pub fn stale_proc_macro_dirs(&self) -> &[Str] {
        match self {
            Self::Degraded { refusal: RepackRefusal::ProcMacroChanged { crates }, .. } => crates.as_slice(),
            Self::Healthy | Self::Degraded { .. } | Self::RepackFailed { .. } => &[],
        }
    }
}

/// Per-crate source baseline and health metadata recorded alongside a seeded [`BaseLayer`] (ADR-0071).
///
/// Stored under its own head (`build/base_sources`) rather than inside [`BaseLayer`] so existing journals remain
/// wire-compatible and content-addressed base layer artifacts stay unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build.base_sources")]
pub struct BaseSources {
    /// The [`BaseLayer`] artifact these crate digests and health describe.
    pub base: Ref<BaseLayer>,
    /// Workspace-relative crate directories and their Merkle subtree digests from `<bundle>.sources.toml`.
    pub crates: Vec<BaseCrateDigest>,
    /// Workspace procedural macro crates recorded in `<bundle>.sources.toml`'s `[repack]` recipe.
    pub proc_macros: Vec<RepackProcMacro>,
    /// Health of the seeded base layer.
    #[migrate(default)]
    pub health: BaseHealth,
}
