//! The journal's database, as its writer and its readers both see it: its files' names, its tables, and how its
//! values are held in them (ADR-0063).

use aethereal_bloomery_journal::{Seq, Unkept};
use aethereal_data::{Budget, Plain, from_bytes};
use rusqlite::Connection;

/// The file whose lock the writer holds while the journal is open, so a second refuses the same directory.
pub const LOCK: &str = "journal.lock";
/// The database beside it.
pub const DATABASE: &str = "journal.sqlite";
/// The bytes a decode of a stored value may allocate, for each byte it reads: what the journal's own checks allow.
const BYTES_PER_STORED: usize = 16;
/// Framed artifacts up to this size are stored inline in `artifact_blobs` inside the database; larger artifacts spill
/// to content-addressed files under `blobs/`.
pub const INLINE_BLOB_LIMIT_BYTES: usize = 8 << 10;
/// The tables and indexes of the database, made unless they are there.
pub const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS entries (
        seq INTEGER PRIMARY KEY,
        kind_key BLOB NOT NULL,
        kind_id BLOB NOT NULL,
        cause_seq INTEGER,
        recorded_at_millis INTEGER NOT NULL,
        payload BLOB NOT NULL
    );
    CREATE INDEX IF NOT EXISTS entries_by_kind_key ON entries (kind_key, seq);
    CREATE INDEX IF NOT EXISTS entries_by_kind_id ON entries (kind_id, seq);
    CREATE INDEX IF NOT EXISTS entries_by_cause ON entries (cause_seq, seq);
    CREATE TABLE IF NOT EXISTS entry_citations (
        seq INTEGER NOT NULL,
        ordinal INTEGER NOT NULL,
        kind_key BLOB NOT NULL,
        kind_id BLOB NOT NULL,
        digest BLOB NOT NULL,
        PRIMARY KEY (seq, ordinal)
    );
    CREATE TABLE IF NOT EXISTS artifacts (
        digest BLOB PRIMARY KEY,
        kind_key BLOB NOT NULL,
        kind_id BLOB NOT NULL,
        size_bytes INTEGER NOT NULL,
        recorded_at_millis INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS artifact_citations (
        artifact_digest BLOB NOT NULL,
        ordinal INTEGER NOT NULL,
        kind_key BLOB NOT NULL,
        kind_id BLOB NOT NULL,
        digest BLOB NOT NULL,
        PRIMARY KEY (artifact_digest, ordinal)
    );
    CREATE TABLE IF NOT EXISTS artifact_blobs (
        digest BLOB PRIMARY KEY,
        data BLOB NOT NULL
    );
    CREATE TABLE IF NOT EXISTS schemas (
        kind_id BLOB PRIMARY KEY,
        kind_key BLOB NOT NULL,
        kind_name TEXT NOT NULL,
        schema_bytes BLOB NOT NULL
    );
";

/// The log's head: the last entry's position, or zero for an empty log.
pub fn head(connection: &Connection) -> Result<Seq, Unkept> {
    let mut statement = connection.prepare_cached("SELECT COALESCE(MAX(seq), 0) FROM entries").map_err(|_| Unkept)?;
    let last: i64 = statement.query_row([], |row| row.get(0)).map_err(|_| Unkept)?;

    Ok(Seq::new(number(last)?))
}

/// The value of the kind `T` whose plain bytes are `bytes`.
pub fn plain<T: Plain>(bytes: &[u8]) -> Result<T, Unkept> {
    from_bytes(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_STORED))).map_err(|_| Unkept)
}

/// `value` as `SQLite` holds an integer: refused past what it holds.
pub fn sql(value: u64) -> Result<i64, Unkept> {
    i64::try_from(value).map_err(|_| Unkept)
}

/// The integer `SQLite` holds as `value`: refused below zero, as nothing the journal keeps is.
pub fn number(value: i64) -> Result<u64, Unkept> {
    u64::try_from(value).map_err(|_| Unkept)
}
