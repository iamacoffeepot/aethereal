//! A step a plan hands out, and what a plan comes to.

use crate::BuildStage;
use aethereal_data::{Digest, Plain, Str};
use alloc::vec::Vec;

/// The BLAKE3 hash of each of Sabi's programs' `.wasm`, which a step's answer is named by beside its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.programs")]
pub struct Programs {
    /// `analyse.wasm`'s.
    pub analyse: Digest,
    /// `emit.wasm`'s.
    pub emit: Digest,
    /// `link.wasm`'s.
    pub link: Digest,
}

impl Programs {
    /// The digest of the program `stage` runs.
    #[must_use]
    pub const fn of(&self, stage: BuildStage) -> Digest {
        match stage {
            BuildStage::Analyse => self.analyse,
            BuildStage::Emit => self.emit,
            BuildStage::Link => self.link,
        }
    }
}

/// One run a plan needs: `module` on the framed `input`, which with everything it reaches is in the plan's store.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.step")]
pub struct Step {
    /// The plan's number for it, which its answer is handed back with.
    pub id: u32,
    /// The program it runs.
    pub stage: BuildStage,
    /// The crate it runs for.
    pub crate_name: Str,
    /// Which unit of the crate it runs for.
    pub unit_name: Str,
    /// The BLAKE3 hash of the program's `.wasm`.
    pub module: Digest,
    /// The Sabi digest of its framed input.
    pub input: Digest,
}

/// Why a build did not link its target.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.failure")]
pub struct Failure {
    /// The crate it failed on, or the target when no crate's step failed.
    pub crate_name: Str,
    /// The step whose result says so, when a step's does.
    pub step: Option<u32>,
    /// What went wrong.
    pub detail: Str,
    /// Every crate's diagnostics up to the failure, rendered.
    pub diagnostics: Str,
}

/// Where a plan stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.outcome")]
pub enum Outcome {
    /// It has more to do.
    Building,
    /// It failed.
    Failed(Failure),
    /// It linked its target.
    Linked {
        /// The module's raw `.wasm`.
        wasm: Vec<u8>,
        /// Every crate's diagnostics, rendered.
        diagnostics: Str,
    },
}
