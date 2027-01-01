//! The events of a build: its request, each step it ran or took from the journal, and how it ended.

use crate::{BaseLayer, BuildGraph, SabiBlob, SabiToolchain};
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Digest, Migrate, Plain, Str};
use alloc::vec::Vec;

/// Build the crate `target` of `graph` from `tree`, with `toolchain` over `base`. The build is named by the position
/// of this entry, which every event of it names as its `build`, and is caused by.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build.requested")]
pub struct BuildRequested {
    /// The crate built: the graph's target.
    pub target: Str,
    /// The tree the crates' sources are read from.
    pub tree: Ref<Tree>,
    /// Sabi's programs.
    pub toolchain: Ref<SabiToolchain>,
    /// The prebuilt crates compiled against.
    pub base: Ref<BaseLayer>,
    /// The crates.
    pub graph: Ref<BuildGraph>,
}

/// Which of Sabi's programs a step runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.build.stage")]
pub enum BuildStage {
    /// `analyse.wasm`, on one crate.
    Analyse,
    /// `emit.wasm`, on one codegen unit.
    Emit,
    /// `link.wasm`, on the target.
    Link,
}

/// A step ran to a result its build went on with. A later step of the same module on the same input is taken from
/// here rather than run, whichever build asks it, as a run's answer is named by the digests of its module and its input
/// alone (ADR-0071).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build.step_completed")]
pub struct StepCompleted {
    /// The build that ran it.
    pub build: Seq,
    /// The program it ran.
    pub stage: BuildStage,
    /// The crate it ran for.
    pub crate_name: Str,
    /// Which unit of the crate it ran for: the crate's name for an analysis or a link, `unit-<n>` for its `n`th
    /// codegen unit.
    pub unit_name: Str,
    /// The BLAKE3 hash of the module's `.wasm`.
    pub module_digest: Digest,
    /// The Sabi digest of the framed input it ran on.
    pub input_digest: Digest,
    /// The framed result it left at `/out/result`.
    pub result: Ref<Blob>,
    /// Each framed artifact it left in `/out/staged`.
    pub staged: Vec<SabiBlob>,
}

/// A step did not come to a result its build could go on with: its run faulted or exited non-zero, what it left broke
/// Sabi's contract, or its result says the crate did not compile, a unit could not be lowered, or the link failed.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build.step_failed")]
pub struct StepFailed {
    /// The build that ran it.
    pub build: Seq,
    /// The program it ran.
    pub stage: BuildStage,
    /// The crate it ran for.
    pub crate_name: Str,
    /// Which unit of the crate it ran for, as [`StepCompleted::unit_name`].
    pub unit_name: Str,
    /// The BLAKE3 hash of the module's `.wasm`.
    pub module_digest: Digest,
    /// The Sabi digest of the framed input it ran on.
    pub input_digest: Digest,
    /// What went wrong.
    pub detail: Str,
}

/// A build linked its target.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build.completed")]
pub struct BuildCompleted {
    /// The build.
    pub build: Seq,
    /// The crate it linked.
    pub target: Str,
    /// The linked module's raw `.wasm`.
    pub wasm: Ref<Blob>,
    /// Every crate's diagnostics, rendered as rustc renders them: its warnings.
    pub diagnostics: Str,
    /// How many of its steps it took from the journal.
    pub cached_steps: u32,
    /// How many of its steps it ran.
    pub ran_steps: u32,
}

/// A build did not link its target.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.build.failed")]
pub struct BuildFailed {
    /// The build.
    pub build: Seq,
    /// The crate it built.
    pub target: Str,
    /// The crate it failed on, or the target when it failed before any crate's step.
    pub failed_crate: Str,
    /// What went wrong.
    pub detail: Str,
    /// Every crate's diagnostics up to the failure, the failing crate's last, rendered as rustc renders them.
    pub diagnostics: Str,
}
