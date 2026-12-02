//! Listings of the files written in a namespace, on the same desk: what the storage lists reaches its asker whole and
//! with the prefix it asked, a namespace not written is refused with no job run, and one too large for mail fails
//! (ADR-0032).

use super::*;
use crate::{EntriesListed, FileEntry, ListEntries};

/// A request to list the saves beneath `prefix`, or all of them with none.
fn saves(prefix: Option<&str>) -> ListEntries {
    ListEntries { namespace: Namespace::Save, prefix: prefix.map(checked) }
}

/// The entry of the file at `path` of `bytes` bytes, as a [`Memory`] lists it.
fn entry(path: &str, bytes: u64) -> FileEntry {
    FileEntry { path: checked(path), bytes, modified: MADE }
}

#[test]
fn entries_beneath_a_prefix_are_listed_whole_to_each_asker() -> Result<(), Unheard> {
    // Catches a prefix dropped on the way to the job, so every save is listed; a listing answered to no one or to the
    // other's asker; and a prefix that is missing answered as an empty listing, which an asker could not tell from a
    // directory that holds nothing.
    let memory = Memory::holding(&[
        ("cache/cd/beef", b"four"),
        ("cache/ab/dead", b"three"),
        ("cached", b"not beneath"),
        ("sessions/1/record", b"r"),
    ]);
    let mut harness = over(memory, 1 << 20)?;
    let files = harness.root::<Files>();

    let cache = harness.ask(files, &saves(Some("cache")))?;
    let all = harness.ask(files, &saves(None))?;
    let none = harness.ask(files, &saves(Some("nothing/here")))?;

    let (cache, all, none) = harness.answers((cache, all, none))?;
    let entries = vec![entry("cache/ab/dead", 5), entry("cache/cd/beef", 4)];
    assert_eq!(cache, Answered::Yes(EntriesListed::Listed { entries }));
    let Answered::Yes(EntriesListed::Listed { entries }) = all else {
        panic!("the whole namespace is listed, not {all:?}");
    };
    assert_eq!(entries.len(), 4);
    assert_eq!(none, Answered::Yes(EntriesListed::Missing));

    Ok(())
}

#[test]
fn entries_of_a_namespace_not_written_are_not_listed_in_the_turn_that_asks() -> Result<(), Unheard> {
    // Catches a listing of the program's assets or modules handed to the host, which a storage that does not check the
    // namespace would walk, and which takes `Files` a second turn to answer.
    let mut harness = over(Memory::holding(&[("tiles/grass.png", b"grass")]), 1 << 20)?;
    let files = harness.root::<Files>();
    Steps::engine(harness.host()).record_jobs();

    let assets = harness.ask(files, &ListEntries { namespace: Namespace::Assets, prefix: None })?;
    let code = harness.ask(files, &ListEntries { namespace: Namespace::Code, prefix: Some(checked("deps")) })?;

    let answers = harness.answers((assets, code))?;
    let not_listed = Answered::Yes(EntriesListed::NotListed);
    assert_eq!(answers, (not_listed.clone(), not_listed));
    let jobbed = Steps::engine(harness.host()).take_jobbed();
    assert!(jobbed.is_empty(), "no job runs for a namespace not written, but {jobbed:?} did");

    Ok(())
}

#[test]
fn a_listing_larger_than_the_read_limit_fails_and_files_answers_on() -> Result<(), Unheard> {
    // Catches a listing whose job's answer `Files` cannot read left unanswered, so its asker waits for good, or taken
    // as a fault that stops `Files`, so every later ask of it goes unanswered.
    let names: Vec<String> = (0..64).map(|number| format!("many/file-{number:03}")).collect();
    let held: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), &b"x"[..])).collect();
    let program = Desk::program()
        .with_engine(EngineSettings { read_limit: 512, ..Default::default() })
        .with_cycle::<()>()
        .root::<Files>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Memory::holding(&held).inline()));
    let files = harness.root::<Files>();

    let listed = harness.ask(files, &saves(Some("many")))?;
    assert_eq!(harness.answer(listed)?, Answered::Yes(EntriesListed::Failed));

    let read = harness.ask(files, &ReadFile { namespace: Namespace::Save, path: checked("many/file-000") })?;
    let Answered::Yes(FileRead::Read { bytes }) = harness.answer(read)? else {
        panic!("`Files` reads on after a listing that failed");
    };
    assert_eq!(harness.read(&bytes), Some(&b"x"[..]));

    Ok(())
}
