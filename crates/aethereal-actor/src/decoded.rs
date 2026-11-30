//! A protocol reference as a reader reads it, and what the reader does with it: notes it, for the actor that reads it
//! to prove against the table once the value is read; asks its host to prove it, in a guest's code; takes it as
//! proven, in a guest's own state carried back into its code; or refuses it, where no actor reads (ADR-0054).

use crate::{Proof, Proving, Seated, Table};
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
    /// Asks `table`'s host to prove each as it is read, held by `by`, the actor whose code reads it: in a guest's code,
    /// whose table holds no other actor's type, and whose host holds what the guest holds of its proofs, through the
    /// call the guest's cast makes, [`Table::proves`]. The guest's own build names the protocol's kinds by their full
    /// ids, layouts included, which its host could not find in the bytes. Each is proven as it is read, so a value
    /// refused for a later reference leaves the proofs of those before it held, each a true one.
    Asked { by: Seated, table: &'a dyn Table },
    /// Takes each as proven: a guest's own state, taken back into an instance of its code as its code took it out,
    /// whose references the guest proved as it got them and still holds. Read by its new code as it moves, it is the
    /// move that checks each reference of the new state.
    Carried,
    /// Refuses each: read where no actor reads it, as a job's work or a harness is, so no one proves it or holds what
    /// a proof of it relies on.
    Refused,
}

impl Refs<'_> {
    /// Takes in a reference to the actor `on` names, read for the protocol `proving` reads, as the reader does.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Refused`] where no actor reads it, and where a host asked finds its actor's type does not keep
    /// the protocol.
    pub fn read(&mut self, on: Seated, proving: &'static Proving) -> Result<(), DecodeError> {
        match self {
            Self::Noted(noted) => {
                noted.push(Decoded { on, proving });

                Ok(())
            }
            Self::Asked { by, table } => match table.proves(*by, on.id, proving) {
                Proof::Kept | Proof::Ended => Ok(()),
                Proof::Unkept => Err(unkept()),
            },
            Self::Carried => Ok(()),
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
