//! The root's appends to the journal, one in flight at a time: what each reaction came to, and the faults it records
//! (ADR-0065, §6).

use super::{Appending, Commit, Outcome, Reactors};
use crate::ReactorFaultReason;
use aethereal_actor::{Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Appended, Journal, Landed};
use aethereal_data::text;

impl Reactors {
    /// Appends the next commit waiting when none is in flight, against the head as the root last heard it.
    pub(super) fn append_next(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &Appending)?;

        Ok(())
    }

    /// The append in flight was answered: a commit made against a head that moved is made again against the head as it
    /// is, ahead of the rest.
    pub(super) fn landed(&mut self, appended: Appended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.lane.landed(appended) {
            Landed::Committed { commit: Commit::Reaction { number, .. }, .. } => self.finished(number),
            // A reaction whose output the journal refuses fails, so the entry is not left unreacted to.
            Landed::Refused { commit: Commit::Reaction { number, outcome: Outcome::Output }, appended } => {
                let detail = text!("the journal refused the reaction's output: {appended:?}");
                self.fault(number, ReactorFaultReason::Failed, detail, turn)?;
            }
            Landed::Refused { commit: Commit::Reaction { number, outcome: Outcome::Fault }, appended } => {
                turn.log(Level::Error, format_args!("the journal refused a reaction's fault: {appended:?}"));
                self.finished(number);
            }
            Landed::Refused { commit: Commit::Record, appended } => {
                turn.log(Level::Error, format_args!("the journal refused a fault the reactors record: {appended:?}"));
            }
            Landed::Committed { commit: Commit::Record, .. } | Landed::Retried | Landed::Unasked => {}
        }

        Ok(())
    }
}
