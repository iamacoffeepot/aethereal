//! The driver's following of the log, its recovery as it begins, and its one append in flight (ADR-0064, §6).

use super::{
    Appending, Asked, Commit, Driver, Lane, Outcome, Paging, PagingLog, Phase, Startup, Unfolded, pack, unpack,
};
use crate::driver::mail::{Call, Called};
use crate::{FaultReason, Requested};
use aethereal_actor::{Bytes, Fault, Held, Level, Turn, path};
use aethereal_data::{Kind, to_bytes};
use aethereal_journal::{Append, Appended, Batch, Cause, Entry, Journal, ReadEntries, Seq};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

/// The most entries the driver asks for in one read of the log.
const PAGE_ENTRIES: u32 = 256;

impl Driver {
    /// Reads the log on up to its head, recovers once it has read up to where it began, and runs what waits.
    pub(super) fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Startup::At(startup) = self.startup else {
            return Ok(());
        };
        let cursor = self.memo.cursor();

        if matches!(self.phase, Phase::CatchingUp { .. }) && cursor >= startup {
            self.recover(startup, turn)?;
        }

        let is_idle = matches!(self.paging, Paging::Idle);
        let is_behind = cursor < self.head;
        if is_idle && is_behind {
            turn.to(path::<Journal>(())).ask(&ReadEntries { since: cursor, limit: PAGE_ENTRIES }, &PagingLog)?;
            self.paging = Paging::Asked;
        }

        self.pump(turn)
    }

    /// Folds the page of entries `entries`, plain bytes of a `Vec<Entry>`, queueing each request made since the driver
    /// began.
    pub(super) fn fold(&mut self, entries: &Bytes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Startup::At(startup) = self.startup else {
            return Ok(());
        };
        let Ok(entries) = unpack::<Vec<Entry>>(turn.read(entries)) else {
            turn.log(Level::Error, format_args!("the driver's page of the log does not read"));
            return Err(Fault::new(&Unfolded { seq: self.memo.cursor() })?);
        };

        for entry in entries {
            let folded = self.memo.apply(&entry).and_then(|()| self.pending.apply(&entry));
            if let Err(error) = folded {
                turn.log(Level::Error, format_args!("the driver cannot fold the log: {error}"));
                return Err(Fault::new(&Unfolded { seq: self.memo.cursor() })?);
            }

            // A request open as the driver began is one a stop left, which it fails rather than runs.
            let is_request = entry.kind_key == Requested::KEY;
            let is_since_startup = entry.seq > startup;
            if is_request && is_since_startup {
                self.queue.push_back(entry.seq);
            }
        }

        Ok(())
    }

    /// Fails each request open as the driver began, up to `startup`, then runs.
    fn recover(&mut self, startup: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut batch = Batch::new();
        for (request, requested) in self.pending.iter().filter(|&(seq, _)| seq <= startup) {
            let fault = crate::Fault {
                program: requested.program,
                input: requested.input,
                reason: FaultReason::Interrupted,
                detail: String::from("the run was left unfinished as the engine stopped"),
            };
            batch.event(&fault, Cause::Entry(request))?;
        }

        if batch.events().is_empty() {
            return self.ready(turn);
        }

        let batch = pack(&batch, turn)?;
        self.commits.push_back(Commit::Recovery { batch });
        if let Phase::CatchingUp { calls } = &mut self.phase {
            self.phase = Phase::Recovering { calls: mem::take(calls) };
        }

        Ok(())
    }

    /// Runs, unless the program is stopping: the calls asked meanwhile are appended, in the order asked.
    fn ready(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let calls = match mem::replace(&mut self.phase, Phase::Ready) {
            Phase::CatchingUp { calls } | Phase::Recovering { calls } => calls,
            Phase::Ready => Vec::new(),
            Phase::Stopping => {
                self.phase = Phase::Stopping;
                return Ok(());
            }
        };
        for Asked { held, call } in calls {
            self.request(held, &call, turn)?;
        }

        Ok(())
    }

    /// Queues the request `call` asks for for the lane, its caller answered once its terminal entry commits.
    pub(super) fn request(&mut self, held: Held<Called>, call: &Call, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut batch = Batch::new();
        batch.event(&Requested { program: call.program, input: call.input }, call.cause)?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            turn.answer(held, &Called::Unavailable)?;
            return Ok(());
        };
        self.commits.push_back(Commit::Request { held, batch });

        Ok(())
    }

    /// Appends the next commit waiting when none is in flight, against the head as the driver last heard it, and
    /// starts the requests waiting.
    pub(super) fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.dispatch(turn)?;

        if let Lane::Appending { .. } = self.lane {
            return Ok(());
        }

        let Some(commit) = self.commits.pop_front() else {
            return Ok(());
        };
        let batch = match &commit {
            Commit::Request { batch, .. } | Commit::Terminal { batch, .. } | Commit::Recovery { batch } => {
                batch.clone()
            }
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

        match appended {
            Appended::Committed { first, head } => {
                self.head = self.head.max(head);
                self.committed(commit, first, turn)?;
            }
            Appended::HeadMoved { actual } => {
                self.head = self.head.max(actual);
                self.commits.push_front(commit);
            }
            refused => self.refused(commit, refused, turn)?,
        }

        self.follow(turn)
    }

    /// `commit` committed, its first entry at `first`.
    fn committed(&mut self, commit: Commit, first: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match commit {
            Commit::Request { held, .. } if matches!(self.phase, Phase::Stopping) => {
                turn.answer(held, &Called::Unavailable)?;
            }
            Commit::Request { held, .. } => self.waiters.entry(first).or_default().push(held),
            Commit::Terminal { number, request, outcome, .. } => {
                self.runs.remove(&number);
                self.answer_waiters(request, &outcome.called(first), turn)?;
            }
            Commit::Recovery { .. } => {
                self.ready(turn)?;
            }
        }

        Ok(())
    }

    /// The journal refused `commit` for a reason other than a moved head, which making it again would not change.
    fn refused(&mut self, commit: Commit, refused: Appended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match commit {
            Commit::Request { held, .. } => {
                turn.log(Level::Warn, format_args!("the journal refused a call's request: {refused:?}"));
                turn.answer(held, &Called::Unavailable)?;
            }
            // A run whose output the journal refuses fails, so its request is not left open.
            Commit::Terminal { number, outcome: Outcome::Transition { .. } | Outcome::Memoized { .. }, .. } => {
                let detail = format!("the journal refused the run's output: {refused:?}");
                self.fault(number, FaultReason::Failed, &detail, turn)?;
            }
            Commit::Terminal { number, request, outcome: Outcome::Fault { .. }, .. } => {
                turn.log(Level::Error, format_args!("the journal refused a run's fault: {refused:?}"));
                self.runs.remove(&number);
                self.answer_waiters(request, &Called::Unavailable, turn)?;
            }
            Commit::Recovery { .. } => {
                turn.log(Level::Error, format_args!("the journal refused the driver's recovery: {refused:?}"));
                self.ready(turn)?;
            }
        }

        Ok(())
    }

    /// Answers each call waiting on the request at `request` with `called`.
    fn answer_waiters(&mut self, request: Seq, called: &Called, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for held in self.waiters.remove(&request).into_iter().flatten() {
            turn.answer(held, called)?;
        }

        Ok(())
    }
}
