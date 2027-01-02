//! Replacing a file whole (ADR-0032): for what the host keeps on its disk, a crash or a power cut leaves the file as it
//! was or as it became, never a part of it.
#![allow(clippy::disallowed_methods, reason = "the native host's own files, each written by the service that keeps it")]

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::Path;

/// Makes `bytes` the whole of `file`, in a directory that is there: writes them to `part`, syncs it, renames it over
/// `file`, and syncs the directory.
///
/// `part` is beside `file`, so the rename stays on one file system, where it is atomic. It is the caller's alone, and
/// what a crash left there is replaced. Nothing is left there when a step fails.
///
/// # Errors
///
/// The step that failed. `file` is as it was, unless only the directory's sync failed.
pub fn replace(file: &Path, part: &Path, bytes: &[u8]) -> io::Result<()> {
    place(file, part, || write_synced(part, bytes))
}

/// Renames `part` over `file` once `finish` has written the last of it and synced it, and syncs the directory, as
/// [`replace`] does: for a file written in more than one piece.
///
/// # Errors
///
/// The step that failed, as [`replace`] answers it.
pub fn place(file: &Path, part: &Path, finish: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let placed = finish().and_then(|()| fs::rename(part, file));
    if placed.is_err() {
        // The part may not have been made; either way, nothing of it is left.
        let _ = fs::remove_file(part);
    }
    placed?;

    // A bare name is in the working directory, whose path is empty.
    let directory = file.parent().filter(|directory| !directory.as_os_str().is_empty());
    sync_directory(directory.unwrap_or_else(|| Path::new(".")))
}

/// Syncs `directory`, so a file made, renamed, or removed in it outlasts a crash.
///
/// # Errors
///
/// The directory did not open, or did not sync.
#[cfg(unix)]
pub fn sync_directory(directory: &Path) -> io::Result<()> {
    File::open(directory)?.sync_all()
}

/// Syncs `directory`: a host that is not Unix keeps a rename with the file.
///
/// # Errors
///
/// None on this host.
#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps, reason = "one signature for every host, as a Unix host's sync can fail")]
pub fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Writes `bytes` as a new file at `part`, in place of any a crash left there, and syncs it.
fn write_synced(part: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::remove_file(part) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut made = File::create_new(part)?;
    made.write_all(bytes)?;

    made.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    #[test]
    fn a_file_is_replaced_past_a_part_a_crash_left_and_nothing_is_left_of_one_that_fails() -> io::Result<()> {
        // Catches a part a crash left making every later write of the file fail, or read as the end of a shorter one;
        // and a write that fails leaving its part beside the file for good.
        let dir = Scratch::new("whole-file");
        let (file, part) = (dir.path("kept"), dir.path("kept.part"));
        fs::write(&file, "old")?;
        fs::write(&part, "cut short by a crash")?;

        replace(&file, &part, b"new")?;

        assert_eq!(fs::read_to_string(&file)?, "new");
        assert!(!part.exists());

        // A directory that holds a file is in the way of the rename, the last step before the file is replaced.
        let taken = dir.path("taken");
        fs::create_dir(&taken)?;
        fs::write(taken.join("held"), "")?;

        assert!(replace(&taken, &part, b"new").is_err());
        assert!(!part.exists(), "nothing is left of a write that failed");

        Ok(())
    }
}
