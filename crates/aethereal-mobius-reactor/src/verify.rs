//! `verify_reaction_output`: what a host checks of a finished reaction before it commits it (ADR-0065, §4).

use crate::{Emission, ReactorAdvanced, ReactorFault, ReactorFaultReason, ViewFault};
use aethereal_data::{Kind, KindId, KindKey};
use aethereal_mobius_journal::{Batch, Cause, ErasedRef, HeadMoved, Seq, StagedArtifact, StagedEvent};
use aethereal_mobius_program::{Fault, Memoized, Requested, Transition, decode};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// The kinds only a host records: of reactions and folds, and of program runs, which only the driver records. A reactor
/// that emits one forges the record of one: a forged advance or fault skips a reaction or a fold, and a forged run's
/// outcome closes a request the driver has not run, or memoizes a result no program made. A reactor asks for a run
/// with [`Requested`] instead.
const RESERVED: [KindKey; 6] =
    [ReactorAdvanced::KEY, ReactorFault::KEY, ViewFault::KEY, Transition::KEY, Memoized::KEY, Fault::KEY];

/// Whether `kind_key` is a host-reserved event kind that no reactor may declare or emit.
#[must_use]
pub fn is_reserved_event(kind_key: KindKey) -> bool {
    RESERVED.contains(&kind_key)
}

/// Checks what a reaction to the entry at `source_seq` finished with, the `batch` it staged and emitted: it emits at
/// most `most_intents` events, each caused by that entry, none of a kind only a host records, every emitted event
/// covered by `declared_emits`, and every artifact it stages reached from what an event cites through what each
/// artifact cites (ADR-0065).
///
/// The journal checks every digest, citation, and schema again as it appends; this checks what only a reaction is held
/// to.
///
/// # Errors
///
/// The first rule the output breaks, in the order above.
pub fn verify_reaction_output(
    batch: &Batch,
    source_seq: Seq,
    most_intents: usize,
    declared_emits: &[Emission],
) -> Result<(), ReactionOutputError> {
    let count = batch.events().len();
    if count > most_intents {
        return Err(ReactionOutputError::IntentLimit { count, most: most_intents });
    }

    let caused = Cause::Entry(source_seq);
    let miscaused = batch.events().iter().position(|event| event.cause() != caused);
    if let Some(index) = miscaused {
        return Err(ReactionOutputError::WrongCause { index, cause: batch.events()[index].cause() });
    }

    let reserved = batch.events().iter().map(StagedEvent::kind_key).find(|&kind_key| is_reserved_event(kind_key));
    if let Some(kind_key) = reserved {
        return Err(ReactionOutputError::ReservedEvent { kind_key });
    }

    let undeclared =
        batch.events().iter().find(|event| !is_declared_emission(event, declared_emits)).map(StagedEvent::kind_key);
    if let Some(kind_key) = undeclared {
        return Err(ReactionOutputError::UndeclaredEmission { kind_key });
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

/// Whether `event` is covered by at least one entry in `declared_emits`.
fn is_declared_emission(event: &StagedEvent, declared_emits: &[Emission]) -> bool {
    let kind_key = event.kind_key();
    if kind_key == Requested::KEY && event.kind_id() == KindId::of::<Requested>() {
        let Ok(requested) = decode::<Requested>(event.payload()) else {
            return false;
        };
        return declared_emits.iter().any(|emission| match *emission {
            Emission::AnyRequest => true,
            Emission::Request { program, input, .. } => {
                program == requested.program.name && input == requested.input.kind_key()
            }
            Emission::Event(key) => key == Requested::KEY,
            Emission::Head(_) => false,
        });
    }
    if kind_key == HeadMoved::KEY && event.kind_id() == KindId::of::<HeadMoved>() {
        let Ok(moved) = decode::<HeadMoved>(event.payload()) else {
            return false;
        };
        return declared_emits.iter().any(|emission| match *emission {
            Emission::Head(key) => key == moved.to.kind_key(),
            Emission::Event(key) => key == HeadMoved::KEY,
            Emission::Request { .. } | Emission::AnyRequest => false,
        });
    }

    declared_emits.iter().any(|emission| matches!(*emission, Emission::Event(key) if key == kind_key))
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
    /// An event, program request, or head move is not covered by the reactor's declared `Emits`.
    UndeclaredEmission {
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
            Self::UndeclaredEmission { .. } => ReactorFaultReason::UndeclaredEmission,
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
            Self::UndeclaredEmission { kind_key } => write!(
                f,
                "the reaction emits an event of kind {:02x?}, which its manifest does not declare",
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
    use aethereal_mobius_journal::{Blob, Head, Journaled, Ref, Symbol};
    use aethereal_mobius_program::{FaultReason, ProgramName, ProgramRef, Requested};
    use alloc::string::String;
    use alloc::vec;

    const SOURCE: Seq = Seq::new(7);

    const CHAINED_EMITS: [Emission; 2] = [Emission::Event(Note::KEY), Emission::Event(Posted::KEY)];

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

    /// What `batch`, with `event` emitted after its own, verifies as under `emits`.
    fn forged<K: Kind + Encode<Journaled>>(
        batch: &Batch,
        event: &K,
        emits: &[Emission],
    ) -> Result<(), ReactionOutputError> {
        let mut forged = batch.clone();
        assert_eq!(forged.event(event, Cause::Entry(SOURCE)), Ok(()));
        verify_reaction_output(&forged, SOURCE, 3, emits)
    }

    #[test]
    fn an_output_whose_events_reach_every_artifact_through_others_passes() {
        // Catches a walk that follows only the events' own citations, so an artifact reached through another is taken
        // for an orphan.
        let Ok((batch, _)) = chained() else {
            panic!("the batch is built")
        };
        assert_eq!(verify_reaction_output(&batch, SOURCE, 2, &CHAINED_EMITS), Ok(()));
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
        let error = verify_reaction_output(&batch, SOURCE, 2, &CHAINED_EMITS);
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
        let error = verify_reaction_output(&batch, SOURCE, 1, &CHAINED_EMITS);
        assert_eq!(error, Err(ReactionOutputError::IntentLimit { count: 2, most: 1 }));
        assert_eq!(error.map_err(|error| error.reason()), Err(ReactorFaultReason::IntentLimit));

        let mut miscaused = batch.clone();
        assert_eq!(miscaused.event(&Note { text: 2 }, Cause::Seed), Ok(()));
        assert_eq!(
            verify_reaction_output(&miscaused, SOURCE, 3, &CHAINED_EMITS),
            Err(ReactionOutputError::WrongCause { index: 2, cause: Cause::Seed })
        );

        let reactor = ReactorName::new("review");
        let view = ViewName::new("tasks");
        let fault = ReactorFault { reactor, entry: SOURCE, reason: ReactorFaultReason::Failed, detail: String::new() };
        let view_fault = ViewFault { view, entry: SOURCE, reason: ViewFaultReason::Failed, detail: String::new() };
        let error = forged(&batch, &ReactorAdvanced { reactor, through: SOURCE }, &CHAINED_EMITS);
        assert_eq!(error, Err(ReactionOutputError::ReservedEvent { kind_key: ReactorAdvanced::KEY }));
        assert_eq!(error.map_err(|error| error.reason()), Err(ReactorFaultReason::Failed));
        assert_eq!(
            forged(&batch, &fault, &CHAINED_EMITS),
            Err(ReactionOutputError::ReservedEvent { kind_key: ReactorFault::KEY })
        );
        assert_eq!(
            forged(&batch, &view_fault, &CHAINED_EMITS),
            Err(ReactionOutputError::ReservedEvent { kind_key: ViewFault::KEY })
        );
    }

    #[test]
    fn a_forged_program_outcome_is_refused_and_a_declared_request_passes() {
        // Catches a reactor let record a run the driver never made, and checks that requests must match either a
        // declared `Request` or `AnyRequest`.
        let Ok((batch, note)) = chained() else {
            panic!("the batch is built")
        };
        let program = ProgramRef { bundle: staged(&Blob(b"bundle".to_vec())), name: ProgramName::new("double") };
        let (input, result) = (note.erase(), staged(&Note { text: 2 }).erase());
        let transition = Transition { program, input, result };
        let memoized = Memoized { program, input, result, of: Seq::new(1) };
        let fault = Fault { program, input, reason: FaultReason::Failed, detail: String::new() };
        assert_eq!(
            forged(&batch, &transition, &CHAINED_EMITS),
            Err(ReactionOutputError::ReservedEvent { kind_key: Transition::KEY })
        );
        assert_eq!(
            forged(&batch, &memoized, &CHAINED_EMITS),
            Err(ReactionOutputError::ReservedEvent { kind_key: Memoized::KEY })
        );
        assert_eq!(
            forged(&batch, &fault, &CHAINED_EMITS),
            Err(ReactionOutputError::ReservedEvent { kind_key: Fault::KEY })
        );

        let request = Requested { program, input };
        assert_eq!(
            forged(&batch, &request, &CHAINED_EMITS),
            Err(ReactionOutputError::UndeclaredEmission { kind_key: Requested::KEY })
        );
        let wrong_program = [
            CHAINED_EMITS[0],
            CHAINED_EMITS[1],
            Emission::Request { program: ProgramName::new("other"), input: Note::KEY, result: Note::KEY },
        ];
        assert_eq!(
            forged(&batch, &request, &wrong_program),
            Err(ReactionOutputError::UndeclaredEmission { kind_key: Requested::KEY })
        );
        let right_program = [
            CHAINED_EMITS[0],
            CHAINED_EMITS[1],
            Emission::Request { program: ProgramName::new("double"), input: Note::KEY, result: Note::KEY },
        ];
        assert_eq!(forged(&batch, &request, &right_program), Ok(()));
        let any_request = [CHAINED_EMITS[0], CHAINED_EMITS[1], Emission::AnyRequest];
        assert_eq!(forged(&batch, &request, &any_request), Ok(()));
    }

    #[test]
    fn undeclared_events_and_head_moves_are_refused_by_declared_emits() {
        // Catches `verify_reaction_output` allowing domain events or `HeadMoved` whose target artifact kind was not
        // declared, or letting `AnyRequest` bypass event/head checks.
        let Ok((batch, note)) = chained() else {
            panic!("the batch is built")
        };
        let only_note = [Emission::Event(Note::KEY), Emission::AnyRequest];
        let error = verify_reaction_output(&batch, SOURCE, 2, &only_note);
        assert_eq!(error, Err(ReactionOutputError::UndeclaredEmission { kind_key: Posted::KEY }));
        assert_eq!(error.map_err(|err| err.reason()), Err(ReactorFaultReason::UndeclaredEmission));

        let head_move = Head::<Note>::new(Symbol::new("test/head")).move_to(note).into_event();
        assert_eq!(
            forged(&batch, &head_move, &CHAINED_EMITS),
            Err(ReactionOutputError::UndeclaredEmission { kind_key: HeadMoved::KEY })
        );
        let wrong_head = [CHAINED_EMITS[0], CHAINED_EMITS[1], Emission::Head(Notes::KEY)];
        assert_eq!(
            forged(&batch, &head_move, &wrong_head),
            Err(ReactionOutputError::UndeclaredEmission { kind_key: HeadMoved::KEY })
        );
        let right_head = [CHAINED_EMITS[0], CHAINED_EMITS[1], Emission::Head(Note::KEY)];
        assert_eq!(forged(&batch, &head_move, &right_head), Ok(()));
    }
}
