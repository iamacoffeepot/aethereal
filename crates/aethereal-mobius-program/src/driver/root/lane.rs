//! The driver's log follower, startup recovery, and serialized journal append lane (ADR-0064).

use super::{
    Appending, Asked, Commit, Driver, Lane, Outcome, Paging, PagingLog, Phase, RecoveringRequest, Startup, Unfolded,
    pack,
};
use crate::driver::mail::{Call, Called};
use crate::{FaultReason, Requested, unpack};
use aethereal_actor::{Bytes, Fault, Held, Level, Turn, path};
use aethereal_data::{Kind, to_bytes};
use aethereal_mobius_journal::{Append, Appended, Batch, Cause, Entry, Journal, ReadEntries, Seq};
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

/// The most entries the driver asks for in one read of the log.
const PAGE_ENTRIES: u32 = 256;

/// Initial event count per startup recovery batch; halved automatically if the journal enforces a smaller limit.
const RECOVERY_CHUNK_EVENTS: u32 = 32;

impl Driver {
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

            let is_request = entry.kind_key == Requested::KEY;
            let is_since_startup = entry.seq > startup;
            if is_request && is_since_startup {
                self.queue.push_back(entry.seq);
            }
        }

        Ok(())
    }

    fn recover(&mut self, startup: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let remaining: VecDeque<RecoveringRequest> = self
            .pending
            .iter()
            .filter(|&(seq, _)| seq <= startup)
            .map(|(seq, requested)| RecoveringRequest { seq, requested: requested.clone() })
            .collect();

        if remaining.is_empty() {
            return self.ready(turn);
        }

        if let Phase::CatchingUp { calls } = &mut self.phase {
            self.phase = Phase::Recovering { calls: mem::take(calls), remaining, chunk_size: RECOVERY_CHUNK_EVENTS };
        }

        self.enqueue_recovery_chunk(turn)
    }

    fn enqueue_recovery_chunk(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Phase::Recovering { remaining, chunk_size, .. } = &mut self.phase else {
            return Ok(());
        };
        if remaining.is_empty() {
            return self.ready(turn);
        }

        let count = usize::try_from(*chunk_size).unwrap_or(usize::MAX).max(1).min(remaining.len());
        let entries: Vec<RecoveringRequest> = remaining.drain(..count).collect();
        let mut batch = Batch::new();
        for entry in &entries {
            let fault = crate::Fault {
                program: entry.requested.program,
                input: entry.requested.input,
                reason: FaultReason::Interrupted,
                detail: String::from("the run was left unfinished as the engine stopped"),
            };
            batch.event(&fault, Cause::Entry(entry.seq))?;
        }

        let batch = pack(&batch, turn)?;
        self.commits.push_back(Commit::Recovery { entries, batch });

        Ok(())
    }

    fn ready(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let calls = match mem::replace(&mut self.phase, Phase::Ready) {
            Phase::CatchingUp { calls } | Phase::Recovering { calls, .. } => calls,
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

    pub(super) fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.dispatch(turn)?;

        if let Lane::Appending { .. } = self.lane {
            return Ok(());
        }

        let Some(commit) = self.commits.pop_front() else {
            return Ok(());
        };
        let batch = match &commit {
            Commit::Request { batch, .. } | Commit::Terminal { batch, .. } | Commit::Recovery { batch, .. } => {
                batch.clone()
            }
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head: self.head, batch }, &Appending)?;
        self.lane = Lane::Appending { commit };

        Ok(())
    }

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

    fn committed(&mut self, commit: Commit, first: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match commit {
            Commit::Request { held, .. } if matches!(self.phase, Phase::Stopping) => {
                turn.answer(held, &Called::Unavailable)?;
            }
            Commit::Request { held, .. } => self.waiters.entry(first).or_default().push(held),
            Commit::Terminal { request, outcome, .. } => {
                self.active.remove(&request);
                self.answer_waiters(request, &outcome.called(first), turn)?;
            }
            Commit::Recovery { .. } => {
                self.enqueue_recovery_chunk(turn)?;
            }
        }

        Ok(())
    }

    fn refused(&mut self, commit: Commit, refused: Appended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match commit {
            Commit::Request { held, .. } => {
                turn.log(Level::Warn, format_args!("the journal refused a call's request: {refused:?}"));
                turn.answer(held, &Called::Unavailable)?;
            }
            Commit::Terminal { request, outcome: Outcome::Transition { .. } | Outcome::Memoized { .. }, .. } => {
                let detail = format!("the journal refused the run's output: {refused:?}");
                self.fault_active(request, FaultReason::Failed, &detail, turn)?;
            }
            Commit::Terminal { request, outcome: Outcome::Fault { .. }, .. } => {
                turn.log(Level::Error, format_args!("the journal refused a run's fault: {refused:?}"));
                self.active.remove(&request);
                self.answer_waiters(request, &Called::Unavailable, turn)?;
            }
            Commit::Recovery { entries, .. } => {
                let is_oversized = matches!(refused, Appended::TooLarge);
                if is_oversized && entries.len() > 1 {
                    if let Phase::Recovering { remaining, chunk_size, .. } = &mut self.phase {
                        *chunk_size = u32::try_from(entries.len() / 2).unwrap_or(u32::MAX).max(1);
                        for entry in entries.into_iter().rev() {
                            remaining.push_front(entry);
                        }
                    }
                } else {
                    turn.log(Level::Error, format_args!("the journal refused the driver's recovery: {refused:?}"));
                }
                self.enqueue_recovery_chunk(turn)?;
            }
        }

        Ok(())
    }

    fn answer_waiters(&mut self, request: Seq, called: &Called, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for held in self.waiters.remove(&request).into_iter().flatten() {
            turn.answer(held, called)?;
        }

        Ok(())
    }
}
