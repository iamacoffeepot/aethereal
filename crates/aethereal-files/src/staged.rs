//! A staged write of one file, beneath the file capability's root (ADR-0039).

use crate::stage::Stage;
use crate::{CommitStaged, DiscardStaged, FileWritten, Files, WritePart};
use aethereal_actor::{Answered, Beginning, Bytes, Ended, ErasedActorRef, Fault, Held, Reply, Turn, actor};
use aethereal_data::{Bound, Plain};
use std::collections::VecDeque;
use std::mem;

/// A staged write of one file: its parts written one at a time, in the order asked, landing nowhere a reader sees
/// until it is committed, when they land as the whole file; or discarded, the file left as it was (ADR-0039). It stands
/// beneath [`Files`], keyed by the number `Files` gave it, and is asked a [`WritePart`] and a [`CommitStaged`], and sent
/// a [`DiscardStaged`]. Holding a reference to it is what lets an actor write, commit, or discard it.
///
/// It ends once it is committed or discarded. A part that fails discards it, so what is committed is every part asked
/// before the commit, or nothing. It watches the actor that opened it, and when that one ends with the write neither
/// committed nor being committed, discards it.
#[derive(Bound)]
#[kind(name = "aether.files.staged")]
pub struct Staged {
    /// The number `Files` gave it, which names it to the host's storage.
    number: u64,
    /// The actor that opened it.
    opener: ErasedActorRef,
    /// What it is doing.
    doing: Doing,
    /// The parts, and the commit, asked behind the step running, each run once the one before it is answered.
    waiting: VecDeque<Waiting>,
}

/// What a staged write is made from: the number `Files` gave it, and the actor that opened it.
#[derive(Bound)]
#[kind(name = "aether.files.staged_config")]
pub struct StagedConfig {
    number: u64,
    opener: ErasedActorRef,
}

impl StagedConfig {
    /// A staged write `Files` numbered `number`, opened by `opener`.
    pub(crate) const fn new(number: u64, opener: ErasedActorRef) -> Self {
        Self { number, opener }
    }
}

/// What a staged write is doing: at most one step of it runs on the host's storage at a time.
#[derive(Bound)]
enum Doing {
    /// Nothing: it takes parts, a commit, and a discard.
    Open,
    /// Writing a part, for whoever asked it.
    Writing(Held<FileWritten>),
    /// Writing a part, for whoever asked it, and discarding once it is written.
    WritingToDiscard(Held<FileWritten>),
    /// Committing, for whoever asked it.
    Committing(Held<FileWritten>),
    /// Discarding.
    Discarding,
    /// Committed or discarded, and closing.
    Ended,
}

/// A part or the commit, asked while another step runs.
#[derive(Bound)]
enum Waiting {
    Part { held: Held<FileWritten>, bytes: Bytes },
    Commit { held: Held<FileWritten> },
}

/// What a staged write keeps for the step it runs: nothing, as it runs one at a time, and what it is doing names it.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.landing")]
pub struct Landing;

#[actor(key = u64, parent = Files)]
impl Staged {
    fn begin(config: StagedConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let StagedConfig { number, opener } = config;
        // An opener that ended before now is shown ended at once, so a write opened for one that is gone is discarded.
        turn.watch(opener);

        Ok(Self { number, opener, doing: Doing::Open, waiting: VecDeque::new() })
    }

    #[request]
    fn write(&mut self, part: WritePart, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if self.is_sealed() {
            return Ok(Reply::Now(FileWritten::Failed));
        }
        let (held, later) = turn.hold();
        if matches!(self.doing, Doing::Open) {
            turn.run(&Stage::part(self.number, part.bytes), &Landing)?;
            self.doing = Doing::Writing(held);
        } else {
            self.waiting.push_back(Waiting::Part { held, bytes: part.bytes });
        }

        Ok(Reply::Later(later))
    }

    #[request]
    fn commit(&mut self, _: CommitStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if self.is_sealed() {
            return Ok(Reply::Now(FileWritten::Failed));
        }
        let (held, later) = turn.hold();
        if matches!(self.doing, Doing::Open) {
            turn.run(&Stage::commit(self.number), &Landing)?;
            self.doing = Doing::Committing(held);
        } else {
            self.waiting.push_back(Waiting::Commit { held });
        }

        Ok(Reply::Later(later))
    }

    #[tell]
    fn discard(&mut self, _: DiscardStaged, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.discard_now(turn)
    }

    #[answer]
    fn landed(
        &mut self,
        (answered, _): (Answered<FileWritten>, Landing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let written = match answered {
            Answered::Yes(written) => written,
            Answered::No(_) => FileWritten::Failed,
        };
        let doing = mem::replace(&mut self.doing, Doing::Ended);
        self.doing = match doing {
            Doing::Writing(held) if written == FileWritten::Written => {
                turn.answer(held, &written)?;
                self.run_next(turn)?
            }
            // A part that failed may have left some of its bytes in the staged write, so it is never committed.
            Doing::Writing(held) => {
                turn.answer(held, &written)?;
                self.fail_waiting(turn)?;
                self.discarding(turn)?
            }
            Doing::WritingToDiscard(held) => {
                turn.answer(held, &written)?;
                self.discarding(turn)?
            }
            Doing::Committing(held) => {
                turn.answer(held, &written)?;
                turn.close();
                Doing::Ended
            }
            Doing::Discarding => {
                turn.close();
                Doing::Ended
            }
            // No step runs: an answer of a step it did not run changes nothing.
            idle @ (Doing::Open | Doing::Ended) => idle,
        };

        Ok(())
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if ended.actor() != self.opener {
            return Ok(());
        }

        self.discard_now(turn)
    }
}

impl Staged {
    /// Whether it takes no more parts or commit: it is committing, discarding, or ended, or a commit waits.
    fn is_sealed(&self) -> bool {
        let is_ending = !matches!(self.doing, Doing::Open | Doing::Writing(_));
        let is_commit_waiting = matches!(self.waiting.back(), Some(Waiting::Commit { .. }));

        is_ending || is_commit_waiting
    }

    /// Discards the staged write: at once when no step runs, once its part is written when one is, and not at all once
    /// it is committing or already discarding. Every part and commit waiting is answered `Failed`.
    fn discard_now(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.fail_waiting(turn)?;
        let doing = mem::replace(&mut self.doing, Doing::Ended);
        self.doing = match doing {
            Doing::Open => self.discarding(turn)?,
            Doing::Writing(held) => Doing::WritingToDiscard(held),
            ending @ (Doing::WritingToDiscard(_) | Doing::Committing(_) | Doing::Discarding | Doing::Ended) => ending,
        };

        Ok(())
    }

    /// Runs the step waiting first, and answers with what it is then doing: nothing, when none waits.
    fn run_next(&mut self, turn: &mut Turn<'_, Self>) -> Result<Doing, Fault> {
        let doing = match self.waiting.pop_front() {
            Some(Waiting::Part { held, bytes }) => {
                turn.run(&Stage::part(self.number, bytes), &Landing)?;
                Doing::Writing(held)
            }
            Some(Waiting::Commit { held }) => {
                turn.run(&Stage::commit(self.number), &Landing)?;
                Doing::Committing(held)
            }
            None => Doing::Open,
        };

        Ok(doing)
    }

    /// Runs the discard, and answers with what it is then doing.
    fn discarding(&self, turn: &mut Turn<'_, Self>) -> Result<Doing, Fault> {
        turn.run(&Stage::discard(self.number), &Landing)?;

        Ok(Doing::Discarding)
    }

    /// Answers every part and commit waiting `Failed`, as none of them will run.
    fn fail_waiting(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for waiting in self.waiting.drain(..) {
            let held = match waiting {
                Waiting::Part { held, .. } | Waiting::Commit { held } => held,
            };
            turn.answer(held, &FileWritten::Failed)?;
        }

        Ok(())
    }
}
