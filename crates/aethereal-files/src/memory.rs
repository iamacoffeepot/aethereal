//! A mount whose files are kept in memory (ADR-0032).

use crate::{
    Assets, ByteRange, Cache, Code, EntriesListed, FileEntry, FileRead, FileRemoved, FileStat, FileWritten,
    FilesListed, ListEntries, ListFiles, Mount, MountCapabilities, MountCommitStaged, MountDiscardStaged,
    MountOpenStaged, MountWriteStaged, Part, RangeRead, ReadFile, ReadRange, RemoveFile, Save, StatFile, StatUsage,
    Unlisted, Unread, Unremoved, Unwritten, UsageStat, WriteFile, Writes,
};
use aethereal_actor::{Beginning, Bytes, Fault, Turn, WallTime, actor};
use aethereal_data::{Bound, FilePath, Kind, KindKey};
use std::collections::BTreeMap;

/// A file a [`MemoryMount`] holds from the start.
#[derive(Debug, Bound)]
pub struct MemoryFile {
    /// The mount the file is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
    /// The file's bytes, in a blob (ADR-0042).
    pub bytes: Bytes,
}

/// What a [`MemoryMount`] is made from: the kinds of mount it serves, what each allows, and the files it holds from the
/// start. By default it serves the four mounts every host has, each allowing what a host's does, and holds no file.
#[derive(Debug, Bound)]
#[kind(name = "aether.files.memory_mount_config")]
pub struct MemoryMountConfig {
    capabilities: BTreeMap<KindKey, MountCapabilities>,
    files: Vec<MemoryFile>,
}

impl Default for MemoryMountConfig {
    fn default() -> Self {
        let capabilities = BTreeMap::from([
            (Assets::KEY, MountCapabilities::READ_ONLY),
            (Save::KEY, MountCapabilities::WRITTEN),
            (Code::KEY, MountCapabilities::LISTED),
            (Cache::KEY, MountCapabilities::WRITTEN),
        ]);

        Self { capabilities, files: Vec::new() }
    }
}

impl MemoryMountConfig {
    /// This, serving every mount of the kind `T` too, allowing `capabilities`, whatever it allowed of them before.
    #[must_use]
    pub fn serving<T: Kind>(mut self, capabilities: MountCapabilities) -> Self {
        self.capabilities.insert(T::KEY, capabilities);

        self
    }

    /// This, holding `file` from the start, whatever its mount allows: a file held already at its path is replaced.
    #[must_use]
    pub fn holding(mut self, file: MemoryFile) -> Self {
        self.files.push(file);

        self
    }
}

/// A file kept: its bytes, and when it last changed.
#[derive(Bound)]
struct Kept {
    bytes: Vec<u8>,
    modified: WallTime,
}

impl Kept {
    /// How many bytes it holds.
    fn length(&self) -> u64 {
        u64::try_from(self.bytes.len()).unwrap_or(u64::MAX)
    }
}

/// A staged write open: the file it lands as, and the parts written, which no reader sees.
#[derive(Bound)]
struct Staging {
    mount: Mount,
    path: FilePath,
    bytes: Vec<u8>,
}

/// Serves mounts from memory, as an actor that speaks [`FileMount`](crate::FileMount), on every host (ADR-0032): for
/// files a program makes as it runs and lets go of as it ends, and for a test, which then needs no disk.
///
/// It is registered for each kind its config names, and checks what the config allows of it, so an actor that asks it
/// directly is refused what [`Files`](crate::Files) would refuse. A mount of any other kind is unavailable. Its files
/// are its own, not blobs, so what it holds is not bounded by the engine's budget for blobs, though each read is.
///
/// A path is a name and nothing more: there are no directories, so a file at `a` and one at `a/b` are both kept, and a
/// prefix no file is beneath is missing. A file's time is the wall time of the turn that changed it.
#[derive(Bound)]
#[kind(name = "aether.files.memory_mount")]
pub struct MemoryMount {
    capabilities: BTreeMap<KindKey, MountCapabilities>,
    files: BTreeMap<Mount, BTreeMap<FilePath, Kept>>,
    /// The staged writes open, each by the number `Files` gave it.
    staged: BTreeMap<u64, Staging>,
}

#[actor]
impl MemoryMount {
    fn begin(config: MemoryMountConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut begun = Self { capabilities: config.capabilities, files: BTreeMap::new(), staged: BTreeMap::new() };
        for MemoryFile { mount, path, bytes } in config.files {
            begun.put(mount, path, turn.read(&bytes).to_vec(), turn.wall_time());
        }

        Ok(begun)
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
        let written = turn.read(&bytes);
        match how {
            Writes::Whole => self.put(mount, path, written.to_vec(), turn.wall_time()),
            Writes::Append => self.append(mount, path, written, turn.wall_time()),
        }

        Ok(FileWritten::Written)
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile) -> Result<FileRemoved, Fault> {
        let removed = self.take(&remove.mount, &remove.path);

        Ok(removed.map_or_else(FileRemoved::from, |_| FileRemoved::Removed))
    }

    #[request]
    fn list(&mut self, list: ListFiles) -> Result<FilesListed, Fault> {
        let listed = self.paths(&list.mount);

        Ok(listed.map_or_else(FilesListed::from, |paths| FilesListed::Listed { paths }))
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries) -> Result<EntriesListed, Fault> {
        let listed = self.entries(&list.mount, list.prefix.as_ref());

        Ok(listed.map_or_else(EntriesListed::from, |entries| EntriesListed::Listed { entries }))
    }

    #[request]
    fn stat_usage(&mut self, stat: StatUsage) -> Result<UsageStat, Fault> {
        let measured = self.usage(&stat.mount, stat.prefix.as_ref());

        Ok(measured.map_or_else(UsageStat::from, |(files, bytes)| UsageStat::Found { files, bytes }))
    }

    #[request]
    fn open_staged(&mut self, open: MountOpenStaged) -> Result<FileWritten, Fault> {
        let MountOpenStaged { number, mount, path } = open;
        if let Err(unwritten) = self.check_written(&mount) {
            return Ok(unwritten.into());
        }
        self.staged.insert(number, Staging { mount, path, bytes: Vec::new() });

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
        let Some(Staging { mount, path, bytes }) = self.staged.remove(&commit.number) else {
            return Ok(FileWritten::Failed);
        };
        self.put(mount, path, bytes, turn.wall_time());

        Ok(FileWritten::Written)
    }

    /// A staged write that is not open, as one already ended, is discarded already.
    #[request]
    fn discard_staged(&mut self, discard: MountDiscardStaged) -> Result<FileWritten, Fault> {
        self.staged.remove(&discard.number);

        Ok(FileWritten::Written)
    }
}

impl MemoryMount {
    /// The file at `path` in `mount`.
    fn found(&self, mount: &Mount, path: &FilePath) -> Result<&Kept, Unread> {
        if !self.capabilities.contains_key(&mount.kind()) {
            return Err(Unread::Unavailable);
        }

        self.files.get(mount).and_then(|files| files.get(path)).ok_or(Unread::Missing)
    }

    /// Whether the files of `mount` are written: why not, when they are not.
    fn check_written(&self, mount: &Mount) -> Result<(), Unwritten> {
        let capabilities = self.capabilities.get(&mount.kind()).ok_or(Unwritten::Unavailable)?;
        if !capabilities.writable {
            return Err(Unwritten::ReadOnly);
        }

        Ok(())
    }

    /// Keeps `bytes` as the whole of the file at `path` in `mount`, changed `at`.
    fn put(&mut self, mount: Mount, path: FilePath, bytes: Vec<u8>, at: WallTime) {
        self.files.entry(mount).or_default().insert(path, Kept { bytes, modified: at });
    }

    /// Adds `bytes` after what the file at `path` in `mount` holds, made when missing, changed `at`.
    fn append(&mut self, mount: Mount, path: FilePath, bytes: &[u8], at: WallTime) {
        let files = self.files.entry(mount).or_default();
        let kept = files.entry(path).or_insert_with(|| Kept { bytes: Vec::new(), modified: at });
        kept.bytes.extend_from_slice(bytes);
        kept.modified = at;
    }

    /// Lets go of the file at `path` in `mount`, and answers with it.
    fn take(&mut self, mount: &Mount, path: &FilePath) -> Result<Kept, Unremoved> {
        let capabilities = self.capabilities.get(&mount.kind()).ok_or(Unremoved::Unavailable)?;
        if !capabilities.writable {
            return Err(Unremoved::ReadOnly);
        }

        self.files.get_mut(mount).and_then(|files| files.remove(path)).ok_or(Unremoved::Missing)
    }

    /// The paths the listing of `mount` holds: the modules of [`Code`], and every path of any other.
    fn paths(&self, mount: &Mount) -> Result<Vec<FilePath>, Unlisted> {
        let capabilities = self.capabilities.get(&mount.kind()).ok_or(Unlisted::Unavailable)?;
        if !capabilities.listable {
            return Err(Unlisted::NotListed);
        }

        let paths = self.files.get(mount).into_iter().flat_map(BTreeMap::keys).cloned();
        if *mount == Mount::code() {
            return Ok(Code::modules(paths));
        }

        Ok(paths.collect())
    }

    /// The entries of `mount` beneath `prefix`, or all of them with none, but for those a host's walk leaves out.
    fn entries(&self, mount: &Mount, prefix: Option<&FilePath>) -> Result<Vec<FileEntry>, Unlisted> {
        let capabilities = self.capabilities.get(&mount.kind()).ok_or(Unlisted::Unavailable)?;
        if !capabilities.list_entries {
            return Err(Unlisted::NotListed);
        }

        let directory = prefix.map_or_else(String::new, |prefix| format!("{prefix}/"));
        let mut beneath = self
            .files
            .get(mount)
            .into_iter()
            .flatten()
            .filter_map(|(path, kept)| Some((path.as_str().strip_prefix(&directory)?, path, kept)))
            .peekable();
        if prefix.is_some() && beneath.peek().is_none() {
            return Err(Unlisted::Missing);
        }
        let entries = beneath.filter(|(walked, ..)| !is_hidden(walked)).map(|(_, path, kept)| FileEntry {
            path: path.clone(),
            bytes: kept.length(),
            modified: kept.modified,
        });

        Ok(entries.collect())
    }

    /// How many files and bytes `mount` holds beneath `prefix`, or in all of it with none, counting hidden names too.
    fn usage(&self, mount: &Mount, prefix: Option<&FilePath>) -> Result<(u64, u64), Unlisted> {
        let capabilities = self.capabilities.get(&mount.kind()).ok_or(Unlisted::Unavailable)?;
        if !capabilities.list_entries {
            return Err(Unlisted::NotListed);
        }

        let directory = prefix.map_or_else(String::new, |prefix| format!("{prefix}/"));
        let mut files = 0_u64;
        let mut bytes = 0_u64;
        let stored = self.files.get(mount).into_iter().flatten();
        for (path, kept) in stored {
            if !path.as_str().starts_with(&directory) {
                continue;
            }
            files = files.saturating_add(1);
            bytes = bytes.saturating_add(kept.length());
        }
        if prefix.is_some() && files == 0 {
            return Err(Unlisted::Missing);
        }

        Ok((files, bytes))
    }
}

/// Whether a walk that reaches a file by the names in `walked` leaves it out, one of them beginning with `.`, by the
/// rule of [`FileEntry::path_of`].
fn is_hidden(walked: &str) -> bool {
    walked.split('/').any(|name| name.starts_with('.'))
}
