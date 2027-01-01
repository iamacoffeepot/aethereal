//! Where each crate of a plan stands.

use crate::CrateType;
use aethereal_data::{Digest, Plain, Str};
use alloc::vec::Vec;

/// One codegen unit of a crate.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.unit")]
pub enum Unit {
    /// Its emit has not been handed out.
    Waiting {
        /// The framed `UnitIr`, which is emit's input.
        unit: Digest,
    },
    /// Its emit is out as this step.
    Emitting {
        /// The framed `UnitIr`.
        unit: Digest,
        /// The step.
        step: u32,
    },
    /// Its emit answered this framed `EmitResult`, not yet read.
    Answered {
        /// The framed `EmitResult`.
        result: Digest,
        /// The step.
        step: u32,
    },
    /// It is this framed object.
    Object(Digest),
}

/// What a crate's analysis said, kept while its units are emitted and it is linked or packed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.compiled")]
pub struct Compiled {
    /// The framed `LibrarySet` it was compiled against.
    pub set: Digest,
    /// Its framed `AnalyseResult`, read again for what the linker must know.
    pub result: Digest,
    /// Its framed `CrateMetadata`.
    pub metadata: Digest,
}

/// Where a crate stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.crate_stage")]
pub enum CrateStage {
    /// Its analysis waits on what it depends on.
    Waiting,
    /// Its analysis is out as this step.
    Analysing {
        /// The framed `LibrarySet` it is compiled against.
        set: Digest,
        /// The step.
        step: u32,
    },
    /// Its analysis answered this framed `AnalyseResult`, not yet read.
    Analysed {
        /// The framed `LibrarySet` it was compiled against.
        set: Digest,
        /// The framed `AnalyseResult`.
        result: Digest,
        /// The step.
        step: u32,
    },
    /// It compiled, and its units are emitted.
    Emitting {
        /// What its analysis said.
        compiled: Compiled,
        /// Each unit, in its analysis's order.
        units: Vec<Unit>,
    },
    /// Its link is out as this step.
    Linking {
        /// What its analysis said.
        compiled: Compiled,
        /// The step.
        step: u32,
    },
    /// Its link answered this framed `LinkResult`, not yet read.
    Linked {
        /// What its analysis said.
        compiled: Compiled,
        /// The framed `LinkResult`.
        result: Digest,
        /// The step.
        step: u32,
    },
    /// A library, packed with its objects for the crates that link it.
    Packed {
        /// What its analysis said.
        compiled: Compiled,
        /// Its objects, in unit order.
        objects: Vec<Digest>,
    },
    /// A procedural macro, linked as this framed module.
    Macro {
        /// What its analysis said.
        compiled: Compiled,
        /// The framed `Module`.
        program: Digest,
    },
}

impl CrateStage {
    /// What its analysis said, once it compiled.
    #[must_use]
    pub const fn compiled(&self) -> Option<&Compiled> {
        match self {
            Self::Emitting { compiled, .. }
            | Self::Linking { compiled, .. }
            | Self::Linked { compiled, .. }
            | Self::Packed { compiled, .. }
            | Self::Macro { compiled, .. } => Some(compiled),
            Self::Waiting | Self::Analysing { .. } | Self::Analysed { .. } => None,
        }
    }
}

/// One crate of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.planned_crate")]
pub struct Crate {
    /// Its index in the graph.
    pub index: u32,
    /// Its name in the graph.
    pub name: Str,
    /// The name rustc gives it.
    pub rustc_name: Str,
    /// Its root file, from its source root.
    pub root_file: Str,
    /// Its framed `SourceTree`.
    pub source: Digest,
    /// Its framed `Options`.
    pub options: Digest,
    /// What this crate is compiled as (`Rlib`, `ProcMacro`, `Cdylib`, or `Test`).
    pub crate_type: CrateType,
    /// The positions in the plan of the crates of the graph it depends on directly, each with the name it uses for
    /// it.
    pub deps: Vec<(u32, Str)>,
    /// The prebuilt crates it names, each by its framed one-library set with the name it uses for it.
    pub prebuilt_deps: Vec<(Digest, Str)>,
    /// The positions in the plan of every crate of the graph it reaches, in plan order.
    pub reaches: Vec<u32>,
    /// Where it stands.
    pub stage: CrateStage,
}
