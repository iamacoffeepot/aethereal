//! Copy-on-write in-memory [`FileMount`] actor ([`OverlayMount`]) with diff capture for [`OverlayPersistence::ReturnDiff`]
//! (ADR-0077).

use super::{RawOverlayDiff, RawSeededFile};
use crate::FilesAccess;
use aethereal_actor::{Beginning, Fault, Given, Handle, Resource, Turn, WallTime, actor};
use aethereal_data::{Bound, FilePath, Kind, KindKey};
use aethereal_files::{
    Assets, ByteRange, Cache, Code, EntriesListed, FileEntry, FileRead, FileRemoved, FileStat, FileWritten,
    FilesListed, ListEntries, ListFiles, Mount, MountCapabilities, MountCommitStaged, MountDiscardStaged,
    MountOpenStaged, MountWriteStaged, Part, RangeRead, ReadFile, ReadRange, RemoveFile, Save, StatFile, StatUsage,
    Unlisted, Unread, Unwritten, UsageStat, WriteFile, Writes,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::vec::Vec;

/// Shared diff recorder observed by the host runner once a child environment finishes.
#[derive(Default)]
struct OverlayDiffState {
    written: BTreeMap<FilePath, Vec<u8>>,
    removed: BTreeSet<FilePath>,
}

/// Handle handed to [`OverlayMount`] and retained by the child `Engine` runner to extract [`OverlayDiff`] on pass.
///
/// Its lock is its own, as the runner reads the final diff from outside the child `Engine` once stepping finishes.
#[derive(Clone, Default)]
pub struct OverlayTracker {
    state: Arc<Mutex<OverlayDiffState>>,
}

impl Resource for OverlayTracker {}

impl OverlayTracker {
    /// Creates an empty tracker recording no mutations yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a written or overwritten file at `path`.
    pub fn record_write(&self, path: FilePath, bytes: Vec<u8>) {
        let mut state = self.locked();
        state.removed.remove(&path);
        state.written.insert(path, bytes);
    }

    /// Records removal of a file at `path`, marking a tombstone if it existed in the base layer.
    pub fn record_remove(&self, path: FilePath, existed_in_base: bool) {
        let mut state = self.locked();
        state.written.remove(&path);
        if existed_in_base {
            state.removed.insert(path);
        }
    }

    /// Extracts the deterministic sorted [`RawOverlayDiff`] recorded during this environment run.
    #[must_use]
    pub fn snapshot_diff(&self) -> RawOverlayDiff {
        let state = self.locked();
        let written = state
            .written
            .iter()
            .map(|(path, bytes)| RawSeededFile { path: path.clone(), bytes: bytes.clone() })
            .collect();
        let removed = state.removed.iter().cloned().collect();

        RawOverlayDiff { written, removed }
    }

    /// Locks the diff state, recovering cleanly if a prior holder panicked.
    fn locked(&self) -> MutexGuard<'_, OverlayDiffState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Immutable base files and mount capability map handed into [`OverlayMount`] as a [`Resource`].
pub struct OverlayBaseData {
    pub capabilities: BTreeMap<KindKey, MountCapabilities>,
    pub files: BTreeMap<Mount, BTreeMap<FilePath, Vec<u8>>>,
}

impl Resource for OverlayBaseData {}

impl OverlayBaseData {
    /// Standard capabilities for built-in mounts under `access` (read-only vs writable copy-on-write overlay).
    #[must_use]
    pub fn default_capabilities(access: FilesAccess) -> BTreeMap<KindKey, MountCapabilities> {
        let save_caps = match access {
            FilesAccess::ReadOnly => MountCapabilities { writable: false, listable: true, list_entries: true },
            FilesAccess::WritableOverlay => MountCapabilities { writable: true, listable: true, list_entries: true },
        };

        BTreeMap::from([
            (Assets::KEY, MountCapabilities { writable: false, listable: true, list_entries: true }),
            (Save::KEY, save_caps),
            (Code::KEY, MountCapabilities::LISTED),
            (Cache::KEY, save_caps),
        ])
    }
}

/// Startup configuration for [`OverlayMount`].
#[derive(Bound)]
#[kind(name = "aether.env.overlay_mount_config")]
pub struct OverlayMountConfig {
    /// Base files and mount capabilities seeded from the host.
    pub base: Given<OverlayBaseData>,
    /// Shared diff tracker populated on every write or removal.
    pub tracker: Given<OverlayTracker>,
}

/// A file held in RAM with its last-modified timestamp.
#[derive(Bound)]
struct KeptFile {
    bytes: Vec<u8>,
    modified: WallTime,
}

impl KeptFile {
    /// Byte length of the file.
    fn length(&self) -> u64 {
        u64::try_from(self.bytes.len()).unwrap_or(u64::MAX)
    }
}

/// An in-flight staged write open on [`OverlayMount`].
#[derive(Bound)]
struct StagedWrite {
    mount: Mount,
    path: FilePath,
    bytes: Vec<u8>,
}

/// Copy-on-write in-memory [`FileMount`](aethereal_files::FileMount) actor serving isolated child `Engine` files
/// (ADR-0077).
#[derive(Bound)]
#[kind(name = "aether.env.overlay_mount")]
pub struct OverlayMount {
    capabilities: BTreeMap<KindKey, MountCapabilities>,
    base_files: BTreeMap<Mount, BTreeMap<FilePath, KeptFile>>,
    written: BTreeMap<Mount, BTreeMap<FilePath, KeptFile>>,
    removed: BTreeMap<Mount, BTreeSet<FilePath>>,
    staged: BTreeMap<u64, StagedWrite>,
    tracker: Handle<OverlayTracker>,
}

#[actor]
impl OverlayMount {
    fn begin(config: OverlayMountConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut base_handle = turn.take(config.base)?;
        let tracker = turn.take(config.tracker)?;
        let now = turn.wall_time();
        let (capabilities, base_files) = {
            let base = turn.open(&mut base_handle)?;
            let mut converted: BTreeMap<Mount, BTreeMap<FilePath, KeptFile>> = BTreeMap::new();
            for (mount, files) in &base.files {
                let entry = converted.entry(mount.clone()).or_default();
                for (path, bytes) in files {
                    entry.insert(path.clone(), KeptFile { bytes: bytes.clone(), modified: now });
                }
            }
            (base.capabilities.clone(), converted)
        };

        Ok(Self {
            capabilities,
            base_files,
            written: BTreeMap::new(),
            removed: BTreeMap::new(),
            staged: BTreeMap::new(),
            tracker,
        })
    }

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<FileRead, Fault> {
        let kept = match self.found(&read.mount, &read.path) {
            Ok(kept) => kept,
            Err(unread) => return Ok(unread.into()),
        };
        let (turn, pool) = turn.split();
        let mut buffer = pool.buffer(kept.bytes.len());
        buffer.extend_from_slice(&kept.bytes);

        Ok(turn.put(buffer).map_or(FileRead::Failed, |bytes| FileRead::Read { bytes }))
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<RangeRead, Fault> {
        let range: ByteRange = read.range();
        let kept = match self.found(&read.mount, &read.path) {
            Ok(kept) => kept,
            Err(unread) => return Ok(unread.into()),
        };
        let Part { bytes, total_bytes } = range.part_of(&kept.bytes);

        Ok(turn.put(bytes).map_or(RangeRead::Failed, |bytes| RangeRead::Read { bytes, total_bytes }))
    }

    #[request]
    fn stat(&mut self, stat: StatFile) -> Result<FileStat, Fault> {
        let found = self.found(&stat.mount, &stat.path);

        Ok(found.map_or_else(FileStat::from, |kept| FileStat::Found {
            bytes: kept.length(),
            modified: Some(kept.modified),
        }))
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<FileWritten, Fault> {
        let WriteFile { mount, path, bytes, how } = write;
        if let Err(unwritten) = self.check_written(&mount) {
            return Ok(unwritten.into());
        }
        let payload = turn.read(&bytes).to_vec();
        let now = turn.wall_time();
        let final_bytes = match how {
            Writes::Whole => payload,
            Writes::Append => {
                let mut combined = self.found(&mount, &path).map(|kept| kept.bytes.clone()).unwrap_or_default();
                combined.extend_from_slice(&payload);
                combined
            }
        };
        self.apply_write(mount, path, final_bytes, now, turn)?;

        Ok(FileWritten::Written)
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<FileRemoved, Fault> {
        if let Err(unwritten) = self.check_written(&remove.mount) {
            return Ok(match unwritten {
                Unwritten::ReadOnly => FileRemoved::ReadOnly,
                Unwritten::Unavailable => FileRemoved::Unavailable,
                Unwritten::Failed => FileRemoved::Failed,
            });
        }
        let existed = self.found(&remove.mount, &remove.path).is_ok();
        if !existed {
            return Ok(FileRemoved::Missing);
        }

        let in_base = self.base_files.get(&remove.mount).is_some_and(|files| files.contains_key(&remove.path));
        if let Some(written) = self.written.get_mut(&remove.mount) {
            written.remove(&remove.path);
        }
        if in_base {
            self.removed.entry(remove.mount).or_default().insert(remove.path.clone());
        }
        turn.open(&mut self.tracker)?.record_remove(remove.path, in_base);

        Ok(FileRemoved::Removed)
    }

    #[request]
    fn list(&mut self, list: ListFiles) -> Result<FilesListed, Fault> {
        let Some(caps) = self.capabilities.get(&list.mount.kind()) else {
            return Ok(Unlisted::Unavailable.into());
        };
        if !caps.listable {
            return Ok(Unlisted::NotListed.into());
        }

        let paths = self.visible_paths(&list.mount);

        Ok(FilesListed::Listed { paths })
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries) -> Result<EntriesListed, Fault> {
        let Some(caps) = self.capabilities.get(&list.mount.kind()) else {
            return Ok(Unlisted::Unavailable.into());
        };
        if !caps.list_entries {
            return Ok(Unlisted::NotListed.into());
        }

        let entries = self.visible_entries(&list.mount, list.prefix.as_ref());

        Ok(EntriesListed::Listed { entries })
    }

    #[request]
    fn stat_usage(&mut self, stat: StatUsage) -> Result<UsageStat, Fault> {
        let Some(caps) = self.capabilities.get(&stat.mount.kind()) else {
            return Ok(Unlisted::Unavailable.into());
        };
        if !caps.list_entries {
            return Ok(Unlisted::NotListed.into());
        }

        Ok(self.visible_usage(&stat.mount, stat.prefix.as_ref()))
    }

    #[request]
    fn open_staged(&mut self, open: MountOpenStaged) -> Result<FileWritten, Fault> {
        let MountOpenStaged { number, mount, path } = open;
        if let Err(unwritten) = self.check_written(&mount) {
            return Ok(unwritten.into());
        }
        self.staged.insert(number, StagedWrite { mount, path, bytes: Vec::new() });

        Ok(FileWritten::Written)
    }

    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<FileWritten, Fault> {
        let Some(staging) = self.staged.get_mut(&part.number) else {
            return Ok(FileWritten::Failed);
        };
        staging.bytes.extend_from_slice(turn.read(&part.bytes));

        Ok(FileWritten::Written)
    }

    #[request]
    fn commit_staged(&mut self, commit: MountCommitStaged, turn: &mut Turn<'_, Self>) -> Result<FileWritten, Fault> {
        let Some(StagedWrite { mount, path, bytes }) = self.staged.remove(&commit.number) else {
            return Ok(FileWritten::Failed);
        };
        let now = turn.wall_time();
        self.apply_write(mount, path, bytes, now, turn)?;

        Ok(FileWritten::Written)
    }

    #[request]
    fn discard_staged(&mut self, discard: MountDiscardStaged) -> Result<FileWritten, Fault> {
        self.staged.remove(&discard.number);

        Ok(FileWritten::Written)
    }
}

impl OverlayMount {
    /// Looks up the visible file at `path` in `mount`, merging overlay writes and tombstones over `base_files`.
    fn found(&self, mount: &Mount, path: &FilePath) -> Result<&KeptFile, Unread> {
        if !self.capabilities.contains_key(&mount.kind()) {
            return Err(Unread::Unavailable);
        }
        if let Some(kept) = self.written.get(mount).and_then(|files| files.get(path)) {
            return Ok(kept);
        }
        if self.removed.get(mount).is_some_and(|tombstones| tombstones.contains(path)) {
            return Err(Unread::Missing);
        }

        self.base_files.get(mount).and_then(|files| files.get(path)).ok_or(Unread::Missing)
    }

    /// Checks whether `mount` allows writes or removals.
    fn check_written(&self, mount: &Mount) -> Result<(), Unwritten> {
        let capabilities = self.capabilities.get(&mount.kind()).ok_or(Unwritten::Unavailable)?;
        if !capabilities.writable {
            return Err(Unwritten::ReadOnly);
        }

        Ok(())
    }

    /// Records a write in RAM and updates the shared [`OverlayTracker`].
    fn apply_write(
        &mut self,
        mount: Mount,
        path: FilePath,
        bytes: Vec<u8>,
        at: WallTime,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(tombstones) = self.removed.get_mut(&mount) {
            tombstones.remove(&path);
        }
        self.written.entry(mount).or_default().insert(path.clone(), KeptFile { bytes: bytes.clone(), modified: at });
        turn.open(&mut self.tracker)?.record_write(path, bytes);

        Ok(())
    }

    /// Sorted visible paths in `mount`.
    fn visible_paths(&self, mount: &Mount) -> Vec<FilePath> {
        let mut merged: BTreeSet<FilePath> = BTreeSet::new();
        if let Some(base) = self.base_files.get(mount) {
            let tombstones = self.removed.get(mount);
            for path in base.keys() {
                if !tombstones.is_some_and(|set| set.contains(path)) {
                    merged.insert(path.clone());
                }
            }
        }
        if let Some(written) = self.written.get(mount) {
            for path in written.keys() {
                merged.insert(path.clone());
            }
        }

        merged.into_iter().collect()
    }

    /// Sorted visible file entries in `mount`, optionally filtered beneath `prefix`.
    fn visible_entries(&self, mount: &Mount, prefix: Option<&FilePath>) -> Vec<FileEntry> {
        let mut entries: BTreeMap<FilePath, FileEntry> = BTreeMap::new();
        if let Some(base) = self.base_files.get(mount) {
            let tombstones = self.removed.get(mount);
            for (path, kept) in base {
                if tombstones.is_some_and(|set| set.contains(path)) {
                    continue;
                }
                if matches_prefix(path, prefix) {
                    entries.insert(
                        path.clone(),
                        FileEntry { path: path.clone(), bytes: kept.length(), modified: kept.modified },
                    );
                }
            }
        }
        if let Some(written) = self.written.get(mount) {
            for (path, kept) in written {
                if matches_prefix(path, prefix) {
                    entries.insert(
                        path.clone(),
                        FileEntry { path: path.clone(), bytes: kept.length(), modified: kept.modified },
                    );
                }
            }
        }

        entries.into_values().collect()
    }

    /// Counts visible files and total bytes in `mount` beneath optional directory `prefix`, accounting for overlay
    /// writes and tombstones without double-counting overwritten base paths.
    fn visible_usage(&self, mount: &Mount, prefix: Option<&FilePath>) -> UsageStat {
        let mut files = 0_u64;
        let mut bytes = 0_u64;
        let written = self.written.get(mount);
        let tombstones = self.removed.get(mount);
        if let Some(base) = self.base_files.get(mount) {
            for (path, kept) in base {
                let is_replaced = written.is_some_and(|map| map.contains_key(path));
                let is_removed = tombstones.is_some_and(|set| set.contains(path));
                if is_replaced || is_removed || !beneath_prefix(path, prefix) {
                    continue;
                }

                files = files.saturating_add(1);
                bytes = bytes.saturating_add(kept.length());
            }
        }
        if let Some(written) = written {
            for (path, kept) in written {
                if !beneath_prefix(path, prefix) {
                    continue;
                }
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(kept.length());
            }
        }
        if prefix.is_some() && files == 0 {
            return UsageStat::Missing;
        }

        UsageStat::Found { files, bytes }
    }
}

/// Checks whether `path` falls beneath optional directory `prefix`.
fn matches_prefix(path: &FilePath, prefix: Option<&FilePath>) -> bool {
    let Some(prefix) = prefix else {
        return true;
    };
    let text = path.as_str();
    let pref = prefix.as_str();
    text == pref || text.strip_prefix(pref).is_some_and(|rest| rest.starts_with('/'))
}

/// Checks whether `path` sits strictly beneath directory `prefix`, or anywhere when `prefix` is none.
fn beneath_prefix(path: &FilePath, prefix: Option<&FilePath>) -> bool {
    let Some(prefix) = prefix else {
        return true;
    };

    path.as_str().strip_prefix(prefix.as_str()).is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_actor::Answered;
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Harness, Unheard};
    use std::num::NonZeroUsize;

    fn path(text: &str) -> FilePath {
        FilePath::parse(text).unwrap_or_else(|_| panic!("valid test path: {text}"))
    }

    #[test]
    fn overlay_stat_usage_merges_writes_overwrites_and_tombstones_without_double_counting() -> Result<(), Unheard> {
        // Catches an overlay usage walk that double-counts overwritten base files, still counts tombstoned base files,
        // forgets re-created tombstoned files, treats a file name as a directory prefix, or skips `NotListed` checks.
        let mut base_files = BTreeMap::new();
        base_files.insert(
            Mount::save(),
            BTreeMap::from([
                (path("dir/keep.txt"), b"keep".to_vec()),
                (path("dir/overwrite.txt"), b"old".to_vec()),
                (path("dir/remove.txt"), b"gone".to_vec()),
                (path("root.txt"), b"top".to_vec()),
            ]),
        );
        let base = OverlayBaseData {
            capabilities: OverlayBaseData::default_capabilities(FilesAccess::WritableOverlay),
            files: base_files,
        };
        let tracker = OverlayTracker::new();
        let mut engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 20, 0).ready();
        let given_base = engine.hand(base);
        let given_tracker = engine.hand(tracker);
        let mut harness = Harness::bare(engine)?;
        harness.add_root::<OverlayMount>(&(), OverlayMountConfig { base: given_base, tracker: given_tracker })?;
        let mount = harness.root::<OverlayMount>();

        let initial = harness.ask(mount, &StatUsage { mount: Mount::save(), prefix: None })?;
        assert_eq!(harness.answer(initial)?, Answered::Yes(UsageStat::Found { files: 4, bytes: 14 }));

        let overwrite_blob = harness.put(b"new-longer".to_vec())?;
        let add_blob = harness.put(b"added".to_vec())?;
        let overwrite = WriteFile {
            mount: Mount::save(),
            path: path("dir/overwrite.txt"),
            bytes: overwrite_blob,
            how: Writes::Whole,
        };
        let added =
            WriteFile { mount: Mount::save(), path: path("dir/added.txt"), bytes: add_blob, how: Writes::Whole };
        let remove = RemoveFile { mount: Mount::save(), path: path("dir/remove.txt") };
        let (w1, w2, rm) = (harness.ask(mount, &overwrite)?, harness.ask(mount, &added)?, harness.ask(mount, &remove)?);
        assert_eq!(
            harness.answers((w1, w2, rm))?,
            (
                Answered::Yes(FileWritten::Written),
                Answered::Yes(FileWritten::Written),
                Answered::Yes(FileRemoved::Removed)
            )
        );

        let whole = harness.ask(mount, &StatUsage { mount: Mount::save(), prefix: None })?;
        let sub = harness.ask(mount, &StatUsage { mount: Mount::save(), prefix: Some(path("dir")) })?;
        let file_prefix = harness.ask(mount, &StatUsage { mount: Mount::save(), prefix: Some(path("root.txt")) })?;
        let missing = harness.ask(mount, &StatUsage { mount: Mount::save(), prefix: Some(path("absent")) })?;
        let empty_cache = harness.ask(mount, &StatUsage { mount: Mount::cache(), prefix: None })?;
        let code = harness.ask(mount, &StatUsage { mount: Mount::code(), prefix: None })?;

        let answers = harness.answers((whole, sub, file_prefix, missing, empty_cache, code))?;
        assert_eq!(answers.0, Answered::Yes(UsageStat::Found { files: 4, bytes: 22 }));
        assert_eq!(answers.1, Answered::Yes(UsageStat::Found { files: 3, bytes: 19 }));
        assert_eq!(answers.2, Answered::Yes(UsageStat::Missing));
        assert_eq!(answers.3, Answered::Yes(UsageStat::Missing));
        assert_eq!(answers.4, Answered::Yes(UsageStat::Found { files: 0, bytes: 0 }));
        assert_eq!(answers.5, Answered::Yes(UsageStat::NotListed));

        Ok(())
    }
}
