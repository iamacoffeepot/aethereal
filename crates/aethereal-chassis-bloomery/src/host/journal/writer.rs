//! The journal's writer: the one thread that holds its lock, writes its artifacts' files, and writes its database,
//! one piece of work at a time in the order asked (ADR-0063).
#![allow(clippy::disallowed_methods, reason = "the native host's journal owns its directory on disk (ADR-0063)")]

use super::blobs::Blobs;
use super::tables::{DATABASE, INLINE_BLOB_LIMIT_BYTES, LOCK, TABLES, head, plain, sql};
use aethereal_bloomery_journal::{
    Cause, Decision, Entry, JournalSync, Kept, KindSchema, Seq, StagedArtifact, StagedEvent, Unkept,
};
use aethereal_chassis_headless::Deliver;
use aethereal_data::{Digest, KIND_PREFIX_BYTES, KindId, KindKey, frame_bytes, to_bytes};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::HashSet;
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
    sync: JournalSync,
    opened: Arc<AtomicBool>,
    state: WriterState,
}

/// Whether the writer holds the journal open.
enum WriterState {
    /// Not opened yet, or its opening was refused.
    Closed,
    /// Open: dropped, so its database closed and its lock let go, as the writer's thread stops.
    Open(Box<OpenWriter>),
}

/// The journal, open for writing.
struct OpenWriter {
    /// `journal.lock`, locked: held, never read, for as long as the writer is open, as the lock goes with the file.
    _lock: File,
    connection: Connection,
    blobs: Blobs,
    /// The log's committed head, owned exclusively by this single writer thread.
    head: Seq,
    /// Kind ids already persisted in `schemas`, avoiding redundant serialization and `INSERT OR IGNORE` per append.
    known_schemas: HashSet<KindId>,
}

impl Writer {
    /// The writer of the journal in `root`, closed, that sets `opened` once it has opened it.
    pub fn new(root: PathBuf, sync: JournalSync, opened: Arc<AtomicBool>) -> Self {
        Self { root, sync, opened, state: WriterState::Closed }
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
            return Ok(open.head);
        }

        let open = OpenWriter::open(&self.root, self.sync)?;
        let current_head = open.head;
        self.state = WriterState::Open(Box::new(open));
        self.opened.store(true, Ordering::Release);

        Ok(current_head)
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
    fn open(root: &Path, sync: JournalSync) -> Result<Self, Unkept> {
        fs::create_dir_all(root).map_err(|_| Unkept)?;
        let lock = File::options().read(true).write(true).create(true).truncate(false).open(root.join(LOCK));
        let lock = lock.map_err(|_| Unkept)?;
        lock.try_lock().map_err(|_| Unkept)?;
        let blobs = Blobs::make(root, sync).map_err(|_| Unkept)?;
        let connection = Connection::open(root.join(DATABASE)).map_err(|_| Unkept)?;
        let mode: String =
            connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0)).map_err(|_| Unkept)?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Unkept);
        }

        let sync_pragma = match sync {
            JournalSync::Normal => "PRAGMA synchronous = NORMAL;",
            JournalSync::Full => "PRAGMA synchronous = FULL;",
        };
        connection
            .execute_batch(&format!(
                "{sync_pragma} PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16384; PRAGMA mmap_size = 268435456; PRAGMA busy_timeout = 5000;"
            ))
            .map_err(|_| Unkept)?;
        connection.execute_batch(TABLES).map_err(|_| Unkept)?;
        let current_head = head(&connection)?;
        let known_schemas = load_known_schemas(&connection)?;

        Ok(Self { _lock: lock, connection, blobs, head: current_head, known_schemas })
    }

    /// Keeps the artifact of the kind `schema` describes whose plain bytes are `payload`, and the schema unless it
    /// has it: small artifacts are stored inline in the database transaction, larger ones are written to `blobs/` first,
    /// answered fresh when the record is new.
    fn stage(&mut self, schema: &KindSchema, payload: &[u8], recorded_at_millis: u64) -> Result<Kept, Unkept> {
        let framed = frame_bytes(schema.kind_key, schema.kind_id, payload);
        let digest = Digest::of(&framed);
        let inline = if framed.len() <= INLINE_BLOB_LIMIT_BYTES {
            Some(framed.as_slice())
        } else {
            self.blobs.write(digest, &framed)?;
            None
        };
        let fresh = record_staged(
            &mut self.connection,
            &mut self.known_schemas,
            schema,
            digest,
            framed.len(),
            inline,
            recorded_at_millis,
        )?;

        Ok(Kept { digest, fresh })
    }

    /// Appends `events` after `expect_head` with `artifacts` and `schemas`: large artifacts' files first, then the one
    /// transaction that records them (and inline small artifacts) with the entries.
    fn append(
        &mut self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: &[StagedArtifact],
        schemas: &[KindSchema],
    ) -> Result<Decision, Unkept> {
        if self.head.value() != expect_head.value() {
            return Ok(Decision::HeadMoved { actual: self.head });
        }
        for artifact in artifacts {
            let size_bytes = KIND_PREFIX_BYTES + artifact.payload().len();
            if size_bytes > INLINE_BLOB_LIMIT_BYTES {
                self.blobs.write(artifact.reference().digest(), &artifact.framed())?;
            }
        }

        let decision = record_appended(
            &mut self.connection,
            &mut self.known_schemas,
            expect_head,
            recorded_at_millis,
            events,
            artifacts,
            schemas,
        )?;
        if let Decision::Committed { head: next_head, .. } = decision {
            self.head = next_head;
        }

        Ok(decision)
    }
}

/// Loads all already-recorded `KindId`s from `schemas` once when opening the writer.
fn load_known_schemas(connection: &Connection) -> Result<HashSet<KindId>, Unkept> {
    let mut statement = connection.prepare("SELECT kind_id FROM schemas").map_err(|_| Unkept)?;
    let rows = statement.query_map([], |row| row.get::<_, Vec<u8>>(0)).map_err(|_| Unkept)?;
    let mut known = HashSet::new();
    for row in rows {
        let bytes = row.map_err(|_| Unkept)?;
        known.insert(plain::<KindId>(&bytes)?);
    }

    Ok(known)
}

/// Records the artifact `digest` names, `size_bytes` of the kind `schema` describes, whose file is written, and the
/// schema unless it is kept, through `writer`: answers whether the artifact was not kept before.
fn record_staged(
    writer: &mut Connection,
    known_schemas: &mut HashSet<KindId>,
    schema: &KindSchema,
    digest: Digest,
    size_bytes: usize,
    inline: Option<&[u8]>,
    recorded_at_millis: u64,
) -> Result<bool, Unkept> {
    let staging = writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| Unkept)?;
    let new_schema = !known_schemas.contains(&schema.kind_id);
    if new_schema {
        keep_schema(&staging, schema)?;
    }
    let fresh = keep_artifact(&staging, digest, schema.kind_key, schema.kind_id, size_bytes, recorded_at_millis)?;
    if fresh && let Some(bytes) = inline {
        keep_inline_blob(&staging, digest, bytes)?;
    }
    staging.commit().map_err(|_| Unkept)?;
    if new_schema {
        known_schemas.insert(schema.kind_id);
    }

    Ok(fresh)
}

/// Records `events` after `expect_head` with `artifacts` and `schemas`, whose files are written, through `writer`: one
/// transaction that keeps unseen schemas and the artifacts' records, checks the citations and the causes, and keeps
/// the entries, committed whole or rolled back whole as it is dropped.
fn record_appended(
    writer: &mut Connection,
    known_schemas: &mut HashSet<KindId>,
    expect_head: Seq,
    recorded_at_millis: u64,
    events: Vec<StagedEvent>,
    artifacts: &[StagedArtifact],
    schemas: &[KindSchema],
) -> Result<Decision, Unkept> {
    let appending = writer.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| Unkept)?;
    let mut added_schemas = Vec::new();
    for schema in schemas {
        if !known_schemas.contains(&schema.kind_id) {
            keep_schema(&appending, schema)?;
            added_schemas.push(schema.kind_id);
        }
    }
    for artifact in artifacts {
        let reference = artifact.reference();
        let size_bytes = KIND_PREFIX_BYTES + artifact.payload().len();
        let (kind_key, kind_id) = (reference.kind_key(), reference.kind_id());
        let fresh = keep_artifact(&appending, reference.digest(), kind_key, kind_id, size_bytes, recorded_at_millis)?;
        if fresh && size_bytes <= INLINE_BLOB_LIMIT_BYTES {
            keep_inline_blob(&appending, reference.digest(), &artifact.framed())?;
        }
        // One kept before, by a staging or an append, is named by the same bytes, so its citations are kept already.
        if fresh {
            keep_artifact_citations(&appending, artifact)?;
        }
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
    known_schemas.extend(added_schemas);
    let first = expect_head.next().ok_or(Unkept)?;

    Ok(Decision::Committed { first, head })
}

/// Keeps `schema` unless one of its kind is kept.
fn keep_schema(keeping: &Transaction<'_>, schema: &KindSchema) -> Result<(), Unkept> {
    let schema_bytes = to_bytes(&schema.schema).map_err(|_| Unkept)?;
    let mut statement = keeping
        .prepare_cached(
            "INSERT OR IGNORE INTO schemas (kind_id, kind_key, kind_name, schema_bytes) VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(|_| Unkept)?;
    statement
        .execute(params![
            &schema.kind_id.plain_bytes()[..],
            &schema.kind_key.plain_bytes()[..],
            schema.name.as_str(),
            schema_bytes
        ])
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
    let mut statement = keeping
        .prepare_cached(
            "INSERT OR IGNORE INTO artifacts (digest, kind_key, kind_id, size_bytes, recorded_at_millis) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .map_err(|_| Unkept)?;
    let inserted = statement
        .execute(params![
            &digest.bytes()[..],
            &kind_key.plain_bytes()[..],
            &kind_id.plain_bytes()[..],
            size_bytes,
            sql(recorded_at_millis)?
        ])
        .map_err(|_| Unkept)?;

    Ok(inserted == 1)
}

/// Keeps the framed bytes of a small artifact inline in `artifact_blobs`.
fn keep_inline_blob(keeping: &Transaction<'_>, digest: Digest, framed: &[u8]) -> Result<(), Unkept> {
    let mut statement = keeping
        .prepare_cached("INSERT OR IGNORE INTO artifact_blobs (digest, data) VALUES (?1, ?2)")
        .map_err(|_| Unkept)?;
    statement.execute(params![&digest.bytes()[..], framed]).map_err(|_| Unkept)?;

    Ok(())
}

/// Keeps what `artifact` cites, in its order.
fn keep_artifact_citations(keeping: &Transaction<'_>, artifact: &StagedArtifact) -> Result<(), Unkept> {
    if artifact.citations().is_empty() {
        return Ok(());
    }
    let mut citing = keeping
        .prepare_cached(
            "INSERT INTO artifact_citations (artifact_digest, ordinal, kind_key, kind_id, digest) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .map_err(|_| Unkept)?;
    let artifact_digest = artifact.reference().digest();
    for (ordinal, cited) in artifact.citations().iter().enumerate() {
        let ordinal = i64::try_from(ordinal).map_err(|_| Unkept)?;
        citing
            .execute(params![
                &artifact_digest.bytes()[..],
                ordinal,
                &cited.kind_key().plain_bytes()[..],
                &cited.kind_id().plain_bytes()[..],
                &cited.digest().bytes()[..]
            ])
            .map_err(|_| Unkept)?;
    }

    Ok(())
}

/// The first citation of `events`, then of `artifacts`, whose artifact is not kept, or is kept as another kind. The
/// batch's own artifacts are kept by now, in the same transaction.
fn unheld(
    checking: &Transaction<'_>,
    events: &[StagedEvent],
    artifacts: &[StagedArtifact],
) -> Result<Option<Decision>, Unkept> {
    let mut cited = events
        .iter()
        .flat_map(StagedEvent::citations)
        .chain(artifacts.iter().flat_map(StagedArtifact::citations))
        .peekable();
    if cited.peek().is_none() {
        return Ok(None);
    }
    let mut statement =
        checking.prepare_cached("SELECT kind_id FROM artifacts WHERE digest = ?1").map_err(|_| Unkept)?;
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
    let mut inserting = keeping
        .prepare_cached(
            "INSERT INTO entries (seq, kind_key, kind_id, cause_seq, recorded_at_millis, payload) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .map_err(|_| Unkept)?;
    inserting
        .execute(params![
            seq,
            &entry.kind_key.plain_bytes()[..],
            &entry.kind_id.plain_bytes()[..],
            cause_seq,
            sql(entry.recorded_at_millis)?,
            &entry.payload[..]
        ])
        .map_err(|_| Unkept)?;
    if entry.citations.is_empty() {
        return Ok(());
    }
    let mut citing = keeping
        .prepare_cached(
            "INSERT INTO entry_citations (seq, ordinal, kind_key, kind_id, digest) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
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
