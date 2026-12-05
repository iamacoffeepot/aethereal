//! The journal's writer: the one thread that holds its lock, writes its artifacts' files, and writes its database,
//! one piece of work at a time in the order asked (ADR-0063).
#![allow(clippy::disallowed_methods, reason = "the native host's journal owns its directory on disk (ADR-0063)")]

use super::blobs::Blobs;
use super::tables::{DATABASE, LOCK, TABLES, head, plain, sql};
use crate::blocking::Deliver;
use aethereal_data::{Digest, KindId, KindKey, to_bytes};
use aethereal_mobius_journal::{
    Cause, Decision, Entry, Kept, KindSchema, Seq, StagedArtifact, StagedEvent, Unkept, framing,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// What the writer is asked, with where to deliver what came of it.
pub enum WriteWork {
    /// Open the journal, answering the log's head.
    Open { done: Deliver<Result<Seq, Unkept>> },
    /// Keep the artifact of the kind `schema` describes whose plain bytes are `payload`.
    Stage { schema: KindSchema, payload: Vec<u8>, recorded_at_millis: u64, done: Deliver<Result<Kept, Unkept>> },
    /// Append `events` after `expect_head` with `artifacts` and `schemas`.
    Append {
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: Vec<StagedArtifact>,
        schemas: Vec<KindSchema>,
        done: Deliver<Result<Decision, Unkept>>,
    },
}

/// The writer thread's own state, on its stack: the journal's directory, the gate it opens for the readers, and
/// whether it holds the journal open.
pub struct Writer {
    root: PathBuf,
    opened: Arc<AtomicBool>,
    state: WriterState,
}

/// Whether the writer holds the journal open.
enum WriterState {
    /// Not opened yet, or its opening was refused.
    Closed,
    /// Open: dropped, so its database closed and its lock let go, as the writer's thread stops.
    Open(OpenWriter),
}

/// The journal, open for writing.
struct OpenWriter {
    /// `journal.lock`, locked: held, never read, for as long as the writer is open, as the lock goes with the file.
    _lock: File,
    connection: Connection,
    blobs: Blobs,
}

impl Writer {
    /// The writer of the journal in `root`, closed, that sets `opened` once it has opened it.
    pub fn new(root: PathBuf, opened: Arc<AtomicBool>) -> Self {
        Self { root, opened, state: WriterState::Closed }
    }

    /// Does `work`, and delivers what came of it.
    pub fn run(&mut self, work: WriteWork) {
        match work {
            WriteWork::Open { done } => done.deliver(self.open()),
            WriteWork::Stage { schema, payload, recorded_at_millis, done } => {
                done.deliver(self.open_writer().and_then(|open| open.stage(&schema, &payload, recorded_at_millis)));
            }
            WriteWork::Append { expect_head, recorded_at_millis, events, artifacts, schemas, done } => {
                let appended = self
                    .open_writer()
                    .and_then(|open| open.append(expect_head, recorded_at_millis, events, &artifacts, &schemas));
                done.deliver(appended);
            }
        }
    }

    /// Opens the journal unless it is open, answering the log's head, and lets the readers in once it is.
    fn open(&mut self) -> Result<Seq, Unkept> {
        if let WriterState::Open(open) = &self.state {
            return head(&open.connection);
        }

        let open = OpenWriter::open(&self.root)?;
        let head = head(&open.connection)?;
        self.state = WriterState::Open(open);
        self.opened.store(true, Ordering::Release);

        Ok(head)
    }

    /// The journal, open: refused before it is.
    fn open_writer(&mut self) -> Result<&mut OpenWriter, Unkept> {
        match &mut self.state {
            WriterState::Open(open) => Ok(open),
            WriterState::Closed => Err(Unkept),
        }
    }
}

impl OpenWriter {
    /// Opens the journal in `root`, making what is not there: refused while another holds its lock.
    fn open(root: &Path) -> Result<Self, Unkept> {
        fs::create_dir_all(root).map_err(|_| Unkept)?;
        let lock = File::options().read(true).write(true).create(true).truncate(false).open(root.join(LOCK));
        let lock = lock.map_err(|_| Unkept)?;
        lock.try_lock().map_err(|_| Unkept)?;
        let blobs = Blobs::make(root).map_err(|_| Unkept)?;
        let connection = Connection::open(root.join(DATABASE)).map_err(|_| Unkept)?;
        let mode: String =
            connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0)).map_err(|_| Unkept)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Unkept);
        }

        connection.execute_batch("PRAGMA synchronous = FULL;").map_err(|_| Unkept)?;
        connection.execute_batch(TABLES).map_err(|_| Unkept)?;

        Ok(Self { _lock: lock, connection, blobs })
    }

    /// Keeps the artifact of the kind `schema` describes whose plain bytes are `payload`, and the schema unless it
    /// has it: its file first, then its record, answered fresh when the record is new.
    fn stage(&mut self, schema: &KindSchema, payload: &[u8], recorded_at_millis: u64) -> Result<Kept, Unkept> {
        let framed = framing::frame(schema.kind_id, payload);
        let digest = Digest::of(&framed);
        self.blobs.write(digest, &framed)?;
        let fresh = record_staged(&mut self.connection, schema, digest, framed.len(), recorded_at_millis)?;

        Ok(Kept { digest, fresh })
    }

    /// Appends `events` after `expect_head` with `artifacts` and `schemas`: the artifacts' files first, then the one
    /// transaction that records them with the entries.
    fn append(
        &mut self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: &[StagedArtifact],
        schemas: &[KindSchema],
    ) -> Result<Decision, Unkept> {
        for artifact in artifacts {
            self.blobs.write(artifact.reference().digest(), &artifact.framed())?;
        }

        record_appended(&mut self.connection, expect_head, recorded_at_millis, events, artifacts, schemas)
    }
}

/// Records the artifact `digest` names, `size_bytes` of the kind `schema` describes, whose file is written, and the
/// schema unless it is kept, through `writer`: answers whether the artifact was not kept before.
fn record_staged(
    writer: &mut Connection,
    schema: &KindSchema,
    digest: Digest,
    size_bytes: usize,
    recorded_at_millis: u64,
) -> Result<bool, Unkept> {
    let staging = writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| Unkept)?;
    keep_schema(&staging, schema)?;
    let fresh = keep_artifact(&staging, digest, schema.kind_key, schema.kind_id, size_bytes, recorded_at_millis)?;
    staging.commit().map_err(|_| Unkept)?;

    Ok(fresh)
}

/// Records `events` after `expect_head` with `artifacts` and `schemas`, whose files are written, through `writer`: one
/// transaction that checks the head, keeps the schemas and the artifacts' records, checks the citations and the
/// causes, and keeps the entries, committed whole or rolled back whole as it is dropped.
fn record_appended(
    writer: &mut Connection,
    expect_head: Seq,
    recorded_at_millis: u64,
    events: Vec<StagedEvent>,
    artifacts: &[StagedArtifact],
    schemas: &[KindSchema],
) -> Result<Decision, Unkept> {
    let appending = writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| Unkept)?;
    let actual = head(&appending)?;
    if actual.value() != expect_head.value() {
        return Ok(Decision::HeadMoved { actual });
    }

    for schema in schemas {
        keep_schema(&appending, schema)?;
    }
    for artifact in artifacts {
        let reference = artifact.reference();
        let size_bytes = framing::PREFIX_BYTES + artifact.payload().len();
        let (kind_key, kind_id) = (reference.kind_key(), reference.kind_id());
        keep_artifact(&appending, reference.digest(), kind_key, kind_id, size_bytes, recorded_at_millis)?;
    }

    let refused = unheld(&appending, &events, artifacts)?.or_else(|| uncaused(&events, expect_head));
    if let Some(refused) = refused {
        return Ok(refused);
    }

    let mut head = expect_head;
    for event in events {
        head = head.next().ok_or(Unkept)?;
        keep_entry(&appending, &event.into_entry(head, recorded_at_millis))?;
    }
    appending.commit().map_err(|_| Unkept)?;
    let first = expect_head.next().ok_or(Unkept)?;

    Ok(Decision::Committed { first, head })
}

/// Keeps `schema` unless one of its kind is kept.
fn keep_schema(keeping: &Transaction<'_>, schema: &KindSchema) -> Result<(), Unkept> {
    let schema_bytes = to_bytes(&schema.schema).map_err(|_| Unkept)?;
    keeping
        .execute(
            "INSERT OR IGNORE INTO schemas (kind_id, kind_key, kind_name, schema_bytes) VALUES (?1, ?2, ?3, ?4)",
            params![
                &schema.kind_id.plain_bytes()[..],
                &schema.kind_key.plain_bytes()[..],
                schema.name.as_str(),
                schema_bytes
            ],
        )
        .map_err(|_| Unkept)?;

    Ok(())
}

/// Keeps the record of the artifact `digest` names unless it is kept: answers whether it was not.
fn keep_artifact(
    keeping: &Transaction<'_>,
    digest: Digest,
    kind_key: KindKey,
    kind_id: KindId,
    size_bytes: usize,
    recorded_at_millis: u64,
) -> Result<bool, Unkept> {
    let size_bytes = i64::try_from(size_bytes).map_err(|_| Unkept)?;
    let inserted = keeping
        .execute(
            "INSERT OR IGNORE INTO artifacts (digest, kind_key, kind_id, size_bytes, recorded_at_millis) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &digest.bytes()[..],
                &kind_key.plain_bytes()[..],
                &kind_id.plain_bytes()[..],
                size_bytes,
                sql(recorded_at_millis)?
            ],
        )
        .map_err(|_| Unkept)?;

    Ok(inserted == 1)
}

/// The first citation of `events`, then of `artifacts`, whose artifact is not kept, or is kept as another kind. The
/// batch's own artifacts are kept by now, in the same transaction.
fn unheld(
    checking: &Transaction<'_>,
    events: &[StagedEvent],
    artifacts: &[StagedArtifact],
) -> Result<Option<Decision>, Unkept> {
    let cited =
        events.iter().flat_map(StagedEvent::citations).chain(artifacts.iter().flat_map(StagedArtifact::citations));
    let mut statement = checking.prepare("SELECT kind_id FROM artifacts WHERE digest = ?1").map_err(|_| Unkept)?;
    for &target in cited {
        let kept = statement
            .query_row([&target.digest().bytes()[..]], |row| row.get::<_, Vec<u8>>(0))
            .optional()
            .map_err(|_| Unkept)?;
        let Some(kind_id) = kept else {
            return Ok(Some(Decision::DanglingRef { target }));
        };

        let actual = plain::<KindId>(&kind_id)?;
        if actual != target.kind_id() {
            return Ok(Some(Decision::KindMismatch { target, actual }));
        }
    }

    Ok(None)
}

/// The first event caused by an entry that is not one from 1 to `expect_head`.
fn uncaused(events: &[StagedEvent], expect_head: Seq) -> Option<Decision> {
    events.iter().find_map(|event| match event.cause() {
        Cause::Entry(seq) if !(1..=expect_head.value()).contains(&seq.value()) => Some(Decision::InvalidCause { seq }),
        Cause::Entry(_) | Cause::Seed => None,
    })
}

/// Keeps `entry` and its citations, in their order.
fn keep_entry(keeping: &Transaction<'_>, entry: &Entry) -> Result<(), Unkept> {
    let seq = sql(entry.seq.value())?;
    let cause_seq = match entry.cause {
        Cause::Seed => None,
        Cause::Entry(cause) => Some(sql(cause.value())?),
    };
    keeping
        .execute(
            "INSERT INTO entries (seq, kind_key, kind_id, cause_seq, recorded_at_millis, payload) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                seq,
                &entry.kind_key.plain_bytes()[..],
                &entry.kind_id.plain_bytes()[..],
                cause_seq,
                sql(entry.recorded_at_millis)?,
                &entry.payload[..]
            ],
        )
        .map_err(|_| Unkept)?;
    let mut citing = keeping
        .prepare("INSERT INTO entry_citations (seq, ordinal, kind_key, kind_id, digest) VALUES (?1, ?2, ?3, ?4, ?5)")
        .map_err(|_| Unkept)?;
    for (ordinal, cited) in entry.citations.iter().enumerate() {
        let ordinal = i64::try_from(ordinal).map_err(|_| Unkept)?;
        citing
            .execute(params![
                seq,
                ordinal,
                &cited.kind_key().plain_bytes()[..],
                &cited.kind_id().plain_bytes()[..],
                &cited.digest().bytes()[..]
            ])
            .map_err(|_| Unkept)?;
    }

    Ok(())
}
