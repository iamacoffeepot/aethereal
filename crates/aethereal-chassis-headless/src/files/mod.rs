//! The native host's storage: a directory for each namespace, read, written, and listed on threads of its own
//! (ADR-0032, ADR-0039, ADR-0054).

#[cfg(test)]
mod tests;

use crate::Headless;
use aethereal_actor::{Service, Spares};
use aethereal_data::{FilePath, Plain};
use aethereal_files::{
    Files, FilesConfig, Listing, Namespace, Read, Reading, Storage, Unlisted, Unread, Unwritten, Writing,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use crossbeam_queue::SegQueue;
use std::fs::{self, File};
use std::future::{self, Future};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::mem;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::thread::{self, JoinHandle, Thread};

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
    /// How many threads read and write files.
    #[flag]
    pub readers: u32,
}

impl Default for FileRoots {
    fn default() -> Self {
        Self { assets: String::from("assets"), save: String::from("save"), code: String::from("code"), readers: 4 }
    }
}

/// The native host's storage (ADR-0032, ADR-0039, ADR-0054): each namespace a directory, each read, write, and listing
/// done on one of threads of its own, so none blocks the thread that polls it, and woken once it is done. A write goes to a
/// sibling of its file, synced, and renamed over the file, so a reader sees the file as it was or as it is written,
/// never half of it. An append is written after the file's end where it is, and synced before it is answered.
/// Dropping the last reference to it stops its threads once each has finished what it was doing.
pub struct Directories {
    /// The directory of the program's assets.
    assets: PathBuf,
    /// The directory of the program's saves.
    save: PathBuf,
    /// The directory of the program's guest modules.
    code: PathBuf,
    shared: Arc<Shared>,
    /// The threads that read and write, which the work asked wakes in turn.
    readers: Vec<Thread>,
    /// The number of the next read or write asked, which names the thread it wakes and a write's sibling.
    next: AtomicUsize,
    /// Every thread, to join once they are told to stop.
    threads: Vec<JoinHandle<()>>,
}

/// What the threads share: the reads, writes, and listings asked and not yet taken, the byte budget for a read, and
/// whether to stop. The queue is how each crosses from the thread that polls it to one that blocks on the disk, which
/// no turn's mail reaches.
struct Shared {
    asked: SegQueue<Asked>,
    most_bytes: usize,
    stopping: AtomicBool,
}

/// Where what a read or a write comes to goes, shared by the thread that does it and the job that polls it.
type Shelf<T> = Arc<Mutex<Delivery<T>>>;

/// One piece of work asked of the threads, and where what it comes to goes.
enum Asked {
    /// Read the whole of `file` into a buffer taken from `lent`.
    Read { file: PathBuf, lent: Spares, delivery: Shelf<Read> },
    /// Write `bytes` as the whole of `file`, by way of `sibling`.
    Write { file: PathBuf, sibling: PathBuf, bytes: Vec<u8>, delivery: Shelf<Result<(), Unwritten>> },
    /// Append `bytes` to `file`, making it when it is missing.
    Append { file: PathBuf, bytes: Vec<u8>, delivery: Shelf<Result<(), Unwritten>> },
    /// List the files directly in `directory` that `namespace`'s listing holds.
    List { directory: PathBuf, namespace: Namespace, delivery: Shelf<Result<Vec<FilePath>, Unlisted>> },
}

/// Where a read or a write stands, as the thread that does it and the job that polls it both see it. A lock, as the
/// two are on different threads and either may come first.
enum Delivery<T> {
    /// Asked, and not yet polled.
    Asked,
    /// Polled before it was done: woken once it is.
    Polled(Waker),
    /// Done, with what it came to.
    Done(T),
    /// Handed to the job that polled it.
    Handed,
}

/// What a read or a write comes to, with what one polled again once handed answers.
trait Outcome {
    /// What a delivery polled once it was handed answers: a failure, as it has nothing left to give.
    const HANDED: Self;
}

impl Outcome for Read {
    const HANDED: Self = Self { bytes: Err(Unread::Failed), lent: Spares::new() };
}

impl Outcome for Result<(), Unwritten> {
    const HANDED: Self = Err(Unwritten::Failed);
}

impl Outcome for Result<Vec<FilePath>, Unlisted> {
    const HANDED: Self = Err(Unlisted::Failed);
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
        let shared = Arc::new(Shared { asked: SegQueue::new(), most_bytes, stopping: AtomicBool::new(false) });
        let threads: Vec<JoinHandle<()>> = (0..count.get())
            .map(|number| {
                let shared = Arc::clone(&shared);
                #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
                let spawned =
                    thread::Builder::new().name(format!("aethereal-files-{number}")).spawn(move || work(&shared));
                let Ok(thread) = spawned else {
                    panic!("the host makes a thread to read files");
                };
                thread
            })
            .collect();
        let readers = threads.iter().map(|thread| thread.thread().clone()).collect();

        Self {
            assets: PathBuf::from(&roots.assets),
            save: PathBuf::from(&roots.save),
            code: PathBuf::from(&roots.code),
            shared,
            readers,
            next: AtomicUsize::new(0),
            threads,
        }
    }

    /// The directory `namespace` is read from.
    fn root(&self, namespace: Namespace) -> &PathBuf {
        match namespace {
            Namespace::Assets => &self.assets,
            Namespace::Save => &self.save,
            Namespace::Code => &self.code,
        }
    }

    /// Hands the work `asked` makes, given its number, to a thread, and answers with its delivery as the job polls it.
    fn ask<T>(&self, asked: impl FnOnce(usize, Shelf<T>) -> Asked) -> Delivered<T> {
        let delivery = Arc::new(Mutex::new(Delivery::Asked));
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        self.shared.asked.push(asked(number, Arc::clone(&delivery)));
        self.readers[number % self.readers.len()].unpark();

        Delivered { delivery }
    }
}

impl Storage for Directories {
    fn read<'a>(&'a self, namespace: Namespace, path: &'a FilePath, lent: Spares) -> Reading<'a> {
        let file = self.root(namespace).join(path.as_str());

        Box::pin(self.ask(|_, delivery| Asked::Read { file, lent, delivery }))
    }

    fn write<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        if !namespace.is_written() {
            return Box::pin(future::ready(Err(Unwritten::ReadOnly)));
        }
        let file = self.root(namespace).join(path.as_str());

        Box::pin(self.ask(|number, delivery| Asked::Write { sibling: sibling(&file, number), file, bytes, delivery }))
    }

    fn append<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        if !namespace.is_written() {
            return Box::pin(future::ready(Err(Unwritten::ReadOnly)));
        }
        let file = self.root(namespace).join(path.as_str());

        Box::pin(self.ask(|_, delivery| Asked::Append { file, bytes, delivery }))
    }

    fn list(&self, namespace: Namespace) -> Listing<'_> {
        if !namespace.is_listed() {
            return Box::pin(future::ready(Err(Unlisted::NotListed)));
        }
        let directory = self.root(namespace).clone();

        Box::pin(self.ask(|_, delivery| Asked::List { directory, namespace, delivery }))
    }
}

impl Drop for Directories {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::Release);
        for reader in &self.readers {
            reader.unpark();
        }
        for thread in self.threads.drain(..) {
            // A thread that panicked has nothing left to read.
            let _ = thread.join();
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

/// Takes reads, writes, and listings and does each until it is told to stop, parking whenever there is none to take.
fn work(shared: &Shared) {
    loop {
        while let Some(asked) = shared.asked.pop() {
            match asked {
                Asked::Read { file, mut lent, delivery } => {
                    let bytes = read_whole(&file, &mut lent, shared.most_bytes);
                    deliver(&delivery, Read { bytes, lent });
                }
                Asked::Write { file, sibling, bytes, delivery } => {
                    deliver(&delivery, write_whole(&file, &sibling, &bytes).map_err(|_| Unwritten::Failed));
                }
                Asked::Append { file, bytes, delivery } => {
                    deliver(&delivery, append_synced(&file, &bytes).map_err(|_| Unwritten::Failed));
                }
                Asked::List { directory, namespace, delivery } => {
                    deliver(&delivery, list_whole(&directory, namespace).map_err(|error| unlisted(error.kind())));
                }
            }
        }
        if shared.stopping.load(Ordering::Acquire) {
            return;
        }
        thread::park();
    }
}

/// Hands `done` to the job polling `delivery`, waking it when it polled first.
fn deliver<T>(delivery: &Mutex<Delivery<T>>, done: T) {
    let was = mem::replace(&mut *delivered(delivery), Delivery::Done(done));
    if let Delivery::Polled(waker) = was {
        waker.wake();
    }
}

/// The sibling of `file` a write numbered `number` goes to before it is renamed over `file`: in the same directory, so
/// the rename replaces the file in one step, and named for this process and the write, so two writes never share one.
fn sibling(file: &Path, number: usize) -> PathBuf {
    let name = file.file_name().map_or_else(Default::default, |name| name.to_string_lossy().into_owned());

    file.with_file_name(format!(".{name}.{}-{number}.saving", process::id()))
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

/// Whether `metadata` is of a file that may be read: a directory is missing, any other non-regular file fails, and a
/// file larger than `most_bytes` fails before it is read.
fn check_readable(metadata: &fs::Metadata, most_bytes: usize) -> Result<(), Unread> {
    if metadata.is_dir() {
        return Err(Unread::Missing);
    }
    if !metadata.is_file() {
        return Err(Unread::Failed);
    }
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

/// Why a namespace was not listed, as the disk said.
fn unlisted(kind: ErrorKind) -> Unlisted {
    match kind {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Unlisted::Missing,
        _ => Unlisted::Failed,
    }
}

/// Why a file was not read, as the disk said.
fn unread(kind: ErrorKind) -> Unread {
    match kind {
        ErrorKind::NotFound | ErrorKind::IsADirectory | ErrorKind::NotADirectory => Unread::Missing,
        _ => Unread::Failed,
    }
}

/// Where a read or a write stands, whatever a thread that panicked holding it left.
fn delivered<T>(delivery: &Mutex<Delivery<T>>) -> MutexGuard<'_, Delivery<T>> {
    delivery.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A read or a write, as the job that asked it polls it.
struct Delivered<T> {
    delivery: Shelf<T>,
}

impl<T: Outcome> Future for Delivered<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut delivery = delivered(&self.delivery);
        let was = mem::replace(&mut *delivery, Delivery::Handed);
        match was {
            Delivery::Done(done) => Poll::Ready(done),
            Delivery::Asked | Delivery::Polled(_) => {
                *delivery = Delivery::Polled(context.waker().clone());
                Poll::Pending
            }
            Delivery::Handed => Poll::Ready(T::HANDED),
        }
    }
}
