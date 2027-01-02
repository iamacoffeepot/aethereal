//! Mounts: an actor registered for a kind of mount is asked what the mount allows of its files, a change of a file at a
//! time, until it is unregistered or ends (ADR-0032).

use super::*;
use crate::{CommitStaged, DiscardStaged, MountCommitStaged, MountInfo, MountWriteStaged, Save, WritePart};
use aethereal_data::{Budget, Json, KindName, Schema, SchemaNodes, Str, text};
use aethereal_substrate::harness::Requested;
use std::time::Duration;

/// A mount of the test's own: the files of one bucket.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.test.bucket")]
struct Bucket {
    bucket: Str,
}

/// The mount of the bucket named `bucket`.
fn bucket(bucket: &'static str) -> Mount {
    let Ok(mount) = Mount::of(&Bucket { bucket: Str::from_static(bucket) }) else {
        panic!("the test's bucket encodes");
    };

    mount
}

/// A mount that allows everything.
const OPEN: MountCapabilities = MountCapabilities { writable: true, listable: true, list_entries: true };

/// A harness running `Files` with no mount registered, and a [`MemoryMount`] that serves buckets.
fn mounted() -> Result<(Harness<Bench>, ActorRef<MemoryMount>), Unheard> {
    let mut harness = unmounted()?;
    harness.add_root::<MemoryMount>(&(), MemoryMountConfig::default().serving::<Bucket>(OPEN))?;
    let mount = harness.root::<MemoryMount>();

    Ok((harness, mount))
}

/// A harness running `Files` with no mount registered.
fn unmounted() -> Result<Harness<Bench>, Unheard> {
    let mut harness = bare(1 << 20, ROOMY)?;
    harness.add_root::<Files>(&(), FilesConfig::default())?;

    Ok(harness)
}

/// What asking the root to serve the mounts of the kind `T`, allowing `capabilities`, through `handler` came to.
fn register<T: Kind>(
    harness: &mut Harness<Bench>,
    capabilities: MountCapabilities,
    handler: ProtocolRef<FileMount>,
) -> Result<Answered<MountRegistered>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &RegisterMount::of::<T>(capabilities, handler))?;

    harness.answer(asked)
}

/// What asking the root to stop serving buckets through `handler` came to.
fn unregister(
    harness: &mut Harness<Bench>,
    handler: ProtocolRef<FileMount>,
) -> Result<Answered<MountUnregistered>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &UnregisterMount { kind: Bucket::KEY, handler })?;

    harness.answer(asked)
}

/// The kinds of mount the root lists.
fn listed(harness: &mut Harness<Bench>) -> Result<Vec<MountInfo>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &ListMounts)?;
    let Answered::Yes(MountsListed { mounts }) = harness.answer(asked)? else {
        panic!("the root lists its mounts");
    };

    Ok(mounts)
}

/// Opens a staged write of the file at `path` in `mount`.
fn opened(harness: &mut Harness<Bench>, mount: Mount, path: &str) -> Result<ActorRef<Staged>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &OpenStaged { mount, path: checked(path) })?;
    let Answered::Yes(StagedOpened::Opened { staged }) = harness.answer(asked)? else {
        panic!("the staged write opens");
    };

    Ok(staged)
}

/// Asks `staged` to write `bytes` as its next part.
fn part(harness: &mut Harness<Bench>, staged: ActorRef<Staged>, bytes: &[u8]) -> Result<Asked<FileWritten>, Unheard> {
    let bytes = harness.put(bytes.to_vec())?;

    harness.ask(staged, &WritePart { bytes })
}

#[test]
fn a_mount_in_the_config_is_served_from_the_first_turn_and_forgotten_once_its_actor_ends() -> Result<(), Unheard> {
    // Catches a config's mounts dropped, so a request in the first step is unavailable, a mount every host has left out
    // of what a host registers, and a mount from the config never watched, so what is asked of it once it ends is never
    // refused.
    let mut harness = bare(1 << 20, ROOMY)?;
    harness.add_root::<Stalling>(&(), StallingConfig)?;
    let mount = harness.root::<Stalling>();
    harness.add_root::<Files>(&(), FilesConfig::new(RegisterMount::built_in(mount.protocol())))?;
    let files = harness.root::<Files>();

    let every = [Mount::assets(), Mount::save(), Mount::code(), Mount::cache()];
    let missing = every.map(|mount| StatFile { mount, path: checked("none") });
    let asked = missing.iter().map(|stat| harness.ask(files, stat)).collect::<Result<Vec<_>, _>>()?;
    assert_eq!(harness.answers(asked)?, vec![Answered::Yes(FileStat::Missing); 4]);

    harness.tell(mount, &End::Close)?;
    harness.settle();
    assert_eq!(listed(&mut harness)?, Vec::new());

    Ok(())
}

#[test]
fn a_config_with_two_mounts_of_one_kind_is_refused() -> Result<(), Unheard> {
    // Catches a second mount of a kind that replaces the first, or is dropped, with nothing said to whoever wrote it.
    let mut harness = bare(1 << 20, ROOMY)?;
    harness.add_root::<MemoryMount>(&(), MemoryMountConfig::default())?;
    let handler = harness.root::<MemoryMount>().protocol();
    let twice = vec![RegisterMount::of::<Bucket>(OPEN, handler), RegisterMount::of::<Bucket>(OPEN, handler)];

    assert!(harness.add_root::<Files>(&(), FilesConfig::new(twice)).is_err());

    Ok(())
}

#[test]
fn a_kind_is_registered_once_listed_as_it_was_and_unregistered_by_its_own_handler() -> Result<(), Unheard> {
    // Catches a second registration that takes a kind from the actor serving it, a listing that loses what a caller
    // writes a target by, a kind given up on the word of an actor that does not serve it, and one served on after it
    // is unregistered.
    let (mut harness, mount) = mounted()?;
    let (own, other) = (mount.protocol(), harness.protocol::<FileMount>());
    let capabilities = MountCapabilities { writable: true, listable: false, list_entries: true };
    assert_eq!(unregister(&mut harness, own)?, Answered::Yes(MountUnregistered::NotRegistered));

    let first = register::<Bucket>(&mut harness, capabilities, own)?;
    let second = register::<Bucket>(&mut harness, OPEN, other)?;

    assert_eq!(first, Answered::Yes(MountRegistered::Registered));
    assert_eq!(second, Answered::Yes(MountRegistered::AlreadyRegistered));
    let info =
        MountInfo { kind: Bucket::KEY, name: Bucket::NAME, schema: SchemaNodes::of(&Bucket::SHAPE), capabilities };
    assert_eq!(listed(&mut harness)?, vec![info]);
    assert_eq!(unregister(&mut harness, other)?, Answered::Yes(MountUnregistered::NotOwner));
    assert_eq!(held(&mut harness, bucket("a"), "none")?, None);

    assert_eq!(unregister(&mut harness, own)?, Answered::Yes(MountUnregistered::Unregistered));
    assert_eq!(listed(&mut harness)?, Vec::new());
    let after = write(&mut harness, bucket("a"), "file", b"late", Writes::Whole)?;
    assert_eq!(harness.answer(after)?, UNAVAILABLE);

    Ok(())
}

#[test]
fn each_request_of_a_mount_reaches_its_actor_with_its_target_and_is_answered_what_it_came_to() -> Result<(), Unheard> {
    // Catches a target, a range, a prefix, or how a write lands dropped on the way to the mount's actor, an answer
    // that reaches another's asker or none, and two buckets served as one.
    let (mut harness, mount) = mounted()?;
    let files = harness.root::<Files>();
    register::<Bucket>(&mut harness, OPEN, mount.protocol())?;
    let (one, two) = (bucket("one"), bucket("two"));

    let whole = write(&mut harness, one.clone(), "logs/day", b"first", Writes::Whole)?;
    let appended = write(&mut harness, one.clone(), "logs/day", b"-second", Writes::Append)?;
    let beside = write(&mut harness, one.clone(), "index", b"index", Writes::Whole)?;
    let apart = write(&mut harness, two.clone(), "logs/day", b"other", Writes::Whole)?;
    assert_eq!(harness.answers(vec![whole, appended, beside, apart])?, vec![WRITTEN; 4]);

    assert_eq!(held(&mut harness, one.clone(), "logs/day")?.as_deref(), Some(&b"first-second"[..]));
    assert_eq!(held(&mut harness, two, "logs/day")?.as_deref(), Some(&b"other"[..]));
    let range = ReadRange { mount: one.clone(), path: checked("logs/day"), offset: 6, bytes: 3 };
    let ranged = harness.ask(files, &range)?;
    let Answered::Yes(RangeRead::Read { bytes, total_bytes: 12 }) = harness.answer(ranged)? else {
        panic!("the range is read, with the file's total");
    };
    assert_eq!(harness.read(&bytes), Some(&b"sec"[..]));
    let stated = harness.ask(files, &StatFile { mount: one.clone(), path: checked("logs/day") })?;
    assert_eq!(harness.answer(stated)?, found(12, MADE));

    let paths = harness.ask(files, &ListFiles { mount: one.clone() })?;
    let both = vec![checked("index"), checked("logs/day")];
    assert_eq!(harness.answer(paths)?, Answered::Yes(FilesListed::Listed { paths: both }));
    let beneath = ListEntries { mount: one.clone(), prefix: Some(checked("logs")) };
    let entries = harness.ask(files, &beneath)?;
    let day = FileEntry { path: checked("logs/day"), bytes: 12, modified: MADE };
    assert_eq!(harness.answer(entries)?, Answered::Yes(EntriesListed::Listed { entries: vec![day] }));
    let usage = harness.ask(files, &StatUsage { mount: one.clone(), prefix: Some(checked("logs")) })?;
    assert_eq!(harness.answer(usage)?, Answered::Yes(UsageStat::Found { files: 1, bytes: 12 }));

    let removed = harness.ask(files, &RemoveFile { mount: one.clone(), path: checked("logs/day") })?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    assert_eq!(held(&mut harness, one, "logs/day")?, None);

    Ok(())
}

#[test]
fn a_staged_write_of_a_mount_lands_whole_once_committed_and_not_at_all_when_discarded() -> Result<(), Unheard> {
    // Catches a step of a staged write dropped on the way to the mount that opened it, a part a
    // reader sees before the commit, a discard that lands, and a write held for good behind a staged write that ended.
    let (mut harness, mount) = mounted()?;
    register::<Bucket>(&mut harness, OPEN, mount.protocol())?;
    let place = bucket("a");

    let kept = opened(&mut harness, place.clone(), "file")?;
    let (first, second) = (part(&mut harness, kept, b"first-")?, part(&mut harness, kept, b"second")?);
    assert_eq!(harness.answers((first, second))?, (WRITTEN, WRITTEN));
    assert_eq!(held(&mut harness, place.clone(), "file")?, None);
    let commit = harness.ask(kept, &CommitStaged)?;
    assert_eq!(harness.answer(commit)?, WRITTEN);
    assert_eq!(held(&mut harness, place.clone(), "file")?.as_deref(), Some(&b"first-second"[..]));

    let dropped = opened(&mut harness, place.clone(), "file")?;
    let written = part(&mut harness, dropped, b"discarded")?;
    let behind = write(&mut harness, place.clone(), "file", b"-third", Writes::Append)?;
    harness.tell(dropped, &DiscardStaged)?;
    assert_eq!(harness.answers((written, behind))?, (WRITTEN, WRITTEN));
    assert_eq!(held(&mut harness, place, "file")?.as_deref(), Some(&b"first-second-third"[..]));

    Ok(())
}

#[test]
fn what_a_mount_does_not_allow_is_refused_and_its_actor_asked_nothing() -> Result<(), Unheard> {
    // Catches a request a mount does not allow handed to its actor, which need not check, and one flag read for
    // another: each listing is refused while the other is allowed.
    let mut harness = unmounted()?;
    let (files, outside) = (harness.root::<Files>(), harness.protocol::<FileMount>());
    let place = bucket("a");
    let paths_only = MountCapabilities { writable: false, listable: true, list_entries: false };
    register::<Bucket>(&mut harness, paths_only, outside)?;

    let written = write(&mut harness, place.clone(), "file", b"no", Writes::Whole)?;
    let removed = harness.ask(files, &RemoveFile { mount: place.clone(), path: checked("file") })?;
    let staged = harness.ask(files, &OpenStaged { mount: place.clone(), path: checked("file") })?;
    let entries = harness.ask(files, &ListEntries { mount: place.clone(), prefix: None })?;
    let usage = harness.ask(files, &StatUsage { mount: place.clone(), prefix: None })?;
    let refused = harness.answers((written, removed, staged, entries, usage))?;
    assert_eq!(refused.0, Answered::Yes(FileWritten::ReadOnly));
    assert_eq!(refused.1, Answered::Yes(FileRemoved::ReadOnly));
    assert_eq!(refused.2, Answered::Yes(StagedOpened::ReadOnly));
    assert_eq!(refused.3, Answered::Yes(EntriesListed::NotListed));
    assert_eq!(refused.4, Answered::Yes(UsageStat::NotListed));

    unregister(&mut harness, outside)?;
    let entries_only = MountCapabilities { writable: false, listable: false, list_entries: true };
    register::<Bucket>(&mut harness, entries_only, outside)?;
    let paths = harness.ask(files, &ListFiles { mount: place })?;
    assert_eq!(harness.answer(paths)?, Answered::Yes(FilesListed::NotListed));
    assert_eq!(harness.rest(), Vec::new(), "the mount's actor is asked nothing");

    Ok(())
}

/// The bucket and the bytes of the next write asked of the outside, serving buckets, and the request to answer.
fn next_write(harness: &mut Harness<Bench>) -> Result<(Str, Vec<u8>, Requested<WriteFile>), Unheard> {
    let asked = harness.asked::<WriteFile>()?;
    let Ok(target) = asked.request.mount.decode::<Bucket>(&mut Budget::new(1 << 10)) else {
        panic!("the write names a bucket");
    };
    let bytes = harness.read(&asked.request.bytes).map(<[u8]>::to_vec).unwrap_or_default();

    Ok((target.bucket, bytes, asked))
}

#[test]
fn writes_of_one_file_of_a_mount_are_asked_in_turn_and_another_bucket_s_waits_on_none() -> Result<(), Unheard> {
    // Catches changes keyed by the mount's kind and the path, so one bucket's write stalls another's; and a second
    // write of one file asked while the first runs, or out of the order asked.
    let mut harness = unmounted()?;
    let outside = harness.protocol::<FileMount>();
    register::<Bucket>(&mut harness, OPEN, outside)?;

    let first = write(&mut harness, bucket("a"), "file", b"first", Writes::Whole)?;
    let second = write(&mut harness, bucket("a"), "file", b"second", Writes::Whole)?;
    let third = write(&mut harness, bucket("a"), "file", b"third", Writes::Whole)?;
    let beside = write(&mut harness, bucket("b"), "file", b"beside", Writes::Whole)?;

    let (one, bytes, running) = next_write(&mut harness)?;
    assert_eq!((one, bytes), (text!("a"), b"first".to_vec()));
    let (two, bytes, apart) = next_write(&mut harness)?;
    assert_eq!((two, bytes), (text!("b"), b"beside".to_vec()));
    harness.settle();
    assert_eq!(harness.rest(), Vec::new(), "the second write waits on the first");

    harness.reply(running, &FileWritten::Written)?;
    let (_, bytes, running) = next_write(&mut harness)?;
    assert_eq!(bytes, b"second");
    harness.reply(running, &FileWritten::Failed)?;
    let (_, bytes, running) = next_write(&mut harness)?;
    assert_eq!(bytes, b"third");
    harness.reply(running, &FileWritten::Written)?;
    harness.reply(apart, &FileWritten::Written)?;
    assert_eq!(harness.answers(vec![first, second, third, beside])?, vec![WRITTEN, FAILED, WRITTEN, WRITTEN]);

    Ok(())
}

#[test]
fn unregistering_refuses_the_changes_waiting_and_leaves_the_one_running_to_its_actor() -> Result<(), Unheard> {
    // Catches a write that waits asked of an actor that gave the mount up, or left unanswered, and one that runs
    // answered before the actor doing it has said what it came to.
    let mut harness = unmounted()?;
    let outside = harness.protocol::<FileMount>();
    register::<Bucket>(&mut harness, OPEN, outside)?;
    let running = write(&mut harness, bucket("a"), "file", b"running", Writes::Whole)?;
    let waiting = write(&mut harness, bucket("a"), "file", b"waiting", Writes::Whole)?;
    let (_, _, asked) = next_write(&mut harness)?;

    unregister(&mut harness, outside)?;

    assert_eq!(harness.answer(waiting)?, UNAVAILABLE);
    assert!(!harness.is_answered(&running), "the write its actor runs is its actor's to answer");
    harness.reply(asked, &FileWritten::Written)?;
    assert_eq!(harness.answer(running)?, WRITTEN);
    assert_eq!(harness.rest(), Vec::new(), "the write refused is asked of no one");

    Ok(())
}

/// An actor that asks one write of `Files` and gives up on it after [`PATIENCE`].
#[derive(Bound)]
#[kind(name = "aether.files.test.hasty")]
struct Hasty;

/// How long a [`Hasty`] waits.
const PATIENCE: Duration = Duration::from_secs(1);

/// What a [`Hasty`] is made from: the write it asks, of whom.
#[derive(Bound)]
#[kind(name = "aether.files.test.hasty_config")]
struct HastyConfig {
    files: ActorRef<Files>,
    write: WriteFile,
}

#[actor]
impl Hasty {
    fn begin(config: HastyConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let due = turn.now() + PATIENCE;
        turn.to(config.files).within(due).ask_bare(&config.write)?;

        Ok(Self)
    }

    /// It gave up, so it is done.
    #[answer]
    fn written(&mut self, _: Answered<FileWritten>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

#[test]
fn a_write_whose_asker_gave_up_holds_its_file_until_the_mount_has_done_it() -> Result<(), Unheard> {
    // Catches a write asked of a mount by its asker's deadline: once that comes the root would take the write for
    // done and ask the next, which the mount could finish first, so the older bytes land over the newer.
    let mut harness = unmounted()?;
    let (files, outside) = (harness.root::<Files>(), harness.protocol::<FileMount>());
    register::<Bucket>(&mut harness, OPEN, outside)?;
    let bytes = harness.put(b"slow".to_vec())?;
    let slow = WriteFile { mount: bucket("a"), path: checked("file"), bytes, how: Writes::Whole };
    harness.add_root::<Hasty>(&(), HastyConfig { files, write: slow })?;
    let (_, _, running) = next_write(&mut harness)?;
    let after = write(&mut harness, bucket("a"), "file", b"after", Writes::Whole)?;

    harness.advance(PATIENCE * 2);
    harness.settle();
    assert_eq!(harness.rest(), Vec::new(), "the next write waits on the mount, not on the asker that gave up");

    harness.reply(running, &FileWritten::Written)?;
    let (_, bytes, next) = next_write(&mut harness)?;
    assert_eq!(bytes, b"after");
    harness.reply(next, &FileWritten::Written)?;
    assert_eq!(harness.answer(after)?, WRITTEN);

    Ok(())
}

/// How a [`Stalling`] is told to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.test.end")]
enum End {
    /// By closing.
    Close,
    /// By a turn that fails.
    Fail,
}

/// An actor that serves mounts and never finishes what it is asked: it opens each staged write and states every file
/// missing, and holds each read, write, and part until it ends.
#[derive(Bound)]
#[kind(name = "aether.files.test.stalling")]
struct Stalling {
    reads: Vec<Held<FileRead>>,
    writes: Vec<Held<FileWritten>>,
}

/// What a [`Stalling`] is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.test.stalling_config")]
struct StallingConfig;

#[actor]
impl Stalling {
    fn begin(_: StallingConfig) -> Result<Self, Fault> {
        Ok(Self { reads: Vec::new(), writes: Vec::new() })
    }

    #[tell]
    fn end_as(&mut self, end: End, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match end {
            End::Close => turn.close(),
            End::Fail => return Err(Fault::bare::<End>()),
        }

        Ok(())
    }

    #[request]
    fn read(&mut self, _: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        let (held, later) = turn.hold();
        self.reads.push(held);

        Ok(Reply::Later(later))
    }

    #[request]
    fn read_range(&mut self, _: ReadRange) -> Result<RangeRead, Fault> {
        Ok(RangeRead::Missing)
    }

    #[request]
    fn stat(&mut self, _: StatFile) -> Result<FileStat, Fault> {
        Ok(FileStat::Missing)
    }

    #[request]
    fn write(&mut self, _: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let (held, later) = turn.hold();
        self.writes.push(held);

        Ok(Reply::Later(later))
    }

    #[request]
    fn remove(&mut self, _: RemoveFile) -> Result<FileRemoved, Fault> {
        Ok(FileRemoved::Missing)
    }

    #[request]
    fn list(&mut self, _: ListFiles) -> Result<FilesListed, Fault> {
        Ok(FilesListed::Missing)
    }

    #[request]
    fn list_entries(&mut self, _: ListEntries) -> Result<EntriesListed, Fault> {
        Ok(EntriesListed::Missing)
    }

    #[request]
    fn stat_usage(&mut self, _: StatUsage) -> Result<UsageStat, Fault> {
        Ok(UsageStat::Missing)
    }

    #[request]
    fn open_staged(&mut self, _: MountOpenStaged) -> Result<FileWritten, Fault> {
        Ok(FileWritten::Written)
    }

    #[request]
    fn write_staged(&mut self, _: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let (held, later) = turn.hold();
        self.writes.push(held);

        Ok(Reply::Later(later))
    }

    #[request]
    fn commit_staged(&mut self, _: MountCommitStaged) -> Result<FileWritten, Fault> {
        Ok(FileWritten::Written)
    }

    #[request]
    fn discard_staged(&mut self, _: MountDiscardStaged) -> Result<FileWritten, Fault> {
        Ok(FileWritten::Written)
    }
}

/// Ends the actor of a mount as `end` says with a read, a write, a write waiting behind it, a staged write idle, and
/// one writing a part all in flight, and checks each is answered and ended.
fn ends_in_flight(end: End) -> Result<(), Unheard> {
    let mut harness = unmounted()?;
    harness.add_root::<Stalling>(&(), StallingConfig)?;
    let (files, mount) = (harness.root::<Files>(), harness.root::<Stalling>());
    register::<Bucket>(&mut harness, OPEN, mount.protocol())?;
    register::<crate::Save>(&mut harness, OPEN, mount.protocol())?;
    let idle = opened(&mut harness, bucket("a"), "idle")?;
    let busy = opened(&mut harness, bucket("a"), "busy")?;
    let read = harness.ask(files, &ReadFile { mount: bucket("a"), path: checked("file") })?;
    let running = write(&mut harness, bucket("a"), "file", b"running", Writes::Whole)?;
    let waiting = write(&mut harness, bucket("a"), "file", b"waiting", Writes::Whole)?;
    let behind = write(&mut harness, bucket("a"), "idle", b"behind", Writes::Whole)?;
    let written = part(&mut harness, busy, b"part")?;
    let commit = harness.ask(busy, &CommitStaged)?;
    harness.settle();

    harness.tell(mount, &end)?;
    harness.settle();

    let Answered::Yes(FileRead::Failed) = harness.answer(read)? else {
        panic!("a read its mount's actor never did fails, {end:?}");
    };
    assert_eq!(harness.answers((running, written, commit))?, (FAILED, FAILED, FAILED), "{end:?}");
    let refused = harness.answers(vec![waiting, behind])?;
    let is_refused = refused.iter().all(|answer| *answer == FAILED || *answer == UNAVAILABLE);
    assert!(is_refused, "a write waiting is not written, {end:?}: {refused:?}");
    for staged in [idle, busy] {
        assert!(matches!(harness.state(staged), Err(Unheard::NoState)), "the staged write has ended, {end:?}");
    }
    assert_eq!(listed(&mut harness)?, Vec::new(), "each kind the actor served is served no longer, {end:?}");
    assert!(harness.state(files)?.changing.is_empty(), "no file waits on a change that will not end, {end:?}");

    // The kind may be served again, and the files its last actor held are free.
    let outside = harness.protocol::<FileMount>();
    assert_eq!(register::<Bucket>(&mut harness, OPEN, outside)?, Answered::Yes(MountRegistered::Registered));
    let again = write(&mut harness, bucket("a"), "idle", b"again", Writes::Whole)?;
    let (_, _, asked) = next_write(&mut harness)?;
    harness.reply(asked, &FileWritten::Written)?;
    assert_eq!(harness.answer(again)?, WRITTEN);

    Ok(())
}

#[test]
fn a_mount_whose_actor_ends_answers_what_was_asked_of_it_and_is_served_no_longer() -> Result<(), Unheard> {
    // Catches an asker left waiting on an actor that is gone, a staged write left open with nothing to write it
    // through, its file held for good, and a kind that stays taken by an actor that has ended.
    ends_in_flight(End::Close)?;
    ends_in_flight(End::Fail)
}

/// What the root answers of the mount of the kind named `kind` whose target is `params`.
fn resolved(harness: &mut Harness<Bench>, kind: KindName, params: &str) -> Result<MountResolved, Unheard> {
    let files = harness.root::<Files>();
    let Ok(params) = Json::parse(params, &mut Budget::for_json(params)) else {
        panic!("the test's params are JSON: {params}");
    };
    let asked = harness.ask(files, &ResolveMount { kind, params })?;
    let Answered::Yes(resolved) = harness.answer(asked)? else {
        panic!("the root answers what a mount resolves to");
    };

    Ok(resolved)
}

#[test]
fn a_mount_named_by_its_kind_s_name_and_params_is_the_one_its_type_makes() -> Result<(), Unheard> {
    // Catches a target written otherwise than its type writes it, so the mount an agent names is another set of files
    // than the one an actor does, and one kind's capabilities answered for another's.
    let mut harness = over(&[], ROOMY)?;
    let mount = harness.root::<MemoryMount>();
    register::<Bucket>(&mut harness, OPEN, mount.protocol())?;

    for params in ["null", "{}"] {
        let assets = MountResolved::Resolved { mount: Mount::assets(), capabilities: MountCapabilities::READ_ONLY };
        assert_eq!(resolved(&mut harness, KindName::new("aether.files.assets"), params)?, assets);
        let save = MountResolved::Resolved { mount: Mount::save(), capabilities: MountCapabilities::WRITTEN };
        assert_eq!(resolved(&mut harness, KindName::new("aether.files.save"), params)?, save);
    }
    let one = MountResolved::Resolved { mount: bucket("one"), capabilities: OPEN };
    assert_eq!(resolved(&mut harness, Bucket::NAME, r#"{ "bucket": "one" }"#)?, one);

    Ok(())
}

#[test]
fn a_mount_that_does_not_resolve_says_what_would() -> Result<(), Unheard> {
    // Catches a target short of a field made into a mount no handler can read, a refusal that does not name the field
    // at fault, and an unknown kind refused without the ones there are.
    let (mut harness, mount) = mounted()?;
    register::<Bucket>(&mut harness, OPEN, mount.protocol())?;
    register::<Save>(&mut harness, OPEN, mount.protocol())?;

    for (params, names) in
        [("null", "bucket"), ("{}", "bucket"), (r#"{"bucket":7}"#, "bucket"), (r#"{"pail":"a"}"#, "bucket")]
    {
        let refused = resolved(&mut harness, Bucket::NAME, params)?;
        let is_named = matches!(&refused, MountResolved::InvalidParams(why) if why.contains(names));
        assert!(is_named, "{params:?}: {refused:?}");
    }
    let extra = resolved(&mut harness, Save::NAME, r#"{"slot":1}"#)?;
    assert!(matches!(&extra, MountResolved::InvalidParams(why) if why.contains("slot")), "{extra:?}");
    let kind = KindName::new("aether.files.nowhere");
    let available = vec![Save::NAME, Bucket::NAME];
    let unknown = MountResolved::UnknownMount { kind: kind.clone(), available };
    assert_eq!(resolved(&mut harness, kind, "{}")?, unknown);

    Ok(())
}
