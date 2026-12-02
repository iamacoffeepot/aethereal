//! Blocking filesystem jobs for [`Tickets`](super::Tickets), executed on `Runner::Compute` so disk I/O never stalls
//! actor turns.

use aethereal_actor::{Bytes, Fault, Job, Runner, Running};
use aethereal_data::{Bound, Budget, Plain, Schema, SchemaNodes, from_bytes, from_json, to_bytes, to_json};
use aethereal_link::TicketRow;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Maximum memory budget for decoding `index.json` (16 MiB).
const INDEX_BUDGET_BYTES: usize = 16 << 20;

/// Serialized root of `index.json` on disk.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "aether.hub.ticket_index")]
pub struct TicketIndex {
    pub next_id: u64,
    pub tickets: Vec<TicketRow>,
}

/// Encodes `index` to UTF-8 JSON bytes for atomic persistence.
#[must_use]
pub fn encode_index(index: &TicketIndex) -> Option<Vec<u8>> {
    let raw = to_bytes(index).ok()?;
    let schema = SchemaNodes::of(&TicketIndex::SHAPE);
    let json = to_json(&schema, &raw, &mut Budget::new(INDEX_BUDGET_BYTES)).ok()?;

    Some(json.into_bytes())
}

/// Decodes `index.json` UTF-8 text back into [`TicketIndex`].
#[must_use]
pub fn decode_index(text: &str) -> Option<TicketIndex> {
    let schema = SchemaNodes::of(&TicketIndex::SHAPE);
    let bytes = from_json(&schema, text, &mut Budget::new(INDEX_BUDGET_BYTES)).ok()?;

    from_bytes(&bytes, &mut Budget::new(INDEX_BUDGET_BYTES)).ok()
}

/// Atomically writes `index.json` inside `dir` via temp file + rename.
fn write_index_atomic(dir: &Path, json: &[u8]) -> Result<(), ()> {
    fs::create_dir_all(dir).map_err(|_| ())?;
    let tmp = dir.join("index.json.tmp");
    let dst = dir.join("index.json");
    fs::write(&tmp, json).map_err(|_| ())?;
    fs::rename(&tmp, &dst).map_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Path to the PNG screenshot file for ticket `id`.
fn image_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.png"))
}

/// Loads `index.json` on hub startup.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_load_index")]
pub struct LoadIndex {
    pub dir: String,
}

/// Result of [`LoadIndex`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.hub.tickets_index_loaded")]
pub struct IndexLoaded {
    pub index: TicketIndex,
}

impl Job for LoadIndex {
    type Done = IndexLoaded;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, _: &mut Running) -> Result<IndexLoaded, Fault> {
        let path = Path::new(&self.dir).join("index.json");
        let Ok(text) = fs::read_to_string(&path) else {
            return Ok(IndexLoaded { index: TicketIndex { next_id: 1, tickets: Vec::new() } });
        };
        let index = decode_index(&text).unwrap_or(TicketIndex { next_id: 1, tickets: Vec::new() });

        Ok(IndexLoaded { index })
    }
}

/// Writes a newly saved ticket's optional PNG screenshot and updated `index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.hub.tickets_write_note")]
pub struct WriteTicket {
    pub dir: String,
    pub id: u64,
    pub png: Option<Bytes>,
    pub index_json: Bytes,
}

/// Result of [`WriteTicket`], [`WriteIndex`], or [`RemoveTicket`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_persisted")]
pub enum Persisted {
    Ok,
    Failed,
}

impl Job for WriteTicket {
    type Done = Persisted;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, running: &mut Running) -> Result<Persisted, Fault> {
        let dir = Path::new(&self.dir);
        if fs::create_dir_all(dir).is_err() {
            return Ok(Persisted::Failed);
        }
        if let Some(png) = self.png {
            let tmp = dir.join(format!("{}.png.tmp", self.id));
            let dst = image_path(dir, self.id);
            if fs::write(&tmp, running.read(&png)).is_err() {
                return Ok(Persisted::Failed);
            }
            if fs::rename(&tmp, &dst).is_err() {
                let _ = fs::remove_file(&tmp);
                return Ok(Persisted::Failed);
            }
        }
        if write_index_atomic(dir, running.read(&self.index_json)).is_err() {
            return Ok(Persisted::Failed);
        }

        Ok(Persisted::Ok)
    }
}

/// Persists updated `index.json` after an edit or resolve.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.hub.tickets_write_index")]
pub struct WriteIndex {
    pub dir: String,
    pub index_json: Bytes,
}

impl Job for WriteIndex {
    type Done = Persisted;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, running: &mut Running) -> Result<Persisted, Fault> {
        let done = match write_index_atomic(Path::new(&self.dir), running.read(&self.index_json)) {
            Ok(()) => Persisted::Ok,
            Err(()) => Persisted::Failed,
        };

        Ok(done)
    }
}

/// Removes a deleted ticket's PNG (if present) and persists updated `index.json`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.hub.tickets_remove_note")]
pub struct RemoveTicket {
    pub dir: String,
    pub id: u64,
    pub index_json: Bytes,
}

impl Job for RemoveTicket {
    type Done = Persisted;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, running: &mut Running) -> Result<Persisted, Fault> {
        let dir = Path::new(&self.dir);
        let _ = fs::remove_file(image_path(dir, self.id));
        let done = match write_index_atomic(dir, running.read(&self.index_json)) {
            Ok(()) => Persisted::Ok,
            Err(()) => Persisted::Failed,
        };

        Ok(done)
    }
}

/// Reads `<id>.png` from disk into a blob for MCP `read_ticket` or engine preview.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_read_image")]
pub struct ReadImage {
    pub dir: String,
    pub id: u64,
}

/// Result of [`ReadImage`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.hub.tickets_image_read")]
pub enum ImageRead {
    Bytes(Bytes),
    Missing,
    Failed,
}

impl Job for ReadImage {
    type Done = ImageRead;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, running: &mut Running) -> Result<ImageRead, Fault> {
        let path = image_path(Path::new(&self.dir), self.id);
        let done = match fs::read(&path) {
            Ok(bytes) => ImageRead::Bytes(running.put(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => ImageRead::Missing,
            Err(_) => ImageRead::Failed,
        };

        Ok(done)
    }
}
