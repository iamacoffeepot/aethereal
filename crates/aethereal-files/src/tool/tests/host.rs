//! The tool `write_file`, of a file on the host.

use super::*;
use crate::{
    FileWritten, MountCommitStaged, MountDiscardStaged, MountOpenStaged, MountWriteStaged, RangeRead, ReadRange,
};
use aethereal_actor::Actors;
use aethereal_data::Decode;
use aethereal_substrate::harness::Requested;
use std::path::PathBuf;
use std::{env, fs, process};

/// How many bytes the reader puts in a part, as the tool is to stream them.
const PART: usize = 512 * 1024;

/// A file on the real disk, outside the engine, removed when dropped.
struct HostSide(PathBuf);

impl HostSide {
    /// A file of `test`'s own that holds `bytes`.
    #[allow(clippy::disallowed_methods, reason = "a test's own file, outside the engine")]
    fn holding(test: &str, bytes: &[u8]) -> Self {
        let file = Self(env::temp_dir().join(format!("aethereal-files-{test}-{}", process::id())));
        assert!(fs::write(&file.0, bytes).is_ok(), "the host's file is written");

        file
    }

    /// The file as an agent names it.
    fn content(&self) -> WriteContent {
        WriteContent::HostPath(Str::from_owned(self.0.display().to_string()))
    }
}

impl Drop for HostSide {
    #[allow(clippy::disallowed_methods, reason = "a test's own file, outside the engine")]
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// `count` bytes, no part of which is as another at its place.
fn varied(count: usize) -> Vec<u8> {
    (0..count).map(|at| ((at ^ (at >> 8) ^ (at >> 16)) & 0xFF) as u8).collect()
}

const ALLOWED: WriteToolConfig = WriteToolConfig { allow_host_path: true };

/// A write of `content` as the save `f`.
fn save(content: WriteContent) -> WriteFileInput {
    WriteFileInput { mount: named::<Save>(None), path: checked("f"), content }
}

/// The harness of [`holding`], with the test itself as the actor of every mount.
fn outside() -> Result<(Harness<Bench>, ActorRef<WriteTool>), Unheard> {
    let mut harness = bare()?;
    let handler = harness.protocol::<FileMount>();
    serve(&mut harness, handler)?;
    harness.add_root::<WriteTool>(&(), ALLOWED)?;
    let tool = harness.root::<WriteTool>();

    Ok((harness, tool))
}

/// The next step of a staged write asked of the test, once every blocking turn it waits on has run.
fn step<K: Kind + Decode<Actors>>(harness: &mut Harness<Bench>) -> Result<Requested<K>, Unheard> {
    harness.settle_blocking();

    harness.asked::<K>()
}

/// The bytes of the file `f` in `mount`, read in ranges, as it is larger than the engine's budget for blobs.
fn held_in_ranges(harness: &mut Harness<Bench>, mount: &Mount) -> Result<Vec<u8>, Unheard> {
    let files = harness.root::<Files>();
    let mut held = Vec::new();
    loop {
        let offset = held.len() as u64;
        let range = ReadRange { mount: mount.clone(), path: checked("f"), offset, bytes: MOST_BYTES as u64 };
        let asked = harness.ask(files, &range)?;
        let Answered::Yes(RangeRead::Read { bytes, .. }) = harness.answer(asked)? else {
            panic!("the range at {offset} is read");
        };
        let part = harness.read(&bytes).unwrap_or_default();
        if part.is_empty() {
            return Ok(held);
        }
        held.extend_from_slice(part);
    }
}

#[test]
fn a_host_s_file_larger_than_the_engine_s_blobs_lands_byte_for_byte() -> Result<(), Unheard> {
    // Catches a file read whole into the engine, which its budget for blobs refuses, a part lost, doubled, or out of
    // its place, the last and shorter part dropped, and a count that is not the file's. An empty file has no part.
    let (mut harness, tool) = holding::<WriteTool>(ALLOWED, Vec::new())?;
    let mount = named::<BucketMount>(Some(r#"{"bucket":"a"}"#));

    for count in [3 * PART, 2 * PART + 7, 0] {
        let bytes = varied(count);
        let host = HostSide::holding("lands", &bytes);
        let input = WriteFileInput { mount: mount.clone(), path: checked("f"), content: host.content() };

        let asked = call(&mut harness, tool, &input, Caller::Owner)?;

        let written = outcome(&mut harness, asked)?;
        assert_eq!(written, Ok(FileWrittenOutput { bytes_written: count as u64 }));
        assert!(held_in_ranges(&mut harness, &bucket("a"))? == bytes, "the {count} bytes are the host's");
    }

    Ok(())
}

#[test]
fn a_scoped_caller_reads_no_file_of_the_host_though_the_tool_is_set_to() -> Result<(), Unheard> {
    // Catches a caller confined to a scope handed the host's files by a tool set up for its owner.
    let host = HostSide::holding("scoped", b"secret");
    let (mut harness, tool) = outside()?;
    let caller = scoped(&mut harness)?;

    let asked = call(&mut harness, tool, &save(host.content()), caller)?;

    let refused = outcome::<FileWrittenOutput>(&mut harness, asked)?;
    assert!(is_refused(&refused, "scoped caller"), "{refused:?}");
    harness.settle_blocking();
    assert_eq!(harness.rest(), Vec::new(), "nothing is asked of the mount");

    Ok(())
}

#[test]
fn a_host_s_path_that_holds_no_file_is_refused_with_nothing_opened() -> Result<(), Unheard> {
    // Catches a staged write opened before the host's file is, and left behind, and a directory or a path to nothing
    // that ends the reader, so its caller is told only that something went away.
    let (mut harness, tool) = outside()?;
    let directory = Str::from_owned(env::temp_dir().display().to_string());

    for path in [text!("/no/such/file/of/this/test"), directory] {
        let asked = call(&mut harness, tool, &save(WriteContent::HostPath(path)), Caller::Owner)?;

        let refused = outcome::<FileWrittenOutput>(&mut harness, asked)?;
        assert!(is_refused(&refused, "no file that can be read"), "{refused:?}");
    }
    harness.settle_blocking();
    assert_eq!(harness.rest(), Vec::new(), "nothing is asked of the mount");

    Ok(())
}

#[test]
fn a_host_s_path_too_long_to_carry_is_refused_and_the_next_write_runs() -> Result<(), Unheard> {
    // Catches a path kept, whatever its length, while the mount is resolved: past the engine's `read_limit` it is not
    // read back, which closes the tool, so every later call goes unanswered.
    let (mut harness, tool) = holding::<WriteTool>(ALLOWED, Vec::new())?;
    let long = Str::from_owned("/x".repeat(READ_LIMIT));

    let asked = call(&mut harness, tool, &save(WriteContent::HostPath(long)), Caller::Owner)?;

    let refused = outcome::<FileWrittenOutput>(&mut harness, asked)?;
    assert!(is_refused(&refused, "a host path is at most"), "{refused:?}");
    let host = HostSide::holding("after-long", b"short");
    let again = call(&mut harness, tool, &save(host.content()), Caller::Owner)?;
    assert_eq!(outcome(&mut harness, again)?, Ok(FileWrittenOutput { bytes_written: 5 }));

    Ok(())
}

#[test]
fn a_part_that_fails_discards_the_staged_write_and_the_next_write_runs() -> Result<(), Unheard> {
    // Catches a stream that goes on past a part the mount refused, commits what is short of one, or leaves the staged
    // write open, which holds back every later write of its file.
    let host = HostSide::holding("fails", &varied(2 * PART));
    let (mut harness, tool) = outside()?;
    let asked = call(&mut harness, tool, &save(host.content()), Caller::Owner)?;

    let opening = step::<MountOpenStaged>(&mut harness)?;
    harness.reply(opening, &FileWritten::Written)?;
    let first = step::<MountWriteStaged>(&mut harness)?;
    harness.reply(first, &FileWritten::Written)?;
    let second = step::<MountWriteStaged>(&mut harness)?;
    harness.reply(second, &FileWritten::Failed)?;
    let discarding = step::<MountDiscardStaged>(&mut harness)?;
    harness.reply(discarding, &FileWritten::Written)?;

    let refused = outcome::<FileWrittenOutput>(&mut harness, asked)?;
    assert!(is_refused(&refused, "could not be written"), "{refused:?}");
    let again = call(&mut harness, tool, &save(host.content()), Caller::Owner)?;
    let opening = step::<MountOpenStaged>(&mut harness)?;
    harness.reply(opening, &FileWritten::Failed)?;
    let refused = outcome::<FileWrittenOutput>(&mut harness, again)?;
    assert!(is_refused(&refused, "could not be written"), "{refused:?}");
    harness.settle_blocking();
    assert_eq!(harness.rest(), Vec::new(), "nothing more is asked of the mount");

    Ok(())
}

#[test]
fn a_commit_the_mount_refuses_is_no_file_written() -> Result<(), Unheard> {
    // Catches a write answered as done once its last part is, before the file lands.
    let host = HostSide::holding("commit", b"short");
    let (mut harness, tool) = outside()?;
    let asked = call(&mut harness, tool, &save(host.content()), Caller::Owner)?;

    let opening = step::<MountOpenStaged>(&mut harness)?;
    harness.reply(opening, &FileWritten::Written)?;
    let part = step::<MountWriteStaged>(&mut harness)?;
    harness.reply(part, &FileWritten::Written)?;
    let landing = step::<MountCommitStaged>(&mut harness)?;
    assert!(!harness.is_answered(&asked), "nothing is answered before the file lands");
    harness.reply(landing, &FileWritten::Failed)?;

    let refused = outcome::<FileWrittenOutput>(&mut harness, asked)?;
    assert!(is_refused(&refused, "could not be written"), "{refused:?}");

    Ok(())
}
