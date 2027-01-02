//! The blocking worker that does the native host's work on the disk, a request a turn (ADR-0032, ADR-0072).

use super::directories::Directories;
use super::disk::{self, Part, Refused};
use super::mount::DirectoriesMount;
use super::staging::{StagedFile, Staging};
use aethereal_actor::{Beginning, BlockingTurn, Bytes, Ended, Fault, actor};
use aethereal_data::{Bound, Plain};
use aethereal_files::{
    EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries, ListFiles, RangeRead,
    ReadFile, ReadRange, RemoveFile, StatFile, StatUsage, UsageStat, WriteFile, Writes,
};
use std::io;

/// What a [`DiskWorker`] is made from: the number its mount gave it, where each mount's files are, and the most
/// bytes one read answers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.disk_worker_config")]
pub struct DiskWorkerConfig {
    pub number: u64,
    pub directories: Directories,
    pub most_bytes: u64,
}

/// Does `step` of the staged write `staging` on the disk: asked of a [`DiskWorker`], and answered a [`FileWritten`].
#[derive(Debug, Bound)]
#[kind(name = "aether.files.disk_stage")]
pub struct StageOnDisk {
    pub staging: Staging,
    pub step: StagingStep,
}

/// A step of a staged write.
#[derive(Debug, Bound)]
pub enum StagingStep {
    /// Makes its sibling, a new file, and the directories it is in.
    Open,
    /// Appends `bytes` to its sibling.
    Part { bytes: Bytes },
    /// Syncs its sibling and renames it over its file.
    Commit,
    /// Removes its sibling.
    Discard,
}

/// The last sibling a worker made for a staged write.
#[derive(Debug, Plain)]
enum LastOpened {
    /// It has made none.
    Nothing,
    /// The sibling of `staging`.
    Sibling { staging: Staging },
}

/// Reads, states, writes, removes, and lists files on the disk for the [`DirectoriesMount`] it stands beneath, a
/// request at a time, each a turn on the host's blocking crew, so the disk never holds up a step. It reads into the
/// buffers it keeps (ADR-0042), and closes once its mount has ended.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.disk_worker")]
pub struct DiskWorker {
    number: u64,
    directories: Directories,
    most_bytes: u64,
    /// How many files it has begun to write, which with its number names each one's sibling.
    writes: u64,
    last_opened: LastOpened,
}

#[actor(blocking, parent = DirectoriesMount, key = u64)]
impl DiskWorker {
    fn begin(config: DiskWorkerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let DiskWorkerConfig { number, directories, most_bytes } = config;
        turn.watch(turn.parent());

        Ok(Self { number, directories, most_bytes, writes: 0, last_opened: LastOpened::Nothing })
    }

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut BlockingTurn<'_, Self>) -> Result<FileRead, Fault> {
        let Some(file) = self.directories.file(&read.mount, &read.path) else {
            return Ok(FileRead::Unavailable);
        };
        let (turn, pool) = turn.split();
        let answer = match disk::read_whole(&file, pool, self.most_bytes()) {
            Ok(bytes) => turn.put(bytes).map_or(FileRead::Failed, |bytes| FileRead::Read { bytes }),
            Err(Refused::Missing) => FileRead::Missing,
            Err(Refused::Failed) => FileRead::Failed,
        };

        Ok(answer)
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut BlockingTurn<'_, Self>) -> Result<RangeRead, Fault> {
        let Some(file) = self.directories.file(&read.mount, &read.path) else {
            return Ok(RangeRead::Unavailable);
        };
        let (turn, pool) = turn.split();
        let answer = match disk::read_part(&file, read.range(), pool, self.most_bytes()) {
            Ok(Part { bytes, total_bytes }) => {
                turn.put(bytes).map_or(RangeRead::Failed, |bytes| RangeRead::Read { bytes, total_bytes })
            }
            Err(Refused::Missing) => RangeRead::Missing,
            Err(Refused::Failed) => RangeRead::Failed,
        };

        Ok(answer)
    }

    #[request]
    fn stat(&mut self, stat: StatFile) -> Result<FileStat, Fault> {
        let Some(file) = self.directories.file(&stat.mount, &stat.path) else {
            return Ok(FileStat::Unavailable);
        };
        let answer = match disk::stat_regular(&file) {
            Ok(found) => found,
            Err(Refused::Missing) => FileStat::Missing,
            Err(Refused::Failed) => FileStat::Failed,
        };

        Ok(answer)
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut BlockingTurn<'_, Self>) -> Result<FileWritten, Fault> {
        let Some(file) = self.directories.file(&write.mount, &write.path) else {
            return Ok(FileWritten::Unavailable);
        };
        let bytes = turn.read(&write.bytes);
        let done = match write.how {
            Writes::Whole => {
                let sibling = disk::sibling(&file, format_args!("{}-{}", self.number, self.writes), "saving");
                self.writes += 1;
                disk::write_whole(&file, &sibling, bytes)
            }
            Writes::Append => disk::append_synced(&file, bytes),
        };

        Ok(written(&done))
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile) -> Result<FileRemoved, Fault> {
        let Some(file) = self.directories.file(&remove.mount, &remove.path) else {
            return Ok(FileRemoved::Unavailable);
        };
        let answer = match disk::remove_synced(&file) {
            Ok(()) => FileRemoved::Removed,
            Err(Refused::Missing) => FileRemoved::Missing,
            Err(Refused::Failed) => FileRemoved::Failed,
        };

        Ok(answer)
    }

    #[request]
    fn list(&mut self, list: ListFiles) -> Result<FilesListed, Fault> {
        let Some(root) = self.directories.root(&list.mount) else {
            return Ok(FilesListed::Unavailable);
        };
        let answer = match disk::list_modules(root) {
            Ok(paths) => FilesListed::Listed { paths },
            Err(Refused::Missing) => FilesListed::Missing,
            Err(Refused::Failed) => FilesListed::Failed,
        };

        Ok(answer)
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries) -> Result<EntriesListed, Fault> {
        let Some(root) = self.directories.root(&list.mount) else {
            return Ok(EntriesListed::Unavailable);
        };
        let answer = match disk::list_entries(root, list.prefix) {
            Ok(entries) => EntriesListed::Listed { entries },
            Err(Refused::Missing) => EntriesListed::Missing,
            Err(Refused::Failed) => EntriesListed::Failed,
        };

        Ok(answer)
    }

    #[request]
    fn stat_usage(&mut self, stat: StatUsage) -> Result<UsageStat, Fault> {
        let Some(root) = self.directories.root(&stat.mount) else {
            return Ok(UsageStat::Unavailable);
        };
        let answer = match disk::stat_usage(root, stat.prefix) {
            Ok(usage) => usage,
            Err(Refused::Missing) => UsageStat::Missing,
            Err(Refused::Failed) => UsageStat::Failed,
        };

        Ok(answer)
    }

    #[request]
    fn stage(&mut self, stage: StageOnDisk, turn: &mut BlockingTurn<'_, Self>) -> Result<FileWritten, Fault> {
        let StageOnDisk { staging, step } = stage;
        let Some(StagedFile { file, sibling }) = staging.located(&self.directories) else {
            return Ok(FileWritten::Unavailable);
        };
        let done = match step {
            StagingStep::Open => {
                let opened = disk::open_staging(&sibling);
                // The engine is being dropped, and with it whatever would have removed the sibling.
                if opened.is_ok() && turn.is_cancelled() {
                    return Ok(written(&disk::remove_staging(&sibling)));
                }
                if opened.is_ok() {
                    self.last_opened = LastOpened::Sibling { staging };
                }
                opened
            }
            StagingStep::Part { bytes } => disk::append_staging(&sibling, turn.read(&bytes)),
            StagingStep::Commit => disk::commit_staging(&file, &sibling),
            StagingStep::Discard => disk::remove_staging(&sibling),
        };

        Ok(written(&done))
    }

    /// Its mount has ended, which removed the sibling of each staged write open as it did, but for one this worker was
    /// still making: that one is removed here. One that ended before leaves nothing to remove.
    #[ended]
    fn ended(&mut self, _: Ended, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        if let LastOpened::Sibling { staging } = &self.last_opened {
            let located = staging.located(&self.directories);
            // What could not be removed is left as a crash would leave it.
            let _ = located.map(|located| disk::remove_staging(&located.sibling));
        }
        turn.close();

        Ok(())
    }
}

impl DiskWorker {
    /// The most bytes one read answers, as an index counts them.
    fn most_bytes(&self) -> usize {
        usize::try_from(self.most_bytes).unwrap_or(usize::MAX)
    }
}

/// What a write the disk did comes to.
const fn written(done: &io::Result<()>) -> FileWritten {
    match done {
        Ok(()) => FileWritten::Written,
        Err(_) => FileWritten::Failed,
    }
}
