//! `verify_output`: what a driver checks of a finished run before it commits it (ADR-0064, §4).

use crate::FaultReason;
use aethereal_bloomery_journal::{Batch, ErasedRef, StagedArtifact};
use aethereal_data::{KindId, KindKey};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// Checks what a run finished with, `result` and the `batch` it staged, against the result kind its program declares,
/// `expected_key` and `expected_id`: the batch holds no event, holds the result, of that kind, and every artifact it
/// holds is reached from the result through what each cites (ADR-0064).
///
/// The journal checks every digest, citation, and schema again as it appends; this checks what only a program's run
/// is held to.
///
/// # Errors
///
/// The first rule the output breaks, in the order above.
pub fn verify_output(
    result: ErasedRef,
    batch: &Batch,
    expected_key: KindKey,
    expected_id: KindId,
) -> Result<(), OutputError> {
    if !batch.events().is_empty() {
        return Err(OutputError::Events { count: batch.events().len() });
    }

    let is_expected_key = result.kind_key() == expected_key;
    let is_expected_id = result.kind_id() == expected_id;
    if !(is_expected_key && is_expected_id) {
        return Err(OutputError::ResultKind { result });
    }

    let staged: Vec<ErasedRef> = batch.artifacts().iter().map(StagedArtifact::reference).collect();
    if !staged.contains(&result) {
        return Err(OutputError::ResultMissing { result });
    }

    // Walked with a stack of its own, as a chain of citations is as deep as the program staged it.
    let mut reached = BTreeSet::from([result]);
    let mut stack = Vec::from([result]);
    while let Some(reference) = stack.pop() {
        let citing = batch.artifacts().iter().filter(|artifact| artifact.reference() == reference);
        for &cited in citing.flat_map(StagedArtifact::citations) {
            if reached.insert(cited) {
                stack.push(cited);
            }
        }
    }

    let orphan = staged.into_iter().find(|reference| !reached.contains(reference));
    if let Some(orphan) = orphan {
        return Err(OutputError::OrphanStaged { orphan });
    }

    Ok(())
}

/// Why a run's output is not committed (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputError {
    /// The batch holds events, which only the driver appends.
    Events {
        /// How many.
        count: usize,
    },
    /// The result is not of the kind the program declares it makes.
    ResultKind {
        /// The result.
        result: ErasedRef,
    },
    /// The batch does not hold the result.
    ResultMissing {
        /// The result.
        result: ErasedRef,
    },
    /// The batch holds an artifact the result does not reach.
    OrphanStaged {
        /// The first such artifact, in the order they were staged.
        orphan: ErasedRef,
    },
}

impl OutputError {
    /// Why the run failed, as its [`Fault`](crate::Fault) records it: an event is an effect on the journal a program
    /// may not have, and a result that is missing or of another kind is the program failing to make its own.
    #[must_use]
    pub const fn reason(&self) -> FaultReason {
        match self {
            Self::Events { .. } => FaultReason::DisallowedEffect,
            Self::ResultKind { .. } | Self::ResultMissing { .. } => FaultReason::Failed,
            Self::OrphanStaged { .. } => FaultReason::OrphanStaged,
        }
    }
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Events { count } => write!(f, "the output holds {count} events, which a program may not append"),
            Self::ResultKind { result } => {
                write!(f, "the result {} is not of the kind the program makes", result.digest())
            }
            Self::ResultMissing { result } => write!(f, "the result {} is not staged", result.digest()),
            Self::OrphanStaged { orphan } => {
                write!(f, "the staged artifact {} is not reached from the result", orphan.digest())
            }
        }
    }
}

impl Error for OutputError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Number, Report, Sum, staged};
    use aethereal_bloomery_journal::{Cause, Ref};
    use aethereal_data::{EncodeError, Kind};
    use alloc::vec;

    /// A report's check of its output.
    fn verify_report(result: ErasedRef, batch: &Batch) -> Result<(), OutputError> {
        verify_output(result, batch, Report::KEY, KindId::of::<Report>())
    }

    /// A batch that stages a number, a sum of it, and a report of the sum: the report reaches the number only through
    /// the sum.
    fn chained() -> Result<(Batch, Ref<Report>), EncodeError> {
        let mut batch = Batch::new();
        let one = batch.stage(&Number { value: 1 })?;
        let sum = batch.stage(&Sum { total: 1, parts: vec![one] })?;
        let report = batch.stage(&Report { sum, extra: None })?;
        Ok((batch, report))
    }

    #[test]
    fn an_output_whose_result_reaches_every_artifact_through_others_passes() {
        // Catches a walk that follows only the result's own citations, so an artifact reached through another is
        // taken for an orphan.
        let Ok((batch, report)) = chained() else {
            panic!("the batch is built")
        };
        assert_eq!(verify_report(report.erase(), &batch), Ok(()));
    }

    #[test]
    fn an_artifact_the_result_does_not_reach_is_an_orphan() {
        // Catches a check that takes any staged artifact for reached, so a run stores what nothing it made points to.
        let Ok((mut batch, report)) = chained() else {
            panic!("the batch is built")
        };
        let Ok(stray) = batch.stage(&Number { value: 7 }) else {
            panic!("a number stages")
        };
        let error = verify_report(report.erase(), &batch);
        assert_eq!(error, Err(OutputError::OrphanStaged { orphan: stray.erase() }));
        assert_eq!(error.map_err(|error| error.reason()), Err(FaultReason::OrphanStaged));
    }

    #[test]
    fn a_result_of_another_kind_missing_or_beside_an_event_is_refused() {
        // Catches a check that trusts the result's reference to be staged and of the declared kind, or lets a run
        // append an event of its own.
        let Ok((mut batch, report)) = chained() else {
            panic!("the batch is built")
        };
        let sum = batch.artifacts()[1].reference();
        let elsewhere = staged(&Report { sum: staged(&Sum { total: 0, parts: vec![] }), extra: None }).erase();
        assert_eq!(verify_report(sum, &batch), Err(OutputError::ResultKind { result: sum }));
        assert_eq!(verify_report(elsewhere, &batch), Err(OutputError::ResultMissing { result: elsewhere }));
        assert_eq!(batch.event(&Number { value: 0 }, Cause::Seed), Ok(()));
        assert_eq!(verify_report(report.erase(), &batch), Err(OutputError::Events { count: 1 }));
    }
}
