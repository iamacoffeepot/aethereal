//! The file capability's root, over a [`MemoryMount`] or the test itself as the mount's actor: what it is asked reaches
//! the mount and is answered, and the changes of one file are asked of its mount in the order they were asked
//! (ADR-0032, ADR-0039).

mod cache;
mod entries;
mod memory;
mod mounts;
mod staged;
mod usage;

use super::*;
use crate::{FileEntry, MemoryFile, MemoryMount, MemoryMountConfig, MountCapabilities};
use aethereal_actor::WallTime;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Asked, Bench, Harness, Unheard};
use std::num::NonZeroUsize;

/// The wall time a test's engine reads until the test sets another, when each file held from the start was made.
const MADE: WallTime = WallTime::from_millis(1_700_000_000_000);

/// A budget for blobs roomy enough for every test that does not test one over it.
const ROOMY: usize = 1 << 20;

const WRITTEN: Answered<FileWritten> = Answered::Yes(FileWritten::Written);
const FAILED: Answered<FileWritten> = Answered::Yes(FileWritten::Failed);
const UNAVAILABLE: Answered<FileWritten> = Answered::Yes(FileWritten::Unavailable);

/// An engine with nothing on it, whose mail is read up to `read_limit` bytes, and whose budget for blobs is
/// `blob_bytes`.
fn bare(read_limit: usize, blob_bytes: usize) -> Result<Harness<Bench>, Unheard> {
    let mut harness = Harness::bare(Engine::new(NonZeroUsize::MIN, read_limit, 0, blob_bytes, 0).ready())?;
    harness.set_wall_time(MADE);
    // A root added between steps begins at the times of the step before.
    harness.settle();

    Ok(harness)
}

/// A harness running `Files` over a [`MemoryMount`] serving the four mounts every host has, which holds `files` from
/// the start, each a mount, a path in it, and its bytes, on an engine as [`bare`] makes one.
fn limited(read_limit: usize, blob_bytes: usize, files: Vec<(Mount, &str, &[u8])>) -> Result<Harness<Bench>, Unheard> {
    let mut harness = bare(read_limit, blob_bytes)?;
    let mut config = MemoryMountConfig::default();
    for (mount, path, bytes) in files {
        let bytes = harness.put(bytes.to_vec())?;
        config = config.holding(MemoryFile { mount, path: checked(path), bytes });
    }
    harness.add_root::<MemoryMount>(&(), config)?;
    let mount = harness.root::<MemoryMount>().protocol();
    harness.add_root::<Files>(&(), FilesConfig::new(RegisterMount::built_in(mount)))?;

    Ok(harness)
}

/// A harness running `Files` over a [`MemoryMount`] holding `saves`, each a path in `Save` and its bytes, whose
/// engine's budget for blobs is `blob_bytes`.
fn over(saves: &[(&str, &[u8])], blob_bytes: usize) -> Result<Harness<Bench>, Unheard> {
    let files = saves.iter().map(|(path, bytes)| (Mount::save(), *path, *bytes)).collect();

    limited(1 << 20, blob_bytes, files)
}

/// A harness running `Files` with the test itself as the actor of the four mounts every host has: it is asked what the
/// mounts are, and answers when it means to, as a host's threads finish when they may.
fn outside() -> Result<Harness<Bench>, Unheard> {
    let mut harness = bare(1 << 20, ROOMY)?;
    let mount = harness.protocol::<FileMount>();
    harness.add_root::<Files>(&(), FilesConfig::new(RegisterMount::built_in(mount)))?;

    Ok(harness)
}

/// The test's path `path`, which conforms.
fn checked(path: &str) -> FilePath {
    let Ok(path) = FilePath::parse(path) else {
        panic!("the test's path conforms");
    };

    path
}

/// Asks the root to write `bytes` to the file at `path` in `mount`, as `how` says.
fn write(
    harness: &mut Harness<Bench>,
    mount: Mount,
    path: &str,
    bytes: &[u8],
    how: Writes,
) -> Result<Asked<FileWritten>, Unheard> {
    let files = harness.root::<Files>();
    let bytes = harness.put(bytes.to_vec())?;

    harness.ask(files, &WriteFile { mount, path: checked(path), bytes, how })
}

/// Asks the root to write `bytes` as the whole of the save at `path`.
fn save(harness: &mut Harness<Bench>, path: &str, bytes: &[u8]) -> Result<Asked<FileWritten>, Unheard> {
    write(harness, Mount::save(), path, bytes, Writes::Whole)
}

/// Asks the root to remove the file at `path` in `mount`.
fn remove(harness: &mut Harness<Bench>, mount: Mount, path: &str) -> Result<Asked<FileRemoved>, Unheard> {
    let files = harness.root::<Files>();

    harness.ask(files, &RemoveFile { mount, path: checked(path) })
}

/// The bytes of the file at `path` in `mount`, read through the root: none when it is missing.
fn held(harness: &mut Harness<Bench>, mount: Mount, path: &str) -> Result<Option<Vec<u8>>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &ReadFile { mount, path: checked(path) })?;
    let found = match harness.answer(asked)? {
        Answered::Yes(FileRead::Read { bytes }) => harness.read(&bytes).map(<[u8]>::to_vec),
        Answered::Yes(FileRead::Missing) => None,
        _ => panic!("the file is read, or missing"),
    };

    Ok(found)
}

#[test]
fn a_removal_waits_on_the_write_asked_before_it_and_a_write_on_the_removal() -> Result<(), Unheard> {
    // Catches a removal asked of the mount while a write of its file runs, which a host's threads may finish first, so
    // the write lands after it and the file is there though the removal was answered removed; and a write asked while
    // that removal runs, which the removal then takes away.
    let mut harness = outside()?;
    let before = save(&mut harness, "slot1", b"before")?;
    let removed = remove(&mut harness, Mount::save(), "slot1")?;
    let after = save(&mut harness, "slot1", b"after")?;

    let writing = harness.asked::<WriteFile>()?;
    harness.settle();
    assert_eq!(harness.rest(), Vec::new(), "the removal waits on the write");
    harness.reply(writing, &FileWritten::Written)?;
    assert_eq!(harness.answer(before)?, WRITTEN);
    let removing = harness.asked::<RemoveFile>()?;
    harness.settle();
    assert_eq!(harness.rest(), Vec::new(), "the second write waits on the removal");
    harness.reply(removing, &FileRemoved::Missing)?;
    let writing = harness.asked::<WriteFile>()?;
    harness.reply(writing, &FileWritten::Failed)?;

    assert_eq!(harness.answers((removed, after))?, (Answered::Yes(FileRemoved::Missing), FAILED));

    Ok(())
}

/// The bytes of the test's file: 0, 1, 2, and on, each a byte, so a part read from the wrong place reads other bytes.
fn counting(count: u8) -> Vec<u8> {
    (0..count).collect()
}

/// A request for `bytes` of the save at `path` from `offset` on.
fn range(path: &str, offset: u64, bytes: u64) -> ReadRange {
    ReadRange { mount: Mount::save(), path: checked(path), offset, bytes }
}

/// Why a ranged read the test asked was not read, as `Files` answered it: a [`RangeRead`] holds a blob, so it has no
/// form to compare.
#[derive(Debug, PartialEq, Eq)]
enum NotRead {
    Missing,
    Unavailable,
    Failed,
}

/// What `harness`'s `Files` answered `read`: the bytes read and the file's total, or why it was not read.
fn part(harness: &mut Harness<Bench>, read: &ReadRange) -> Result<Result<(Vec<u8>, u64), NotRead>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, read)?;
    let answered = match harness.answer(asked)? {
        Answered::Yes(RangeRead::Read { bytes, total_bytes }) => {
            Ok((harness.read(&bytes).map(<[u8]>::to_vec).unwrap_or_default(), total_bytes))
        }
        Answered::Yes(RangeRead::Missing) => Err(NotRead::Missing),
        Answered::Yes(RangeRead::Unavailable) => Err(NotRead::Unavailable),
        Answered::Yes(RangeRead::Failed) => Err(NotRead::Failed),
        Answered::No(_) => panic!("`Files` answers every ranged read"),
    };

    Ok(answered)
}

#[test]
fn a_file_read_in_parts_one_after_another_is_the_whole_file() -> Result<(), Unheard> {
    // Catches a part read from the wrong offset or cut short of its range, so the parts put together are not the
    // file; a total that is the part's length rather than the file's, which leaves an asker no way to know it is done;
    // and a last part that runs past the file's end failed rather than cut back to it.
    let file = counting(100);
    let mut harness = over(&[("big.bin", &file)], ROOMY)?;

    let mut read = Vec::new();
    let mut totals = Vec::new();
    for offset in (0..100).step_by(32) {
        let Ok((bytes, total_bytes)) = part(&mut harness, &range("big.bin", offset, 32))? else {
            panic!("the part at {offset} is read");
        };
        read.extend(bytes);
        totals.push(total_bytes);
    }

    assert_eq!(read, file);
    assert_eq!(totals, vec![100; 4]);

    Ok(())
}

#[test]
fn a_range_at_or_past_the_end_reads_nothing_and_the_file_s_total() -> Result<(), Unheard> {
    // Catches a range beginning at the end, or past it, answered failed, or one whose end overflows as its offset is
    // added to its length, so it panics or wraps round to read from the file's start.
    let mut harness = over(&[("small.bin", &counting(10))], ROOMY)?;

    for offset in [10, 11, u64::MAX] {
        assert_eq!(part(&mut harness, &range("small.bin", offset, 8))?, Ok((Vec::new(), 10)), "at {offset}");
    }
    assert_eq!(part(&mut harness, &range("small.bin", 4, 0))?, Ok((Vec::new(), 10)));

    Ok(())
}

#[test]
fn a_range_of_a_missing_file_is_missing_and_one_over_the_budget_for_blobs_fails() -> Result<(), Unheard> {
    // Catches a ranged read of no file answered as anything but missing, and a part over the engine's budget for
    // blobs, which the mount cannot put, answered to no one, so its asker waits for good.
    let mut harness = over(&[], 32)?;
    for part in counting(100).chunks(25) {
        let appended = write(&mut harness, Mount::save(), "big.bin", part, Writes::Append)?;
        assert_eq!(harness.answer(appended)?, WRITTEN);
    }

    assert_eq!(part(&mut harness, &range("none.bin", 0, 8))?, Err(NotRead::Missing));
    assert_eq!(part(&mut harness, &range("big.bin", 0, 33))?, Err(NotRead::Failed));
    assert_eq!(part(&mut harness, &range("big.bin", 68, 32))?, Ok((counting(100)[68..].to_vec(), 100)));

    Ok(())
}

/// What `harness`'s `Files` answered a stat of the file at `path` in `mount`.
fn stat(harness: &mut Harness<Bench>, mount: Mount, path: &str) -> Result<Answered<FileStat>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &StatFile { mount, path: checked(path) })?;

    harness.answer(asked)
}

/// What a stat finds of a file of `bytes` last changed at `modified`.
const fn found(bytes: u64, modified: WallTime) -> Answered<FileStat> {
    Answered::Yes(FileStat::Found { bytes, modified: Some(modified) })
}

#[test]
fn a_file_over_the_budget_for_blobs_is_stated_whole_where_a_read_of_it_fails() -> Result<(), Unheard> {
    // Catches a stat done as a read, whose bytes the engine refuses to put past its budget for blobs, so a file too
    // large to read cannot be sized either; a size or a time dropped on the way from the mount to the asker; and a
    // file not there answered as anything but missing.
    let mut harness = over(&[], 32)?;
    let files = harness.root::<Files>();
    for _ in 0..4 {
        let appended = write(&mut harness, Mount::save(), "big.bin", &counting(25), Writes::Append)?;
        assert_eq!(harness.answer(appended)?, WRITTEN);
    }

    let read = harness.ask(files, &ReadFile { mount: Mount::save(), path: checked("big.bin") })?;
    let Answered::Yes(FileRead::Failed) = harness.answer(read)? else {
        panic!("a file over the budget for blobs is not read whole");
    };
    assert_eq!(stat(&mut harness, Mount::save(), "big.bin")?, found(100, MADE));
    assert_eq!(stat(&mut harness, Mount::save(), "none.bin")?, Answered::Yes(FileStat::Missing));

    Ok(())
}

#[test]
fn a_stat_finds_a_save_as_its_writes_and_its_removal_left_it() -> Result<(), Unheard> {
    // Catches a stat answered from what `Files` saw before rather than from the mount, so a file written or removed
    // since is stated as it was; and two stats in flight answered to each other's askers.
    let mut harness = over(&[], ROOMY)?;
    let files = harness.root::<Files>();
    let later = WallTime::from_millis(MADE.millis() + 1);

    assert_eq!(stat(&mut harness, Mount::save(), "slot1")?, Answered::Yes(FileStat::Missing));
    let (first, other) = (save(&mut harness, "slot1", b"first")?, save(&mut harness, "slot2", b"other save")?);
    assert_eq!(harness.answers((first, other))?, (WRITTEN, WRITTEN));

    let one = harness.ask(files, &StatFile { mount: Mount::save(), path: checked("slot1") })?;
    let two = harness.ask(files, &StatFile { mount: Mount::save(), path: checked("slot2") })?;
    assert_eq!(harness.answers((one, two))?, (found(5, MADE), found(10, MADE)));

    harness.set_wall_time(later);
    let shorter = save(&mut harness, "slot1", b"one")?;
    assert_eq!(harness.answer(shorter)?, WRITTEN);
    assert_eq!(stat(&mut harness, Mount::save(), "slot1")?, found(3, later));

    let removed = remove(&mut harness, Mount::save(), "slot1")?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    assert_eq!(stat(&mut harness, Mount::save(), "slot1")?, Answered::Yes(FileStat::Missing));

    Ok(())
}

#[test]
fn a_mount_nothing_is_registered_for_is_unavailable_to_every_request() -> Result<(), Unheard> {
    // Catches a request with no actor to ask answered failed or missing, which tells its asker the file is broken or
    // gone where the host only has nowhere to look, or answered to no one.
    let mut harness = bare(1 << 20, ROOMY)?;
    harness.add_root::<Files>(&(), FilesConfig::default())?;
    let files = harness.root::<Files>();

    let written = save(&mut harness, "slot1", b"nowhere")?;
    let removed = remove(&mut harness, Mount::save(), "slot1")?;
    let staged = harness.ask(files, &OpenStaged { mount: Mount::save(), path: checked("slot1") })?;
    let listed = harness.ask(files, &ListFiles { mount: Mount::code() })?;
    let entries = harness.ask(files, &ListEntries { mount: Mount::save(), prefix: None })?;
    let usage = harness.ask(files, &StatUsage { mount: Mount::save(), prefix: None })?;
    let read = harness.ask(files, &ReadFile { mount: Mount::assets(), path: checked("tile") })?;

    assert_eq!(stat(&mut harness, Mount::code(), "guest.wasm")?, Answered::Yes(FileStat::Unavailable));
    assert_eq!(harness.answer(written)?, UNAVAILABLE);
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Unavailable));
    assert_eq!(harness.answer(staged)?, Answered::Yes(StagedOpened::Unavailable));
    assert_eq!(harness.answer(listed)?, Answered::Yes(FilesListed::Unavailable));
    assert_eq!(harness.answer(entries)?, Answered::Yes(EntriesListed::Unavailable));
    assert_eq!(harness.answer(usage)?, Answered::Yes(UsageStat::Unavailable));
    assert!(matches!(harness.answer(read)?, Answered::Yes(FileRead::Unavailable)), "a read has nowhere to look");

    Ok(())
}
