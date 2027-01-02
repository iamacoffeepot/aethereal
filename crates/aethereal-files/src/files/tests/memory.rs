//! The mount kept in memory, asked directly, as an actor that holds it may: it refuses what [`Files`] would never ask
//! of it, and lists and stamps its files as a host's does (ADR-0032).

use super::*;
use crate::{MountCommitStaged, MountWriteStaged};

/// A harness of a [`MemoryMount`] serving the four mounts every host has, holding `files` from the start, each a mount,
/// a path in it, and its bytes, and the mount.
fn holding(files: Vec<(Mount, &str, &[u8])>) -> Result<(Harness<Bench>, ActorRef<MemoryMount>), Unheard> {
    let mut harness = limited(1 << 20, ROOMY, files)?;
    let mount = harness.root::<MemoryMount>();

    Ok((harness, mount))
}

#[test]
fn a_change_its_mount_does_not_allow_is_refused_and_leaves_the_file_it_held_from_the_start() -> Result<(), Unheard> {
    // Catches a mount that trusts whoever asks it, so an actor holding it writes, stages, or removes the program's
    // assets that `Files` keeps it from; and a file held from the start refused as if it were written.
    let (mut harness, mount) = holding(vec![(Mount::assets(), "tile", b"grass")])?;
    let bytes = harness.put(b"mud".to_vec())?;
    let path = || checked("tile");

    let write = WriteFile { mount: Mount::assets(), path: path(), bytes, how: Writes::Whole };
    let written = harness.ask(mount, &write)?;
    let removed = harness.ask(mount, &RemoveFile { mount: Mount::assets(), path: path() })?;
    let opened = harness.ask(mount, &MountOpenStaged { number: 1, mount: Mount::assets(), path: path() })?;
    let commit = harness.ask(mount, &MountCommitStaged { number: 1 })?;
    let entries = harness.ask(mount, &ListEntries { mount: Mount::assets(), prefix: None })?;
    let usage = harness.ask(mount, &StatUsage { mount: Mount::assets(), prefix: None })?;
    let paths = harness.ask(mount, &ListFiles { mount: Mount::save() })?;

    let read_only = Answered::Yes(FileWritten::ReadOnly);
    assert_eq!(harness.answers((written, opened, commit))?, (read_only.clone(), read_only, FAILED));
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::ReadOnly));
    assert_eq!(harness.answer(entries)?, Answered::Yes(EntriesListed::NotListed));
    assert_eq!(harness.answer(usage)?, Answered::Yes(UsageStat::NotListed));
    assert_eq!(harness.answer(paths)?, Answered::Yes(FilesListed::NotListed));
    assert_eq!(held(&mut harness, Mount::assets(), "tile")?.as_deref(), Some(&b"grass"[..]));

    Ok(())
}

#[test]
fn code_lists_the_modules_at_its_top_and_no_other_file() -> Result<(), Unheard> {
    // Catches every file kept in `Code` listed, so a library loads a manifest or a build's leftovers as modules, where
    // a disk's listing leaves them out.
    let files: Vec<(Mount, &str, &[u8])> =
        ["zed.wasm", "app.wasm", "notes.txt", "deps/inner.wasm"].map(|path| (Mount::code(), path, &b""[..])).into();
    let (mut harness, mount) = holding(files)?;

    let listed = harness.ask(mount, &ListFiles { mount: Mount::code() })?;

    let paths = vec![checked("app.wasm"), checked("zed.wasm")];
    assert_eq!(harness.answer(listed)?, Answered::Yes(FilesListed::Listed { paths }));

    Ok(())
}

#[test]
fn entries_leave_out_hidden_names_beneath_the_prefix_and_not_the_prefix_itself() -> Result<(), Unheard> {
    // Catches a listing that shows a file a host's walk leaves out, or one that leaves out every file beneath a hidden
    // directory asked for by name; and a prefix that is a file, or that only begins a name, listed as a directory.
    let files: Vec<(Mount, &str, &[u8])> =
        [".trash/old", ".trash/.lock", "slot", "slots/one"].map(|path| (Mount::save(), path, &b"x"[..])).into();
    let (mut harness, mount) = holding(files)?;
    let list = |prefix: Option<&str>| ListEntries { mount: Mount::save(), prefix: prefix.map(checked) };
    let entry = |path: &str| FileEntry { path: checked(path), bytes: 1, modified: MADE };

    let all = harness.ask(mount, &list(None))?;
    let trash = harness.ask(mount, &list(Some(".trash")))?;
    let file = harness.ask(mount, &list(Some("slot")))?;

    let (all, trash, file) = harness.answers((all, trash, file))?;
    assert_eq!(all, Answered::Yes(EntriesListed::Listed { entries: vec![entry("slot"), entry("slots/one")] }));
    assert_eq!(trash, Answered::Yes(EntriesListed::Listed { entries: vec![entry(".trash/old")] }));
    assert_eq!(file, Answered::Yes(EntriesListed::Missing));

    Ok(())
}

#[test]
fn a_file_is_stamped_when_its_change_lands_and_not_when_it_was_staged() -> Result<(), Unheard> {
    // Catches an append that leaves the file's old time, so a cache sees no change, and a staged write stamped when it
    // opened, which makes a file landed last look older than one written meanwhile.
    let (mut harness, mount) = holding(vec![(Mount::save(), "log", b"a")])?;
    let opened = harness.ask(mount, &MountOpenStaged { number: 7, mount: Mount::save(), path: checked("staged") })?;
    let bytes = harness.put(b"part".to_vec())?;
    let part = harness.ask(mount, &MountWriteStaged { number: 7, bytes })?;
    assert_eq!(harness.answers((opened, part))?, (WRITTEN, WRITTEN));
    let later = WallTime::from_millis(MADE.millis() + 5);
    harness.set_wall_time(later);

    let appended = write(&mut harness, Mount::save(), "log", b"b", Writes::Append)?;
    let committed = harness.ask(mount, &MountCommitStaged { number: 7 })?;
    assert_eq!(harness.answers((appended, committed))?, (WRITTEN, WRITTEN));

    assert_eq!(stat(&mut harness, Mount::save(), "log")?, found(2, later));
    assert_eq!(stat(&mut harness, Mount::save(), "staged")?, found(4, later));

    Ok(())
}
