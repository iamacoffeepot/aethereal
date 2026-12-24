//! The native host's storage: a directory for each namespace, read whole or in ranges, stated, written, removed from,
//! and listed, the modules of `Code` and the files written in `Save` and `Cache`, on threads of its own (ADR-0032,
//! ADR-0039, ADR-0054).
#![allow(clippy::disallowed_methods, reason = "the native host's storage, which `Files` runs on (ADR-0032)")]

#[cfg(test)]
mod tests;

use crate::Headless;
use crate::blocking::{BlockingPool, Deliver, Oneshot};
use crate::clock::wall_time_of;
use aethereal_actor::{Service, ServiceFuture, Spares, WallTime};
use aethereal_data::{FilePath, Plain};
use aethereal_files::{
    ByteRange, FileEntry, Files, FilesConfig, Listing, ListingEntries, Namespace, Part, Read, ReadPart, Reading,
    ReadingPart, Removing, Stat, Stating, Storage, Unlisted, Unread, Unremoved, Unwritten, Writing,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use std::collections::HashMap;
use std::fmt::Display;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Where the native host reads and writes each namespace, and how many threads do it: the file capability's section,
/// `files` (ADR-0028, ADR-0032, ADR-0039, ADR-0054).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.files.directories")]
#[settings]
pub struct FileRoots {
    /// The directory the program's assets are read from: relative to where the program runs, or absolute.
    #[flag]
    pub assets: String,
    /// The directory the program's saves are read from and written to: relative to where the program runs, or
    /// absolute.
    #[flag]
    pub save: String,
    /// The directory the program's guest modules are read and listed from: relative to where the program runs, or
    /// absolute. A module is built where it points, so a rebuild is a new file to read (ADR-0054).
    #[flag]
    pub code: String,
    /// The directory the program's cache is read from, written to, and evicted from: relative to where the program
    /// runs, or absolute. Kept apart from the saves', so a cache may be cleared without touching a save.
    #[flag]
    pub cache: String,
    /// How many threads read and write files.
    #[flag]
    pub readers: u32,
}

impl Default for FileRoots {
    fn default() -> Self {
        Self {
            assets: String::from("assets"),
            save: String::from("save"),
            code: String::from("code"),
            cache: String::from("cache"),
            readers: 4,
        }
    }
}

/// The native host's storage (ADR-0032, ADR-0039, ADR-0054): each namespace a directory, each read, ranged read, stat,
/// write, removal, step of a staged write, and listing done on one of threads of its own, so none blocks the thread that
/// polls it, and woken once it is done. A stat asks the file's metadata, and reads none of it. A write goes to a sibling of its file, synced, and renamed over the file, so a reader
/// sees the file as it was or as it is written, never half of it. An append is written after the file's end where it
/// is, and synced before it is answered. A removal unlinks the file and syncs its directory before it is answered. A
/// staged write is written to a sibling of its file part by part, and synced and renamed over the file as it is
/// committed. Dropping the last reference to it stops its threads once each has finished what it was doing, and removes
/// the sibling of each staged write still open.
pub struct Directories {
    /// The directory of the program's assets.
    assets: PathBuf,
    /// The directory of the program's saves.
    save: PathBuf,
    /// The directory of the program's guest modules.
    code: PathBuf,
    /// The directory of the program's cache.
    cache: PathBuf,
    pool: BlockingPool<Asked>,
    /// The number of the next write asked, which names a write's sibling file. An atomic, as jobs ask from whichever
    /// thread polls them.
    next_sibling: AtomicUsize,
    /// Each staged write open, by the number `Files` gave it. A lock, as jobs ask from whichever thread polls them, and
    /// it is read as it is dropped, which no mail orders.
    staged: Mutex<HashMap<u64, StagedTarget>>,
}

/// A staged write open: the file it lands as once committed, and the sibling of it its parts are written to.
struct StagedTarget {
    file: PathBuf,
    staging: PathBuf,
}

/// One piece of work asked of the threads, and where what it comes to goes.
enum Asked {
    /// Read the whole of `file` into a buffer taken from `lent`.
    Read { file: PathBuf, lent: Spares, delivery: Deliver<Read> },
    /// Read the bytes of `range` of `file` into a buffer taken from `lent`.
    ReadRange { file: PathBuf, range: ByteRange, lent: Spares, delivery: Deliver<ReadPart> },
    /// Find how many bytes `file` holds, and when it last changed.
    Stat { file: PathBuf, delivery: Deliver<Result<Stat, Unread>> },
    /// Write `bytes` as the whole of `file`, by way of `sibling`.
    Write { file: PathBuf, sibling: PathBuf, bytes: Vec<u8>, delivery: Deliver<Result<(), Unwritten>> },
    /// Append `bytes` to `file`, making it when it is missing.
    Append { file: PathBuf, bytes: Vec<u8>, delivery: Deliver<Result<(), Unwritten>> },
    /// Remove `file`.
    Remove { file: PathBuf, delivery: Deliver<Result<(), Unremoved>> },
    /// Make `staging`, a new file, and the directories it is in.
    OpenStaged { staging: PathBuf, delivery: Deliver<Result<(), Unwritten>> },
    /// Append `bytes` to `staging`.
    WriteStaged { staging: PathBuf, bytes: Vec<u8>, delivery: Deliver<Result<(), Unwritten>> },
    /// Sync `target`'s sibling and rename it over its file.
    CommitStaged { target: StagedTarget, delivery: Deliver<Result<(), Unwritten>> },
    /// Remove `staging`.
    DiscardStaged { staging: PathBuf, delivery: Deliver<Result<(), Unwritten>> },
    /// List the files directly in `directory` that `namespace`'s listing holds.
    List { directory: PathBuf, namespace: Namespace, delivery: Deliver<Result<Vec<FilePath>, Unlisted>> },
    /// List every regular file beneath `prefix` of the namespace whose directory is `root`, however deep.
    ListEntries { root: PathBuf, prefix: Option<FilePath>, delivery: Deliver<Result<Vec<FileEntry>, Unlisted>> },
}

impl Directories {
    /// The storage reading the directories `roots` names, on as many threads as it says, one at the least, refusing
    /// reads past `most_bytes`.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn new(roots: &FileRoots, most_bytes: usize) -> Self {
        let count = usize::try_from(roots.readers).ok().and_then(NonZeroUsize::new).unwrap_or(NonZeroUsize::MIN);
        let pool = BlockingPool::new("aethereal-files", count, move |asked| run_asked(asked, most_bytes));

        Self {
            assets: PathBuf::from(&roots.assets),
            save: PathBuf::from(&roots.save),
            code: PathBuf::from(&roots.code),
            cache: PathBuf::from(&roots.cache),
            pool,
            next_sibling: AtomicUsize::new(0),
            staged: Mutex::default(),
        }
    }

    /// The directory `namespace` is read from.
    fn root(&self, namespace: Namespace) -> &PathBuf {
        match namespace {
            Namespace::Assets => &self.assets,
            Namespace::Save => &self.save,
            Namespace::Code => &self.code,
            Namespace::Cache => &self.cache,
        }
    }

    /// Each staged write open, whatever a thread that panicked holding them left.
    fn staged(&self) -> MutexGuard<'_, HashMap<u64, StagedTarget>> {
        self.staged.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands the work `asked` makes to an idle thread, and answers with its one-shot delivery.
    fn ask<T>(&self, asked: impl FnOnce(Deliver<T>) -> Asked) -> Oneshot<T> {
        let (delivery, oneshot) = Oneshot::pair();
        self.pool.submit(asked(delivery));

        oneshot
    }
}

impl Storage for Directories {
    fn read<'a>(&'a self, namespace: Namespace, path: &'a FilePath, lent: Spares) -> Reading<'a> {
        let file = self.root(namespace).join(path.as_str());
        let reading = self.ask(|delivery| Asked::Read { file, lent, delivery });

        ServiceFuture::pending(async move {
            reading.await.unwrap_or_else(|_| Read { bytes: Err(Unread::Failed), lent: Spares::new() })
        })
    }

    fn read_range<'a>(
        &'a self,
        namespace: Namespace,
        path: &'a FilePath,
        range: ByteRange,
        lent: Spares,
    ) -> ReadingPart<'a> {
        let file = self.root(namespace).join(path.as_str());
        let reading = self.ask(|delivery| Asked::ReadRange { file, range, lent, delivery });

        ServiceFuture::pending(async move {
            reading.await.unwrap_or_else(|_| ReadPart { part: Err(Unread::Failed), lent: Spares::new() })
        })
    }

    fn stat<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Stating<'a> {
        let file = self.root(namespace).join(path.as_str());
        let stating = self.ask(|delivery| Asked::Stat { file, delivery });

        ServiceFuture::pending(async move { stating.await.unwrap_or(Err(Unread::Failed)) })
    }

    fn write<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        if !namespace.is_written() {
            return ServiceFuture::ready(Err(Unwritten::ReadOnly));
        }
        let file = self.root(namespace).join(path.as_str());
        let number = self.next_sibling.fetch_add(1, Ordering::Relaxed);
        let writing =
            self.ask(|delivery| Asked::Write { sibling: sibling(&file, number, "saving"), file, bytes, delivery });

        ServiceFuture::pending(async move { writing.await.unwrap_or(Err(Unwritten::Failed)) })
    }

    fn append<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        if !namespace.is_written() {
            return ServiceFuture::ready(Err(Unwritten::ReadOnly));
        }
        let file = self.root(namespace).join(path.as_str());
        let appending = self.ask(|delivery| Asked::Append { file, bytes, delivery });

        ServiceFuture::pending(async move { appending.await.unwrap_or(Err(Unwritten::Failed)) })
    }

    fn remove<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Removing<'a> {
        if !namespace.is_written() {
            return ServiceFuture::ready(Err(Unremoved::ReadOnly));
        }
        let file = self.root(namespace).join(path.as_str());
        let removing = self.ask(|delivery| Asked::Remove { file, delivery });

        ServiceFuture::pending(async move { removing.await.unwrap_or(Err(Unremoved::Failed)) })
    }

    fn open_staged<'a>(&'a self, number: u64, namespace: Namespace, path: &'a FilePath) -> Writing<'a> {
        if !namespace.is_written() {
            return ServiceFuture::ready(Err(Unwritten::ReadOnly));
        }
        let file = self.root(namespace).join(path.as_str());
        let staging = sibling(&file, number, "staging");
        // Kept before the sibling is made, so a sibling made for a job stopped before it is answered is still removed.
        self.staged().insert(number, StagedTarget { file, staging: staging.clone() });
        let opening = self.ask(|delivery| Asked::OpenStaged { staging, delivery });

        ServiceFuture::pending(async move {
            let opened = opening.await.unwrap_or(Err(Unwritten::Failed));
            // A sibling that could not be made may be another's, so it is let go of and not removed.
            if opened.is_err() {
                self.staged().remove(&number);
            }

            opened
        })
    }

    fn write_staged(&self, number: u64, bytes: Vec<u8>) -> Writing<'_> {
        let Some(staging) = self.staged().get(&number).map(|target| target.staging.clone()) else {
            return ServiceFuture::ready(Err(Unwritten::Failed));
        };
        let writing = self.ask(|delivery| Asked::WriteStaged { staging, bytes, delivery });

        ServiceFuture::pending(async move { writing.await.unwrap_or(Err(Unwritten::Failed)) })
    }

    fn commit_staged(&self, number: u64) -> Writing<'_> {
        let Some(target) = self.staged().remove(&number) else {
            return ServiceFuture::ready(Err(Unwritten::Failed));
        };
        let committing = self.ask(|delivery| Asked::CommitStaged { target, delivery });

        ServiceFuture::pending(async move { committing.await.unwrap_or(Err(Unwritten::Failed)) })
    }

    fn discard_staged(&self, number: u64) -> Writing<'_> {
        let Some(StagedTarget { staging, .. }) = self.staged().remove(&number) else {
            return ServiceFuture::ready(Ok(()));
        };
        let discarding = self.ask(|delivery| Asked::DiscardStaged { staging, delivery });

        ServiceFuture::pending(async move { discarding.await.unwrap_or(Err(Unwritten::Failed)) })
    }

    fn list(&self, namespace: Namespace) -> Listing<'_> {
        if !namespace.is_listed() {
            return ServiceFuture::ready(Err(Unlisted::NotListed));
        }
        let directory = self.root(namespace).clone();
        let listing = self.ask(|delivery| Asked::List { directory, namespace, delivery });

        ServiceFuture::pending(async move { listing.await.unwrap_or(Err(Unlisted::Failed)) })
    }

    fn list_entries<'a>(&'a self, namespace: Namespace, prefix: Option<&'a FilePath>) -> ListingEntries<'a> {
        if !namespace.is_written() {
            return ServiceFuture::ready(Err(Unlisted::NotListed));
        }
        let (root, prefix) = (self.root(namespace).clone(), prefix.cloned());
        let listing = self.ask(|delivery| Asked::ListEntries { root, prefix, delivery });

        ServiceFuture::pending(async move { listing.await.unwrap_or(Err(Unlisted::Failed)) })
    }
}

/// Removes the sibling of each staged write still open, which no commit or discard will now come for.
impl Drop for Directories {
    fn drop(&mut self) {
        for StagedTarget { staging, .. } in self.staged().drain().map(|(_, target)| target) {
            // One already gone leaves nothing to remove.
            let _ = fs::remove_file(staging);
        }
    }
}

/// The file capability on the native host: its storage the directories its settings name, served to the host for its
/// runners (ADR-0032).
impl Bootstrap<Headless> for Files {
    const SECTION: &'static str = "files";
    type Settings = FileRoots;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(roots: FileRoots, (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.serve(Service::<dyn Storage>::of(Arc::new(Directories::new(&roots, cx.blob_bytes()))));
        cx.begin(&(), FilesConfig)?;

        Ok(())
    }
}

/// Runs one queued read, ranged read, stat, write, append, removal, step of a staged write, or listing on a blocking
/// worker thread.
fn run_asked(asked: Asked, most_bytes: usize) {
    match asked {
        Asked::Read { file, mut lent, delivery } => {
            let bytes = read_whole(&file, &mut lent, most_bytes);
            delivery.deliver(Read { bytes, lent });
        }
        Asked::ReadRange { file, range, mut lent, delivery } => {
            let part = read_part(&file, range, &mut lent, most_bytes);
            delivery.deliver(ReadPart { part, lent });
        }
        Asked::Stat { file, delivery } => {
            delivery.deliver(stat_regular(&file));
        }
        Asked::Write { file, sibling, bytes, delivery } => {
            delivery.deliver(write_whole(&file, &sibling, &bytes).map_err(|_| Unwritten::Failed));
        }
        Asked::Append { file, bytes, delivery } => {
            delivery.deliver(append_synced(&file, &bytes).map_err(|_| Unwritten::Failed));
        }
        Asked::Remove { file, delivery } => {
            delivery.deliver(remove_synced(&file));
        }
        Asked::OpenStaged { staging, delivery } => {
            delivery.deliver(open_staging(&staging).map_err(|_| Unwritten::Failed));
        }
        Asked::WriteStaged { staging, bytes, delivery } => {
            delivery.deliver(append_staging(&staging, &bytes).map_err(|_| Unwritten::Failed));
        }
        Asked::CommitStaged { target, delivery } => {
            delivery.deliver(commit_staging(&target).map_err(|_| Unwritten::Failed));
        }
        Asked::DiscardStaged { staging, delivery } => {
            delivery.deliver(remove_staging(&staging).map_err(|_| Unwritten::Failed));
        }
        Asked::List { directory, namespace, delivery } => {
            delivery.deliver(list_whole(&directory, namespace).map_err(|error| unlisted(error.kind())));
        }
        Asked::ListEntries { root, prefix, delivery } => {
            delivery.deliver(list_entries(&root, prefix));
        }
    }
}

/// The path of the temporary file, numbered `number` and ending `ending`, a write to `file` writes and syncs before
/// renaming over `file`. It is beside `file`, so the rename stays on one file system, where it is atomic.
fn sibling(file: &Path, number: impl Display, ending: &str) -> PathBuf {
    let name = file.file_name().map_or_else(Default::default, |name| name.to_string_lossy().into_owned());

    file.with_file_name(format!(".{name}.{}-{number}.{ending}", process::id()))
}

/// Reads the whole of `file`, when it is a regular file of at most `most_bytes`, into a buffer taken from `lent` for
/// its size. Non-regular files are refused before opening so a pipe never blocks a reader thread, and the read is
/// capped at `most_bytes + 1` bytes so a file that grows past the budget as it is read fails without filling memory. A
/// buffer taken for a read that failed is kept in `lent` again.
fn read_whole(file: &Path, lent: &mut Spares, most_bytes: usize) -> Result<Vec<u8>, Unread> {
    // Asked before the file is opened, so a pipe, which an open would wait on, is never opened.
    let found = fs::metadata(file).map_err(|error| unread(error.kind()))?;
    check_readable(&found, most_bytes)?;
    let opened = File::open(file).map_err(|error| unread(error.kind()))?;
    let metadata = opened.metadata().map_err(|error| unread(error.kind()))?;
    check_readable(&metadata, most_bytes)?;
    let hint_bytes = usize::try_from(metadata.len()).unwrap_or(0);

    read_capped(opened, lent, hint_bytes, most_bytes)
}

/// Reads the bytes of `range` of `file`, when it is a regular file and `range` asks at most `most_bytes`, into a buffer
/// taken from `lent` for as many as the file holds of it, and learns how many the whole file holds. A range that begins
/// at or past the file's end reads none. Non-regular files are refused before opening, as [`read_whole`] refuses them,
/// and a file that shrinks as it is read is read as far as its end. A buffer taken for a read that failed is kept in
/// `lent` again.
fn read_part(file: &Path, range: ByteRange, lent: &mut Spares, most_bytes: usize) -> Result<Part, Unread> {
    // Refused before the disk is asked anything, as the browser refuses it before it fetches.
    if range.is_over(most_bytes) {
        return Err(Unread::Failed);
    }
    // Asked before the file is opened, so a pipe, which an open would wait on, is never opened.
    let found = fs::metadata(file).map_err(|error| unread(error.kind()))?;
    check_regular(&found)?;
    let mut opened = File::open(file).map_err(|error| unread(error.kind()))?;
    let metadata = opened.metadata().map_err(|error| unread(error.kind()))?;
    check_regular(&metadata)?;
    let total_bytes = metadata.len();
    let within = range.within(total_bytes);
    // At most `most_bytes`, as the range asks no more.
    let length = within.end - within.start;
    opened.seek(SeekFrom::Start(within.start)).map_err(|error| unread(error.kind()))?;
    let mut bytes = lent.take(usize::try_from(length).unwrap_or(0));
    let read = opened.take(length).read_to_end(&mut bytes);
    if let Err(error) = read {
        lent.keep(bytes, usize::MAX);
        return Err(unread(error.kind()));
    }

    Ok(Part { bytes, total_bytes })
}

/// How many bytes `file` holds, and when it last changed, when it is a regular file, by the rule a ranged read finds it
/// by: a directory is missing, and any other non-regular file fails. Its metadata alone is asked, so a pipe is never
/// opened, and a file of any size is stated. A link is followed, as a read follows it. A platform that keeps no time of
/// a change leaves it none.
fn stat_regular(file: &Path) -> Result<Stat, Unread> {
    let found = fs::metadata(file).map_err(|error| unread(error.kind()))?;
    check_regular(&found)?;

    Ok(Stat { bytes: found.len(), modified: found.modified().ok().map(wall_time_of) })
}

/// Whether `metadata` is of a file that may be read: a directory is missing, and any other non-regular file fails.
fn check_regular(metadata: &fs::Metadata) -> Result<(), Unread> {
    if metadata.is_dir() {
        return Err(Unread::Missing);
    }
    if !metadata.is_file() {
        return Err(Unread::Failed);
    }

    Ok(())
}

/// Whether `metadata` is of a file that may be read whole: a directory is missing, any other non-regular file fails,
/// and a file larger than `most_bytes` fails before it is read.
fn check_readable(metadata: &fs::Metadata, most_bytes: usize) -> Result<(), Unread> {
    check_regular(metadata)?;
    let limit = u64::try_from(most_bytes).unwrap_or(u64::MAX);
    if metadata.len() > limit {
        return Err(Unread::Failed);
    }

    Ok(())
}

/// Reads at most `most_bytes` from `reader` into a buffer taken from `lent` for `hint_bytes`, reading at most one byte
/// past the budget to detect a file that grew while it was read. A buffer taken for a read that failed is kept in
/// `lent` again.
fn read_capped(
    reader: impl io::Read,
    lent: &mut Spares,
    hint_bytes: usize,
    most_bytes: usize,
) -> Result<Vec<u8>, Unread> {
    let mut bytes = lent.take(hint_bytes);
    let limit = u64::try_from(most_bytes).unwrap_or(u64::MAX).saturating_add(1);
    let read = reader.take(limit).read_to_end(&mut bytes);
    match read {
        Ok(_) if bytes.len() <= most_bytes => Ok(bytes),
        Ok(_) => {
            lent.keep(bytes, usize::MAX);
            Err(Unread::Failed)
        }
        Err(error) => {
            lent.keep(bytes, usize::MAX);
            Err(unread(error.kind()))
        }
    }
}

/// Writes `bytes` as the whole of `file`: makes the directories it is in, writes `sibling` and syncs it, and renames it
/// over `file`. A sibling that was not renamed is removed.
fn write_whole(file: &Path, sibling: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = file.parent().ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    fs::create_dir_all(directory)?;
    let written = write_synced(sibling, bytes).and_then(|()| fs::rename(sibling, file));
    if written.is_err() {
        // The sibling may not have been made; either way, nothing of it is left.
        let _ = fs::remove_file(sibling);
    }
    written?;
    // The directory is synced too, so the rename outlasts a crash; a host that is not Unix keeps it with the file.
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;

    Ok(())
}

/// Writes `bytes` as a new file at `file`, and syncs it to the disk before it is renamed into place.
fn write_synced(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut made = File::options().write(true).create_new(true).open(file)?;
    made.write_all(bytes)?;

    made.sync_all()
}

/// Makes `staging`, a new and empty file, and the directories it is in.
fn open_staging(staging: &Path) -> io::Result<()> {
    let directory = staging.parent().ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    fs::create_dir_all(directory)?;
    File::options().write(true).create_new(true).open(staging)?;

    Ok(())
}

/// Appends `bytes` to `staging`, which a staged write's open made. It is not synced: its commit syncs it once.
fn append_staging(staging: &Path, bytes: &[u8]) -> io::Result<()> {
    File::options().append(true).open(staging)?.write_all(bytes)
}

/// Syncs `target`'s sibling and renames it over its file, and syncs the directory, as a write whole does. A sibling
/// that was not renamed is removed.
fn commit_staging(target: &StagedTarget) -> io::Result<()> {
    let StagedTarget { file, staging } = target;
    let committed = File::open(staging).and_then(|opened| opened.sync_all()).and_then(|()| fs::rename(staging, file));
    if committed.is_err() {
        // The sibling may be gone already; either way, nothing of it is left.
        let _ = fs::remove_file(staging);
    }
    committed?;
    // The directory is synced too, so the rename outlasts a crash; a host that is not Unix keeps it with the file.
    #[cfg(unix)]
    if let Some(directory) = file.parent() {
        File::open(directory)?.sync_all()?;
    }

    Ok(())
}

/// Removes `staging`: one already gone is removed already.
fn remove_staging(staging: &Path) -> io::Result<()> {
    match fs::remove_file(staging) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Appends `bytes` to `file`, making the directories it is in and the file itself when they are missing, and syncs
/// what it wrote to the disk. A new file's directory is synced too, so the file outlasts a crash.
fn append_synced(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = file.parent().ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    let is_new = !file.exists();
    let mut opened = File::options().create(true).append(true).open(file)?;
    opened.write_all(bytes)?;
    opened.sync_data()?;
    #[cfg(unix)]
    if is_new {
        File::open(directory)?.sync_all()?;
    }

    Ok(())
}

/// Removes `file`, and syncs the directory it was in, so the removal outlasts a crash. Nothing at `file`, or a
/// directory there, is missing, as a read of it is: a directory is never removed.
fn remove_synced(file: &Path) -> Result<(), Unremoved> {
    // Asked of the path itself, not what a link there points at, so a link is removed and never followed.
    let found = fs::symlink_metadata(file).map_err(|error| unremoved(error.kind()))?;
    if found.is_dir() {
        return Err(Unremoved::Missing);
    }
    fs::remove_file(file).map_err(|error| unremoved(error.kind()))?;
    // The directory is synced too, so the removal outlasts a crash; a host that is not Unix keeps it with the file.
    #[cfg(unix)]
    {
        let directory = file.parent().ok_or(Unremoved::Failed)?;
        File::open(directory).and_then(|opened| opened.sync_all()).map_err(|_| Unremoved::Failed)?;
    }

    Ok(())
}

/// The files directly in `directory` that `namespace`'s listing holds. Each is a file, or a link to one; a name no path
/// spells is not listed, as no path could read it.
fn list_whole(directory: &Path, namespace: Namespace) -> io::Result<Vec<FilePath>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(path) = FilePath::parse(name) else {
            continue;
        };
        if entry.path().is_file() {
            found.push(path);
        }
    }

    Ok(namespace.listing(found))
}

/// Every regular file beneath `prefix` of the namespace whose directory is `root`, or beneath `root` with none, however
/// deep, walked with a stack of the directories still to read rather than by recursion. Each name is taken by
/// [`FileEntry::path_of`], so a hidden one, as a write's or a staged write's sibling is, or one no path spells, is left
/// out, and a directory so named is not walked. A link is no regular file and is neither listed nor followed, so the
/// walk never leaves the namespace or goes round a loop; nor is any other entry that is not a file or a directory. A
/// file or a directory removed while it is walked is left out. A prefix naming nothing, or a file, is missing.
fn list_entries(root: &Path, prefix: Option<FilePath>) -> Result<Vec<FileEntry>, Unlisted> {
    let start = prefix.as_ref().map_or_else(|| root.to_path_buf(), |prefix| root.join(prefix.as_str()));
    // Asked of the path itself, so a link at the prefix is no directory, as a link beneath it is not walked.
    let found = fs::symlink_metadata(&start).map_err(|error| unlisted(error.kind()))?;
    if !found.is_dir() {
        return Err(Unlisted::Missing);
    }
    let mut entries = Vec::new();
    let mut directories = vec![(start, prefix)];
    while let Some((directory, at)) = directories.pop() {
        let read = match fs::read_dir(&directory) {
            Ok(read) => read,
            // Removed since it was found: nothing beneath it is there to list.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(Unlisted::Failed),
        };
        for entry in read {
            let entry = entry.map_err(|_| Unlisted::Failed)?;
            let Some(path) = entry.file_name().to_str().and_then(|name| FileEntry::path_of(at.as_ref(), name)) else {
                continue;
            };
            // Asked of the entry itself, not what a link there points at.
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(Unlisted::Failed),
            };
            if metadata.is_dir() {
                directories.push((entry.path(), Some(path)));
            } else if metadata.is_file() {
                let modified = metadata.modified().map_or(WallTime::ZERO, wall_time_of);
                entries.push(FileEntry { path, bytes: metadata.len(), modified });
            }
        }
    }

    Ok(FileEntry::in_order(entries))
}

/// Why a namespace was not listed, as the disk said.
fn unlisted(kind: ErrorKind) -> Unlisted {
    match kind {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Unlisted::Missing,
        _ => Unlisted::Failed,
    }
}

/// Why a file was not removed, as the disk said.
fn unremoved(kind: ErrorKind) -> Unremoved {
    match kind {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Unremoved::Missing,
        _ => Unremoved::Failed,
    }
}

/// Why a file was not read, as the disk said.
fn unread(kind: ErrorKind) -> Unread {
    match kind {
        ErrorKind::NotFound | ErrorKind::IsADirectory | ErrorKind::NotADirectory => Unread::Missing,
        _ => Unread::Failed,
    }
}
