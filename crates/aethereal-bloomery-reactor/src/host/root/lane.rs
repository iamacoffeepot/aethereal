//! The root's one append in flight: what each reaction came to, and the faults it records (ADR-0065, §6).

use super::{Appending, Commit, Lane, Outcome, Reactors};
use crate::ReactorFaultReason;
use aethereal_actor::{Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Append, Appended, Journal};
use aethereal_data::text;
use core::mem;

impl Reactors {
    /// Appends the next commit waiting when none is in flight, against the head as the root last heard it.
    pub(super) fn append_next(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Lane::Appending { .. } = self.lane {
            return Ok(());
        }
        let Some(commit) = self.commits.pop_front() else {
            return Ok(());
        };
        let batch = match &commit {
            Commit::Reaction { batch, .. } | Commit::Record { batch } => batch.clone(),
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head: self.head, batch }, &Appending)?;
        self.lane = Lane::Appending { commit };

        Ok(())
    }

    /// The append in flight was answered: a commit made against a head that moved is made again against the head as it
    /// is, ahead of the rest.
    pub(super) fn landed(&mut self, appended: Appended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Lane::Appending { commit } = mem::replace(&mut self.lane, Lane::Idle) else {
            return Ok(());
        };

        match (appended, commit) {
            (Appended::Committed { head, .. }, commit) => {
                self.head = self.head.max(head);
                if let Commit::Reaction { number, .. } = commit {
                    self.finished(number);
                }
            }
            (Appended::HeadMoved { actual }, commit) => {
                self.head = self.head.max(actual);
                self.commits.push_front(commit);
            }
            // A reaction whose output the journal refuses fails, so the entry is not left unreacted to.
            (refused, Commit::Reaction { number, outcome: Outcome::Output, .. }) => {
                let detail = text!("the journal refused the reaction's output: {refused:?}");
                self.fault(number, ReactorFaultReason::Failed, detail, turn)?;
            }
            (refused, Commit::Reaction { number, outcome: Outcome::Fault, .. }) => {
                turn.log(Level::Error, format_args!("the journal refused a reaction's fault: {refused:?}"));
                self.finished(number);
            }
            (refused, Commit::Record { .. }) => {
                turn.log(Level::Error, format_args!("the journal refused a fault the reactors record: {refused:?}"));
            }
        }

        Ok(())
    }
}
