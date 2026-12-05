//! A program's identity and determinism, and the journal events that record each run of one (ADR-0064, §2).
//!
//! A run is requested by a [`Requested`] entry and ends in at most one terminal entry caused by it
//! (`Cause::Entry(request)`): a [`Transition`] when it ran, a [`Memoized`] when an earlier run's result is reused, or a
//! [`Fault`] when it failed.
//!
//! The events hold erased references, so a driver and the folds read the runs of programs whose kinds they were never
//! built with. A caller that knows the program names its input and result typed through the `*_for::<P>()` helpers,
//! which check the event is of `P`, by its name, and each reference of `P`'s kind.

use crate::{Program, ProgramName};
use aethereal_data::{Key, Kind, Plain};
use aethereal_mobius_journal::{Blob, ErasedRef, Ref, Seq};
use alloc::string::String;

/// One program inside a compiled bundle, by content: the bundle's `.wasm` bytes as a blob, and the program's name in it
/// (ADR-0064).
///
/// A change to the bundle's code is a change of its digest, so a reference to a program names the exact code it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.mobius.program.ref")]
pub struct ProgramRef {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
    /// The program's name in its bundle.
    pub name: ProgramName,
}

/// A set of program references, or a map keyed by them, is written in the order of their bundle, then their name.
impl Key for ProgramRef {}

impl ProgramRef {
    /// The program `P` in the bundle `bundle`.
    #[must_use]
    pub const fn of<P: Program>(bundle: Ref<Blob>) -> Self {
        Self { bundle, name: P::NAME }
    }
}

/// `reference` typed as a `K`, when `program` is named as `P` is, and `reference` is to a `K`.
fn typed_for<P: Program, K: Kind>(program: &ProgramRef, reference: ErasedRef) -> Option<Ref<K>> {
    if program.name != P::NAME {
        return None;
    }

    reference.typed::<K>()
}

/// A program's determinism contract (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.mode")]
pub enum Mode {
    /// Deterministic over its program, its input, and the immutable artifacts it reads: its result is reused for the
    /// same program and input.
    Pure,
    /// Not deterministic, or calls on capabilities its host mediates: it runs each time it is asked.
    Sampled,
}

/// A request to run `program` on `input` (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.requested")]
pub struct Requested {
    /// The program to run.
    pub program: ProgramRef,
    /// The artifact it runs on.
    pub input: ErasedRef,
}

impl Requested {
    /// The request to run `P` of the bundle `bundle` on `input`.
    #[must_use]
    pub const fn for_program<P: Program>(bundle: Ref<Blob>, input: Ref<P::Input>) -> Self {
        Self { program: ProgramRef::of::<P>(bundle), input: input.erase() }
    }

    /// Its input, typed: none when it does not ask for `P`, or its input is not `P`'s kind.
    #[must_use]
    pub fn input_for<P: Program>(&self) -> Option<Ref<P::Input>> {
        typed_for::<P, P::Input>(&self.program, self.input)
    }
}

/// A run of a [`Requested`] entry that finished, caused by it (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.transition")]
pub struct Transition {
    /// The program that ran.
    pub program: ProgramRef,
    /// The artifact it ran on.
    pub input: ErasedRef,
    /// The artifact it made.
    pub result: ErasedRef,
}

impl Transition {
    /// Its input, typed: none when it is not a run of `P`, or its input is not `P`'s kind.
    #[must_use]
    pub fn input_for<P: Program>(&self) -> Option<Ref<P::Input>> {
        typed_for::<P, P::Input>(&self.program, self.input)
    }

    /// Its result, typed: none when it is not a run of `P`, or its result is not `P`'s kind.
    #[must_use]
    pub fn result_for<P: Program>(&self) -> Option<Ref<P::Result>> {
        typed_for::<P, P::Result>(&self.program, self.result)
    }
}

/// A [`Requested`] entry of a pure program answered by an earlier run's result, caused by it (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.memoized")]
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

impl Memoized {
    /// Its input, typed: none when it is not an answer for `P`, or its input is not `P`'s kind.
    #[must_use]
    pub fn input_for<P: Program>(&self) -> Option<Ref<P::Input>> {
        typed_for::<P, P::Input>(&self.program, self.input)
    }

    /// Its result, typed: none when it is not an answer for `P`, or its result is not `P`'s kind.
    #[must_use]
    pub fn result_for<P: Program>(&self) -> Option<Ref<P::Result>> {
        typed_for::<P, P::Result>(&self.program, self.result)
    }
}

/// A run of a [`Requested`] entry that failed, caused by it (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.fault")]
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

impl Fault {
    /// Its input, typed: none when it is not a run of `P`, or its input is not `P`'s kind.
    #[must_use]
    pub fn input_for<P: Program>(&self) -> Option<Ref<P::Input>> {
        typed_for::<P, P::Input>(&self.program, self.input)
    }
}

/// Why a run failed (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.program.fault_reason")]
pub enum FaultReason {
    /// The bundle's blob is not in the journal.
    BundleMissing,
    /// The bundle is not a program module: it does not compile, imports something, lacks an export, or its
    /// `aethereal.mobius.programs` section does not read.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Double, Doubled, Number, Stall, staged};

    /// The bundle every test's programs are in.
    fn bundle() -> Ref<Blob> {
        staged(&Blob(b"bundle".to_vec()))
    }

    #[test]
    fn a_request_built_for_a_program_types_its_input_back_for_that_program_alone() {
        // Catches a helper that checks the kind alone, so a program of the same input kind, `Stall` beside `Double`,
        // reads another's request as its own, or one that drops the program's name or the bundle it was given.
        let two = staged(&Number { value: 2 });
        let requested = Requested::for_program::<Double>(bundle(), two);
        assert_eq!(requested.program, ProgramRef { bundle: bundle(), name: Double::NAME });
        assert_eq!(requested.input_for::<Double>(), Some(two));
        assert_eq!(requested.input_for::<Stall>(), None);
    }

    #[test]
    fn a_terminal_entry_types_its_references_only_for_its_program_and_their_kinds() {
        // Catches a helper that checks the name alone, so a reference of another kind is typed as the program's, or
        // one that reads the input where the result is asked for.
        let program = ProgramRef::of::<Double>(bundle());
        let (two, four) = (staged(&Number { value: 2 }), staged(&Doubled { value: 4 }));
        let (input, result) = (two.erase(), four.erase());
        let transition = Transition { program, input, result };
        let memoized = Memoized { program, input, result, of: Seq::new(2) };
        let fault = Fault { program, input, reason: FaultReason::Failed, detail: String::new() };
        let swapped = Transition { program, input: result, result: input };
        assert_eq!((transition.input_for::<Double>(), transition.result_for::<Double>()), (Some(two), Some(four)));
        assert_eq!((memoized.input_for::<Double>(), memoized.result_for::<Double>()), (Some(two), Some(four)));
        assert_eq!(fault.input_for::<Double>(), Some(two));
        assert_eq!((swapped.input_for::<Double>(), swapped.result_for::<Double>()), (None, None));
        assert_eq!((transition.input_for::<Stall>(), transition.result_for::<Stall>()), (None, None));
        assert_eq!((memoized.input_for::<Stall>(), memoized.result_for::<Stall>()), (None, None));
        assert_eq!(fault.input_for::<Stall>(), None);
    }
}
