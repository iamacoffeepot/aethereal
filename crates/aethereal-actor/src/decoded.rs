//! A protocol reference as a reader reads it, and what the reader does with it: notes it, for the actor that reads it
//! to prove against the table once the value is read; takes it as its host proved it, in a guest's code; or refuses
//! it, where no actor reads (ADR-0054).

use crate::{Proving, Seated};
use aethereal_data::DecodeError;
use alloc::vec::Vec;

/// A protocol reference read, to prove once the value that holds it is read: the actor it refers to, and what a proof
/// of its protocol reads (ADR-0016, ADR-0054).
#[derive(Debug, Clone, Copy)]
pub struct Decoded {
    pub on: Seated,
    pub proving: &'static Proving,
}

/// What a reader does with each protocol reference it reads (ADR-0054).
pub enum Refs<'a> {
    /// Notes each here, for the actor that reads it to prove against the table once the value is read, and to hold
    /// what the proof relies on.
    Noted(&'a mut Vec<Decoded>),
    /// Takes each as its host proved it: in a guest's code, whose host proves each reference in what it hands the guest.
    Hosted,
    /// Refuses each: read where no actor reads it, as a job's work or a harness is, so no one proves it or holds what
    /// a proof of it relies on.
    Refused,
}

impl Refs<'_> {
    /// Takes in a reference to the actor `on` names, read for the protocol `proving` reads, as the reader does.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Refused`] where no actor reads it.
    pub fn read(&mut self, on: Seated, proving: &'static Proving) -> Result<(), DecodeError> {
        match self {
            Self::Noted(noted) => {
                noted.push(Decoded { on, proving });

                Ok(())
            }
            Self::Hosted => Ok(()),
            Self::Refused => Err(refused()),
        }
    }
}

/// The refusal of a protocol reference no actor reads.
#[cold]
#[inline(never)]
const fn refused() -> DecodeError {
    DecodeError::Refused { name: "ProtocolRef", rule: "a protocol reference is read only by an actor, which proves it" }
}

/// The refusal of a protocol reference to a live actor whose type does not keep every kind of its protocol, with the
/// answer the protocol carries for it (ADR-0054).
#[cold]
#[inline(never)]
pub const fn unkept() -> DecodeError {
    DecodeError::Refused {
        name: "ProtocolRef",
        rule: "its actor's type keeps every kind of its protocol, with the answer the protocol carries for it",
    }
}
