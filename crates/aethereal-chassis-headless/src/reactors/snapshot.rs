//! Disk-backed host-local view snapshot storage (ADR-0034, ADR-0065).
//!
//! Layout: `<root>/<bundle_digest_hex>/<view_name>/<seq_20digits>.snap`.
//! Each file is written atomically via temp file + rename and verified on load by format version, [`ViewRef`],
//! `Seq`, size bound, and payload digest. Older snapshots for the same `(bundle_digest, view_name)` are pruned
//! after each atomic write so disk usage stays bounded.

#![allow(clippy::disallowed_methods, reason = "host-local disk backing for ViewSnapshotStore (ADR-0034, ADR-0065)")]

use crate::blocking::{BlockingPool, Errand};
use aethereal_data::{Budget, Digest, Plain, from_bytes, to_bytes};
use aethereal_mobius_journal::Seq;
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use aethereal_mobius_reactor::{SnapshotLoading, SnapshotSaving, StoredViewSnapshot, ViewRef, ViewSnapshotStore};
use std::cmp::Reverse;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Current on-disk snapshot envelope format version.
const SNAPSHOT_FORMAT_VERSION: u32 = 1;

/// Envelope overhead headroom added to `most_bytes` when checking raw on-disk file length.
const ENVELOPE_OVERHEAD_BYTES: u64 = 4096;

/// On-disk snapshot envelope, checked for integrity before handing bytes to a view instance.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.reactor.snapshot_file")]
struct SnapshotFile {
    version: u32,
    view: ViewRef,
    at_seq: Seq,
    entry_digest: Digest,
    payload_digest: Digest,
    bytes: Vec<u8>,
}

/// Host-local disk directory backing [`ViewSnapshotStore`] (ADR-0065).
///
/// Performs all filesystem reads and writes on a dedicated blocking thread so actor worker threads never block on
/// disk I/O.
pub struct ViewSnapshotDirectory {
    root: PathBuf,
    errands: BlockingPool<Errand>,
    /// Monotonic suffix for temp files before atomic rename. An atomic because `SaveViewSnapshot` jobs may call
    /// `save` concurrently from different runner threads, and suffixes only need to stay distinct within this process.
    next_temp: AtomicU64,
}

impl ViewSnapshotDirectory {
    /// Creates a snapshot store rooted at `root`. Directories are created lazily on first save.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot spawn the blocking thread.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            errands: BlockingPool::errands("aethereal-view-snapshots", NonZeroUsize::MIN),
            next_temp: AtomicU64::new(0),
        }
    }

    /// Directory where snapshots for `view` are stored.
    #[must_use]
    pub fn view_dir(&self, view: ViewRef) -> PathBuf {
        view_dir(&self.root, view)
    }
}

impl ViewSnapshotStore for ViewSnapshotDirectory {
    fn load(&self, view: ViewRef, at_most_seq: Seq, most_bytes: u64) -> SnapshotLoading<'_> {
        let root = self.root.clone();
        let loading = self.errands.ask(move || load_from_disk(&root, view, at_most_seq, most_bytes));

        Box::pin(async move { loading.await.unwrap_or_else(|_| Err(String::from("snapshot worker stopped"))) })
    }

    fn save(&self, view: ViewRef, snapshot: StoredViewSnapshot) -> SnapshotSaving<'_> {
        let root = self.root.clone();
        let temp_id = self.next_temp.fetch_add(1, Ordering::Relaxed);
        let saving = self.errands.ask(move || save_to_disk(&root, view, snapshot, temp_id));

        Box::pin(async move { saving.await.unwrap_or_else(|_| Err(String::from("snapshot worker stopped"))) })
    }
}

/// Directory path `<root>/<bundle_digest_hex>/<view_name>` for `view`.
fn view_dir(root: &Path, view: ViewRef) -> PathBuf {
    root.join(view.bundle.digest().to_string()).join(view.name.as_str())
}

/// Canonical filename for a snapshot at `seq`.
fn snapshot_filename(seq: Seq) -> String {
    format!("{:020}.snap", seq.value())
}

/// Parses `<seq>.snap` into its `Seq`.
fn parse_snapshot_filename(name: &str) -> Option<Seq> {
    let stem = name.strip_suffix(".snap")?;
    let value = stem.parse::<u64>().ok()?;
    (value > 0).then(|| Seq::new(value))
}

/// Loads the newest valid snapshot for `view` at or before `at_most_seq` whose payload fits in `most_bytes`.
fn load_from_disk(
    root: &Path,
    view: ViewRef,
    at_most_seq: Seq,
    most_bytes: u64,
) -> Result<Option<StoredViewSnapshot>, String> {
    let dir = view_dir(root, view);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not read snapshot directory: {error}")),
    };

    let mut candidates: Vec<(Seq, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(seq) = parse_snapshot_filename(name) else {
            continue;
        };
        if seq <= at_most_seq {
            candidates.push((seq, entry.path()));
        }
    }
    candidates.sort_by_key(|candidate| Reverse(candidate.0));

    let max_file_bytes = most_bytes.saturating_add(ENVELOPE_OVERHEAD_BYTES);
    for (seq, path) in candidates {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > max_file_bytes {
            continue;
        }
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        let budget_bytes = raw.len().saturating_mul(BYTES_PER_WRITTEN);
        let Ok(file) = from_bytes::<SnapshotFile>(&raw, &mut Budget::new(budget_bytes)) else {
            continue;
        };
        let valid = file.version == SNAPSHOT_FORMAT_VERSION
            && file.view == view
            && file.at_seq == seq
            && u64::try_from(file.bytes.len()).is_ok_and(|len| len <= most_bytes)
            && Digest::of(&file.bytes) == file.payload_digest;
        if valid {
            return Ok(Some(StoredViewSnapshot {
                at_seq: file.at_seq,
                entry_digest: file.entry_digest,
                bytes: file.bytes,
            }));
        }
    }

    Ok(None)
}

/// Atomically writes `snapshot` for `view` and prunes older snapshots for the same `view`.
fn save_to_disk(root: &Path, view: ViewRef, snapshot: StoredViewSnapshot, temp_id: u64) -> Result<(), String> {
    if snapshot.at_seq == Seq::ZERO {
        return Ok(());
    }
    let dir = view_dir(root, view);
    fs::create_dir_all(&dir).map_err(|error| format!("could not create snapshot directory: {error}"))?;

    let envelope = SnapshotFile {
        version: SNAPSHOT_FORMAT_VERSION,
        view,
        at_seq: snapshot.at_seq,
        entry_digest: snapshot.entry_digest,
        payload_digest: Digest::of(&snapshot.bytes),
        bytes: snapshot.bytes,
    };
    let encoded = to_bytes(&envelope).map_err(|error| format!("could not encode snapshot file: {error}"))?;

    let final_name = snapshot_filename(snapshot.at_seq);
    let temp_path = dir.join(format!("{final_name}.{temp_id}.tmp"));
    let final_path = dir.join(final_name);

    let write_result = (|| -> io::Result<()> {
        let mut file = File::create(&temp_path)?;
        file.write_all(&encoded)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("could not write snapshot file: {error}"));
    }

    if let Err(error) = fs::rename(&temp_path, &final_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("could not commit snapshot file: {error}"));
    }

    // Best-effort prune of older snapshots for this view version so disk usage stays bounded.
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(seq) = parse_snapshot_filename(name) else {
                continue;
            };
            if seq < snapshot.at_seq {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    Ok(())
}
