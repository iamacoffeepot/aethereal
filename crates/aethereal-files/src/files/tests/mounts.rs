//! Mounts, on the same desk: an actor registered for a kind of mount is asked what the mount allows of its files, a
//! change of a file at a time, a namespace's mount among them, until it is unregistered or ends (ADR-0032).

use super::*;
use crate::{
    CommitStaged, DiscardStaged, FileMount, Mount, MountCapabilities, MountCommitStaged, MountInfo, MountWriteStaged,
    WritePart,
};
use aethereal_actor::{Beginning, ProtocolRef};
use aethereal_data::{Budget, Kind, Schema, SchemaNodes, Str, text};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Asked, Bench, Jobbed, Requested};
use std::num::NonZeroUsize;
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

/// How a [`MemoryMount`] answers a read, a write, or a staged write's part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.test.pace")]
enum Pace {
    /// In the turn that asks it.
    AtOnce,
    /// Never: it holds each until it ends.
    Silent,
}

/// How a [`MemoryMount`] is told to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.test.end")]
enum End {
    /// By closing.
    Close,
    /// By a turn that fails.
    Fail,
}

/// Puts a file in a [`MemoryMount`] with no write asked of `Files`, as a program's assets are there from the start.
#[derive(Bound)]
#[kind(name = "aether.files.test.stock")]
struct Stock {
    mount: Mount,
    path: FilePath,
    bytes: Bytes,
}

/// An actor that serves mounts, keeping each one's files in memory apart from every other's.
#[derive(Bound)]
#[kind(name = "aether.files.test.memory_mount")]
struct MemoryMount {
    pace: Pace,
    files: BTreeMap<Changed, Vec<u8>>,
    staged: BTreeMap<u64, StagedFile>,
    reads: Vec<Held<FileRead>>,
    writes: Vec<Held<FileWritten>>,
}

/// A staged write a [`MemoryMount`] keeps: its file, and the parts written.
#[derive(Bound)]
struct StagedFile {
    file: Changed,
    bytes: Vec<u8>,
}

/// How long a file of `bytes` is.
fn length(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

#[actor]
impl MemoryMount {
    fn begin(pace: Pace) -> Result<Self, Fault> {
        Ok(Self { pace, files: BTreeMap::new(), staged: BTreeMap::new(), reads: Vec::new(), writes: Vec::new() })
    }

    #[tell]
    fn stock(&mut self, stock: Stock, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Stock { mount, path, bytes } = stock;
        self.files.insert(Changed { mount, path }, turn.read(&bytes).to_vec());

        Ok(())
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
    fn read(&mut self, read: MountRead, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        if self.pace == Pace::Silent {
            let (held, later) = turn.hold();
            self.reads.push(held);
            return Ok(Reply::Later(later));
        }
        let file = Changed { mount: read.mount, path: read.path };
        let Some(held) = self.files.get(&file) else {
            return Ok(Reply::Now(FileRead::Missing));
        };

        let read = turn.put(held.clone()).map_or(FileRead::Failed, |bytes| FileRead::Read { bytes });

        Ok(Reply::Now(read))
    }

    #[request]
    fn read_range(&mut self, read: MountReadRange, turn: &mut Turn<'_, Self>) -> Result<RangeRead, Fault> {
        let Some(held) = self.files.get(&Changed { mount: read.mount, path: read.path }) else {
            return Ok(RangeRead::Missing);
        };
        let part = read.range.part_of(held);
        let total_bytes = part.total_bytes;
        let read = turn.put(part.bytes).map_or(RangeRead::Failed, |bytes| RangeRead::Read { bytes, total_bytes });

        Ok(read)
    }

    #[request]
    fn stat(&mut self, stat: MountStat) -> Result<FileStat, Fault> {
        let found = self.files.get(&Changed { mount: stat.mount, path: stat.path });

        Ok(found.map_or(FileStat::Missing, |held| FileStat::Found { bytes: length(held), modified: Some(MADE) }))
    }

    #[request]
    fn write(&mut self, write: MountWrite, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if self.pace == Pace::Silent {
            let (held, later) = turn.hold();
            self.writes.push(held);
            return Ok(Reply::Later(later));
        }
        let held = self.files.entry(Changed { mount: write.mount, path: write.path }).or_default();
        if write.how == Writes::Whole {
            held.clear();
        }
        held.extend_from_slice(turn.read(&write.bytes));

        Ok(Reply::Now(FileWritten::Written))
    }

    #[request]
    fn remove(&mut self, remove: MountRemove) -> Result<FileRemoved, Fault> {
        let removed = self.files.remove(&Changed { mount: remove.mount, path: remove.path });

        Ok(removed.map_or(FileRemoved::Missing, |_| FileRemoved::Removed))
    }

    #[request]
    fn list(&mut self, list: MountList) -> Result<FilesListed, Fault> {
        let paths = self.files.keys().filter(|file| file.mount == list.mount).map(|file| file.path.clone()).collect();

        Ok(FilesListed::Listed { paths })
    }

    #[request]
    fn list_entries(&mut self, list: MountListEntries) -> Result<EntriesListed, Fault> {
        let beneath = list.prefix.map_or_else(String::new, |prefix| format!("{prefix}/"));
        let entries = self
            .files
            .iter()
            .filter(|(file, _)| file.mount == list.mount && file.path.as_str().starts_with(&beneath))
            .map(|(file, held)| FileEntry { path: file.path.clone(), bytes: length(held), modified: MADE })
            .collect();

        Ok(EntriesListed::Listed { entries })
    }

    #[request]
    fn open_staged(&mut self, open: MountOpenStaged) -> Result<FileWritten, Fault> {
        let file = Changed { mount: open.mount, path: open.path };
        self.staged.insert(open.number, StagedFile { file, bytes: Vec::new() });

        Ok(FileWritten::Written)
    }

    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if self.pace == Pace::Silent {
            let (held, later) = turn.hold();
            self.writes.push(held);
            return Ok(Reply::Later(later));
        }
        let Some(staged) = self.staged.get_mut(&part.number) else {
            return Ok(Reply::Now(FileWritten::Failed));
        };
        staged.bytes.extend_from_slice(turn.read(&part.bytes));

        Ok(Reply::Now(FileWritten::Written))
    }

    #[request]
    fn commit_staged(&mut self, commit: MountCommitStaged) -> Result<FileWritten, Fault> {
        let Some(StagedFile { file, bytes }) = self.staged.remove(&commit.number) else {
            return Ok(FileWritten::Failed);
        };
        self.files.insert(file, bytes);

        Ok(FileWritten::Written)
    }

    #[request]
    fn discard_staged(&mut self, discard: MountDiscardStaged) -> Result<FileWritten, Fault> {
        self.staged.remove(&discard.number);

        Ok(FileWritten::Written)
    }
}

/// A harness of the root over a storage holding nothing, and a [`MemoryMount`] that answers at `pace`.
fn mounted(pace: Pace) -> Result<(Harness<Desk>, ActorRef<MemoryMount>), Unheard> {
    let mut harness = over(Memory::new(0), 1 << 20)?;
    harness.add_root::<MemoryMount>(&(), pace)?;
    let mount = harness.root::<MemoryMount>();

    Ok((harness, mount))
}

/// What asking the root to serve the mounts of the kind `T`, allowing `capabilities`, through `handler` came to.
fn register<T: Kind>(
    harness: &mut Harness<Desk>,
    capabilities: MountCapabilities,
    handler: ProtocolRef<FileMount>,
) -> Result<Answered<MountRegistered>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &RegisterMount::of::<T>(capabilities, handler))?;

    harness.answer(asked)
}

/// What asking the root to stop serving buckets through `handler` came to.
fn unregister(
    harness: &mut Harness<Desk>,
    handler: ProtocolRef<FileMount>,
) -> Result<Answered<MountUnregistered>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &UnregisterMount { kind: Bucket::KEY, handler })?;

    harness.answer(asked)
}

/// The kinds of mount the root lists.
fn listed(harness: &mut Harness<Desk>) -> Result<Vec<MountInfo>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &ListMounts)?;
    let Answered::Yes(MountsListed { mounts }) = harness.answer(asked)? else {
        panic!("the root lists its mounts");
    };

    Ok(mounts)
}

/// Asks the root to write `bytes` to the file at `path` in `mount`, as `how` says.
fn write(
    harness: &mut Harness<Desk>,
    mount: Mount,
    path: &str,
    bytes: &[u8],
    how: Writes,
) -> Result<Asked<FileWritten>, Unheard> {
    let files = harness.root::<Files>();
    let bytes = harness.put(bytes.to_vec())?;

    harness.ask(files, &MountWrite { mount, path: checked(path), bytes, how })
}

/// The bytes of the file at `path` in `mount`, read through the root: none when it is missing.
fn held(harness: &mut Harness<Desk>, mount: Mount, path: &str) -> Result<Option<Vec<u8>>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &MountRead { mount, path: checked(path) })?;
    let found = match harness.answer(asked)? {
        Answered::Yes(FileRead::Read { bytes }) => harness.read(&bytes).map(<[u8]>::to_vec),
        Answered::Yes(FileRead::Missing) => None,
        _ => panic!("the file is read, or missing"),
    };

    Ok(found)
}

/// Opens a staged write of the file at `path` in `mount`.
fn opened(harness: &mut Harness<Desk>, mount: Mount, path: &str) -> Result<ActorRef<Staged>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &OpenStagedMount { mount, path: checked(path) })?;
    let Answered::Yes(StagedOpened::Opened { staged }) = harness.answer(asked)? else {
        panic!("the staged write opens");
    };

    Ok(staged)
}

/// Asks `staged` to write `bytes` as its next part.
fn part(harness: &mut Harness<Desk>, staged: ActorRef<Staged>, bytes: &[u8]) -> Result<Asked<FileWritten>, Unheard> {
    let bytes = harness.put(bytes.to_vec())?;

    harness.ask(staged, &WritePart { bytes })
}

const WRITTEN: Answered<FileWritten> = Answered::Yes(FileWritten::Written);
const FAILED: Answered<FileWritten> = Answered::Yes(FileWritten::Failed);
const UNAVAILABLE: Answered<FileWritten> = Answered::Yes(FileWritten::Unavailable);

/// An engine with nothing on it, to begin the root on from a config of the test's own.
fn bare() -> Result<Harness<Bench>, Unheard> {
    Harness::bare(Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 20, 0).ready())
}

#[test]
fn a_mount_in_the_config_is_served_from_the_first_turn_and_forgotten_once_its_actor_ends() -> Result<(), Unheard> {
    // Catches a config's mounts dropped, so a request in the first step is unavailable, a namespace left out of what a
    // host mounts, and a mount from the config never watched, so what is asked of it once it ends is never refused.
    let mut harness = bare()?;
    harness.add_root::<MemoryMount>(&(), Pace::AtOnce)?;
    let mount = harness.root::<MemoryMount>();
    harness.add_root::<Files>(&(), FilesConfig::mounting(RegisterMount::namespaces(mount.protocol())))?;
    let files = harness.root::<Files>();

    let namespaces = [Namespace::Assets, Namespace::Save, Namespace::Code, Namespace::Cache];
    let missing = namespaces.map(|namespace| ReadFile { namespace, path: checked("none") });
    let asked = missing.iter().map(|read| harness.ask(files, read)).collect::<Result<Vec<_>, _>>()?;
    for (answered, read) in harness.answers(asked)?.into_iter().zip(&missing) {
        assert!(matches!(answered, Answered::Yes(FileRead::Missing)), "{:?} is served", read.namespace);
    }

    harness.tell(mount, &End::Close)?;
    harness.settle();
    let asked = harness.ask(files, &ListMounts)?;
    assert_eq!(harness.answer(asked)?, Answered::Yes(MountsListed { mounts: Vec::new() }));

    Ok(())
}

#[test]
fn a_config_with_two_mounts_of_one_kind_is_refused() -> Result<(), Unheard> {
    // Catches a second mount of a kind that replaces the first, or is dropped, with nothing said to whoever wrote it.
    let mut harness = bare()?;
    harness.add_root::<MemoryMount>(&(), Pace::AtOnce)?;
    let handler = harness.root::<MemoryMount>().protocol();
    let twice = vec![RegisterMount::of::<Bucket>(OPEN, handler), RegisterMount::of::<Bucket>(OPEN, handler)];

    assert!(harness.add_root::<Files>(&(), FilesConfig::mounting(twice)).is_err());

    Ok(())
}

#[test]
fn a_kind_is_registered_once_listed_as_it_was_and_unregistered_by_its_own_handler() -> Result<(), Unheard> {
    // Catches a second registration that takes a kind from the actor serving it, a listing that loses what a caller
    // writes a target by, a kind given up on the word of an actor that does not serve it, and one served on after it
    // is unregistered.
    let (mut harness, mount) = mounted(Pace::AtOnce)?;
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
    let (mut harness, mount) = mounted(Pace::AtOnce)?;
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
    let range = ByteRange { offset: 6, bytes: 3 };
    let ranged = harness.ask(files, &MountReadRange { mount: one.clone(), path: checked("logs/day"), range })?;
    let Answered::Yes(RangeRead::Read { bytes, total_bytes: 12 }) = harness.answer(ranged)? else {
        panic!("the range is read, with the file's total");
    };
    assert_eq!(harness.read(&bytes), Some(&b"sec"[..]));
    let stated = harness.ask(files, &MountStat { mount: one.clone(), path: checked("logs/day") })?;
    assert_eq!(harness.answer(stated)?, found(12, MADE));

    let paths = harness.ask(files, &MountList { mount: one.clone() })?;
    let both = vec![checked("index"), checked("logs/day")];
    assert_eq!(harness.answer(paths)?, Answered::Yes(FilesListed::Listed { paths: both }));
    let beneath = MountListEntries { mount: one.clone(), prefix: Some(checked("logs")) };
    let entries = harness.ask(files, &beneath)?;
    let day = FileEntry { path: checked("logs/day"), bytes: 12, modified: MADE };
    assert_eq!(harness.answer(entries)?, Answered::Yes(EntriesListed::Listed { entries: vec![day] }));

    let removed = harness.ask(files, &MountRemove { mount: one.clone(), path: checked("logs/day") })?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    assert_eq!(held(&mut harness, one, "logs/day")?, None);

    Ok(())
}

#[test]
fn a_staged_write_of_a_mount_lands_whole_once_committed_and_not_at_all_when_discarded() -> Result<(), Unheard> {
    // Catches a step of a staged write sent to the host's storage rather than the actor that opened it, a part a
    // reader sees before the commit, a discard that lands, and a write held for good behind a staged write that ended.
    let (mut harness, mount) = mounted(Pace::AtOnce)?;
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
    assert!(harness.state(mount)?.staged.is_empty(), "the discarded parts are let go of");

    Ok(())
}

#[test]
fn what_a_mount_does_not_allow_is_refused_and_its_actor_asked_nothing() -> Result<(), Unheard> {
    // Catches a request a mount does not allow handed to its actor, which need not check, and one flag read for
    // another: each listing is refused while the other is allowed.
    let (mut harness, _) = mounted(Pace::AtOnce)?;
    let (files, outside) = (harness.root::<Files>(), harness.protocol::<FileMount>());
    let place = bucket("a");
    let paths_only = MountCapabilities { writable: false, listable: true, list_entries: false };
    register::<Bucket>(&mut harness, paths_only, outside)?;

    let written = write(&mut harness, place.clone(), "file", b"no", Writes::Whole)?;
    let removed = harness.ask(files, &MountRemove { mount: place.clone(), path: checked("file") })?;
    let staged = harness.ask(files, &OpenStagedMount { mount: place.clone(), path: checked("file") })?;
    let entries = harness.ask(files, &MountListEntries { mount: place.clone(), prefix: None })?;
    let refused = harness.answers((written, removed, staged, entries))?;
    assert_eq!(refused.0, Answered::Yes(FileWritten::ReadOnly));
    assert_eq!(refused.1, Answered::Yes(FileRemoved::ReadOnly));
    assert_eq!(refused.2, Answered::Yes(StagedOpened::ReadOnly));
    assert_eq!(refused.3, Answered::Yes(EntriesListed::NotListed));

    unregister(&mut harness, outside)?;
    let entries_only = MountCapabilities { writable: false, listable: false, list_entries: true };
    register::<Bucket>(&mut harness, entries_only, outside)?;
    let paths = harness.ask(files, &MountList { mount: place })?;
    assert_eq!(harness.answer(paths)?, Answered::Yes(FilesListed::NotListed));
    assert_eq!(harness.rest(), Vec::new(), "the mount's actor is asked nothing");

    Ok(())
}

/// The bucket and the bytes of the next write asked of the outside, serving buckets, and the request to answer.
fn next_write(harness: &mut Harness<Desk>) -> Result<(Str, Vec<u8>, Requested<MountWrite>), Unheard> {
    let asked = harness.asked::<MountWrite>()?;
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
    let mut harness = over(Memory::new(0), 1 << 20)?;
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
    let mut harness = over(Memory::new(0), 1 << 20)?;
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
    write: MountWrite,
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
    let mut harness = over(Memory::new(0), 1 << 20)?;
    let (files, outside) = (harness.root::<Files>(), harness.protocol::<FileMount>());
    register::<Bucket>(&mut harness, OPEN, outside)?;
    let bytes = harness.put(b"slow".to_vec())?;
    let slow = MountWrite { mount: bucket("a"), path: checked("file"), bytes, how: Writes::Whole };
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

/// Ends the actor of a mount as `end` says with a read, a write, a write waiting behind it, a staged write idle, and
/// one writing a part all in flight, and checks each is answered and ended.
fn ends_in_flight(end: End) -> Result<(), Unheard> {
    let (mut harness, mount) = mounted(Pace::Silent)?;
    let files = harness.root::<Files>();
    register::<Bucket>(&mut harness, OPEN, mount.protocol())?;
    register::<crate::Save>(&mut harness, OPEN, mount.protocol())?;
    let idle = opened(&mut harness, bucket("a"), "idle")?;
    let busy = opened(&mut harness, bucket("a"), "busy")?;
    let read = harness.ask(files, &MountRead { mount: bucket("a"), path: checked("file") })?;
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

/// How many jobs the engine of `harness` started since its jobs were last taken, recording them on.
fn started(harness: &mut Harness<Desk>) -> usize {
    let jobbed = Steps::engine(harness.host()).take_jobbed();

    jobbed.iter().filter(|jobbed| matches!(jobbed, Jobbed::Started { .. })).count()
}

#[test]
fn a_namespace_is_served_by_the_actor_registered_for_it_and_the_others_by_the_storage() -> Result<(), Unheard> {
    // Catches a request of a namespace run on the host's storage though an actor serves its mount, one handed to an
    // actor of another namespace, and a namespace no one registered left unserved. The registered capabilities are
    // the ones that hold: `Assets` lists its entries only here.
    let mut harness = over(Memory::holding(&[("slot1", b"stored")]), 1 << 20)?;
    harness.add_root::<MemoryMount>(&(), Pace::AtOnce)?;
    let (files, mount) = (harness.root::<Files>(), harness.root::<MemoryMount>());
    let entries_too = MountCapabilities { writable: false, listable: false, list_entries: true };
    register::<crate::Assets>(&mut harness, entries_too, mount.protocol())?;
    let bytes = harness.put(b"grass".to_vec())?;
    harness.tell(mount, &Stock { mount: Mount::assets(), path: checked("tile"), bytes })?;
    Steps::engine(harness.host()).record_jobs();

    let read = harness.ask(files, &ReadFile { namespace: Namespace::Assets, path: checked("tile") })?;
    let Answered::Yes(FileRead::Read { bytes }) = harness.answer(read)? else {
        panic!("the asset is read from its mount");
    };
    assert_eq!(harness.read(&bytes), Some(&b"grass"[..]));
    assert_eq!(stat(&mut harness, Namespace::Assets, "tile")?, found(5, MADE));
    let entries = harness.ask(files, &ListEntries { namespace: Namespace::Assets, prefix: None })?;
    let tile = FileEntry { path: checked("tile"), bytes: 5, modified: MADE };
    assert_eq!(harness.answer(entries)?, Answered::Yes(EntriesListed::Listed { entries: vec![tile] }));
    let bytes = harness.put(b"no".to_vec())?;
    let refused = WriteFile { namespace: Namespace::Assets, path: checked("tile"), bytes, how: Writes::Whole };
    let refused = harness.ask(files, &refused)?;
    assert_eq!(harness.answer(refused)?, Answered::Yes(FileWritten::ReadOnly));
    assert_eq!(started(&mut harness), 0, "no job runs for a namespace an actor serves");

    let stored = harness.ask(files, &ReadFile { namespace: Namespace::Save, path: checked("slot1") })?;
    let Answered::Yes(FileRead::Read { bytes }) = harness.answer(stored)? else {
        panic!("the save is read from the storage");
    };
    assert_eq!(harness.read(&bytes), Some(&b"stored"[..]));
    assert_eq!(started(&mut harness), 1);
    assert_eq!(held(&mut harness, Mount::save(), "slot1")?.as_deref(), Some(&b"stored"[..]));

    Ok(())
}

#[test]
fn a_write_of_a_namespace_and_one_of_its_mount_are_changes_of_one_file() -> Result<(), Unheard> {
    // Catches a namespace's writes ordered apart from its mount's, so a caller that names the file one way overtakes
    // one that names it the other.
    let mut harness = over(Memory::new(0), 1 << 20)?;
    let (files, outside) = (harness.root::<Files>(), harness.protocol::<FileMount>());
    register::<crate::Save>(&mut harness, OPEN, outside)?;

    let by_namespace = save(&mut harness, "slot1", b"first")?;
    let first = harness.ask(files, &by_namespace)?;
    let second = write(&mut harness, Mount::save(), "slot1", b"second", Writes::Whole)?;
    let running = harness.asked::<MountWrite>()?;
    assert_eq!(running.request.mount.as_namespace(), Some(Namespace::Save));
    harness.settle();
    assert_eq!(harness.rest(), Vec::new(), "the second write waits on the first");

    harness.reply(running, &FileWritten::Written)?;
    let running = harness.asked::<MountWrite>()?;
    harness.reply(running, &FileWritten::Written)?;
    assert_eq!(harness.answers((first, second))?, (WRITTEN, WRITTEN));

    Ok(())
}
