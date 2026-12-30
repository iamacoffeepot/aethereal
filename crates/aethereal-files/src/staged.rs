//! A staged write of one file, beneath the file capability's root (ADR-0039).

use crate::backing::Backing;
use crate::stage::Stage;
use crate::{
    CommitStaged, DiscardStaged, FileWritten, Files, MountCommitStaged, MountDiscardStaged, MountWriteStaged, WritePart,
};
use aethereal_actor::{Answered, Beginning, Bytes, Due, Ended, ErasedActorRef, Fault, Held, Reply, Turn, actor};
use aethereal_data::{Bound, Plain};
use std::collections::VecDeque;
use std::mem;

/// A staged write of one file: its parts written one at a time, in the order asked, landing nowhere a reader sees
/// until it is committed, when they land as the whole file; or discarded, the file left as it was (ADR-0039). It stands
/// beneath [`Files`], keyed by the number `Files` gave it, and is asked a [`WritePart`] and a [`CommitStaged`], and sent
/// a [`DiscardStaged`]. Holding a reference to it is what lets an actor write, commit, or discard it.
///
/// It ends once it is committed or discarded. A part that fails discards it, so what is committed is every part asked
/// before the commit, or nothing. It watches the actor that opened it, and the one that serves its file's mount when one
/// does, and when either ends with the write neither committed nor being committed, discards it.
#[derive(Bound)]
#[kind(name = "aether.files.staged")]
pub struct Staged {
    /// The number `Files` gave it, which names it to what it is written through.
    number: u64,
    /// What it is written through.
    backing: Backing,
    /// What it is doing.
    doing: Doing,
    /// The parts, and the commit, asked behind the step running, each run once the one before it is answered.
    waiting: VecDeque<Waiting>,
}

/// What a staged write is made from: the number `Files` gave it, the actor that opened it, and what it is written
/// through.
#[derive(Bound)]
#[kind(name = "aether.files.staged_config")]
pub struct StagedConfig {
    number: u64,
    opener: ErasedActorRef,
    backing: Backing,
}

impl StagedConfig {
    /// A staged write `Files` numbered `number`, opened by `opener` and written through `backing`.
    pub(crate) const fn new(number: u64, opener: ErasedActorRef, backing: Backing) -> Self {
        Self { number, opener, backing }
    }
}

/// What a staged write is doing: at most one step of it runs at a time.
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
        let StagedConfig { number, opener, backing } = config;
        // An opener that ended before now is shown ended at once, so a write opened for one that is gone is discarded.
        turn.watch(opener);
        if let Backing::Mounted(handler) = backing {
            turn.watch(handler);
        }

        Ok(Self { number, backing, doing: Doing::Open, waiting: VecDeque::new() })
    }

    #[request]
    fn write(&mut self, part: WritePart, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if self.is_sealed() {
            return Ok(Reply::Now(FileWritten::Failed));
        }
        let (held, later) = turn.hold();
        if matches!(self.doing, Doing::Open) {
            self.write_part(part.bytes, turn)?;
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
            self.commit_parts(turn)?;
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

    /// The opener has ended, so no one is left to commit it; or the actor that serves its mount has, and what it held
    /// with it. A step asked of an actor that has ended is answered at once, so either way it discards and closes.
    #[ended]
    fn ended(&mut self, _: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
                self.write_part(bytes, turn)?;
                Doing::Writing(held)
            }
            Some(Waiting::Commit { held }) => {
                self.commit_parts(turn)?;
                Doing::Committing(held)
            }
            None => Doing::Open,
        };

        Ok(doing)
    }

    /// Runs the discard, and answers with what it is then doing.
    fn discarding(&self, turn: &mut Turn<'_, Self>) -> Result<Doing, Fault> {
        let number = self.number;
        match self.backing {
            Backing::Mounted(handler) => {
                turn.to(handler).within(Due::Never).ask(&MountDiscardStaged { number }, &Landing)?;
            }
            Backing::Stored(_) => {
                turn.run(&Stage::discard(number), &Landing)?;
            }
        }

        Ok(Doing::Discarding)
    }

    /// Writes `bytes` after the parts it holds. As every step, it is due `Never`, whatever its asker's deadline: the
    /// next step waits until this one is done, not until its asker has given up on it (ADR-0039).
    fn write_part(&self, bytes: Bytes, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.number;
        match self.backing {
            Backing::Mounted(handler) => {
                turn.to(handler).within(Due::Never).ask(&MountWriteStaged { number, bytes }, &Landing)?;
            }
            Backing::Stored(_) => {
                turn.run(&Stage::part(number, bytes), &Landing)?;
            }
        }

        Ok(())
    }

    /// Lands the parts it holds as the whole file.
    fn commit_parts(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.number;
        match self.backing {
            Backing::Mounted(handler) => {
                turn.to(handler).within(Due::Never).ask(&MountCommitStaged { number }, &Landing)?;
            }
            Backing::Stored(_) => {
                turn.run(&Stage::commit(number), &Landing)?;
            }
        }

        Ok(())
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
