//! The journal's artifacts on disk: each one's framed bytes in a file named by their digest (ADR-0063).
#![allow(clippy::disallowed_methods, reason = "the native host's journal owns its directory on disk (ADR-0063)")]

use aethereal_bloomery_journal::{JournalSync, Unkept};
use aethereal_data::Digest;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The directory beneath the journal's that holds the artifacts.
const BLOBS: &str = "blobs";
/// The hex digits of a digest that name the directory its file is in.
const SHARD_DIGITS: usize = 2;
/// What follows a file's name as it is written, until it is renamed into place.
const PART: &str = ".part";

/// The artifacts' directory, `blobs/<2-hex>/<64-hex>`: each file is an artifact's framed bytes, named by their
/// digest, written once by the writer and never changed, and read by any reader.
pub struct Blobs {
    /// `<root>/blobs`.
    directory: PathBuf,
    /// Durability mode for newly written artifact files.
    sync: JournalSync,
    /// Shard prefixes already created on disk by this writer, avoiding redundant `mkdir` syscalls.
    shards: HashSet<[u8; 2]>,
}

impl Blobs {
    /// The artifacts' directory beneath `root`, for a reader: made by the writer, as it opens the journal.
    pub fn beneath(root: &Path) -> Self {
        Self { directory: root.join(BLOBS), sync: JournalSync::Normal, shards: HashSet::new() }
    }

    /// The artifacts' directory beneath `root`, made if it is not there, for the writer.
    pub fn make(root: &Path, sync: JournalSync) -> io::Result<Self> {
        let blobs = Self { directory: root.join(BLOBS), sync, shards: HashSet::new() };
        fs::create_dir_all(&blobs.directory)?;

        Ok(blobs)
    }

    /// The file of the artifact `digest` names.
    fn file(&self, digest: Digest) -> PathBuf {
        let hex = digest.to_string();
        let shard = hex.get(..SHARD_DIGITS).unwrap_or_default();
        self.directory.join(shard).join(hex)
    }

    /// Writes `framed`, the bytes `digest` names, unless the file is already there: to a part beside it, renamed into
    /// place atomically (and synced with its directory under [`JournalSync::Full`]). Only the writer's one thread
    /// writes, so the part is named for the file alone, and one a crash left is written over.
    pub fn write(&mut self, digest: Digest, framed: &[u8]) -> Result<(), Unkept> {
        let hex = digest.to_string();
        let shard_str = hex.get(..SHARD_DIGITS).unwrap_or_default();
        let shard_dir = self.directory.join(shard_str);
        let file = shard_dir.join(&hex);
        if file.try_exists().map_err(|_| Unkept)? {
            return Ok(());
        }

        let shard_key: [u8; 2] = shard_str.as_bytes().try_into().unwrap_or([0, 0]);
        if self.shards.insert(shard_key) && self.make_shard(&shard_dir).is_err() {
            self.shards.remove(&shard_key);
            return Err(Unkept);
        }
        let part = shard_dir.join(format!("{hex}{PART}"));
        let placed = write_part(&part, framed, self.sync).and_then(|()| fs::rename(&part, &file));
        if placed.is_err() {
            let _ = fs::remove_file(&part);
        }
        let synced = match self.sync {
            JournalSync::Normal => placed,
            JournalSync::Full => placed.and_then(|()| sync_dir(&shard_dir)),
        };

        synced.map_err(|_| Unkept)
    }

    /// Makes `shard` unless it is there, syncing the directory it is in once made under [`JournalSync::Full`].
    fn make_shard(&self, shard: &Path) -> io::Result<()> {
        match fs::create_dir(shard) {
            Ok(()) if self.sync == JournalSync::Full => sync_dir(&self.directory),
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Totals the file count and byte size of committed files stored beneath `blobs/`, skipping in-flight `.part`
    /// scratch files and tolerating concurrent deletions.
    #[must_use]
    pub fn disk_usage(&self) -> (u64, u64) {
        let mut files: u64 = 0;
        let mut bytes: u64 = 0;
        let Ok(shards) = fs::read_dir(&self.directory) else {
            return (0, 0);
        };
        for shard in shards.flatten() {
            let Ok(entries) = fs::read_dir(shard.path()) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry.file_name().to_str().is_some_and(|name| name.ends_with(PART)) {
                    continue;
                }
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        files = files.saturating_add(1);
                        bytes = bytes.saturating_add(meta.len());
                    }
                }
            }
        }
        (files, bytes)
    }

    /// The bytes of the file `digest` names, as they are now. A file gone from beneath the record that says it is
    /// kept is read as no bytes, which no digest names, so it is answered corrupt as bytes changed behind the vault
    /// are.
    pub fn read(&self, digest: Digest) -> Result<Vec<u8>, Unkept> {
        match fs::read(self.file(digest)) {
            Ok(framed) => Ok(framed),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(_) => Err(Unkept),
        }
    }
}

/// Writes `bytes` to `part`, over what a crash left there, syncing it to disk under [`JournalSync::Full`].
fn write_part(part: &Path, bytes: &[u8], sync: JournalSync) -> io::Result<()> {
    let mut written = File::create(part)?;
    written.write_all(bytes)?;
    if sync == JournalSync::Full {
        written.sync_all()?;
    }

    Ok(())
}

/// Syncs `directory`, so a file made or renamed in it outlasts a crash.
#[cfg(unix)]
fn sync_dir(directory: &Path) -> io::Result<()> {
    File::open(directory)?.sync_all()
}

/// Syncs `directory`: a host that is not Unix keeps the rename with the file.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)] // One signature for every host, as a unix host's sync can fail.
fn sync_dir(_: &Path) -> io::Result<()> {
    Ok(())
}
