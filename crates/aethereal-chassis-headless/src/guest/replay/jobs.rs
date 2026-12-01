//! Replaying guest job submission and cancellation records.

use super::super::answering::Given;
use super::super::instance::Holdings;
use super::sends::carried_pins;
use super::{asks, lying, record};

use aethereal_actor::records::{self, CancelRecord, JobRecord, OutHead, TurnEnds};
use aethereal_actor::{Broke, Due, FalseSend, Fault, Hosted, Request};

/// The jobs one of a guest's turns ran, as its host files them among the turn's sends: each at the count it took among
/// what its runner sends, in the order they ran (ADR-0018).
pub(super) enum Unfiled {
    /// The turn ran none.
    None,
    /// Its job records lie from `at`, and the `next`th to the `end`th are still to be filed.
    Left { at: u32, next: u32, end: u32 },
}

impl Unfiled {
    /// The jobs of the turn after `before` among the call's that `head` heads in `data`, up to `ends`.
    ///
    /// # Errors
    ///
    /// [`Broke::Garbled`] when where they lie does not read back.
    pub(super) fn of(data: &[u8], head: &OutHead, before: TurnEnds, ends: TurnEnds) -> Result<Self, Broke> {
        // Most turns run no job.
        let runs = ends.jobs > before.jobs;
        if !runs {
            return Ok(Self::None);
        }
        let last = head.ran.checked_sub(1).ok_or(Broke::Garbled)?;
        let all = record(data, head.turns_at, last, TurnEnds::BYTES).and_then(TurnEnds::read).ok_or(Broke::Garbled)?;
        let at = head.jobs_at(all).ok_or(Broke::Garbled)?;

        Ok(Self::Left { at, next: before.jobs, end: ends.jobs })
    }

    /// Whether any is still to be filed.
    pub(super) const fn is_left(&self) -> bool {
        matches!(self, Self::Left { .. })
    }

    /// As [`Self::run_due`], for a turn that may have no job left to file.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due`].
    #[inline]
    pub(super) fn file_due(
        &mut self,
        data: &[u8],
        holdings: &Holdings,
        given: &Given,
        hosted: &mut Hosted<'_>,
    ) -> Result<Result<(), Fault>, Broke> {
        // Most turns run no job.
        if !self.is_left() {
            return Ok(Ok(()));
        }
        self.run_due(data, holdings, given, hosted)
    }

    /// Files every job left once the turn's sends are handed in, as [`Self::run_due`] does: each must be due by then.
    ///
    /// # Errors
    ///
    /// As [`Self::run_due`], and [`Broke::Garbled`] when a job is left that is not due, as it takes a count no send of
    /// its runner leaves it.
    #[inline]
    pub(super) fn file_rest(
        &mut self,
        data: &[u8],
        holdings: &Holdings,
        given: &Given,
        hosted: &mut Hosted<'_>,
    ) -> Result<Result<(), Fault>, Broke> {
        let honest = self.file_due(data, holdings, given, hosted)?;
        if self.is_left() {
            return Err(Broke::Garbled);
        }

        Ok(honest)
    }

    /// Files in `hosted`, in the order they ran, each job whose count is the next its runner takes: the jobs it ran
    /// before the next piece of mail it sends. Each refers to blobs `holdings` hold a reference to or `given` offered,
    /// and its context too. Answers with the fault the turn fails with when one is false. Kept out of line, as most
    /// turns run no job.
    ///
    /// # Errors
    ///
    /// [`Broke::Forged`] when a job or its context refers to a blob that is neither, and [`Broke::Garbled`] when a
    /// record does not read back.
    #[cold]
    #[inline(never)]
    pub(super) fn run_due(
        &mut self,
        data: &[u8],
        holdings: &Holdings,
        given: &Given,
        hosted: &mut Hosted<'_>,
    ) -> Result<Result<(), Fault>, Broke> {
        while let Self::Left { at, next, end } = *self {
            let job = record(data, at, next, JobRecord::BYTES).and_then(JobRecord::read).ok_or(Broke::Garbled)?;
            let is_due = hosted.next_count(job.by) == Some(job.count);
            if !is_due {
                break;
            }
            let carried = lying(data, job.job).ok_or(Broke::Garbled)?;
            let lent = carried_pins(carried, holdings, &given.offered)?;
            let (bytes, _) = records::carried(carried).ok_or(Broke::Garbled)?;
            // A job is cancelled by its asker, and carries no deadline (ADR-0041).
            let answering = (job.answer, Due::Never);
            let Request::Asks { context, .. } = asks(data, answering, job.context, holdings, given)? else {
                return Err(Broke::Garbled);
            };
            let is_false = hosted.run(job.by, job.kind, job.answer, bytes.to_vec(), lent, context).is_err();
            if is_false {
                return Ok(Err(Fault::new(&FalseSend).unwrap_or_else(|_| Broke::Garbled.fault())));
            }
            let is_last = next + 1 == end;
            *self = if is_last {
                Self::None
            } else {
                Self::Left { at, next: next + 1, end }
            };
        }

        Ok(Ok(()))
    }
}

/// As [`cancel`], for a turn that may cancel no job.
///
/// # Errors
///
/// As [`cancel`].
#[inline]
pub(super) fn cancels(
    data: &[u8],
    head: &OutHead,
    before: TurnEnds,
    ends: TurnEnds,
    hosted: &mut Hosted<'_>,
) -> Result<(), Broke> {
    // Most turns cancel no job.
    let cancels = ends.cancels > before.cancels;
    if !cancels {
        return Ok(());
    }
    cancel(data, head, before, ends, hosted)
}

/// Cancels in `hosted` each job the turn after `before` among the call's that `head` heads in `data` cancelled, up to
/// `ends`, as its guest's code cancelled it (ADR-0018). Kept out of line, as most turns cancel none.
///
/// # Errors
///
/// [`Broke::Garbled`] when a record does not read back.
#[cold]
#[inline(never)]
pub(super) fn cancel(
    data: &[u8],
    head: &OutHead,
    before: TurnEnds,
    ends: TurnEnds,
    hosted: &mut Hosted<'_>,
) -> Result<(), Broke> {
    let last = head.ran.checked_sub(1).ok_or(Broke::Garbled)?;
    let all = record(data, head.turns_at, last, TurnEnds::BYTES).and_then(TurnEnds::read).ok_or(Broke::Garbled)?;
    let cancels_at = head.cancels_at(all).ok_or(Broke::Garbled)?;
    for index in before.cancels..ends.cancels {
        let cancelled = record(data, cancels_at, index, CancelRecord::BYTES).and_then(CancelRecord::read);
        let CancelRecord { job } = cancelled.ok_or(Broke::Garbled)?;
        hosted.cancel(job);
    }

    Ok(())
}
