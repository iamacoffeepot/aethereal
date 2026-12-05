//! `verify_reaction_output`: what a host checks of a finished reaction before it commits it (ADR-0065, §4).

use crate::{ReactorAdvanced, ReactorFault, ReactorFaultReason, ViewFault};
use aethereal_data::{Kind, KindKey};
use aethereal_mobius_journal::{Batch, Cause, ErasedRef, Seq, StagedArtifact, StagedEvent};
use aethereal_mobius_program::{Fault, Memoized, Transition};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// The kinds only a host records: of reactions and folds, and of program runs, which only the driver records. A reactor
/// that emits one forges the record of one: a forged advance or fault skips a reaction or a fold, and a forged run's
/// outcome closes a request the driver has not run, or memoizes a result no program made. A reactor asks for a run
/// with [`Requested`](aethereal_mobius_program::Requested) instead.
const RESERVED: [KindKey; 6] =
    [ReactorAdvanced::KEY, ReactorFault::KEY, ViewFault::KEY, Transition::KEY, Memoized::KEY, Fault::KEY];

/// Checks what a reaction to the entry at `source_seq` finished with, the `batch` it staged and emitted: it emits at
/// most `most_intents` events, each caused by that entry and none of a kind only a host records (a reaction's advance or
/// fault, a view's fault, or a program run's outcome), and every artifact
/// it stages is reached from what an event cites, through what each artifact cites (ADR-0065).
///
/// The journal checks every digest, citation, and schema again as it appends; this checks what only a reaction is held
/// to.
///
/// # Errors
///
/// The first rule the output breaks, in the order above.
pub fn verify_reaction_output(batch: &Batch, source_seq: Seq, most_intents: usize) -> Result<(), ReactionOutputError> {
    let count = batch.events().len();
    if count > most_intents {
        return Err(ReactionOutputError::IntentLimit { count, most: most_intents });
    }

    let caused = Cause::Entry(source_seq);
    let miscaused = batch.events().iter().position(|event| event.cause() != caused);
    if let Some(index) = miscaused {
        return Err(ReactionOutputError::WrongCause { index, cause: batch.events()[index].cause() });
    }

    let reserved = batch.events().iter().map(StagedEvent::kind_key).find(|kind_key| RESERVED.contains(kind_key));
    if let Some(kind_key) = reserved {
        return Err(ReactionOutputError::ReservedEvent { kind_key });
    }

    // Walked with a stack of its own, as a chain of citations is as deep as the reactor staged it.
    let mut reached: BTreeSet<ErasedRef> = BTreeSet::new();
    let mut stack: Vec<ErasedRef> = batch.events().iter().flat_map(StagedEvent::citations).copied().collect();
    while let Some(reference) = stack.pop() {
        if !reached.insert(reference) {
            continue;
        }

        let citing = batch.artifacts().iter().filter(|artifact| artifact.reference() == reference);
        stack.extend(citing.flat_map(StagedArtifact::citations).filter(|cited| !reached.contains(cited)));
    }

    let orphan = batch.artifacts().iter().map(StagedArtifact::reference).find(|staged| !reached.contains(staged));
    if let Some(orphan) = orphan {
        return Err(ReactionOutputError::OrphanStaged { orphan });
    }

    Ok(())
}

/// Why a reaction's output is not committed (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReactionOutputError {
    /// It emits more events than a reaction may.
    IntentLimit {
        /// How many it emits.
        count: usize,
        /// How many a reaction may.
        most: usize,
    },
    /// An event is caused by something other than the entry reacted to.
    WrongCause {
        /// The event's place in the batch.
        index: usize,
        /// Its cause.
        cause: Cause,
    },
    /// An event is of a kind only a host records: of reactions and folds, or of program runs.
    ReservedEvent {
        /// The key of its kind.
        kind_key: KindKey,
    },
    /// The batch holds an artifact no event reaches.
    OrphanStaged {
        /// The first such artifact, in the order they were staged.
        orphan: ErasedRef,
    },
}

impl ReactionOutputError {
    /// Why the reaction failed, as its [`ReactorFault`] records it: a cause or a record it may not write is the
    /// reactor failing its contract.
    #[must_use]
    pub const fn reason(&self) -> ReactorFaultReason {
        match self {
            Self::IntentLimit { .. } => ReactorFaultReason::IntentLimit,
            Self::WrongCause { .. } | Self::ReservedEvent { .. } => ReactorFaultReason::Failed,
            Self::OrphanStaged { .. } => ReactorFaultReason::OrphanStaged,
        }
    }
}

impl fmt::Display for ReactionOutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IntentLimit { count, most } => {
                write!(f, "the reaction emits {count} events, past the {most} a reaction may")
            }
            Self::WrongCause { index, cause } => {
                write!(f, "event {index} is caused by {cause:?}, not the entry the reaction reacted to")
            }
            Self::ReservedEvent { kind_key } => write!(
                f,
                "the reaction emits an event of kind {:02x?}, which only its host records",
                kind_key.plain_bytes()
            ),
            Self::OrphanStaged { orphan } => {
                write!(f, "the staged artifact {} is not reached from an event", orphan.digest())
            }
        }
    }
}

impl Error for ReactionOutputError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Note, Notes, Posted, staged};
    use crate::{ReactorName, ViewFaultReason, ViewName};
    use aethereal_data::{Encode, EncodeError};
    use aethereal_mobius_journal::{Blob, Journaled, Ref};
    use aethereal_mobius_program::{FaultReason, ProgramName, ProgramRef, Requested};
    use alloc::string::String;
    use alloc::vec;

    const SOURCE: Seq = Seq::new(7);

    /// A batch that stages a note and a list citing it, and emits an event citing the list: the event reaches the
    /// note only through the list.
    fn chained() -> Result<(Batch, Ref<Note>), EncodeError> {
        let mut batch = Batch::new();
        let note = batch.stage(&Note { text: 1 })?;
        let notes = batch.stage(&Notes { notes: vec![note] })?;
        batch.event(&Note { text: 0 }, Cause::Entry(SOURCE))?;
        batch.event(&Posted { notes }, Cause::Entry(SOURCE))?;
        Ok((batch, note))
    }

    /// What `batch`, with `event` emitted after its own, verifies as.
    fn forged<K: Kind + Encode<Journaled>>(batch: &Batch, event: &K) -> Result<(), ReactionOutputError> {
        let mut forged = batch.clone();
        assert_eq!(forged.event(event, Cause::Entry(SOURCE)), Ok(()));
        verify_reaction_output(&forged, SOURCE, 3)
    }

    #[test]
    fn an_output_whose_events_reach_every_artifact_through_others_passes() {
        // Catches a walk that follows only the events' own citations, so an artifact reached through another is taken
        // for an orphan.
        let Ok((batch, _)) = chained() else {
            panic!("the batch is built")
        };
        assert_eq!(verify_reaction_output(&batch, SOURCE, 2), Ok(()));
    }

    #[test]
    fn an_artifact_no_event_reaches_is_an_orphan() {
        // Catches a check that takes any staged artifact for reached, so a reaction stores what nothing it emitted
        // points to.
        let Ok((mut batch, _)) = chained() else {
            panic!("the batch is built")
        };
        let Ok(stray) = batch.stage(&Note { text: 9 }) else {
            panic!("a note stages")
        };
        let error = verify_reaction_output(&batch, SOURCE, 2);
        assert_eq!(error, Err(ReactionOutputError::OrphanStaged { orphan: stray.erase() }));
        assert_eq!(error.map_err(|error| error.reason()), Err(ReactorFaultReason::OrphanStaged));
    }

    #[test]
    fn too_many_events_one_caused_elsewhere_or_a_forged_record_is_refused() {
        // Catches a limit that counts one short, a cause checked on the first event alone, and a reactor let emit the
        // host's own record of an advance or a fault, which would skip a reaction or a fold.
        let Ok((batch, _)) = chained() else {
            panic!("the batch is built")
        };
        let error = verify_reaction_output(&batch, SOURCE, 1);
        assert_eq!(error, Err(ReactionOutputError::IntentLimit { count: 2, most: 1 }));
        assert_eq!(error.map_err(|error| error.reason()), Err(ReactorFaultReason::IntentLimit));

        let mut miscaused = batch.clone();
        assert_eq!(miscaused.event(&Note { text: 2 }, Cause::Seed), Ok(()));
        assert_eq!(
            verify_reaction_output(&miscaused, SOURCE, 3),
            Err(ReactionOutputError::WrongCause { index: 2, cause: Cause::Seed })
        );

        let reactor = ReactorName::new("review");
        let view = ViewName::new("tasks");
        let fault = ReactorFault { reactor, entry: SOURCE, reason: ReactorFaultReason::Failed, detail: String::new() };
        let view_fault = ViewFault { view, entry: SOURCE, reason: ViewFaultReason::Failed, detail: String::new() };
        let error = forged(&batch, &ReactorAdvanced { reactor, through: SOURCE });
        assert_eq!(error, Err(ReactionOutputError::ReservedEvent { kind_key: ReactorAdvanced::KEY }));
        assert_eq!(error.map_err(|error| error.reason()), Err(ReactorFaultReason::Failed));
        assert_eq!(forged(&batch, &fault), Err(ReactionOutputError::ReservedEvent { kind_key: ReactorFault::KEY }));
        assert_eq!(forged(&batch, &view_fault), Err(ReactionOutputError::ReservedEvent { kind_key: ViewFault::KEY }));
    }

    #[test]
    fn a_forged_program_outcome_is_refused_and_a_request_passes() {
        // Catches a reactor let record a run the driver never made, which closes its request in `Pending` and, as a
        // transition, is reused by `Memo` for every later request of the program and input; a reactor asks for a run
        // instead.
        let Ok((batch, note)) = chained() else {
            panic!("the batch is built")
        };
        let program = ProgramRef { bundle: staged(&Blob(b"bundle".to_vec())), name: ProgramName::new("double") };
        let (input, result) = (note.erase(), staged(&Note { text: 2 }).erase());
        let transition = Transition { program, input, result };
        let memoized = Memoized { program, input, result, of: Seq::new(1) };
        let fault = Fault { program, input, reason: FaultReason::Failed, detail: String::new() };
        assert_eq!(forged(&batch, &transition), Err(ReactionOutputError::ReservedEvent { kind_key: Transition::KEY }));
        assert_eq!(forged(&batch, &memoized), Err(ReactionOutputError::ReservedEvent { kind_key: Memoized::KEY }));
        assert_eq!(forged(&batch, &fault), Err(ReactionOutputError::ReservedEvent { kind_key: Fault::KEY }));
        assert_eq!(forged(&batch, &Requested { program, input }), Ok(()));
    }
}
