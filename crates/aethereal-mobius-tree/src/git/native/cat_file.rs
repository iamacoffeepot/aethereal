//! Reading blobs through one `git cat-file --batch`.

use super::command::{Git, succeeded};
use super::error::GitError;
use crate::git::GitOid;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, ChildStdout, Stdio};
use std::str;
use std::vec::Vec;

/// The command, as errors name it.
const COMMAND: &str = "cat-file";

/// Reads the blob of each of `oids` through one `git cat-file --batch`, handing each to `each` with its bytes as it
/// arrives, in the order asked.
///
/// Each object is asked for, then read, before the next is asked for: `git cat-file --batch` prints each answer as
/// it is asked, so neither side waits on a full pipe. Each answer's header must name the object asked for as a blob,
/// and exactly as many bytes as it says must follow it.
pub fn read_blobs<E>(
    git: Git<'_>,
    oids: &[GitOid],
    each: impl FnMut(&GitOid, Vec<u8>) -> Result<(), GitError<E>>,
) -> Result<(), GitError<E>> {
    let spawn = |error| GitError::Spawn { command: COMMAND, error };
    let mut child = git
        .command(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn)?;
    let Some(stdin) = child.stdin.take() else {
        unreachable!("the input was asked to be piped");
    };
    let Some(stdout) = child.stdout.take() else {
        unreachable!("the output was asked to be piped");
    };

    if let Err(error) = stream(stdin, BufReader::new(stdout), oids, each) {
        // The batch is abandoned part way: stopped, and waited for, so it does not outlive the import.
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }

    let output = child.wait_with_output().map_err(spawn)?;
    succeeded(COMMAND, output).map(|_| ())
}

/// Asks for each object in turn on `stdin` and reads its answer from `stdout`, then closes `stdin`.
fn stream<E>(
    mut stdin: ChildStdin,
    mut stdout: BufReader<ChildStdout>,
    oids: &[GitOid],
    mut each: impl FnMut(&GitOid, Vec<u8>) -> Result<(), GitError<E>>,
) -> Result<(), GitError<E>> {
    let spawn = |error| GitError::Spawn { command: COMMAND, error };
    let malformed = |reason| GitError::Output { command: COMMAND, reason };
    let mut header = Vec::new();
    for oid in oids {
        writeln!(stdin, "{oid}").and_then(|()| stdin.flush()).map_err(spawn)?;

        header.clear();
        stdout.read_until(b'\n', &mut header).map_err(spawn)?;
        let size_bytes = blob_size(&header, oid).map_err(malformed)?;

        let mut bytes = Vec::new();
        (&mut stdout).take(size_bytes).read_to_end(&mut bytes).map_err(spawn)?;
        if bytes.len() as u64 != size_bytes {
            return Err(malformed("ended inside an object"));
        }

        let mut terminator = [0];
        stdout.read_exact(&mut terminator).map_err(spawn)?;
        if terminator != *b"\n" {
            return Err(malformed("printed an object longer than its header said"));
        }

        each(oid, bytes)?;
    }

    Ok(())
}

/// The size in bytes the header line `<oid> blob <size>\n` gives for the blob `oid`.
fn blob_size(header: &[u8], oid: &GitOid) -> Result<u64, &'static str> {
    let Some(line) = header.strip_suffix(b"\n") else {
        return Err("ended before an object's header");
    };
    let line = str::from_utf8(line).map_err(|_| "printed a header that is not UTF-8")?;
    let fields: Vec<&str> = line.split(' ').collect();
    let [named, object_type, size_bytes] = fields[..] else {
        return Err("printed no object for an object name, or a malformed header");
    };

    if named != oid.as_str() {
        return Err("answered for another object than the one asked for");
    }

    if object_type != "blob" {
        return Err("printed an object that is not a blob where a blob was listed");
    }

    size_bytes.parse().map_err(|_| "printed a header whose size is not a count of bytes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_must_name_the_blob_asked_for() {
        // Catches an answer for another object, a `missing` answer, or a tree taken as the blob listed, so the bytes
        // of the wrong object are imported as a file.
        let Ok(oid) = GitOid::parse(&"a".repeat(40)) else {
            panic!("forty hex digits are an object name");
        };
        let header = |text: &str| blob_size(text.as_bytes(), &oid);
        assert_eq!(header(&["a".repeat(40), " blob 12\n".into()].concat()), Ok(12));
        assert!(header(&["b".repeat(40), " blob 12\n".into()].concat()).is_err());
        assert!(header(&["a".repeat(40), " missing\n".into()].concat()).is_err());
        assert!(header(&["a".repeat(40), " tree 12\n".into()].concat()).is_err());
        assert!(header(&["a".repeat(40), " blob 12".into()].concat()).is_err());
        assert!(header(&["a".repeat(40), " blob -1\n".into()].concat()).is_err());
    }
}
