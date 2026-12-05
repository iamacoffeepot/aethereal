//! The journal's root (ADR-0063).

#[cfg(test)]
mod tests;

use crate::actor::jobs::{
    Commit, Committing, Describe, Describing, Fetch, Fetching, Keep, Keeping, Open, Opened, Opening, Page, Paging,
};
use crate::{
    Advanced, Append, Appended, ArtifactRead, EntriesRead, GetHead, HeadIs, JournalConfig, Listen, ReadArtifact,
    ReadEntries, ReadSchema, SchemaRead, Seq, Stage, StagePayload, Staged,
};
use aethereal_actor::{Answered, Beginning, Bytes, Ended, Fault, Held, Later, Level, Speaks, Subscribers, Turn, actor};
use aethereal_data::{Bound, Digest, KindId, Plain};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::mem;

/// The journal: one append-only log of typed events, the content-addressed artifacts they cite, and the schema of every
/// kind either is written as, kept through its host's [`Vault`](crate::Vault) (ADR-0063). An actor asks it at its
/// typed path, `path::<Journal>(())`: [`GetHead`], [`Stage`], [`Append`], [`ReadEntries`], [`ReadArtifact`], and
/// [`ReadSchema`]; and tells it [`Listen`] to be told [`Advanced`] each time the log moves on.
///
/// It opens its vault as it begins, holding what it is asked until it has, in the order asked. It runs one append at a
/// time, in the order asked, so an append built against the head another moves is refused as stale rather than raced;
/// stagings and reads run beside it, and the head is answered from what it holds.
#[derive(Bound)]
#[kind(name = "aether.mobius.journal")]
pub struct Journal {
    config: JournalConfig,
    phase: Phase,
    listeners: Subscribers<(Advanced,)>,
}

/// Why the journal failed: it could not open its vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.journal.unopened")]
pub struct Unopened;

/// Where the journal is in beginning.
#[derive(Bound)]
enum Phase {
    /// Its vault is opening: what it was asked, in the order asked, waits for it.
    Opening { asks: Vec<Ask> },
    /// Its vault is open.
    Open { open: Box<Ledger> },
}

/// A request the journal holds, with what it asked.
#[derive(Bound)]
enum Ask {
    GetHead { held: Held<HeadIs> },
    Stage { held: Held<Staged>, payload: StagePayload },
    Append { held: Held<Appended>, expect_head: Seq, batch: Bytes },
    ReadEntries { held: Held<EntriesRead>, read: ReadEntries },
    ReadArtifact { held: Held<ArtifactRead>, digest: Digest },
    ReadSchema { held: Held<SchemaRead>, kind_id: KindId },
}

/// An append waiting for the write lane.
#[derive(Bound)]
struct Waiting {
    held: Held<Appended>,
    expect_head: Seq,
    batch: Bytes,
}

/// The append the journal is running.
#[derive(Bound)]
enum Lane {
    /// None.
    Idle,
    /// One, which `held` is answered with.
    Appending { held: Held<Appended> },
}

/// The journal once its vault is open.
#[derive(Bound)]
struct Ledger {
    /// The log's head, as the last append it committed left it.
    head: Seq,
    lane: Lane,
    /// The appends waiting for the lane, in the order asked.
    queue: VecDeque<Waiting>,
    /// The stagings it holds, each by the number of the job it ran for it.
    stagings: BTreeMap<u64, Held<Staged>>,
    /// The reads of the log it holds, each by the number of the job it ran for it.
    pages: BTreeMap<u64, Held<EntriesRead>>,
    /// The reads of artifacts it holds, each by the number of the job it ran for it.
    fetches: BTreeMap<u64, Held<ArtifactRead>>,
    /// The reads of schemas it holds, each by the number of the job it ran for it.
    descriptions: BTreeMap<u64, Held<SchemaRead>>,
    /// The number of the next job it runs.
    next: u64,
}

impl Ledger {
    /// The journal open at `head`, running nothing.
    const fn at(head: Seq) -> Self {
        Self {
            head,
            lane: Lane::Idle,
            queue: VecDeque::new(),
            stagings: BTreeMap::new(),
            pages: BTreeMap::new(),
            fetches: BTreeMap::new(),
            descriptions: BTreeMap::new(),
            next: 0,
        }
    }

    /// The number of the next job it runs.
    const fn number(&mut self) -> u64 {
        let number = self.next;
        self.next += 1;
        number
    }

    /// Answers `ask`, runs the job that will, or queues it for the lane when it is an append.
    fn take(&mut self, ask: Ask, config: JournalConfig, turn: &mut Turn<'_, Journal>) -> Result<(), Fault> {
        match ask {
            Ask::GetHead { held } => turn.answer(held, &HeadIs { head: self.head })?,
            Ask::Stage { held, payload } => self.stage(held, payload, config, turn)?,
            Ask::Append { held, expect_head, batch } => self.queue.push_back(Waiting { held, expect_head, batch }),
            Ask::ReadEntries { held, read } => {
                let number = self.number();
                let limit = read.limit.min(config.most_read_entries);
                turn.run(&Page { since: read.since, limit }, &Paging { number })?;
                self.pages.insert(number, held);
            }
            Ask::ReadArtifact { held, digest } => {
                let number = self.number();
                turn.run(&Fetch { digest }, &Fetching { number })?;
                self.fetches.insert(number, held);
            }
            Ask::ReadSchema { held, kind_id } => {
                let number = self.number();
                turn.run(&Describe { kind_id }, &Describing { number })?;
                self.descriptions.insert(number, held);
            }
        }

        Ok(())
    }

    /// Runs the staging of `payload`.
    fn stage(
        &mut self,
        held: Held<Staged>,
        payload: StagePayload,
        config: JournalConfig,
        turn: &mut Turn<'_, Journal>,
    ) -> Result<(), Fault> {
        let number = self.number();
        let recorded_at_millis = turn.wall_time().millis();
        let keep = Keep { payload, recorded_at_millis, most_artifact_bytes: config.most_artifact_bytes };
        turn.run(&keep, &Keeping { number })?;
        self.stagings.insert(number, held);

        Ok(())
    }

    /// Runs the next append waiting when none is running.
    fn pump(&mut self, config: JournalConfig, turn: &mut Turn<'_, Journal>) -> Result<(), Fault> {
        if let Lane::Appending { .. } = self.lane {
            return Ok(());
        }

        let Some(Waiting { held, expect_head, batch }) = self.queue.pop_front() else {
            return Ok(());
        };
        let recorded_at_millis = turn.wall_time().millis();
        turn.run(&Commit { expect_head, batch, recorded_at_millis, config }, &Committing)?;
        self.lane = Lane::Appending { held };

        Ok(())
    }
}

impl Journal {
    /// Answers `ask` once the vault is open, or keeps it until then.
    fn take(&mut self, ask: Ask, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &mut self.phase {
            Phase::Opening { asks } => asks.push(ask),
            Phase::Open { open } => {
                open.take(ask, self.config, turn)?;
                open.pump(self.config, turn)?;
            }
        }

        Ok(())
    }

    /// The journal once open: none while its vault is opening, when no job but the opening runs, so no answer of
    /// another job arrives.
    fn open(&mut self) -> Option<&mut Ledger> {
        match &mut self.phase {
            Phase::Open { open } => Some(open),
            Phase::Opening { .. } => None,
        }
    }
}

#[actor]
impl Journal {
    fn begin(config: JournalConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.run(&Open, &Opening)?;

        Ok(Self { config, phase: Phase::Opening { asks: Vec::new() }, listeners: Subscribers::new() })
    }

    #[request]
    fn get_head(&mut self, GetHead: GetHead, turn: &mut Turn<'_, Self>) -> Result<Later<HeadIs>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::GetHead { held }, turn)?;

        Ok(later)
    }

    #[request]
    fn stage(&mut self, Stage { payload }: Stage, turn: &mut Turn<'_, Self>) -> Result<Later<Staged>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::Stage { held, payload }, turn)?;

        Ok(later)
    }

    #[request]
    fn append(
        &mut self,
        Append { expect_head, batch }: Append,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<Appended>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::Append { held, expect_head, batch }, turn)?;

        Ok(later)
    }

    #[request]
    fn read_entries(&mut self, read: ReadEntries, turn: &mut Turn<'_, Self>) -> Result<Later<EntriesRead>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::ReadEntries { held, read }, turn)?;

        Ok(later)
    }

    #[request]
    fn read_artifact(
        &mut self,
        ReadArtifact { digest }: ReadArtifact,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ArtifactRead>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::ReadArtifact { held, digest }, turn)?;

        Ok(later)
    }

    #[request]
    fn read_schema(
        &mut self,
        ReadSchema { kind_id }: ReadSchema,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<SchemaRead>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::ReadSchema { held, kind_id }, turn)?;

        Ok(later)
    }

    /// Holds the sender among those told of each append, watching it, whether the vault is open yet or not: an append
    /// commits only once it is, and is told then.
    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn listen(&mut self, Listen: Listen, turn: &mut Turn<'_, Self, Speaks<(Advanced,)>>) -> Result<(), Fault> {
        let listener = *turn.from();
        self.listeners.subscribe(turn, listener);

        Ok(())
    }

    /// A listener has ended: it is told nothing more.
    #[ended]
    #[allow(clippy::unnecessary_wraps, reason = "actor ended handler returns Result")]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.listeners.ended(&ended);

        Ok(())
    }

    #[answer]
    fn opened(
        &mut self,
        (answered, Opening): (Answered<Opened>, Opening),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Opened::Open { head }) = answered else {
            turn.log(Level::Error, format_args!("the journal's vault did not open: {answered:?}"));
            return Err(Fault::new(&Unopened)?);
        };
        let opened = Phase::Open { open: Box::new(Ledger::at(head)) };
        let Phase::Opening { asks } = mem::replace(&mut self.phase, opened) else {
            return Ok(());
        };
        for ask in asks {
            self.take(ask, turn)?;
        }

        Ok(())
    }

    #[answer]
    fn kept(
        &mut self,
        (answered, Keeping { number }): (Answered<Staged>, Keeping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.stagings.remove(&number)) else {
            return Ok(());
        };
        let staged = match answered {
            Answered::Yes(staged) => staged,
            Answered::No(_) => Staged::Failed,
        };
        turn.answer(held, &staged)?;

        Ok(())
    }

    #[answer]
    fn committed(
        &mut self,
        (answered, Committing): (Answered<Appended>, Committing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let config = self.config;
        let Phase::Open { open } = &mut self.phase else {
            return Ok(());
        };
        let Lane::Appending { held } = mem::replace(&mut open.lane, Lane::Idle) else {
            return Ok(());
        };
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(_) => Appended::Failed,
        };
        if let Appended::Committed { head, .. } = appended {
            open.head = head;
            turn.to(&self.listeners).send(&Advanced { head })?;
        }
        turn.answer(held, &appended)?;

        open.pump(config, turn)
    }

    #[answer]
    fn paged(
        &mut self,
        (answered, Paging { number }): (Answered<EntriesRead>, Paging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.pages.remove(&number)) else {
            return Ok(());
        };
        // A page its job put that did not fit the engine's budget for blobs reaches here unanswered.
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => EntriesRead::Failed,
        };
        turn.answer(held, &read)?;

        Ok(())
    }

    #[answer]
    fn fetched(
        &mut self,
        (answered, Fetching { number }): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.fetches.remove(&number)) else {
            return Ok(());
        };
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => ArtifactRead::Failed,
        };
        turn.answer(held, &read)?;

        Ok(())
    }

    #[answer]
    fn described(
        &mut self,
        (answered, Describing { number }): (Answered<SchemaRead>, Describing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.descriptions.remove(&number)) else {
            return Ok(());
        };
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => SchemaRead::Failed,
        };
        turn.answer(held, &read)?;

        Ok(())
    }
}
