//! A program's identity and determinism, and the journal events that record each run of one (ADR-0064, §2).
//!
//! A run is requested by a [`Requested`] entry and ends in at most one terminal entry caused by it
//! (`Cause::Entry(request)`): a [`Transition`] when it ran, a [`Memoized`] when an earlier run's result is reused, or a
//! [`Fault`] when it failed.

use crate::ProgramName;
use aethereal_data::Plain;
use aethereal_journal::{Blob, ErasedRef, Ref, Seq};
use alloc::string::String;

/// One program inside a compiled bundle, by content: the bundle's `.wasm` bytes as a blob, and the program's name in it
/// (ADR-0064).
///
/// A change to the bundle's code is a change of its digest, so a reference to a program names the exact code it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.program.ref")]
pub struct ProgramRef {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
    /// The program's name in its bundle.
    pub name: ProgramName,
}

/// A program's determinism contract (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.mode")]
pub enum Mode {
    /// Deterministic over its program, its input, and the immutable artifacts it reads: its result is reused for the
    /// same program and input.
    Pure,
    /// Not deterministic, or calls on capabilities its host mediates: it runs each time it is asked.
    Sampled,
}

/// A request to run `program` on `input` (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.requested")]
pub struct Requested {
    /// The program to run.
    pub program: ProgramRef,
    /// The artifact it runs on.
    pub input: ErasedRef,
}

/// A run of a [`Requested`] entry that finished, caused by it (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.transition")]
pub struct Transition {
    /// The program that ran.
    pub program: ProgramRef,
    /// The artifact it ran on.
    pub input: ErasedRef,
    /// The artifact it made.
    pub result: ErasedRef,
}

/// A [`Requested`] entry of a pure program answered by an earlier run's result, caused by it (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.memoized")]
pub struct Memoized {
    /// The program asked for.
    pub program: ProgramRef,
    /// The artifact it was asked to run on.
    pub input: ErasedRef,
    /// The earlier run's result, reused.
    pub result: ErasedRef,
    /// The position of the [`Transition`] whose result is reused.
    pub of: Seq,
}

/// A run of a [`Requested`] entry that failed, caused by it (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.fault")]
pub struct Fault {
    /// The program asked for.
    pub program: ProgramRef,
    /// The artifact it was asked to run on.
    pub input: ErasedRef,
    /// Why it failed.
    pub reason: FaultReason,
    /// What failed, for a reader: cut to the driver's bound on a character's boundary.
    pub detail: String,
}

/// Why a run failed (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.program.fault_reason")]
pub enum FaultReason {
    /// The bundle's blob is not in the journal.
    BundleMissing,
    /// The bundle is not a program module: it does not compile, imports something, lacks an export, or its
    /// `aethereal.programs` section does not read.
    BundleInvalid,
    /// The bundle declares no program of the name.
    UnknownProgram,
    /// The input artifact is not in the journal.
    InputMissing,
    /// The input artifact is not of the kind the program takes.
    InputType,
    /// The input artifact's bytes do not read as the kind the program takes.
    InputDecode,
    /// The program asked for an effect its mode or its host does not allow.
    DisallowedEffect,
    /// The program staged an artifact its result does not reach.
    OrphanStaged,
    /// The program ran out of its fuel.
    OutOfFuel,
    /// The program asked for more memory than it may have.
    OutOfMemory,
    /// The program trapped.
    Trapped,
    /// The run was cut off by a stop or a restart before it ended.
    Interrupted,
    /// The program said it failed.
    Failed,
}
