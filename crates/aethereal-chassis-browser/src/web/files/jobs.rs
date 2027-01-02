//! The jobs that do the browser's work on files, made by its mount alone (ADR-0018, ADR-0032).
//!
//! Each waits on the page's promises, so it runs where waiting is polled, and reaches the page through the [`Fetching`]
//! its bootstrap serves: unavailable where none is.

use super::fetching::{Fetching, Refused};
use aethereal_actor::{Bytes, Fault, Fills, Job, Runner, Running};
use aethereal_data::{Bound, FilePath, Plain};
use aethereal_files::{
    ByteRange, EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, Mount, RangeRead, UsageStat,
};
use js_sys::Uint8Array;

/// Reads the whole file at `path` in `mount`, and puts its bytes as a blob.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.page_read")]
pub struct Read {
    pub mount: Mount,
    pub path: FilePath,
}

/// Reads the bytes of `range` of the file at `path` in `mount`, and puts them as a blob.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.page_read_range")]
pub struct ReadPart {
    pub mount: Mount,
    pub path: FilePath,
    pub range: ByteRange,
}

/// Says what the file at `path` in `mount` is.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.page_stat")]
pub struct Stat {
    pub mount: Mount,
    pub path: FilePath,
}

/// Writes a file, or does a step of a staged write.
#[derive(Debug, Bound)]
#[kind(name = "aether.files.page_write")]
pub enum Write {
    /// Writes `bytes` as the whole of the file at `path` in `mount`.
    Whole { mount: Mount, path: FilePath, bytes: Bytes },
    /// Writes `bytes` after what the file at `path` in `mount` holds.
    Append { mount: Mount, path: FilePath, bytes: Bytes },
    /// Opens the staged write `number` of the file at `path` in `mount`.
    Open { number: u64, mount: Mount, path: FilePath },
    /// Writes `bytes` after what the staged write `number` holds.
    Part { number: u64, bytes: Bytes },
    /// Lands what the staged write `number` holds as the whole file.
    Commit { number: u64 },
    /// Lets go of what the staged write `number` holds.
    Discard { number: u64 },
}

/// Removes the file at `path` in `mount`.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.page_remove")]
pub struct Remove {
    pub mount: Mount,
    pub path: FilePath,
}

/// Lists the paths of the files of `mount`.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.page_list")]
pub struct List {
    pub mount: Mount,
}

/// Lists every file of `mount` beneath `prefix`, or all of them with none.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.page_list_entries")]
pub struct ListEntries {
    pub mount: Mount,
    pub prefix: Option<FilePath>,
}

/// Measures how many files and bytes `mount` holds beneath `prefix`, or in all of it with none.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.page_stat_usage")]
pub struct StatUsage {
    pub mount: Mount,
    pub prefix: Option<FilePath>,
}

/// It fills buffers: it is lent the largest buffer its mount keeps, which the bytes are copied into when they fit it
/// (ADR-0042).
impl Job for Read {
    type Done = FileRead;
    const RUNNER: Runner = Runner::Io;
    const FILLS: Fills = Fills::Buffers;

    async fn run(self, job: &mut Running) -> Result<FileRead, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(FileRead::Unavailable);
        };
        let read = page.read(&self.mount, &self.path).await;
        let answer = match read.and_then(|array| put(job, &array)) {
            Ok(bytes) => FileRead::Read { bytes },
            Err(Refused::Missing) => FileRead::Missing,
            Err(Refused::Unavailable) => FileRead::Unavailable,
            Err(Refused::Failed) => FileRead::Failed,
        };

        Ok(answer)
    }
}

/// It fills buffers, as [`Read`] does.
impl Job for ReadPart {
    type Done = RangeRead;
    const RUNNER: Runner = Runner::Io;
    const FILLS: Fills = Fills::Buffers;

    async fn run(self, job: &mut Running) -> Result<RangeRead, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(RangeRead::Unavailable);
        };
        let read = page.read_range(&self.mount, &self.path, self.range).await;
        let answer = match read.and_then(|(array, total_bytes)| Ok((put(job, &array)?, total_bytes))) {
            Ok((bytes, total_bytes)) => RangeRead::Read { bytes, total_bytes },
            Err(Refused::Missing) => RangeRead::Missing,
            Err(Refused::Unavailable) => RangeRead::Unavailable,
            Err(Refused::Failed) => RangeRead::Failed,
        };

        Ok(answer)
    }
}

impl Job for Stat {
    type Done = FileStat;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FileStat, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(FileStat::Unavailable);
        };
        let answer = match page.stat(&self.mount, &self.path).await {
            Ok(found) => found,
            Err(Refused::Missing) => FileStat::Missing,
            Err(Refused::Unavailable) => FileStat::Unavailable,
            Err(Refused::Failed) => FileStat::Failed,
        };

        Ok(answer)
    }
}

/// A write that found a file where a directory was asked for, or a directory where its file was, could not be done.
impl Job for Write {
    type Done = FileWritten;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FileWritten, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(FileWritten::Unavailable);
        };
        let written = match self {
            Self::Whole { mount, path, bytes } => page.write(&mount, &path, job.read(&bytes)).await,
            Self::Append { mount, path, bytes } => page.append(&mount, &path, job.read(&bytes)).await,
            Self::Open { number, mount, path } => page.open_staged(number, &mount, &path).await,
            Self::Part { number, bytes } => page.write_staged(number, job.read(&bytes)).await,
            Self::Commit { number } => page.commit_staged(number).await,
            Self::Discard { number } => page.discard_staged(number).await,
        };
        let answer = match written {
            Ok(()) => FileWritten::Written,
            Err(Refused::Unavailable) => FileWritten::Unavailable,
            Err(Refused::Missing | Refused::Failed) => FileWritten::Failed,
        };

        Ok(answer)
    }
}

impl Job for Remove {
    type Done = FileRemoved;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FileRemoved, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(FileRemoved::Unavailable);
        };
        let answer = match page.remove(&self.mount, &self.path).await {
            Ok(()) => FileRemoved::Removed,
            Err(Refused::Missing) => FileRemoved::Missing,
            Err(Refused::Unavailable) => FileRemoved::Unavailable,
            Err(Refused::Failed) => FileRemoved::Failed,
        };

        Ok(answer)
    }
}

impl Job for List {
    type Done = FilesListed;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FilesListed, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(FilesListed::Unavailable);
        };
        let answer = match page.list(&self.mount).await {
            Ok(paths) => FilesListed::Listed { paths },
            Err(Refused::Missing) => FilesListed::Missing,
            Err(Refused::Unavailable) => FilesListed::Unavailable,
            Err(Refused::Failed) => FilesListed::Failed,
        };

        Ok(answer)
    }
}

impl Job for ListEntries {
    type Done = EntriesListed;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<EntriesListed, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(EntriesListed::Unavailable);
        };
        let answer = match page.list_entries(&self.mount, self.prefix.as_ref()).await {
            Ok(entries) => EntriesListed::Listed { entries },
            Err(Refused::Missing) => EntriesListed::Missing,
            Err(Refused::Unavailable) => EntriesListed::Unavailable,
            Err(Refused::Failed) => EntriesListed::Failed,
        };

        Ok(answer)
    }
}

impl Job for StatUsage {
    type Done = UsageStat;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<UsageStat, Fault> {
        let Some(page) = job.service::<Fetching>() else {
            return Ok(UsageStat::Unavailable);
        };
        let answer = match page.stat_usage(&self.mount, self.prefix.as_ref()).await {
            Ok(usage) => usage,
            Err(Refused::Missing) => UsageStat::Missing,
            Err(Refused::Unavailable) => UsageStat::Unavailable,
            Err(Refused::Failed) => UsageStat::Failed,
        };

        Ok(answer)
    }
}

/// The bytes of `array`, copied out of the page into a buffer `job` was lent when they fit it, and put as a blob.
fn put(job: &mut Running, array: &Uint8Array) -> Result<Bytes, Refused> {
    let size = usize::try_from(array.length()).map_err(|_| Refused::Failed)?;
    let mut buffer = job.buffer(size);
    buffer.resize(size, 0);
    array.copy_to(&mut buffer);
    let bytes = Vec::from(buffer);

    Ok(job.put(bytes))
}
