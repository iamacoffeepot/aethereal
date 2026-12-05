//! The journal's artifacts on disk: each one's framed bytes in a file named by their digest (ADR-0063).
#![allow(clippy::disallowed_methods, reason = "the native host's journal owns its directory on disk (ADR-0063)")]

use aethereal_data::Digest;
use aethereal_mobius_journal::Unkept;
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
}

impl Blobs {
    /// The artifacts' directory beneath `root`, for a reader: made by the writer, as it opens the journal.
    pub fn beneath(root: &Path) -> Self {
        Self { directory: root.join(BLOBS) }
    }

    /// The artifacts' directory beneath `root`, made if it is not there, for the writer.
    pub fn make(root: &Path) -> io::Result<Self> {
        let blobs = Self::beneath(root);
        fs::create_dir_all(&blobs.directory)?;

        Ok(blobs)
    }

    /// The file of the artifact `digest` names.
    fn file(&self, digest: Digest) -> PathBuf {
        let hex = digest.to_string();
        let shard = hex.get(..SHARD_DIGITS).unwrap_or_default();
        self.directory.join(shard).join(hex)
    }

    /// Writes `framed`, the bytes `digest` names, unless the file is already there: to a part beside it, synced,
    /// then renamed into place and the directory synced, so a crash leaves the whole file or none. Only the writer's
    /// one thread writes, so the part is named for the file alone, and one a crash left is written over.
    pub fn write(&self, digest: Digest, framed: &[u8]) -> Result<(), Unkept> {
        let file = self.file(digest);
        if file.try_exists().map_err(|_| Unkept)? {
            return Ok(());
        }

        let shard = file.parent().ok_or(Unkept)?;
        self.make_shard(shard).map_err(|_| Unkept)?;
        let part = shard.join(format!("{digest}{PART}"));
        let placed = write_part(&part, framed).and_then(|()| fs::rename(&part, &file));
        if placed.is_err() {
            let _ = fs::remove_file(&part);
        }
        placed.and_then(|()| sync_dir(shard)).map_err(|_| Unkept)
    }

    /// Makes `shard` unless it is there, syncing the directory it is in once made.
    fn make_shard(&self, shard: &Path) -> io::Result<()> {
        match fs::create_dir(shard) {
            Ok(()) => sync_dir(&self.directory),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error),
        }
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

/// Writes `bytes` to `part`, over what a crash left there, and syncs it to the disk.
fn write_part(part: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut written = File::create(part)?;
    written.write_all(bytes)?;

    written.sync_all()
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
