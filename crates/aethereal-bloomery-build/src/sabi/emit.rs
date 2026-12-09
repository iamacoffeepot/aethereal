//! What a build reads of `emit.wasm`'s answer: the unit's input is the framed unit itself, as analyse staged it.

use alloc::string::String;
use alloc::vec::Vec;
use sabi_contracts::{EmitOutcome, EmitResult, Object, Ref};

/// What a unit's emit came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Emitted {
    /// The unit is this object.
    Object(Ref<Object>),
    /// The unit holds what emit cannot lower: each refusal's message.
    Refused(Vec<String>),
}

/// What `result` says of its unit.
#[must_use]
pub fn read_emitted(result: EmitResult) -> Emitted {
    match result.outcome {
        EmitOutcome::Emitted { object } => Emitted::Object(object),
        EmitOutcome::Refused { refusals } => {
            Emitted::Refused(refusals.into_iter().map(|refusal| refusal.message).collect())
        }
    }
}
