//! Files the store keeps or reads that only their owner may read: a vault, a master key, an external secret
//! (ADR-0067, §4). The store reads them itself, as the host starts or on a job of the secrets root, and never through
//! `Files`, whose namespaces any actor may read.

use super::SecretsUnopened;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// Opens the file at `path` to read, refused when its group or others may read or write it.
///
/// # Errors
///
/// [`SecretsUnopened::Unread`] when it does not open, and [`SecretsUnopened::Exposed`] when it is not its owner's alone.
pub(super) fn open(path: &Path) -> Result<File, SecretsUnopened> {
    #[allow(clippy::disallowed_methods, reason = "the host reads its own secrets, never through `Files` (ADR-0067)")]
    let file = File::open(path).map_err(|why| SecretsUnopened::Unread { path: path.to_path_buf(), why })?;
    owned(&file, path)?;

    Ok(file)
}

/// The bytes of the file at `path`, at most `most_bytes`, read into a buffer wiped as it is dropped: refused when its
/// group or others may read or write it.
///
/// # Errors
///
/// As [`open`], and [`SecretsUnopened::Oversized`] when it holds more than `most_bytes`.
pub(super) fn read(path: &Path, most_bytes: u64) -> Result<Zeroizing<Vec<u8>>, SecretsUnopened> {
    let file = open(path)?;
    let unread = |why| SecretsUnopened::Unread { path: path.to_path_buf(), why };
    let bytes = file.metadata().map_err(unread)?.len();
    if bytes > most_bytes {
        return Err(SecretsUnopened::Oversized { path: path.to_path_buf() });
    }

    // Room for the whole file and a byte past it up front, so the buffer is never moved and leaves no copy behind; a
    // file that grew since its length was read past `most_bytes` is refused as one that was that long.
    let room = usize::try_from(bytes).map_err(|_| SecretsUnopened::Oversized { path: path.to_path_buf() })? + 1;
    let mut read = Zeroizing::new(Vec::with_capacity(room));
    file.take(most_bytes + 1).read_to_end(&mut read).map_err(unread)?;
    if read.len() as u64 > most_bytes {
        return Err(SecretsUnopened::Oversized { path: path.to_path_buf() });
    }

    Ok(read)
}

/// Opens the file at `path` to write, made if it is not there, readable and writable by its owner alone: the vault's
/// companion lock file.
///
/// # Errors
///
/// [`SecretsUnopened::Unread`] when it does not open.
pub(super) fn open_or_make(path: &Path) -> Result<File, SecretsUnopened> {
    #[allow(clippy::disallowed_methods, reason = "the host keeps its own vault, never through `Files` (ADR-0067)")]
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    owner_only(&mut options);

    options.open(path).map_err(|why| SecretsUnopened::Unread { path: path.to_path_buf(), why })
}

/// Makes a new file at `path` to write, readable and writable by its owner alone, refused when one is there.
///
/// # Errors
///
/// The error that refused it.
pub(super) fn make_new(path: &Path) -> io::Result<File> {
    #[allow(clippy::disallowed_methods, reason = "the host keeps its own vault, never through `Files` (ADR-0067)")]
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    owner_only(&mut options);

    options.open(path)
}

/// Makes what `options` opens readable and writable by its owner alone, `0600`, as it is made.
#[cfg(unix)]
fn owner_only(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;

    options.mode(0o600);
}

/// A host with no Unix modes keeps a file as its directory's permissions say.
#[cfg(not(unix))]
const fn owner_only(_: &mut OpenOptions) {}

/// Refuses `file`, opened from `path`, when its group or others may read or write it: its mode, as Unix keeps it.
#[cfg(unix)]
fn owned(file: &File, path: &Path) -> Result<(), SecretsUnopened> {
    use std::os::unix::fs::PermissionsExt;

    let mode =
        file.metadata().map_err(|why| SecretsUnopened::Unread { path: path.to_path_buf(), why })?.permissions().mode();
    if mode & 0o077 != 0 {
        return Err(SecretsUnopened::Exposed { path: path.to_path_buf(), mode: mode & 0o777 });
    }

    Ok(())
}

/// A host with no Unix modes keeps a file as its directory's permissions say, which the store does not read.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps, reason = "the Unix check, of the same signature, refuses")]
const fn owned(_: &File, _: &Path) -> Result<(), SecretsUnopened> {
    Ok(())
}

/// The path of the file beside `path` named as it is with `suffix` after: none when `path` names no file.
pub(super) fn beside(path: &Path, suffix: &str) -> Option<PathBuf> {
    let mut name = OsString::from(path.file_name()?);
    name.push(suffix);

    Some(path.with_file_name(name))
}

/// Syncs the directory holding `path`, so a rename into it outlives a crash: on Unix, where a directory opens to be
/// synced.
#[cfg(unix)]
#[allow(clippy::disallowed_methods, reason = "the host keeps its own vault, never through `Files` (ADR-0067)")]
pub(super) fn sync_directory(path: &Path) {
    if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
        let _ = File::open(directory).and_then(|directory| directory.sync_all());
    }
}

/// A host whose directories do not open to be synced makes a rename as durable as it makes it.
#[cfg(not(unix))]
pub(super) const fn sync_directory(_: &Path) {}
