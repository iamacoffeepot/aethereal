//! What the native host's workers do on the disk (ADR-0032, ADR-0039, ADR-0054): each call blocks until the disk is
//! done.

use crate::clock::wall_time_of;
use crate::whole_file;
use aethereal_actor::{Pool, WallTime};
use aethereal_data::FilePath;
use aethereal_files::{ByteRange, Code, FileEntry, FileStat, UsageStat};
use std::ffi::OsStr;
use std::fmt::Display;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::process;

/// Why the disk did not do what was asked of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Nothing is there to read, state, remove, or list: no file, or a directory where a file was asked for.
    Missing,
    /// The disk could not do it, or what is there is no regular file.
    Failed,
}

/// What an error the disk answered comes to.
impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound | ErrorKind::IsADirectory | ErrorKind::NotADirectory => Self::Missing,
            _ => Self::Failed,
        }
    }
}

/// The path of the temporary file, numbered `number` and ending `ending`, a write to `file` writes and syncs before
/// renaming over `file`. It is beside `file`, so the rename stays on one file system, where it is atomic.
pub fn sibling(file: &Path, number: impl Display, ending: &str) -> PathBuf {
    let name = file.file_name().map_or_else(Default::default, |name| name.to_string_lossy().into_owned());

    file.with_file_name(format!(".{name}.{}-{number}.{ending}", process::id()))
}

/// Reads the whole of `file`, when it is a regular file of at most `most_bytes`, into a buffer taken from `pool` for
/// its size. Non-regular files are refused before opening so a pipe never blocks a worker's turn, and the read is
/// capped at `most_bytes + 1` bytes so a file that grows past the budget as it is read fails without filling memory. A
/// buffer taken for a read that failed goes back to `pool`.
pub fn read_whole(file: &Path, pool: &mut Pool<'_>, most_bytes: usize) -> Result<Vec<u8>, Refused> {
    // Asked before the file is opened, so a pipe, which an open would wait on, is never opened.
    let found = fs::metadata(file)?;
    check_readable(&found, most_bytes)?;
    let opened = File::open(file)?;
    let metadata = opened.metadata()?;
    check_readable(&metadata, most_bytes)?;
    let mut buffer = pool.buffer(usize::try_from(metadata.len()).unwrap_or(0));
    read_capped(opened, &mut buffer, most_bytes)?;

    Ok(Vec::from(buffer))
}

/// What a ranged read of a file read: the bytes of its range the file holds, and how many the whole file holds.
pub struct Part {
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
}

/// Reads the bytes of `range` of `file`, when it is a regular file and `range` asks at most `most_bytes`, into a buffer
/// taken from `pool` for as many as the file holds of it, and learns how many the whole file holds. A range that begins
/// at or past the file's end reads none. Non-regular files are refused before opening, as [`read_whole`] refuses them,
/// and a file that shrinks as it is read is read as far as its end. A buffer taken for a read that failed goes back to
/// `pool`.
pub fn read_part(file: &Path, range: ByteRange, pool: &mut Pool<'_>, most_bytes: usize) -> Result<Part, Refused> {
    // Refused before the disk is asked anything, as the browser refuses it before it fetches.
    if range.is_over(most_bytes) {
        return Err(Refused::Failed);
    }
    // Asked before the file is opened, so a pipe, which an open would wait on, is never opened.
    let found = fs::metadata(file)?;
    check_regular(&found)?;
    let mut opened = File::open(file)?;
    let metadata = opened.metadata()?;
    check_regular(&metadata)?;

    let total_bytes = metadata.len();
    let within = range.within(total_bytes);
    // At most `most_bytes`, as the range asks no more.
    let length = within.end - within.start;
    opened.seek(SeekFrom::Start(within.start))?;
    let mut buffer = pool.buffer(usize::try_from(length).unwrap_or(0));
    opened.take(length).read_to_end(&mut buffer)?;

    Ok(Part { bytes: Vec::from(buffer), total_bytes })
}

/// How many bytes `file` holds, and when it last changed, when it is a regular file, by the rule a ranged read finds it
/// by: a directory is missing, and any other non-regular file fails. Its metadata alone is asked, so a pipe is never
/// opened, and a file of any size is stated. A link is followed, as a read follows it. A platform that keeps no time of
/// a change leaves it none.
pub fn stat_regular(file: &Path) -> Result<FileStat, Refused> {
    let found = fs::metadata(file)?;
    check_regular(&found)?;

    Ok(FileStat::Found { bytes: found.len(), modified: found.modified().ok().map(wall_time_of) })
}

/// Whether `metadata` is of a file that may be read: a directory is missing, and any other non-regular file fails.
fn check_regular(metadata: &fs::Metadata) -> Result<(), Refused> {
    if metadata.is_dir() {
        return Err(Refused::Missing);
    }
    if !metadata.is_file() {
        return Err(Refused::Failed);
    }

    Ok(())
}

/// Whether `metadata` is of a file that may be read whole: a directory is missing, any other non-regular file fails,
/// and a file larger than `most_bytes` fails before it is read.
fn check_readable(metadata: &fs::Metadata, most_bytes: usize) -> Result<(), Refused> {
    check_regular(metadata)?;
    let limit = u64::try_from(most_bytes).unwrap_or(u64::MAX);
    if metadata.len() > limit {
        return Err(Refused::Failed);
    }

    Ok(())
}

/// Reads at most `most_bytes` from `reader` into `buffer`, reading at most one byte past the budget to detect a file
/// that grew while it was read.
pub fn read_capped(reader: impl io::Read, buffer: &mut Vec<u8>, most_bytes: usize) -> Result<(), Refused> {
    let limit = u64::try_from(most_bytes).unwrap_or(u64::MAX).saturating_add(1);
    reader.take(limit).read_to_end(buffer)?;
    if buffer.len() > most_bytes {
        return Err(Refused::Failed);
    }

    Ok(())
}

/// Writes `bytes` as the whole of `file`, by way of `sibling`: makes the directories it is in, and replaces it whole.
pub fn write_whole(file: &Path, sibling: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = file.parent().ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    fs::create_dir_all(directory)?;

    whole_file::replace(file, sibling, bytes)
}

/// Makes `staging`, a new and empty file, and the directories it is in.
pub fn open_staging(staging: &Path) -> io::Result<()> {
    let directory = staging.parent().ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    fs::create_dir_all(directory)?;
    File::options().write(true).create_new(true).open(staging)?;

    Ok(())
}

/// Appends `bytes` to `staging`, which a staged write's open made. It is not synced: its commit syncs it once.
pub fn append_staging(staging: &Path, bytes: &[u8]) -> io::Result<()> {
    File::options().append(true).open(staging)?.write_all(bytes)
}

/// Syncs `staging` and renames it over `file`, and syncs the directory, as a write whole does. A sibling that was not
/// renamed is removed.
pub fn commit_staging(file: &Path, staging: &Path) -> io::Result<()> {
    whole_file::place(file, staging, || File::open(staging)?.sync_all())
}

/// Removes `staging`: one already gone is removed already.
pub fn remove_staging(staging: &Path) -> io::Result<()> {
    match fs::remove_file(staging) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Appends `bytes` to `file`, making the directories it is in and the file itself when they are missing, and syncs
/// what it wrote to the disk. A new file's directory is synced too, so the file outlasts a crash.
pub fn append_synced(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = file.parent().ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    fs::create_dir_all(directory)?;
    let is_new = !file.exists();
    let mut opened = File::options().create(true).append(true).open(file)?;
    opened.write_all(bytes)?;
    opened.sync_data()?;
    if is_new {
        whole_file::sync_directory(directory)?;
    }

    Ok(())
}

/// Removes `file`, and syncs the directory it was in, so the removal outlasts a crash. Nothing at `file`, or a
/// directory there, is missing, as a read of it is: a directory is never removed.
pub fn remove_synced(file: &Path) -> Result<(), Refused> {
    // Asked of the path itself, not what a link there points at, so a link is removed and never followed.
    let found = fs::symlink_metadata(file)?;
    if found.is_dir() {
        return Err(Refused::Missing);
    }
    fs::remove_file(file)?;
    // The directory is synced too, so the removal outlasts a crash.
    let directory = file.parent().ok_or(Refused::Failed)?;

    whole_file::sync_directory(directory).map_err(|_| Refused::Failed)
}

/// The modules directly in `directory`, that of `Code` ([`Code::modules`]). Each is a file, or a link to one; a name no
/// path spells is not listed, as no path could read it.
pub fn list_modules(directory: &Path) -> Result<Vec<FilePath>, Refused> {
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

    Ok(Code::modules(found))
}

/// Every regular file beneath `prefix` of the mount whose directory is `root`, or beneath `root` with none, however
/// deep, walked with a stack of the directories still to read rather than by recursion. Each name is taken by
/// [`FileEntry::path_of`], so a hidden one, as a write's or a staged write's sibling is, or one no path spells, is left
/// out, and a directory so named is not walked. A link is no regular file and is neither listed nor followed, so the
/// walk never leaves the mount or goes round a loop; nor is any other entry that is not a file or a directory. A
/// file or a directory removed while it is walked is left out. A prefix naming nothing, or a file, is missing.
pub fn list_entries(root: &Path, prefix: Option<FilePath>) -> Result<Vec<FileEntry>, Refused> {
    let start = prefix.as_ref().map_or_else(|| root.to_path_buf(), |prefix| root.join(prefix.as_str()));
    // Asked of the path itself, so a link at the prefix is no directory, as a link beneath it is not walked.
    let found = fs::symlink_metadata(&start)?;
    if !found.is_dir() {
        return Err(Refused::Missing);
    }
    let mut entries = Vec::new();
    let mut directories = vec![(start, prefix)];
    while let Some((directory, at)) = directories.pop() {
        let read = match fs::read_dir(&directory) {
            Ok(read) => read,
            // Removed since it was found: nothing beneath it is there to list.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(Refused::Failed),
        };
        for entry in read {
            let entry = entry.map_err(|_| Refused::Failed)?;
            let Some(path) = entry.file_name().to_str().and_then(|name| FileEntry::path_of(at.as_ref(), name)) else {
                continue;
            };
            // Asked of the entry itself, not what a link there points at.
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(Refused::Failed),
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

/// How many regular files and total bytes lie beneath `prefix` of the mount whose directory is `root`, or beneath
/// `root` with none, however deep, walked with an explicit directory stack rather than recursion. Unlike
/// [`list_entries`], every regular file is counted, including hidden names, raw cache files such as `.cwasm`, and names
/// no [`FilePath`] spells, while in-flight temporary siblings (`.saving` and `.staging`) created by [`sibling`] are
/// ignored. A symlink is neither counted nor followed, and a file or directory removed mid-walk is skipped. A prefix
/// naming nothing, a file, or a symlink is missing.
pub fn stat_usage(root: &Path, prefix: Option<FilePath>) -> Result<UsageStat, Refused> {
    let start = prefix.as_ref().map_or_else(|| root.to_path_buf(), |prefix| root.join(prefix.as_str()));
    // Asked of the path itself, so a link at the prefix is no directory, as a link beneath it is not walked.
    let found = fs::symlink_metadata(&start)?;
    if !found.is_dir() {
        return Err(Refused::Missing);
    }

    let mut files = 0_u64;
    let mut bytes = 0_u64;
    let mut directories = vec![start];
    while let Some(directory) = directories.pop() {
        let read = match fs::read_dir(&directory) {
            Ok(read) => read,
            // Removed since it was found: nothing beneath it is there to count.
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(Refused::Failed),
        };
        for entry in read {
            let entry = entry.map_err(|_| Refused::Failed)?;
            if is_in_flight_sibling(&entry.file_name()) {
                continue;
            }
            // Asked of the entry itself, not what a link there points at.
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(Refused::Failed),
            };
            if metadata.is_dir() {
                directories.push(entry.path());
            } else if metadata.is_file() {
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }

    Ok(UsageStat::Found { files, bytes })
}

/// Whether `name` is an in-flight temporary sibling written by [`sibling`] (a whole write's `.saving` or a staged
/// write's `.staging` file).
fn is_in_flight_sibling(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let is_dot = name.starts_with('.');
    let is_temp = name.ends_with(".saving") || name.ends_with(".staging");

    is_dot && is_temp
}
