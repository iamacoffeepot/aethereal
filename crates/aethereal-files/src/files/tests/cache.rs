//! The cache beside the saves: a file of `Cache` and one of `Save` at one path are two files, each written, staged,
//! stated, removed, and listed apart, and neither's changes wait on the other's (ADR-0032).

use super::*;

/// The paths `mount`'s listing of entries holds.
fn listed(harness: &mut Harness<Bench>, mount: Mount) -> Result<Vec<String>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &ListEntries { mount, prefix: None })?;
    let Answered::Yes(EntriesListed::Listed { entries }) = harness.answer(asked)? else {
        panic!("the mount is listed");
    };

    Ok(entries.into_iter().map(|entry| entry.path.as_str().to_owned()).collect())
}

#[test]
fn a_cache_write_and_a_save_write_of_one_path_are_asked_at_once_each_of_its_own_mount() -> Result<(), Unheard> {
    // Catches the map of changes keyed by path alone, so a cache write waits behind a save of the same name, or is
    // answered to its asker; and a write asked of the other mount, so a cache entry overwrites a save.
    let mut harness = outside()?;
    let saved = save(&mut harness, "slot1", b"saved")?;
    let cached = write(&mut harness, Mount::cache(), "slot1", b"cached", Writes::Whole)?;

    let saving = harness.asked::<WriteFile>()?;
    let caching = harness.asked::<WriteFile>()?;
    assert_eq!((&saving.request.mount, &caching.request.mount), (&Mount::save(), &Mount::cache()));
    harness.reply(caching, &FileWritten::Failed)?;
    harness.reply(saving, &FileWritten::Written)?;

    assert_eq!(harness.answers((saved, cached))?, (WRITTEN, FAILED));

    Ok(())
}

#[test]
fn a_cache_file_is_stated_removed_and_listed_apart_from_the_saves() -> Result<(), Unheard> {
    // Catches a stat, a removal, or a listing of the cache that reaches the saves, so a cache eviction removes a save
    // of the same name, or a cache's listing counts the saves as entries to evict.
    let mut harness = over(&[("a/b/c/1f", b"a save"), ("index", b"saves")], ROOMY)?;
    let written = write(&mut harness, Mount::cache(), "a/b/c/1f", b"entry", Writes::Whole)?;
    assert_eq!(harness.answer(written)?, WRITTEN);

    assert_eq!(listed(&mut harness, Mount::cache())?, vec![String::from("a/b/c/1f")]);
    assert_eq!(stat(&mut harness, Mount::cache(), "index")?, Answered::Yes(FileStat::Missing));
    let Answered::Yes(FileStat::Found { bytes: 5, .. }) = stat(&mut harness, Mount::cache(), "a/b/c/1f")? else {
        panic!("the cache entry is stated at its own size");
    };
    let removed = remove(&mut harness, Mount::cache(), "a/b/c/1f")?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));

    assert_eq!(held(&mut harness, Mount::cache(), "a/b/c/1f")?, None);
    assert_eq!(held(&mut harness, Mount::save(), "a/b/c/1f")?.as_deref(), Some(&b"a save"[..]));
    assert_eq!(listed(&mut harness, Mount::save())?, vec![String::from("a/b/c/1f"), String::from("index")]);

    Ok(())
}

#[test]
fn a_staged_cache_write_opens_beside_a_save_write_of_one_path_in_the_cache() -> Result<(), Unheard> {
    // Catches a staged write of the cache held behind a save of the same name in flight, so a slow save stalls an
    // upload; and one opened in the saves.
    let mut harness = outside()?;
    let files = harness.root::<Files>();
    let saved = save(&mut harness, "slot1", b"saved")?;
    let saving = harness.asked::<WriteFile>()?;

    let asked = harness.ask(files, &OpenStaged { mount: Mount::cache(), path: checked("slot1") })?;
    let opening = harness.asked::<MountOpenStaged>()?;
    assert_eq!(opening.request.mount, Mount::cache());
    harness.reply(opening, &FileWritten::Written)?;

    assert!(matches!(harness.answer(asked)?, Answered::Yes(StagedOpened::Opened { .. })), "it opens beside the save");
    assert!(!harness.is_answered(&saved), "the save is in flight still");
    harness.reply(saving, &FileWritten::Written)?;
    assert_eq!(harness.answer(saved)?, WRITTEN);

    Ok(())
}
