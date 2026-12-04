//! What the native stockroom does to the disk, each blocking on its thread (ADR-0039, ADR-0040, ADR-0054).
#![allow(clippy::disallowed_methods, reason = "the native host's store owns its directory on disk (ADR-0039)")]

use aethereal_data::Digest;
use aethereal_store::{Copied, LaunchCopy, NamesFile, RecordFile, Shelf, Uncopied, Unkept, module_file};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{self, Path, PathBuf};

/// The directory beneath the store's that holds each entry's bytes and record.
const ENTRIES: &str = "entries";
/// The file beside it that holds every name.
const NAMES: &str = "names";
/// The directory beside it that holds the launch copies.
const RUNNING: &str = "running";
/// The directory beside it that holds each launch's `Code`, by the launch's number.
const CODE: &str = "code";
/// The directory beside it that holds each session's drop box, by the session's number (ADR-0057).
const DROPS: &str = "drops";
/// What a launch copy is marked, where the host marks files so: read and run by anyone, written by its owner.
#[cfg(unix)]
const EXECUTABLE: u32 = 0o755;
/// What follows an entry's hash in its record's name.
const RECORD: &str = ".entry";
/// What follows a file's name as it is written, until it is renamed into place.
const PART: &str = ".part";
/// How many bytes a copy reads at a time.
const CHUNK_BYTES: usize = 1 << 16;

/// What a file in `entries/` is, by its name.
enum Found {
    /// An entry's bytes.
    Bytes(Digest),
    /// An entry's record.
    Record(Digest),
    /// Neither: a copy or a write a crash cut short.
    Stray,
}

impl Found {
    /// What the file named `name` is.
    fn of(name: &str) -> Self {
        let record = name.strip_suffix(RECORD).and_then(Digest::from_hex);
        let bytes = Digest::from_hex(name);
        match (record, bytes) {
            (Some(hash), _) => Self::Record(hash),
            (None, Some(hash)) => Self::Bytes(hash),
            (None, None) => Self::Stray,
        }
    }
}

/// The file of the bytes of `hash`.
fn bytes_file(entries: &Path, hash: Digest) -> PathBuf {
    entries.join(hash.to_string())
}

/// The file of the record of `hash`.
fn record_file(entries: &Path, hash: Digest) -> PathBuf {
    entries.join(format!("{hash}{RECORD}"))
}

/// Copies the file at `path` into the store at `root`, as its copy numbered `number`, hashing as it copies: only a
/// regular file of at most `most_bytes`. It is written beside the entries and renamed to its hash once whole; when an
/// entry of its hash is there already, the copy is removed and the entry kept.
pub fn copy(root: &Path, path: &Path, most_bytes: u64, number: u64) -> Result<Copied, Uncopied> {
    // Asked before the file is opened, so a pipe, which an open would wait on, is never opened.
    let found = fs::metadata(path).map_err(|error| uncopied(error.kind()))?;
    check(&found, most_bytes)?;
    let source = File::open(path).map_err(|error| uncopied(error.kind()))?;

    copy_open(root, source, most_bytes, number)
}

/// Copies the file `file` in the drop box of the session numbered `session` into the store at `root`, as `copy`
/// does, opening it without following a link, and without waiting on a pipe: a link, a pipe, a directory, or a socket
/// there is not a file the store copies (ADR-0057). The box is the hub's, and only its session writes in it, so a name
/// in it reaches nothing outside it but through a link, which is never followed.
pub fn copy_dropped(root: &Path, session: u32, file: &str, most_bytes: u64, number: u64) -> Result<Copied, Uncopied> {
    let path = drop_box_of(root, session).join(file);
    let source = open_unfollowed(&path)?;

    copy_open(root, source, most_bytes, number)
}

/// Makes the drop box of the session numbered `session` in the store at `root`, when it is not there, and answers its
/// absolute path.
pub fn drop_box(root: &Path, session: u32) -> Result<String, Unkept> {
    let place = drop_box_of(root, session);
    fs::create_dir_all(&place).map_err(|_| Unkept)?;

    path::absolute(&place).map_err(|_| Unkept)?.into_os_string().into_string().map_err(|_| Unkept)
}

/// The drop box of the session numbered `session` in the store at `root`.
fn drop_box_of(root: &Path, session: u32) -> PathBuf {
    root.join(DROPS).join(session.to_string())
}

/// Opens the file at `path` to read, refusing a link at its last name and never waiting on a pipe.
#[cfg(unix)]
fn open_unfollowed(path: &Path) -> Result<File, Uncopied> {
    use std::os::unix::fs::OpenOptionsExt;

    let opened = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path);

    opened.map_err(|error| match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENXIO) => Uncopied::NotAFile,
        _ => uncopied(error.kind()),
    })
}

/// Opens nothing: a host that cannot refuse to follow a link takes no file from a drop box.
#[cfg(not(unix))]
fn open_unfollowed(_: &Path) -> Result<File, Uncopied> {
    Err(Uncopied::Failed)
}

/// Copies the opened `source` into the store at `root`, as its copy numbered `number`: only a regular file of at most
/// `most_bytes`.
fn copy_open(root: &Path, mut source: File, most_bytes: u64, number: u64) -> Result<Copied, Uncopied> {
    check(&source.metadata().map_err(|_| Uncopied::Failed)?, most_bytes)?;
    let entries = root.join(ENTRIES);
    fs::create_dir_all(&entries).map_err(|_| Uncopied::Failed)?;
    let part = entries.join(format!("{number}{PART}"));
    let streamed = stream(&mut source, &part, most_bytes).and_then(|(hash, bytes)| {
        let entry = bytes_file(&entries, hash);
        let is_kept = entry.exists();
        let placed = if is_kept {
            fs::remove_file(&part)
        } else {
            fs::rename(&part, &entry).and_then(|()| sync_dir(&entries))
        };
        placed.map(|()| Copied { hash, bytes }).map_err(|_| Uncopied::Failed)
    });
    if streamed.is_err() {
        // A copy that did not finish is let go; one the removal misses is a stray the recount removes.
        let _ = fs::remove_file(&part);
    }

    streamed
}

/// Whether `metadata` is of a file the store copies: a regular file of at most `most_bytes`.
fn check(metadata: &fs::Metadata, most_bytes: u64) -> Result<(), Uncopied> {
    if !metadata.is_file() {
        return Err(Uncopied::NotAFile);
    }
    if metadata.len() > most_bytes {
        return Err(Uncopied::TooLarge);
    }

    Ok(())
}

/// Why a file was not copied, as the disk said.
fn uncopied(kind: ErrorKind) -> Uncopied {
    match kind {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Uncopied::Missing,
        _ => Uncopied::Failed,
    }
}

/// Streams `source` into a new file at `part`, hashing as it goes, then syncs it: its hash and how many bytes it held.
/// A file that grows past `most_bytes` as it is read is too large.
fn stream(source: &mut File, part: &Path, most_bytes: u64) -> Result<(Digest, u64), Uncopied> {
    let mut copy = File::create(part).map_err(|_| Uncopied::Failed)?;
    let mut hasher = blake3::Hasher::new();
    let mut chunk = vec![0; CHUNK_BYTES];
    let mut bytes: u64 = 0;
    loop {
        let read = match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(Uncopied::Failed),
        };
        bytes += u64::try_from(read).map_err(|_| Uncopied::Failed)?;
        if bytes > most_bytes {
            return Err(Uncopied::TooLarge);
        }
        hasher.update(&chunk[..read]);
        copy.write_all(&chunk[..read]).map_err(|_| Uncopied::Failed)?;
    }
    copy.sync_all().map_err(|_| Uncopied::Failed)?;

    Ok((Digest::from_bytes(*hasher.finalize().as_bytes()), bytes))
}

/// Reads every record and the names file of the store at `root`, removing on the way an entry without its record, a
/// record without its entry, every stray, and every launch copy and launch's `Code`.
pub fn count(root: &Path) -> Result<Shelf, Unkept> {
    // Nothing the store began before runs from a launch copy or reads a `Code` now; one the removal misses is replaced
    // by the launch that takes its name, or removed at the next recount.
    let _ = fs::remove_dir_all(root.join(RUNNING));
    let _ = fs::remove_dir_all(root.join(CODE));
    let entries = root.join(ENTRIES);
    fs::create_dir_all(&entries).map_err(|_| Unkept)?;
    let mut bytes = BTreeSet::new();
    let mut records = BTreeSet::new();
    for file in fs::read_dir(&entries).map_err(|_| Unkept)? {
        let file = file.map_err(|_| Unkept)?;
        let name = file.file_name();
        match name.to_str().map_or(Found::Stray, Found::of) {
            Found::Bytes(hash) => {
                bytes.insert(hash);
            }
            Found::Record(hash) => {
                records.insert(hash);
            }
            // One the removal misses is tried again at the next recount.
            Found::Stray => {
                let _ = fs::remove_file(file.path());
            }
        }
    }
    for hash in bytes.difference(&records) {
        let _ = fs::remove_file(bytes_file(&entries, *hash));
    }
    for hash in records.difference(&bytes) {
        let _ = fs::remove_file(record_file(&entries, *hash));
    }
    let records = bytes
        .intersection(&records)
        .map(|hash| fs::read(record_file(&entries, *hash)).map(|bytes| RecordFile { hash: *hash, bytes }))
        .collect::<Result<Vec<RecordFile>, io::Error>>()
        .map_err(|_| Unkept)?;
    let names = match fs::read(root.join(NAMES)) {
        Ok(bytes) => NamesFile::Read(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => NamesFile::Absent,
        Err(_) => return Err(Unkept),
    };

    Ok(Shelf { records, names })
}

/// Writes each of `records` beside its entry, then `names` as the names file, of the store at `root`, each whole.
pub fn write(root: &Path, records: &[RecordFile], names: &[u8]) -> Result<(), Unkept> {
    let entries = root.join(ENTRIES);
    fs::create_dir_all(&entries).map_err(|_| Unkept)?;
    for RecordFile { hash, bytes } in records {
        write_whole(&record_file(&entries, *hash), bytes).map_err(|_| Unkept)?;
    }

    write_whole(&root.join(NAMES), names).map_err(|_| Unkept)
}

/// Writes `bytes` to a file beside `file`, syncs it, renames it over `file`, and syncs the directory, so a crash
/// leaves the old or the new.
fn write_whole(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = file.parent().ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
    let mut part = OsString::from(file);
    part.push(PART);
    let part = PathBuf::from(part);
    let placed = write_part(&part, bytes).and_then(|()| fs::rename(&part, file));
    if placed.is_err() {
        let _ = fs::remove_file(&part);
    }
    placed?;

    sync_dir(directory)
}

/// Writes `bytes` to `part` and syncs it to the disk.
fn write_part(part: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut written = File::create(part)?;
    written.write_all(bytes)?;

    written.sync_all()
}

/// Syncs `directory`, so a rename in it outlasts a crash.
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

/// Removes the bytes and the record of each of `hashes` from the store at `root`. One already gone is not missed;
/// any other that is not removed is told once all have been tried.
pub fn prune(root: &Path, hashes: &[Digest]) -> Result<(), Unkept> {
    let entries = root.join(ENTRIES);
    let mut kept = false;
    for hash in hashes {
        for file in [bytes_file(&entries, *hash), record_file(&entries, *hash)] {
            let removed = fs::remove_file(file);
            let is_left = removed.is_err_and(|error| error.kind() != ErrorKind::NotFound);
            kept |= is_left;
        }
    }
    if kept {
        return Err(Unkept);
    }

    Ok(())
}

/// Copies the entry `hash` of the store at `root` to the launch copy `copy` in `running/`, checking that its bytes
/// still hash to `hash`, marked executable, and answers its absolute path. It is written beside the launch copy and
/// renamed into place once whole, verified, and marked, so a file of that name a removal missed is replaced.
pub fn launch(root: &Path, hash: Digest, copy: &str) -> Result<String, Unkept> {
    let running = root.join(RUNNING);
    fs::create_dir_all(&running).map_err(|_| Unkept)?;
    let program = running.join(copy);
    let part = running.join(format!("{copy}{PART}"));
    let made = copy_checked(&bytes_file(&root.join(ENTRIES), hash), &part, hash)
        .and_then(|()| mark_executable(&part))
        .and_then(|()| fs::rename(&part, &program));
    if made.is_err() {
        // One the removal misses is removed with `running/` as the store next begins.
        let _ = fs::remove_file(&part);
        return Err(Unkept);
    }

    path::absolute(&program).map_err(|_| Unkept)?.into_os_string().into_string().map_err(|_| Unkept)
}

/// Copies `source` to `part`, hashing as it goes, and fails when the copied bytes do not hash to `expected`.
fn copy_checked(source: &Path, part: &Path, expected: Digest) -> io::Result<()> {
    let mut from = File::open(source)?;
    let mut to = File::create(part)?;
    let mut hasher = blake3::Hasher::new();
    let mut chunk = vec![0; CHUNK_BYTES];
    loop {
        let read = match from.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hasher.update(&chunk[..read]);
        to.write_all(&chunk[..read])?;
    }
    let actual = Digest::from_bytes(*hasher.finalize().as_bytes());
    if actual != expected {
        return Err(io::Error::new(ErrorKind::InvalidData, "stored entry bytes do not match its hash"));
    }

    Ok(())
}

/// Marks `file` executable.
#[cfg(unix)]
fn mark_executable(file: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(file, fs::Permissions::from_mode(EXECUTABLE))
}

/// Marks `file` executable: a host that marks no file so has nothing to do.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)] // One signature for every host, as a unix host's marking can fail.
fn mark_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

/// The `Code` of the launch numbered `launch` in the store at `root`.
fn code_of(root: &Path, launch: u64) -> PathBuf {
    root.join(CODE).join(launch.to_string())
}

/// Makes the `Code` of the launch numbered `launch` in the store at `root`, empty, removing what a removal missed
/// there, and answers its absolute path.
pub fn open_code(root: &Path, launch: u64) -> Result<String, Unkept> {
    let code = code_of(root, launch);
    let cleared = fs::remove_dir_all(&code);
    let is_left = cleared.is_err_and(|error| error.kind() != ErrorKind::NotFound);
    if is_left {
        return Err(Unkept);
    }
    fs::create_dir_all(&code).map_err(|_| Unkept)?;

    path::absolute(&code).map_err(|_| Unkept)?.into_os_string().into_string().map_err(|_| Unkept)
}

/// Copies each of `hashes`' entries in the store at `root` to `<hash>.wasm` in the `Code` of the launch numbered
/// `launch`, checking its bytes still hash to it. Each is written beside its target and renamed into place once whole;
/// one already there is left as it is, since a file named for its hash never changes. It stops at the first that is
/// not placed; those before it stay placed.
pub fn place(root: &Path, launch: u64, hashes: &[Digest]) -> Result<(), Unkept> {
    let code = code_of(root, launch);
    let entries = root.join(ENTRIES);
    for hash in hashes {
        let file = code.join(module_file(*hash));
        place_one(&bytes_file(&entries, *hash), &code, &file, *hash).map_err(|_| Unkept)?;
    }

    Ok(())
}

/// Copies `source`, checked against `hash`, to `file` inside `code`, through a file beside it renamed into place once
/// whole, and syncs `code`. If `file` is already there, it holds the verified bytes of `hash` and is left untouched.
fn place_one(source: &Path, code: &Path, file: &Path, hash: Digest) -> io::Result<()> {
    if file.try_exists()? {
        return Ok(());
    }
    let mut part = OsString::from(file);
    part.push(PART);
    let part = PathBuf::from(part);
    let placed = copy_checked(source, &part, hash).and_then(|()| fs::rename(&part, file));
    if placed.is_err() {
        // One the removal misses goes with the `Code` it is in.
        let _ = fs::remove_file(&part);
    }
    placed?;

    sync_dir(code)
}

/// Removes each of the launch copies `copies` from `running/`, and the `Code` of each launch `codes` numbers, with all
/// it holds, in the store at `root`. One already gone is not missed; any other that is not removed is told once all
/// have been tried.
pub fn unlaunch(root: &Path, copies: &[LaunchCopy], codes: &[u64]) -> Result<(), Unkept> {
    let running = root.join(RUNNING);
    let mut kept = false;
    for copy in copies {
        let removed = fs::remove_file(running.join(copy.as_str()));
        let is_left = removed.is_err_and(|error| error.kind() != ErrorKind::NotFound);
        kept |= is_left;
    }
    for launch in codes {
        let removed = fs::remove_dir_all(code_of(root, *launch));
        let is_left = removed.is_err_and(|error| error.kind() != ErrorKind::NotFound);
        kept |= is_left;
    }
    if kept {
        return Err(Unkept);
    }

    Ok(())
}
