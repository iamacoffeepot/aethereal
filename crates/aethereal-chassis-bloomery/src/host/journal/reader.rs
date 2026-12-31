//! The journal's readers: threads that each read its database through a connection of their own, and its artifacts'
//! files, beside the writer, as WAL lets them (ADR-0063).
#![allow(clippy::disallowed_methods, reason = "the native host's journal owns its directory on disk (ADR-0063)")]

use super::blobs::Blobs;
use super::tables::{DATABASE, LOCK, head, number, plain, sql};
use aethereal_bloomery_journal::{
    ArtifactKindStats, Cause, Entry, EntryPage, ErasedRef, Found, HeadMoved, KindSchema, Seq, Stored, StoredStat,
    Symbol, Unkept, VaultStats,
};
use aethereal_chassis_headless::Deliver;
use aethereal_data::{Digest, Kind, KindId, KindKey, KindName, SchemaNodes, Str, to_bytes};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, Transaction, params};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a reader is asked, with where to deliver what came of it.
pub enum ReadWork {
    /// Read at most `limit` entries after `since`, with the log's head.
    Entries { since: Seq, limit: u32, done: Deliver<Result<EntryPage, Unkept>> },
    /// Read the artifact `digest` names.
    Artifact { digest: Digest, done: Deliver<Result<Found<Stored>, Unkept>> },
    /// Read every artifact in `digests` in one read transaction.
    Artifacts { digests: Vec<Digest>, done: Deliver<Result<Vec<Found<Stored>>, Unkept>> },
    /// Read what is recorded of the artifact `digest` names, and none of its bytes.
    Stat { digest: Digest, done: Deliver<Result<Found<StoredStat>, Unkept>> },
    /// Read what is recorded of every artifact in `digests` in one read transaction, and none of their bytes.
    StatMany { digests: Vec<Digest>, done: Deliver<Result<Vec<Found<StoredStat>>, Unkept>> },
    /// Read what the artifact `digest` names cites.
    Citations { digest: Digest, done: Deliver<Result<Found<Vec<ErasedRef>>, Unkept>> },
    /// Read the schema of the kind `kind_id`.
    Schema { kind_id: KindId, done: Deliver<Result<Found<KindSchema>, Unkept>> },
    /// Read aggregate storage and content statistics for this journal vault.
    Stats { done: Deliver<Result<VaultStats, Unkept>> },
}

/// A reader thread's own state, on its stack: the journal's database and artifacts, the gate the writer opens, and
/// whether it has its connection yet.
pub struct Reader {
    database: PathBuf,
    blobs: Blobs,
    opened: Arc<AtomicBool>,
    state: ReaderState,
}

/// Whether a reader has its connection.
enum ReaderState {
    /// Not yet: it opens one at its first read once the writer has opened the journal.
    Unopened,
    /// Open, read-only: closed as the reader's thread stops.
    Open(Connection),
}

impl Reader {
    /// A reader of the journal in `root`, which reads once the writer sets `opened`.
    pub fn new(root: &Path, opened: Arc<AtomicBool>) -> Self {
        Self { database: root.join(DATABASE), blobs: Blobs::beneath(root), opened, state: ReaderState::Unopened }
    }

    /// Does `work`, and delivers what came of it.
    pub fn run(&mut self, work: ReadWork) {
        match work {
            ReadWork::Entries { since, limit, done } => {
                done.deliver(self.read(|reading| entries(reading, since, limit)));
            }
            ReadWork::Artifact { digest, done } => done.deliver(self.artifact(digest)),
            ReadWork::Artifacts { digests, done } => done.deliver(self.artifacts(&digests)),
            ReadWork::Stat { digest, done } => done.deliver(self.read(|reading| stat(reading, digest))),
            ReadWork::StatMany { digests, done } => {
                done.deliver(self.read(|reading| digests.iter().map(|&digest| stat(reading, digest)).collect()));
            }
            ReadWork::Citations { digest, done } => done.deliver(self.read(|reading| citations(reading, digest))),
            ReadWork::Schema { kind_id, done } => done.deliver(self.read(|reading| schema(reading, kind_id))),
            ReadWork::Stats { done } => done.deliver(self.stats()),
        }
    }

    /// What `read` answers in one read transaction: refused before the writer has opened the journal, so a reader
    /// never makes or reads a database no lock guards.
    fn read<T>(&mut self, read: impl FnOnce(&Transaction<'_>) -> Result<T, Unkept>) -> Result<T, Unkept> {
        if !self.opened.load(Ordering::Acquire) {
            return Err(Unkept);
        }

        if matches!(self.state, ReaderState::Unopened) {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            let connection = Connection::open_with_flags(&self.database, flags).map_err(|_| Unkept)?;
            connection
                .execute_batch(
                    "PRAGMA temp_store = MEMORY; PRAGMA cache_size = -8192; PRAGMA mmap_size = 268435456; PRAGMA busy_timeout = 5000;",
                )
                .map_err(|_| Unkept)?;
            self.state = ReaderState::Open(connection);
        }
        let ReaderState::Open(connection) = &mut self.state else {
            return Err(Unkept);
        };
        let reading = connection.transaction().map_err(|_| Unkept)?;

        read(&reading)
    }

    /// Reads the artifact `digest` names: its record and bytes (inline from `artifact_blobs` for small artifacts, or
    /// from its file under `blobs/` for larger ones).
    fn artifact(&mut self, digest: Digest) -> Result<Found<Stored>, Unkept> {
        let record = self.read(|reading| {
            let mut statement = reading
                .prepare_cached(
                    "SELECT a.kind_key, a.kind_id, b.data                      FROM artifacts a                      LEFT JOIN artifact_blobs b ON b.digest = a.digest                      WHERE a.digest = ?1",
                )
                .map_err(|_| Unkept)?;
            statement
                .query_row([&digest.bytes()[..]], |row| {
                    Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?, row.get::<_, Option<Vec<u8>>>(2)?))
                })
                .optional()
                .map_err(|_| Unkept)
        })?;
        let Some((kind_key, kind_id, inline)) = record else {
            return Ok(Found::Missing);
        };

        let framed = match inline {
            Some(bytes) => bytes,
            None => self.blobs.read(digest)?,
        };
        let stored = Stored { kind_key: plain(&kind_key)?, kind_id: plain(&kind_id)?, framed };
        Ok(Found::Found(stored))
    }

    /// Reads every artifact in `digests` in one read transaction, then reads any out-of-line files under `blobs/`.
    fn artifacts(&mut self, digests: &[Digest]) -> Result<Vec<Found<Stored>>, Unkept> {
        if digests.is_empty() {
            return Ok(Vec::new());
        }
        let records = self.read(|reading| {
            let mut statement = reading
                .prepare_cached(
                    "SELECT a.kind_key, a.kind_id, b.data                      FROM artifacts a                      LEFT JOIN artifact_blobs b ON b.digest = a.digest                      WHERE a.digest = ?1",
                )
                .map_err(|_| Unkept)?;
            let mut out = Vec::with_capacity(digests.len());
            for digest in digests {
                let row = statement
                    .query_row([&digest.bytes()[..]], |row| {
                        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?, row.get::<_, Option<Vec<u8>>>(2)?))
                    })
                    .optional()
                    .map_err(|_| Unkept)?;
                out.push(row);
            }
            Ok(out)
        })?;

        let mut out = Vec::with_capacity(records.len());
        for (&digest, record) in digests.iter().zip(records) {
            let Some((kind_key, kind_id, inline)) = record else {
                out.push(Found::Missing);
                continue;
            };
            let framed = match inline {
                Some(bytes) => bytes,
                None => self.blobs.read(digest)?,
            };
            out.push(Found::Found(Stored { kind_key: plain(&kind_key)?, kind_id: plain(&kind_id)?, framed }));
        }

        Ok(out)
    }

    /// Reads aggregate journal counts, distinct heads, per-kind artifact bytes, and on-disk database/blob sizes.
    fn stats(&mut self) -> Result<VaultStats, Unkept> {
        let mut stats = self.read(vault_stats)?;
        stats.database_bytes = database_disk_bytes(&self.database);
        let (blob_dir_file_count, blob_dir_bytes) = self.blobs.disk_usage();
        stats.blob_dir_file_count = blob_dir_file_count;
        stats.blob_dir_bytes = blob_dir_bytes;

        Ok(stats)
    }
}

/// At most `limit` entries after `since`, in order, with the log's head, as `reading` sees them.
fn entries(reading: &Transaction<'_>, since: Seq, limit: u32) -> Result<EntryPage, Unkept> {
    let head = head(reading)?;
    let mut statement = reading
        .prepare_cached(
            "SELECT seq, kind_key, kind_id, cause_seq, recorded_at_millis, payload FROM entries WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )
        .map_err(|_| Unkept)?;
    let rows = statement
        .query_map(params![sql(since.value())?, limit], |row| {
            Ok(EntryRow {
                seq: row.get(0)?,
                kind_key: row.get(1)?,
                kind_id: row.get(2)?,
                cause_seq: row.get(3)?,
                recorded_at_millis: row.get(4)?,
                payload: row.get(5)?,
            })
        })
        .map_err(|_| Unkept)?;
    let mut entry_rows = Vec::new();
    for row in rows {
        entry_rows.push(row.map_err(|_| Unkept)?);
    }
    if entry_rows.is_empty() {
        return Ok(EntryPage { entries: Vec::new(), head });
    }

    let first_seq = entry_rows[0].seq;
    let last_seq = entry_rows[entry_rows.len() - 1].seq;
    let mut cited_by_seq = citations_range(reading, first_seq, last_seq)?;
    let mut entries = Vec::with_capacity(entry_rows.len());
    for row in entry_rows {
        let citations = cited_by_seq.remove(&row.seq).unwrap_or_default();
        entries.push(row.entry(citations)?);
    }

    Ok(EntryPage { entries, head })
}

/// What is recorded of the artifact `digest` names, as `reading` sees it: its row in `artifacts` alone, whichever tier
/// holds its bytes.
fn stat(reading: &Transaction<'_>, digest: Digest) -> Result<Found<StoredStat>, Unkept> {
    let mut statement = reading
        .prepare_cached("SELECT kind_key, kind_id, size_bytes, recorded_at_millis FROM artifacts WHERE digest = ?1")
        .map_err(|_| Unkept)?;
    let row = statement
        .query_row([&digest.bytes()[..]], |row| {
            Ok(StatRow {
                kind_key: row.get(0)?,
                kind_id: row.get(1)?,
                size_bytes: row.get(2)?,
                recorded_at_millis: row.get(3)?,
            })
        })
        .optional()
        .map_err(|_| Unkept)?;

    row.map_or(Ok(Found::Missing), |row| row.stat().map(Found::Found))
}

/// What the artifact `digest` names cites, in order, as `reading` sees it: missing when no artifact of that digest is
/// kept, and none when one is kept that cites nothing.
fn citations(reading: &Transaction<'_>, digest: Digest) -> Result<Found<Vec<ErasedRef>>, Unkept> {
    let mut kept = reading.prepare_cached("SELECT 1 FROM artifacts WHERE digest = ?1").map_err(|_| Unkept)?;
    let is_kept = kept.exists([&digest.bytes()[..]]).map_err(|_| Unkept)?;
    if !is_kept {
        return Ok(Found::Missing);
    }

    let mut statement = reading
        .prepare_cached(
            "SELECT kind_key, kind_id, digest FROM artifact_citations WHERE artifact_digest = ?1 ORDER BY ordinal",
        )
        .map_err(|_| Unkept)?;
    let rows = statement.query_map([&digest.bytes()[..]], |row| erased(row, 0)).map_err(|_| Unkept)?;
    let mut citations = Vec::new();
    for row in rows {
        citations.push(plain(&row.map_err(|_| Unkept)?)?);
    }

    Ok(Found::Found(citations))
}

/// The plain bytes of the reference `row` holds from its column `first`: its kind's key, its kind's id, then its
/// digest, as an `ErasedRef` is written.
fn erased(row: &Row<'_>, first: usize) -> rusqlite::Result<Vec<u8>> {
    let mut bytes: Vec<u8> = row.get(first)?;
    bytes.extend(row.get::<_, Vec<u8>>(first + 1)?);
    bytes.extend(row.get::<_, Vec<u8>>(first + 2)?);

    Ok(bytes)
}

/// The schema of the kind `kind_id`, as `reading` sees it: refused when what is kept does not describe it.
fn schema(reading: &Transaction<'_>, kind_id: KindId) -> Result<Found<KindSchema>, Unkept> {
    let mut statement = reading
        .prepare_cached("SELECT kind_key, kind_name, schema_bytes FROM schemas WHERE kind_id = ?1")
        .map_err(|_| Unkept)?;
    let row = statement
        .query_row([&kind_id.plain_bytes()[..]], |row| {
            Ok(SchemaRow { kind_key: row.get(0)?, kind_name: row.get(1)?, schema_bytes: row.get(2)? })
        })
        .optional()
        .map_err(|_| Unkept)?;
    let Some(row) = row else {
        return Ok(Found::Missing);
    };

    let schema = row.schema(kind_id)?;
    if !schema.is_consistent() {
        return Err(Unkept);
    }

    Ok(Found::Found(schema))
}

/// The citations of all entries in `first_seq..=last_seq`, grouped by `seq` in ordinal order.
fn citations_range(
    reading: &Transaction<'_>,
    first_seq: i64,
    last_seq: i64,
) -> Result<BTreeMap<i64, Vec<ErasedRef>>, Unkept> {
    let mut statement = reading
        .prepare_cached(
            "SELECT seq, kind_key, kind_id, digest FROM entry_citations WHERE seq >= ?1 AND seq <= ?2 ORDER BY seq, ordinal",
        )
        .map_err(|_| Unkept)?;
    let rows = statement
        .query_map(params![first_seq, last_seq], |row| {
            let seq: i64 = row.get(0)?;
            Ok((seq, erased(row, 1)?))
        })
        .map_err(|_| Unkept)?;
    let mut by_seq: BTreeMap<i64, Vec<ErasedRef>> = BTreeMap::new();
    for row in rows {
        let (seq, bytes) = row.map_err(|_| Unkept)?;
        by_seq.entry(seq).or_default().push(plain(&bytes)?);
    }

    Ok(by_seq)
}

/// An entry as its row holds it.
struct EntryRow {
    seq: i64,
    kind_key: Vec<u8>,
    kind_id: Vec<u8>,
    cause_seq: Option<i64>,
    recorded_at_millis: i64,
    payload: Vec<u8>,
}

impl EntryRow {
    /// The entry the row holds, citing `citations`.
    fn entry(self, citations: Vec<ErasedRef>) -> Result<Entry, Unkept> {
        let cause = match self.cause_seq {
            None => Cause::Seed,
            Some(cause) => Cause::Entry(Seq::new(number(cause)?)),
        };

        Ok(Entry {
            seq: Seq::new(number(self.seq)?),
            kind_key: plain(&self.kind_key)?,
            kind_id: plain(&self.kind_id)?,
            cause,
            recorded_at_millis: number(self.recorded_at_millis)?,
            payload: self.payload,
            citations,
        })
    }
}

/// What an artifact's row records of it.
struct StatRow {
    kind_key: Vec<u8>,
    kind_id: Vec<u8>,
    size_bytes: i64,
    recorded_at_millis: i64,
}

impl StatRow {
    /// The stat the row holds.
    fn stat(self) -> Result<StoredStat, Unkept> {
        Ok(StoredStat {
            kind_key: plain(&self.kind_key)?,
            kind_id: plain(&self.kind_id)?,
            framed_bytes: number(self.size_bytes)?,
            recorded_at_millis: number(self.recorded_at_millis)?,
        })
    }
}

/// A schema as its row holds it.
struct SchemaRow {
    kind_key: Vec<u8>,
    kind_name: String,
    schema_bytes: Vec<u8>,
}

impl SchemaRow {
    /// The schema the row holds of the kind `kind_id`. Its name is read back as plain data reads one, as a kind's name
    /// is built from text no other way outside the data crate.
    fn schema(self, kind_id: KindId) -> Result<KindSchema, Unkept> {
        let name = to_bytes(&self.kind_name).map_err(|_| Unkept)?;

        Ok(KindSchema {
            kind_key: plain(&self.kind_key)?,
            kind_id,
            name: plain::<KindName>(&name)?,
            schema: plain::<SchemaNodes>(&self.schema_bytes)?,
        })
    }
}

/// On-disk byte total for `journal.sqlite`, `-wal`, `-shm`, and sibling `journal.lock`.
fn database_disk_bytes(database: &Path) -> u64 {
    let mut total: u64 = 0;
    let base = database.as_os_str();
    let mut wal = base.to_os_string();
    wal.push("-wal");
    let mut shm = base.to_os_string();
    shm.push("-shm");
    let candidates = [
        database.to_path_buf(),
        PathBuf::from(wal),
        PathBuf::from(shm),
        database.parent().map_or_else(|| PathBuf::from(LOCK), |dir| dir.join(LOCK)),
    ];
    for candidate in candidates {
        if let Ok(meta) = fs::metadata(candidate) {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Reads aggregate counts and per-kind artifact statistics inside one read transaction.
fn vault_stats(reading: &Transaction<'_>) -> Result<VaultStats, Unkept> {
    let (entry_count, head_seq): (i64, i64) = reading
        .query_row("SELECT COUNT(*), COALESCE(MAX(seq), 0) FROM entries", [], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|_| Unkept)?;
    let schema_count: i64 =
        reading.query_row("SELECT COUNT(*) FROM schemas", [], |row| row.get(0)).map_err(|_| Unkept)?;
    let (artifact_count, artifact_bytes): (i64, i64) = reading
        .query_row("SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM artifacts", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(|_| Unkept)?;
    let inline_artifact_bytes: i64 = reading
        .query_row("SELECT COALESCE(SUM(LENGTH(data)), 0) FROM artifact_blobs", [], |row| row.get(0))
        .map_err(|_| Unkept)?;

    let head_moved_key = to_bytes(&HeadMoved::KEY).map_err(|_| Unkept)?;
    let mut heads: HashSet<(Symbol, KindKey)> = HashSet::new();
    {
        let mut statement =
            reading.prepare_cached("SELECT payload FROM entries WHERE kind_key = ?1").map_err(|_| Unkept)?;
        let rows = statement.query_map([&head_moved_key[..]], |row| row.get::<_, Vec<u8>>(0)).map_err(|_| Unkept)?;
        for row in rows {
            let payload = row.map_err(|_| Unkept)?;
            if let Ok(moved) = plain::<HeadMoved>(&payload) {
                heads.insert((moved.symbol, moved.to.kind_key()));
            }
        }
    }

    let mut artifact_kinds = Vec::new();
    {
        let mut statement = reading
            .prepare_cached(
                "WITH cited_by_artifact AS (                      SELECT ac.digest AS digest, MIN(cs.kind_name) AS owner_kind                      FROM artifact_citations ac                      JOIN artifacts parent ON parent.digest = ac.artifact_digest                      JOIN schemas cs ON cs.kind_id = parent.kind_id                      GROUP BY ac.digest                  ),                  cited_by_entry AS (                      SELECT ec.digest AS digest, MIN(es.kind_name) AS owner_kind                      FROM entry_citations ec                      JOIN entries e ON e.seq = ec.seq                      JOIN schemas es ON es.kind_id = e.kind_id                      GROUP BY ec.digest                  )                  SELECT                      CASE                          WHEN COALESCE(s.kind_name, '') != 'bloomery.journal.blob' THEN COALESCE(s.kind_name, '')                          ELSE COALESCE(cba.owner_kind, cbe.owner_kind, 'bloomery.journal.blob')                      END AS effective_kind,                      COUNT(*),                      COALESCE(SUM(a.size_bytes), 0)                  FROM artifacts a                  LEFT JOIN schemas s ON s.kind_id = a.kind_id                  LEFT JOIN cited_by_artifact cba ON cba.digest = a.digest                  LEFT JOIN cited_by_entry cbe ON cbe.digest = a.digest                  GROUP BY effective_kind                  ORDER BY COALESCE(SUM(a.size_bytes), 0) DESC, effective_kind ASC",
            )
            .map_err(|_| Unkept)?;
        let rows = statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)))
            .map_err(|_| Unkept)?;
        for row in rows {
            let (kind_name, count, bytes) = row.map_err(|_| Unkept)?;
            artifact_kinds.push(ArtifactKindStats {
                kind_name: Str::from_owned(kind_name),
                count: number(count)?,
                bytes: number(bytes)?,
            });
        }
    }

    Ok(VaultStats {
        entry_count: number(entry_count)?,
        head_seq: number(head_seq)?,
        head_count: u32::try_from(heads.len()).unwrap_or(u32::MAX),
        schema_count: u32::try_from(number(schema_count)?).unwrap_or(u32::MAX),
        artifact_count: number(artifact_count)?,
        artifact_bytes: number(artifact_bytes)?,
        inline_artifact_bytes: number(inline_artifact_bytes)?,
        database_bytes: 0,
        blob_dir_bytes: 0,
        blob_dir_file_count: 0,
        artifact_kinds,
    })
}
