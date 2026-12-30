//! The journal's root (ADR-0063).

#[cfg(test)]
mod tests;

use crate::actor::jobs::{
    Commit, Committed, Committing, Describe, Describing, Fetch, FetchMany, Fetching, FetchingMany, Keep, Keeping,
    Measure, MeasureMany, Measuring, MeasuringMany, Open, Opened, Opening, Page, Paging, ReadingStats, Stats, Trace,
    Tracing,
};
use crate::{
    Advanced, Append, Appended, ArtifactCitationsRead, ArtifactRead, ArtifactStat, ArtifactsRead, ArtifactsStat,
    BYTES_PER_WRITTEN, EntriesRead, Entry, GetHead, HeadIs, JournalConfig, Listen, ReadArtifact, ReadArtifactCitations,
    ReadArtifacts, ReadEntries, ReadSchema, ReadStats, SchemaRead, Seq, Stage, StagePayload, Staged, StatArtifact,
    StatArtifacts, StatsRead,
};
use aethereal_actor::{Answered, Beginning, Bytes, Ended, Fault, Held, Later, Level, Speaks, Subscribers, Turn, actor};
use aethereal_data::{Bound, Budget, Digest, KindId, Plain, from_bytes, to_bytes};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::mem;

/// The journal: one append-only log of typed events, the content-addressed artifacts they cite, and the schema of every
/// kind either is written as, kept through its host's [`Vault`](crate::Vault) (ADR-0063). An actor asks it at its
/// typed path, `path::<Journal>(())`: [`GetHead`], [`Stage`], [`Append`], [`ReadEntries`], [`ReadArtifact`],
/// [`StatArtifact`], [`ReadArtifactCitations`], and [`ReadSchema`]; and tells it [`Listen`] to be told [`Advanced`] each time the log moves on.
///
/// It opens its vault as it begins, holding what it is asked until it has, in the order asked. It runs one append at a
/// time, in the order asked, so an append built against the head another moves is refused as stale rather than raced;
/// stagings and reads run beside it, and the head is answered from what it holds.
#[derive(Bound)]
#[kind(name = "bloomery.journal")]
pub struct Journal {
    config: JournalConfig,
    phase: Phase,
    listeners: Subscribers<(Advanced,)>,
}

/// Why the journal failed: it could not open its vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.unopened")]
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
    ReadArtifacts { held: Held<ArtifactsRead>, digests: Vec<Digest> },
    StatArtifact { held: Held<ArtifactStat>, digest: Digest },
    StatArtifacts { held: Held<ArtifactsStat>, digests: Vec<Digest> },
    ReadArtifactCitations { held: Held<ArtifactCitationsRead>, digest: Digest },
    ReadSchema { held: Held<SchemaRead>, kind_id: KindId },
    ReadStats { held: Held<StatsRead> },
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

/// The most entries kept in the journal's in-memory tail cache.
const MOST_TAIL_ENTRIES: usize = 4_096;
/// The most payload bytes kept in the journal's in-memory tail cache.
const MOST_TAIL_BYTES: u64 = 8 << 20;

/// Contiguous suffix of recently committed entries ending at the ledger's head, so live `ReadEntries` calls resolve
/// inline on the journal actor without touching `Runner::Io` or `SQLite`.
#[derive(Bound)]
struct TailCache {
    entries: VecDeque<Entry>,
    bytes: u64,
}

impl TailCache {
    const fn new() -> Self {
        Self { entries: VecDeque::new(), bytes: 0 }
    }

    fn entry_bytes(entry: &Entry) -> u64 {
        let payload = u64::try_from(entry.payload.len()).unwrap_or(u64::MAX);
        let citations = u64::try_from(entry.citations.len()).unwrap_or(u64::MAX).saturating_mul(48);
        payload.saturating_add(citations).saturating_add(64)
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    fn push_committed(&mut self, committed: Vec<Entry>) {
        let Some(first) = committed.first().map(|entry| entry.seq.value()) else {
            return;
        };
        let contiguous = self.entries.back().is_none_or(|back| back.seq.value().saturating_add(1) == first);
        if !contiguous {
            self.clear();
        }
        for entry in committed {
            let size = Self::entry_bytes(&entry);
            if size > MOST_TAIL_BYTES {
                self.clear();
                return;
            }
            self.bytes = self.bytes.saturating_add(size);
            self.entries.push_back(entry);
        }
        while self.entries.len() > MOST_TAIL_ENTRIES || self.bytes > MOST_TAIL_BYTES {
            let Some(dropped) = self.entries.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(Self::entry_bytes(&dropped));
        }
    }

    fn slice(&self, since: Seq, limit: u32, head: Seq) -> Option<Vec<Entry>> {
        if self.entries.back()?.seq != head {
            return None;
        }
        let first = self.entries.front()?.seq.value();
        let wanted = since.value().checked_add(1)?;
        if wanted < first {
            return None;
        }
        let start = usize::try_from(wanted - first).ok()?;
        let take = usize::try_from(limit).unwrap_or(usize::MAX);
        if start >= self.entries.len() {
            return Some(Vec::new());
        }
        let end = start.saturating_add(take).min(self.entries.len());
        Some(self.entries.range(start..end).cloned().collect())
    }
}

/// The journal once its vault is open.
#[derive(Bound)]
struct Ledger {
    /// The log's head, as the last append it committed left it.
    head: Seq,
    /// Contiguous suffix of recently committed entries ending at `head`.
    tail: TailCache,
    lane: Lane,
    /// The appends waiting for the lane, in the order asked.
    queue: VecDeque<Waiting>,
    /// The stagings it holds, each by the number of the job it ran for it.
    stagings: BTreeMap<u64, Held<Staged>>,
    /// The reads of the log it holds, each by the number of the job it ran for it.
    pages: BTreeMap<u64, Held<EntriesRead>>,
    /// The reads of artifacts it holds, each by the number of the job it ran for it.
    fetches: BTreeMap<u64, Held<ArtifactRead>>,
    /// The batched reads of artifacts it holds, each by the number of the job it ran for it.
    fetches_many: BTreeMap<u64, Held<ArtifactsRead>>,
    /// The stats of artifacts it holds, each by the number of the job it ran for it.
    measures: BTreeMap<u64, Held<ArtifactStat>>,
    /// The batched stats of artifacts it holds, each by the number of the job it ran for it.
    measures_many: BTreeMap<u64, Held<ArtifactsStat>>,
    /// The reads of what artifacts cite it holds, each by the number of the job it ran for it.
    traces: BTreeMap<u64, Held<ArtifactCitationsRead>>,
    /// The reads of schemas it holds, each by the number of the job it ran for it.
    descriptions: BTreeMap<u64, Held<SchemaRead>>,
    /// The reads of vault statistics it holds, each by the number of the job it ran for it.
    stats_reads: BTreeMap<u64, Held<StatsRead>>,
    /// The number of the next job it runs.
    next: u64,
}

impl Ledger {
    /// The journal open at `head`, running nothing.
    const fn at(head: Seq) -> Self {
        Self {
            head,
            tail: TailCache::new(),
            lane: Lane::Idle,
            queue: VecDeque::new(),
            stagings: BTreeMap::new(),
            pages: BTreeMap::new(),
            fetches: BTreeMap::new(),
            fetches_many: BTreeMap::new(),
            measures: BTreeMap::new(),
            measures_many: BTreeMap::new(),
            traces: BTreeMap::new(),
            descriptions: BTreeMap::new(),
            stats_reads: BTreeMap::new(),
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
                let limit = read.limit.min(config.most_read_entries);
                if read.since >= self.head || limit == 0 {
                    let reply = to_bytes(&Vec::<Entry>::new())
                        .ok()
                        .and_then(|raw| turn.put(raw).ok())
                        .map_or(EntriesRead::Failed, |entries| EntriesRead::Read { entries, head: self.head });
                    turn.answer(held, &reply)?;
                    return Ok(());
                }
                if let Some(entries) = self.tail.slice(read.since, limit, self.head) {
                    let reply = to_bytes(&entries)
                        .ok()
                        .and_then(|raw| turn.put(raw).ok())
                        .map_or(EntriesRead::Failed, |entries| EntriesRead::Read { entries, head: self.head });
                    turn.answer(held, &reply)?;
                    return Ok(());
                }
                let number = self.number();
                turn.run(&Page { since: read.since, limit }, &Paging { number })?;
                self.pages.insert(number, held);
            }
            Ask::ReadArtifact { held, digest } => {
                let number = self.number();
                turn.run(&Fetch { digest }, &Fetching { number })?;
                self.fetches.insert(number, held);
            }
            Ask::ReadArtifacts { held, digests } => {
                if digests.is_empty() {
                    turn.answer(held, &ArtifactsRead::Read { items: Vec::new() })?;
                    return Ok(());
                }
                let number = self.number();
                turn.run(&FetchMany { digests }, &FetchingMany { number })?;
                self.fetches_many.insert(number, held);
            }
            Ask::StatArtifact { held, digest } => {
                let number = self.number();
                turn.run(&Measure { digest }, &Measuring { number })?;
                self.measures.insert(number, held);
            }
            Ask::StatArtifacts { held, digests } => {
                if digests.is_empty() {
                    turn.answer(held, &ArtifactsStat::Read { items: Vec::new() })?;
                    return Ok(());
                }
                let number = self.number();
                turn.run(&MeasureMany { digests }, &MeasuringMany { number })?;
                self.measures_many.insert(number, held);
            }
            Ask::ReadArtifactCitations { held, digest } => {
                let number = self.number();
                turn.run(&Trace { digest }, &Tracing { number })?;
                self.traces.insert(number, held);
            }
            Ask::ReadSchema { held, kind_id } => {
                let number = self.number();
                turn.run(&Describe { kind_id }, &Describing { number })?;
                self.descriptions.insert(number, held);
            }
            Ask::ReadStats { held } => {
                let number = self.number();
                turn.run(&Stats, &ReadingStats { number })?;
                self.stats_reads.insert(number, held);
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
    fn read_artifacts(
        &mut self,
        ReadArtifacts { digests }: ReadArtifacts,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ArtifactsRead>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::ReadArtifacts { held, digests }, turn)?;

        Ok(later)
    }

    #[request]
    fn stat_artifact(
        &mut self,
        StatArtifact { digest }: StatArtifact,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ArtifactStat>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::StatArtifact { held, digest }, turn)?;

        Ok(later)
    }

    #[request]
    fn stat_artifacts(
        &mut self,
        StatArtifacts { digests }: StatArtifacts,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ArtifactsStat>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::StatArtifacts { held, digests }, turn)?;

        Ok(later)
    }

    #[request]
    fn read_artifact_citations(
        &mut self,
        ReadArtifactCitations { digest }: ReadArtifactCitations,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ArtifactCitationsRead>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::ReadArtifactCitations { held, digest }, turn)?;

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

    #[request]
    fn read_stats(&mut self, ReadStats: ReadStats, turn: &mut Turn<'_, Self>) -> Result<Later<StatsRead>, Fault> {
        let (held, later) = turn.hold();
        self.take(Ask::ReadStats { held }, turn)?;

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
        (answered, Committing): (Answered<Committed>, Committing),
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
            Answered::Yes(Committed::Committed { first, head, entries }) => {
                if let Some(entries) = entries {
                    let raw = turn.read(&entries);
                    let mut budget = Budget::new(raw.len().saturating_mul(BYTES_PER_WRITTEN));
                    if let Ok(decoded) = from_bytes::<Vec<Entry>>(raw, &mut budget) {
                        open.tail.push_committed(decoded);
                    } else {
                        open.tail.clear();
                    }
                } else {
                    open.tail.clear();
                }
                open.head = head;
                turn.to(&self.listeners).send(&Advanced { head })?;
                Appended::Committed { first, head }
            }
            Answered::Yes(Committed::Other(appended)) => appended,
            Answered::No(_) => Appended::Failed,
        };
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
    fn fetched_many(
        &mut self,
        (answered, FetchingMany { number }): (Answered<ArtifactsRead>, FetchingMany),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.fetches_many.remove(&number)) else {
            return Ok(());
        };
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => ArtifactsRead::Failed,
        };
        turn.answer(held, &read)?;

        Ok(())
    }

    #[answer]
    fn measured(
        &mut self,
        (answered, Measuring { number }): (Answered<ArtifactStat>, Measuring),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.measures.remove(&number)) else {
            return Ok(());
        };
        let stat = match answered {
            Answered::Yes(stat) => stat,
            Answered::No(_) => ArtifactStat::Failed,
        };
        turn.answer(held, &stat)?;

        Ok(())
    }

    #[answer]
    fn measured_many(
        &mut self,
        (answered, MeasuringMany { number }): (Answered<ArtifactsStat>, MeasuringMany),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.measures_many.remove(&number)) else {
            return Ok(());
        };
        let stat = match answered {
            Answered::Yes(stat) => stat,
            Answered::No(_) => ArtifactsStat::Failed,
        };
        turn.answer(held, &stat)?;

        Ok(())
    }

    #[answer]
    fn traced(
        &mut self,
        (answered, Tracing { number }): (Answered<ArtifactCitationsRead>, Tracing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.traces.remove(&number)) else {
            return Ok(());
        };
        // Citations its job put that did not fit the engine's budget for blobs reach here unanswered.
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => ArtifactCitationsRead::Failed,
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

    #[answer]
    fn stats_read(
        &mut self,
        (answered, ReadingStats { number }): (Answered<StatsRead>, ReadingStats),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.open().and_then(|open| open.stats_reads.remove(&number)) else {
            return Ok(());
        };
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => StatsRead::Failed,
        };
        turn.answer(held, &read)?;

        Ok(())
    }
}
