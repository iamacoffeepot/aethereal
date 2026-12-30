//! Listings of the files written in a mount: what the mount lists reaches its asker whole and with the prefix it asked,
//! a mount not written is refused with nothing asked of its actor, and a listing too large for mail fails (ADR-0032).

use super::*;

/// A request to list the saves beneath `prefix`, or all of them with none.
fn saves(prefix: Option<&str>) -> ListEntries {
    ListEntries { mount: Mount::save(), prefix: prefix.map(checked) }
}

/// The entry of the file at `path` of `bytes` bytes, as a [`MemoryMount`] lists one held from the start.
fn entry(path: &str, bytes: u64) -> FileEntry {
    FileEntry { path: checked(path), bytes, modified: MADE }
}

#[test]
fn entries_beneath_a_prefix_are_listed_whole_to_each_asker() -> Result<(), Unheard> {
    // Catches a prefix dropped on the way to the mount, so every save is listed; a listing answered to no one or to the
    // other's asker; and a prefix that is missing answered as an empty listing, which an asker could not tell from a
    // directory that holds nothing.
    let saves_held: [(&str, &[u8]); 4] = [
        ("cache/cd/beef", b"four"),
        ("cache/ab/dead", b"three"),
        ("cached", b"not beneath"),
        ("sessions/1/record", b"r"),
    ];
    let mut harness = over(&saves_held, ROOMY)?;
    let files = harness.root::<Files>();

    let cache = harness.ask(files, &saves(Some("cache")))?;
    let all = harness.ask(files, &saves(None))?;
    let none = harness.ask(files, &saves(Some("nothing/here")))?;

    let (cache, all, none) = harness.answers((cache, all, none))?;
    let entries = vec![entry("cache/ab/dead", 5), entry("cache/cd/beef", 4)];
    assert_eq!(cache, Answered::Yes(EntriesListed::Listed { entries }));
    let Answered::Yes(EntriesListed::Listed { entries }) = all else {
        panic!("the whole mount is listed, not {all:?}");
    };
    assert_eq!(entries.len(), 4);
    assert_eq!(none, Answered::Yes(EntriesListed::Missing));

    Ok(())
}

#[test]
fn entries_of_a_mount_not_written_are_not_listed_and_its_actor_is_asked_nothing() -> Result<(), Unheard> {
    // Catches a listing of the program's assets or modules handed to the host's mount, which need not check it and
    // would walk them.
    let mut harness = outside()?;
    let files = harness.root::<Files>();

    let assets = harness.ask(files, &ListEntries { mount: Mount::assets(), prefix: None })?;
    let code = harness.ask(files, &ListEntries { mount: Mount::code(), prefix: Some(checked("deps")) })?;

    let answers = harness.answers((assets, code))?;
    let not_listed = Answered::Yes(EntriesListed::NotListed);
    assert_eq!(answers, (not_listed.clone(), not_listed));
    assert_eq!(harness.rest(), Vec::new(), "a mount not written is asked nothing");

    Ok(())
}

#[test]
fn a_listing_larger_than_the_read_limit_fails_and_files_answers_on() -> Result<(), Unheard> {
    // Catches a listing whose answer from the mount is too large to read left unanswered, so its asker waits for good,
    // or taken as a fault that stops `Files`, so every later ask of it goes unanswered.
    let names: Vec<String> = (0..64).map(|number| format!("many/file-{number:03}")).collect();
    let held = names.iter().map(|name| (Mount::save(), name.as_str(), &b"x"[..])).collect();
    let mut harness = limited(512, ROOMY, held)?;
    let files = harness.root::<Files>();

    let listed = harness.ask(files, &saves(Some("many")))?;
    assert_eq!(harness.answer(listed)?, Answered::Yes(EntriesListed::Failed));

    let read = harness.ask(files, &ReadFile { mount: Mount::save(), path: checked("many/file-000") })?;
    let Answered::Yes(FileRead::Read { bytes }) = harness.answer(read)? else {
        panic!("`Files` reads on after a listing that failed");
    };
    assert_eq!(harness.read(&bytes), Some(&b"x"[..]));

    Ok(())
}
