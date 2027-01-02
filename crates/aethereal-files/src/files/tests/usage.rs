//! Recursive usage queries on a mount: totals match the stored files beneath the prefix, including hidden names, in a
//! fixed-size answer that never outgrows mail, and mounts not written are refused with nothing asked of their actor
//! (ADR-0032).

use super::*;

/// A request to measure usage of the saves beneath `prefix`, or all of them with none.
fn saves(prefix: Option<&str>) -> StatUsage {
    StatUsage { mount: Mount::save(), prefix: prefix.map(checked) }
}

#[test]
fn usage_counts_all_files_beneath_a_prefix_including_hidden_and_rejects_missing() -> Result<(), Unheard> {
    // Catches a prefix dropped on the way to the mount, a sibling prefix matched by text prefix, hidden files skipped
    // as `ListEntries` skips them, a file-as-prefix counted as a directory, and an empty mount answered missing.
    let saves_held: [(&str, &[u8]); 5] = [
        ("cache/cd/beef", b"four"),
        ("cache/ab/.cwasm", b"compiled"),
        ("cached", b"not beneath"),
        ("sessions/1/record", b""),
        (".hidden", b"hi"),
    ];
    let mut harness = over(&saves_held, ROOMY)?;
    let files = harness.root::<Files>();

    let all = harness.ask(files, &saves(None))?;
    let cache = harness.ask(files, &saves(Some("cache")))?;
    let nested = harness.ask(files, &saves(Some("cache/ab")))?;
    let empty_file_dir = harness.ask(files, &saves(Some("sessions")))?;
    let file_prefix = harness.ask(files, &saves(Some("cached")))?;
    let missing = harness.ask(files, &saves(Some("nothing/here")))?;
    let empty_mount = harness.ask(files, &StatUsage { mount: Mount::cache(), prefix: None })?;

    let answers = harness.answers(vec![all, cache, nested, empty_file_dir, file_prefix, missing, empty_mount])?;
    let expected = vec![
        Answered::Yes(UsageStat::Found { files: 5, bytes: 25 }),
        Answered::Yes(UsageStat::Found { files: 2, bytes: 12 }),
        Answered::Yes(UsageStat::Found { files: 1, bytes: 8 }),
        Answered::Yes(UsageStat::Found { files: 1, bytes: 0 }),
        Answered::Yes(UsageStat::Missing),
        Answered::Yes(UsageStat::Missing),
        Answered::Yes(UsageStat::Found { files: 0, bytes: 0 }),
    ];
    assert_eq!(answers, expected);

    Ok(())
}

#[test]
fn usage_of_a_mount_not_written_is_not_listed_and_its_actor_is_asked_nothing() -> Result<(), Unheard> {
    // Catches a usage query of the program's assets or modules handed to the host's mount, which need not check it and
    // would walk them.
    let mut harness = outside()?;
    let files = harness.root::<Files>();

    let assets = harness.ask(files, &StatUsage { mount: Mount::assets(), prefix: None })?;
    let code = harness.ask(files, &StatUsage { mount: Mount::code(), prefix: Some(checked("deps")) })?;

    let answers = harness.answers((assets, code))?;
    let not_listed = Answered::Yes(UsageStat::NotListed);
    assert_eq!(answers, (not_listed.clone(), not_listed));
    assert_eq!(harness.rest(), Vec::new(), "a mount not written is asked nothing");

    Ok(())
}

#[test]
fn usage_succeeds_in_a_fixed_size_reply_when_list_entries_exceeds_read_limit() -> Result<(), Unheard> {
    // Catches a usage query that allocates or forwards a full entry listing across mail instead of returning fixed-size
    // totals, which would blow `read_limit` on large caches.
    let names: Vec<String> = (0..64).map(|number| format!("many/file-{number:03}")).collect();
    let held = names.iter().map(|name| (Mount::save(), name.as_str(), &b"abc"[..])).collect();
    let mut harness = limited(512, ROOMY, held)?;
    let files = harness.root::<Files>();

    let listed = harness.ask(files, &ListEntries { mount: Mount::save(), prefix: Some(checked("many")) })?;
    let usage = harness.ask(files, &saves(Some("many")))?;

    assert_eq!(harness.answer(listed)?, Answered::Yes(EntriesListed::Failed));
    assert_eq!(harness.answer(usage)?, Answered::Yes(UsageStat::Found { files: 64, bytes: 192 }));

    Ok(())
}
