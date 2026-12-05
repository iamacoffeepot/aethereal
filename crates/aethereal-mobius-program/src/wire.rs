//! What crosses a program module's boundary: the request that starts a run, each step it yields, and what resumes it
//! (ADR-0064, §5).
//!
//! Each is plain data, written to and read from the module's memory. Every artifact handed in is its plain payload, as
//! the journal answers a read: the journal checked its digest and kind as it fetched it, so the module checks only the
//! kind of the reference it asked by, and reads the bytes as that kind.

use crate::ProgramName;
use aethereal_data::{Budget, DecodeError, KindId, KindKey, Plain, from_bytes};
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use aethereal_mobius_journal::{Batch, ErasedRef};
use alloc::string::String;
use alloc::vec::Vec;

/// The start of a run: the program to run, by its name in the bundle, and its input (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct StartRequest {
    /// The program's name in its bundle.
    pub name: ProgramName,
    /// The reference to the input artifact.
    pub input_ref: ErasedRef,
    /// The input artifact's plain bytes.
    pub input_bytes: Vec<u8>,
}

/// What a run yields each time it is polled (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Step {
    /// It waits for these artifacts, read in one round, answered by [`ResumeInput::Artifacts`] in the same order.
    Read(Vec<ErasedRef>),
    /// It waits for an effect its host mediates, answered by [`ResumeInput::EffectReply`].
    Effect(EffectCall),
    /// It finished: its result, staged last in `batch` with every artifact it staged, and no event.
    Done {
        /// The reference to its result.
        result: ErasedRef,
        /// What it staged.
        batch: Batch,
    },
    /// It failed, and what failed.
    Fault(String),
}

/// What a suspended run is resumed with (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ResumeInput {
    /// The plain bytes of each artifact a [`Step::Read`] asked for, in its order: none for one the journal lacks.
    Artifacts(Vec<Option<Vec<u8>>>),
    /// The answer to a [`Step::Effect`].
    EffectReply(EffectResult),
}

/// An effect a run asks its host for: a request of a kind, as its plain bytes (ADR-0064, §7).
///
/// A sampled program asks through [`Env::effect`](crate::Env::effect); a driver answers its clock's itself, relays any
/// other to the handler registered for its kind, and refuses one nothing serves, or any a pure program asks for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct EffectCall {
    /// The key of the request's kind.
    pub kind_key: KindKey,
    /// The id of the request's kind.
    pub kind_id: KindId,
    /// The request's plain bytes.
    pub payload: Vec<u8>,
}

/// The answer to an [`EffectCall`]: a reply of a kind, as its plain bytes (ADR-0064, §7).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct EffectResult {
    /// The key of the reply's kind.
    pub kind_key: KindKey,
    /// The id of the reply's kind.
    pub kind_id: KindId,
    /// The reply's plain bytes.
    pub payload: Vec<u8>,
}

/// The `T` that the plain bytes `bytes` hold, within the budget a value read back from its bytes is allowed: what a
/// host reads an [`EffectCall`] and its request back with, as the driver reads what crosses a module's boundary.
///
/// # Errors
///
/// Why the bytes do not read as a `T`, or would allocate past the budget.
pub fn unpack<T: Plain>(bytes: &[u8]) -> Result<T, DecodeError> {
    from_bytes::<T>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
}
