//! The cache beside the saves, on the same desk: a file of `Cache` and one of `Save` at one path are two files, each
//! written, staged, stated, removed, and listed apart, and neither's changes wait on the other's (ADR-0032).

use super::*;
use crate::{CommitStaged, EntriesListed, ListEntries, OpenStaged, StagedOpened, WritePart};
use aethereal_data::Kind;
use aethereal_substrate::harness::Jobbed;

/// A request to write `bytes` as the whole of the file at `path` in `namespace`, its bytes put in `harness`.
fn whole(harness: &mut Harness<Desk>, namespace: Namespace, path: &str, bytes: &[u8]) -> Result<WriteFile, Unheard> {
    let bytes = harness.put(bytes.to_vec())?;

    Ok(WriteFile { namespace, path: checked(path), bytes, how: Writes::Whole })
}

/// The file at `path` in `namespace`, read through the root: none when it is missing.
fn held(harness: &mut Harness<Desk>, namespace: Namespace, path: &str) -> Result<Option<Vec<u8>>, Unheard> {
    let files = harness.root::<Files>();
    let read = harness.ask(files, &ReadFile { namespace, path: checked(path) })?;
    let found = match harness.answer(read)? {
        Answered::Yes(FileRead::Read { bytes }) => harness.read(&bytes).map(<[u8]>::to_vec),
        Answered::Yes(FileRead::Missing) => None,
        _ => panic!("the file is read, or missing"),
    };

    Ok(found)
}

/// The paths `namespace`'s listing of entries holds.
fn listed(harness: &mut Harness<Desk>, namespace: Namespace) -> Result<Vec<String>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &ListEntries { namespace, prefix: None })?;
    let Answered::Yes(EntriesListed::Listed { entries }) = harness.answer(asked)? else {
        panic!("the namespace is listed");
    };

    Ok(entries.into_iter().map(|entry| entry.path.as_str().to_owned()).collect())
}

/// How many jobs of kind `J` the engine of `harness` started since its jobs were last taken, recording them on.
fn started<J: Kind>(harness: &mut Harness<Desk>) -> usize {
    let jobbed = Steps::engine(harness.host()).take_jobbed();

    jobbed.iter().filter(|jobbed| matches!(jobbed, Jobbed::Started { kind, .. } if *kind == KindId::of::<J>())).count()
}

const WRITTEN: Answered<FileWritten> = Answered::Yes(FileWritten::Written);

#[test]
fn a_cache_write_and_a_save_write_of_one_path_run_at_once_and_land_apart() -> Result<(), Unheard> {
    // Catches the map of changes keyed by path alone, so a cache write waits behind a save of the same name, or is
    // answered to its asker; and a write that lands in the other namespace, so a cache entry overwrites a save.
    let runner = Arc::new(LastFirst::new(0));
    let mut harness = Harness::of(Desk::program().with_cycle::<()>().root::<Files>())?;
    Steps::engine(harness.host()).set_jobs(Arc::clone(&runner) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).record_jobs();
    let files = harness.root::<Files>();
    let (saved, cached) = (
        whole(&mut harness, Namespace::Save, "slot1", b"saved")?,
        whole(&mut harness, Namespace::Cache, "slot1", b"cached")?,
    );

    let saved = harness.ask(files, &saved)?;
    let cached = harness.ask(files, &cached)?;
    harness.settle();
    assert_eq!(started::<Save>(&mut harness), 2, "neither write waits on the other");
    runner.let_go_last();
    runner.let_go_last();

    assert_eq!(harness.answers((saved, cached))?, (WRITTEN, WRITTEN));
    assert_eq!(held(&mut harness, Namespace::Save, "slot1")?.as_deref(), Some(&b"saved"[..]));
    assert_eq!(held(&mut harness, Namespace::Cache, "slot1")?.as_deref(), Some(&b"cached"[..]));

    Ok(())
}

#[test]
fn a_cache_file_is_stated_removed_and_listed_apart_from_the_saves() -> Result<(), Unheard> {
    // Catches a stat, a removal, or a listing of the cache that reaches the saves, so a cache eviction removes a save
    // of the same name, or a cache's listing counts the saves as entries to evict.
    let mut harness = over(Memory::holding(&[("a/b/c/1f", b"a save"), ("index", b"saves")]), 1 << 20)?;
    let files = harness.root::<Files>();
    let entry = whole(&mut harness, Namespace::Cache, "a/b/c/1f", b"entry")?;
    let written = harness.ask(files, &entry)?;
    assert_eq!(harness.answer(written)?, WRITTEN);

    assert_eq!(listed(&mut harness, Namespace::Cache)?, vec![String::from("a/b/c/1f")]);
    assert_eq!(stat(&mut harness, Namespace::Cache, "index")?, Answered::Yes(FileStat::Missing));
    let Answered::Yes(FileStat::Found { bytes: 5, .. }) = stat(&mut harness, Namespace::Cache, "a/b/c/1f")? else {
        panic!("the cache entry is stated at its own size");
    };
    let removed = harness.ask(files, &RemoveFile { namespace: Namespace::Cache, path: checked("a/b/c/1f") })?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));

    assert_eq!(held(&mut harness, Namespace::Cache, "a/b/c/1f")?, None);
    assert_eq!(held(&mut harness, Namespace::Save, "a/b/c/1f")?.as_deref(), Some(&b"a save"[..]));
    assert_eq!(listed(&mut harness, Namespace::Save)?, vec![String::from("a/b/c/1f"), String::from("index")]);

    Ok(())
}

#[test]
fn a_staged_cache_write_opens_beside_a_save_write_of_one_path_and_commits_into_the_cache() -> Result<(), Unheard> {
    // Catches a staged write of the cache held behind a save of the same name in flight, so a slow save stalls an
    // upload; and a commit that lands in the saves.
    let runner = Arc::new(LastFirst::new(1 << 16));
    let mut harness = Harness::of(Desk::program().with_cycle::<()>().root::<Files>())?;
    Steps::engine(harness.host()).set_jobs(Arc::clone(&runner) as Arc<dyn Jobs>);
    let files = harness.root::<Files>();
    let save = whole(&mut harness, Namespace::Save, "slot1", b"saved")?;
    let saving = harness.ask(files, &save)?;
    harness.settle();

    let asked = harness.ask(files, &OpenStaged { namespace: Namespace::Cache, path: checked("slot1") })?;
    let Answered::Yes(StagedOpened::Opened { staged }) = harness.answer(asked)? else {
        panic!("the staged cache write opens while the save is in flight");
    };
    let bytes = harness.put(b"staged".to_vec())?;
    let part = harness.ask(staged, &WritePart { bytes })?;
    let commit = harness.ask(staged, &CommitStaged)?;
    assert_eq!(harness.answers((part, commit))?, (WRITTEN, WRITTEN));
    runner.let_go_last();

    assert_eq!(harness.answer(saving)?, WRITTEN);
    assert_eq!(held(&mut harness, Namespace::Cache, "slot1")?.as_deref(), Some(&b"staged"[..]));
    assert_eq!(held(&mut harness, Namespace::Save, "slot1")?.as_deref(), Some(&b"saved"[..]));

    Ok(())
}
