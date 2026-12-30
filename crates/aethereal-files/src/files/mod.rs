//! The file capability's root (ADR-0032, ADR-0039, ADR-0054).

mod mounts;
#[cfg(test)]
mod tests;

use crate::backing::Backing;
use crate::erase::Erase;
use crate::inspect::Inspect;
use crate::load::Load;
use crate::load_range::LoadRange;
use crate::save::Save;
use crate::scan::Scan;
use crate::scan_entries::ScanEntries;
use crate::stage::Stage;
use crate::staged::StagedConfig;
use crate::{
    ByteRange, EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries, ListFiles,
    ListMounts, Mount, MountDiscardStaged, MountList, MountListEntries, MountOpenStaged, MountRead, MountReadRange,
    MountRegistered, MountRemove, MountStat, MountUnregistered, MountWrite, MountsListed, OpenStaged, OpenStagedMount,
    RangeRead, ReadFile, ReadRange, RegisterMount, RemoveFile, Staged, StagedOpened, StatFile, UnregisterMount,
    WriteFile, Writes,
};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Due, Ended, ErasedActorRef, Fault, Held, How, Reply, Spawn, Turn, actor,
};
use aethereal_data::{Bound, FilePath, Key, KindKey, Plain};
use mounts::{Mounts, Refused};
use std::collections::{BTreeMap, VecDeque};
use std::mem;

/// The file capability: reads, states, writes, removes, and lists files for every other actor, in named namespaces, by
/// path (ADR-0032, ADR-0039, ADR-0054). An actor asks it a [`ReadFile`], a [`ReadRange`], a [`StatFile`], a
/// [`WriteFile`], a [`RemoveFile`], an [`OpenStaged`], a [`ListFiles`], or a [`ListEntries`] at its typed path,
/// `path::<Files>(())`, and is answered a [`FileRead`], a [`RangeRead`], a [`FileStat`], a [`FileWritten`], a
/// [`FileRemoved`], a [`StagedOpened`], a [`FilesListed`], or an [`EntriesListed`] once the work is done.
///
/// It holds each request, runs a read, a stat, a write, a removal, the opening of a staged write, or a listing for it,
/// and answers it with what that came to; one that could not be run is answered `Failed`. A write, a removal, or a
/// staged write in a namespace that is not written is answered `ReadOnly`, a listing of one that is not listed
/// [`FilesListed::NotListed`], and a listing of the entries of one that is not written [`EntriesListed::NotListed`], in
/// the turn that asks, with no job run.
///
/// A namespace is one [`Mount`], and an actor names any other as it names those, with a [`MountRead`] and the requests
/// beside it. It serves a mount through the actor registered for its kind with a [`RegisterMount`], which it asks each
/// request the mount allows, or for a namespace none is registered for through a [`Storage`](crate::Storage), by a job.
/// A mount nothing serves is `Unavailable`. It watches each actor registered, and once one ends serves none of its
/// mounts.
///
/// It runs one change of a file at a time, a write, a removal, or a staged write, which counts as one from its opening
/// until it ends: one asked of a file while another of it runs waits until that one is answered, or the staged write
/// has ended, so a file's changes land in the order they were asked, whichever of its workers a host would finish first
/// (ADR-0032, ADR-0039). A staged write open stands beneath it as a [`Staged`], which it watches.
#[derive(Bound)]
#[kind(name = "aether.files")]
pub struct Files {
    /// The mounts registered with it.
    mounts: Mounts,
    /// The reads it holds, each by its number.
    waiting: BTreeMap<u64, Held<FileRead>>,
    /// The ranged reads it holds, each by its number.
    parts: BTreeMap<u64, Held<RangeRead>>,
    /// The stats it holds, each by its number.
    stats: BTreeMap<u64, Held<FileStat>>,
    /// The files a change runs for, each by its mount and path, with the changes asked of it after that one, in the
    /// order asked. A file at one path in each of two mounts is two files, so neither's changes wait on the other's.
    changing: BTreeMap<Changed, VecDeque<Change>>,
    /// The writes it runs, each by its number.
    writes: BTreeMap<u64, Held<FileWritten>>,
    /// The removals it runs, each by its number.
    removals: BTreeMap<u64, Held<FileRemoved>>,
    /// The staged writes it has begun to open and not seen end, each by its number.
    staging: BTreeMap<u64, Stand>,
    /// The listings it holds, each by its number.
    listing: BTreeMap<u64, Held<FilesListed>>,
    /// The listings of entries it holds, each by its number.
    entries: BTreeMap<u64, Held<EntriesListed>>,
    /// The number of the next request it runs, which names a staged write to what it is written through.
    next: u64,
}

/// What the file capability is made from: the mounts it serves from its first turn on.
#[derive(Debug, Bound)]
#[kind(name = "aether.files.config")]
pub struct FilesConfig {
    /// The mounts its host serves, each through an actor begun before it.
    mounts: Vec<RegisterMount>,
}

impl FilesConfig {
    /// The capability serving `mounts` from its first turn on: no request reaches it before they are registered, as
    /// one could if each were asked for by mail.
    #[must_use]
    pub const fn mounting(mounts: Vec<RegisterMount>) -> Self {
        Self { mounts }
    }
}

/// The config that mounts nothing, for a host whose namespaces are the [`Storage`](crate::Storage) it serves, and
/// written as a value of its own name: it goes when `Storage` does.
#[expect(non_upper_case_globals, reason = "a host that serves a `Storage` names its config as the value `FilesConfig`")]
pub const FilesConfig: FilesConfig = FilesConfig::mounting(Vec::new());

/// What the file capability keeps for a read it runs: which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.reading")]
pub struct Reading {
    number: u64,
}

/// What the file capability keeps for a ranged read it runs: which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.reading_range")]
pub struct ReadingRange {
    number: u64,
}

/// What the file capability keeps for a stat it runs: which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.inspecting")]
pub struct Inspecting {
    number: u64,
}

/// A file, as its changes are run one at a time: its mount, and its path in it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "aether.files.changed")]
pub struct Changed {
    mount: Mount,
    path: FilePath,
}

impl Key for Changed {}

/// What the file capability keeps for a write it runs, or the opening or discarding of a staged write: the file it
/// writes, which runs no other change until it is answered, and the number of the request or the staged write it was run
/// for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.saving")]
pub struct Saving {
    file: Changed,
    number: u64,
}

/// What the file capability keeps for a removal it runs: the file it removes, which runs no other change until it
/// is answered, and which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.erasing")]
pub struct Erasing {
    file: Changed,
    number: u64,
}

/// A change of a file, for its asker, held until it is answered.
#[derive(Bound)]
enum Change {
    /// Write `bytes` to the file, as `how` says.
    Write { held: Held<FileWritten>, bytes: Bytes, how: Writes },
    /// Remove the file.
    Remove { held: Held<FileRemoved> },
    /// Open a staged write of the file, for `opener`.
    Open { held: Held<StagedOpened>, opener: ErasedActorRef },
}

/// Where a staged write the file capability has numbered stands.
#[derive(Bound)]
enum Stand {
    /// Opening.
    Opening(Opening),
    /// Open beneath the root as `staged`, written through `backing`, its file running no other change until it ends.
    Open { staged: ActorRef<Staged>, file: Changed, backing: Backing },
    /// Ended with no one to discard it, and being discarded by the root.
    Discarding,
}

/// A staged write the root opens through `backing`: who asked it, held until it is answered, and the actor that opened
/// it.
#[derive(Bound)]
struct Opening {
    held: Held<StagedOpened>,
    opener: ErasedActorRef,
    backing: Backing,
}

/// What the file capability keeps for a listing it runs: which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.scanning")]
pub struct Scanning {
    number: u64,
}

/// What the file capability keeps for a listing of entries it runs: which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.scanning_entries")]
pub struct ScanningEntries {
    number: u64,
}

#[actor(spawns(Staged))]
impl Files {
    /// Serves each mount its config names, watched, as one registered by a request is. Two of one kind fail it.
    fn begin(config: FilesConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut mounts = Mounts::default();
        for register in config.mounts {
            let handler = register.handler;
            let registered = mounts.register(register);
            if registered != MountRegistered::Registered {
                return Err(Fault::new(&registered)?);
            }
            turn.watch(handler);
        }

        Ok(Self {
            mounts,
            waiting: BTreeMap::new(),
            parts: BTreeMap::new(),
            stats: BTreeMap::new(),
            changing: BTreeMap::new(),
            writes: BTreeMap::new(),
            removals: BTreeMap::new(),
            staging: BTreeMap::new(),
            listing: BTreeMap::new(),
            entries: BTreeMap::new(),
            next: 0,
        })
    }

    /// Serves the mounts of a kind through the handler, watched, unless another serves them.
    #[request]
    fn register(&mut self, register: RegisterMount, turn: &mut Turn<'_, Self>) -> Result<MountRegistered, Fault> {
        let handler = register.handler;
        let registered = self.mounts.register(register);
        if registered == MountRegistered::Registered {
            turn.watch(handler);
        }

        Ok(registered)
    }

    #[request]
    fn unregister(
        &mut self,
        unregister: UnregisterMount,
        turn: &mut Turn<'_, Self>,
    ) -> Result<MountUnregistered, Fault> {
        let UnregisterMount { kind, handler } = unregister;
        let unregistered = self.mounts.unregister(kind, handler);
        if unregistered == MountUnregistered::Unregistered {
            self.refuse_waiting(kind, turn)?;
        }

        Ok(unregistered)
    }

    #[request]
    fn list_mounts(&mut self, _: ListMounts) -> Result<MountsListed, Fault> {
        Ok(MountsListed { mounts: self.mounts.infos() })
    }

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        self.load(Mount::from_namespace(read.namespace), read.path, turn)
    }

    #[request]
    fn read_mount(&mut self, read: MountRead, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        self.load(read.mount, read.path, turn)
    }

    #[answer]
    fn loaded(
        &mut self,
        (answered, reading): (Answered<FileRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.waiting.remove(&reading.number) else {
            return Ok(());
        };
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => FileRead::Failed,
        };
        turn.answer(held, &read)?;

        Ok(())
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        let range = read.range();

        self.load_range(Mount::from_namespace(read.namespace), read.path, range, turn)
    }

    #[request]
    fn read_mount_range(&mut self, read: MountReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        self.load_range(read.mount, read.path, read.range, turn)
    }

    #[answer]
    fn loaded_range(
        &mut self,
        (answered, reading): (Answered<RangeRead>, ReadingRange),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.parts.remove(&reading.number) else {
            return Ok(());
        };
        // A part its job put that did not fit the engine's budget for blobs reaches here unanswered, as a whole file's
        // does, and is answered as one that failed.
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => RangeRead::Failed,
        };
        turn.answer(held, &read)?;

        Ok(())
    }

    #[request]
    fn stat(&mut self, stat: StatFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        self.inspect(Mount::from_namespace(stat.namespace), stat.path, turn)
    }

    #[request]
    fn stat_mount(&mut self, stat: MountStat, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        self.inspect(stat.mount, stat.path, turn)
    }

    #[answer]
    fn inspected(
        &mut self,
        (answered, inspecting): (Answered<FileStat>, Inspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.stats.remove(&inspecting.number) else {
            return Ok(());
        };
        let stat = match answered {
            Answered::Yes(stat) => stat,
            Answered::No(_) => FileStat::Failed,
        };
        turn.answer(held, &stat)?;

        Ok(())
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let WriteFile { namespace, path, bytes, how } = write;

        self.save(Changed { mount: Mount::from_namespace(namespace), path }, bytes, how, turn)
    }

    #[request]
    fn write_mount(&mut self, write: MountWrite, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let MountWrite { mount, path, bytes, how } = write;

        self.save(Changed { mount, path }, bytes, how, turn)
    }

    #[answer]
    fn saved(
        &mut self,
        (answered, Saving { file, number }): (Answered<FileWritten>, Saving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let written = match answered {
            Answered::Yes(written) => written,
            Answered::No(_) => FileWritten::Failed,
        };
        if let Some(held) = self.writes.remove(&number) {
            turn.answer(held, &written)?;
            return self.changed(file, turn);
        }

        // Not a write's: the opening of a staged write, or its discarding.
        match self.staging.remove(&number) {
            Some(Stand::Opening(opening)) => self.opened(file, number, opening, written, turn),
            // No job of a staged write open is the root's, so none answers here; it stands as it was.
            Some(open @ Stand::Open { .. }) => {
                self.staging.insert(number, open);
                Ok(())
            }
            Some(Stand::Discarding) | None => self.changed(file, turn),
        }
    }

    #[request]
    fn open_staged(&mut self, open: OpenStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<StagedOpened>, Fault> {
        self.open(Changed { mount: Mount::from_namespace(open.namespace), path: open.path }, turn)
    }

    #[request]
    fn open_staged_mount(
        &mut self,
        open: OpenStagedMount,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<StagedOpened>, Fault> {
        self.open(Changed { mount: open.mount, path: open.path }, turn)
    }

    /// A staged write has ended, and its file's next change runs; or an actor that served mounts has, and they are served
    /// no longer. What was asked of that actor the engine answers, as that it ended.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for kind in self.mounts.ended(ended.actor()) {
            self.refuse_waiting(kind, turn)?;
        }
        let Some((number, file, backing)) = self.open_as(ended.actor()) else {
            return Ok(());
        };

        // A staged write that closed was committed or discarded; one that failed, or ended before it was watched, may
        // have left what it held, so it is discarded before the file's next change runs.
        if matches!(ended.how(), How::Closed) {
            self.staging.remove(&number);
            return self.changed(file, turn);
        }

        self.discard(file, number, backing, turn)
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        self.erase(Changed { mount: Mount::from_namespace(remove.namespace), path: remove.path }, turn)
    }

    #[request]
    fn remove_mount(&mut self, remove: MountRemove, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        self.erase(Changed { mount: remove.mount, path: remove.path }, turn)
    }

    #[answer]
    fn erased(
        &mut self,
        (answered, Erasing { file, number }): (Answered<FileRemoved>, Erasing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let removed = match answered {
            Answered::Yes(removed) => removed,
            Answered::No(_) => FileRemoved::Failed,
        };
        if let Some(held) = self.removals.remove(&number) {
            turn.answer(held, &removed)?;
        }

        self.changed(file, turn)
    }

    #[request]
    fn list(&mut self, list: ListFiles, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        self.scan(Mount::from_namespace(list.namespace), turn)
    }

    #[request]
    fn list_mount(&mut self, list: MountList, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        self.scan(list.mount, turn)
    }

    #[answer]
    fn scanned(
        &mut self,
        (answered, scanning): (Answered<FilesListed>, Scanning),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.listing.remove(&scanning.number) else {
            return Ok(());
        };
        // A listing larger than the engine's `read_limit` reaches here unreadable, and is answered as one that failed.
        let listed = match answered {
            Answered::Yes(listed) => listed,
            Answered::No(_) => FilesListed::Failed,
        };
        turn.answer(held, &listed)?;

        Ok(())
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries, turn: &mut Turn<'_, Self>) -> Result<Reply<EntriesListed>, Fault> {
        self.scan_entries(Mount::from_namespace(list.namespace), list.prefix, turn)
    }

    #[request]
    fn list_mount_entries(
        &mut self,
        list: MountListEntries,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EntriesListed>, Fault> {
        self.scan_entries(list.mount, list.prefix, turn)
    }

    #[answer]
    fn scanned_entries(
        &mut self,
        (answered, scanning): (Answered<EntriesListed>, ScanningEntries),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.entries.remove(&scanning.number) else {
            return Ok(());
        };
        // A listing larger than the engine's `read_limit` reaches here unreadable, as a listing of modules does, and is
        // answered as one that failed.
        let listed = match answered {
            Answered::Yes(listed) => listed,
            Answered::No(_) => EntriesListed::Failed,
        };
        turn.answer(held, &listed)?;

        Ok(())
    }
}

impl Files {
    /// Reads the file at `path` in `mount`, for the asker of the request the turn handles.
    fn load(&mut self, mount: Mount, path: FilePath, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        let Ok(backing) = self.mounts.reads(&mount) else {
            return Ok(Reply::Now(FileRead::Unavailable));
        };
        let (held, later) = turn.hold();
        let number = self.number();
        match backing {
            Backing::Mounted(handler) => {
                turn.to(handler).ask(&MountRead { mount, path }, &Reading { number })?;
            }
            Backing::Stored(namespace) => {
                turn.run(&Load::new(namespace, path), &Reading { number })?;
            }
        }
        self.waiting.insert(number, held);

        Ok(Reply::Later(later))
    }

    /// Reads `range` of the file at `path` in `mount`, for the asker of the request the turn handles.
    fn load_range(
        &mut self,
        mount: Mount,
        path: FilePath,
        range: ByteRange,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<RangeRead>, Fault> {
        let Ok(backing) = self.mounts.reads(&mount) else {
            return Ok(Reply::Now(RangeRead::Unavailable));
        };
        let (held, later) = turn.hold();
        let number = self.number();
        match backing {
            Backing::Mounted(handler) => {
                turn.to(handler).ask(&MountReadRange { mount, path, range }, &ReadingRange { number })?;
            }
            Backing::Stored(namespace) => {
                turn.run(&LoadRange::new(namespace, path, range), &ReadingRange { number })?;
            }
        }
        self.parts.insert(number, held);

        Ok(Reply::Later(later))
    }

    /// States the file at `path` in `mount`, for the asker of the request the turn handles.
    ///
    /// A stat reads no bytes, so it runs on a file of any size and is never refused for the budget for blobs. It is no
    /// change of its file, so it runs at once, beside a change of that file in flight, and finds the file as it was or
    /// as that change left it.
    fn inspect(&mut self, mount: Mount, path: FilePath, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        let Ok(backing) = self.mounts.reads(&mount) else {
            return Ok(Reply::Now(FileStat::Unavailable));
        };
        let (held, later) = turn.hold();
        let number = self.number();
        match backing {
            Backing::Mounted(handler) => {
                turn.to(handler).ask(&MountStat { mount, path }, &Inspecting { number })?;
            }
            Backing::Stored(namespace) => {
                turn.run(&Inspect::new(namespace, path), &Inspecting { number })?;
            }
        }
        self.stats.insert(number, held);

        Ok(Reply::Later(later))
    }

    /// Lists the paths of `mount`, for the asker of the request the turn handles.
    fn scan(&mut self, mount: Mount, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        let backing = match self.mounts.lists(&mount) {
            Ok(backing) => backing,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        let number = self.number();
        match backing {
            Backing::Mounted(handler) => {
                turn.to(handler).ask(&MountList { mount }, &Scanning { number })?;
            }
            Backing::Stored(namespace) => {
                turn.run(&Scan::new(namespace), &Scanning { number })?;
            }
        }
        self.listing.insert(number, held);

        Ok(Reply::Later(later))
    }

    /// Lists the entries of `mount` beneath `prefix`, for the asker of the request the turn handles.
    fn scan_entries(
        &mut self,
        mount: Mount,
        prefix: Option<FilePath>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EntriesListed>, Fault> {
        let backing = match self.mounts.lists_entries(&mount) {
            Ok(backing) => backing,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        let number = self.number();
        match backing {
            Backing::Mounted(handler) => {
                turn.to(handler).ask(&MountListEntries { mount, prefix }, &ScanningEntries { number })?;
            }
            Backing::Stored(namespace) => {
                turn.run(&ScanEntries::new(namespace, prefix), &ScanningEntries { number })?;
            }
        }
        self.entries.insert(number, held);

        Ok(Reply::Later(later))
    }

    /// Writes `bytes` to `file`, in its place among the file's changes, for the asker of the request the turn handles.
    fn save(
        &mut self,
        file: Changed,
        bytes: Bytes,
        how: Writes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let backing = match self.mounts.changes(&file.mount) {
            Ok(backing) => backing,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        self.change(file, Change::Write { held, bytes, how }, backing, turn)?;

        Ok(Reply::Later(later))
    }

    /// Removes `file`, in its place among the file's changes, for the asker of the request the turn handles.
    fn erase(&mut self, file: Changed, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        let backing = match self.mounts.changes(&file.mount) {
            Ok(backing) => backing,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        self.change(file, Change::Remove { held }, backing, turn)?;

        Ok(Reply::Later(later))
    }

    /// Opens a staged write of `file`, in its place among the file's changes, for the asker of the request the turn
    /// handles.
    fn open(&mut self, file: Changed, turn: &mut Turn<'_, Self>) -> Result<Reply<StagedOpened>, Fault> {
        let backing = match self.mounts.changes(&file.mount) {
            Ok(backing) => backing,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        let opener = turn.sender();
        self.change(file, Change::Open { held, opener }, backing, turn)?;

        Ok(Reply::Later(later))
    }

    /// Runs `change` of `file` through `backing`, or queues it behind the change of it that runs.
    fn change(
        &mut self,
        file: Changed,
        change: Change,
        backing: Backing,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(queued) = self.changing.get_mut(&file) {
            queued.push_back(change);
            return Ok(());
        }
        self.run(file.clone(), change, backing, turn)?;
        self.changing.insert(file, VecDeque::new());

        Ok(())
    }

    /// The change of `file` that ran is answered: the one asked after it runs only now, so the two never land out of
    /// order; with none waiting, the file leaves the map. What a change runs through is found as it runs, so one its
    /// mount no longer takes is refused, and the one after it runs.
    fn changed(&mut self, file: Changed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while let Some(next) = self.changing.get_mut(&file).and_then(VecDeque::pop_front) {
            match self.mounts.changes(&file.mount) {
                Ok(backing) => return self.run(file, next, backing, turn),
                Err(refused) => Self::refuse(next, refused, turn)?,
            }
        }
        self.changing.remove(&file);

        Ok(())
    }

    /// Runs `change` of `file` through `backing`. What it asks of an actor is due `Never`, as a job is, whatever its
    /// asker's deadline: the file's next change waits until this one is done, not until its asker has given up on it.
    fn run(&mut self, file: Changed, change: Change, backing: Backing, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.number();
        let Changed { mount, path } = file.clone();
        match change {
            Change::Write { held, bytes, how } => {
                let saving = Saving { file, number };

                match backing {
                    Backing::Mounted(handler) => {
                        let write = MountWrite { mount, path, bytes, how };
                        turn.to(handler).within(Due::Never).ask(&write, &saving)?;
                    }
                    Backing::Stored(namespace) => {
                        turn.run(&Save::new(namespace, path, bytes, how), &saving)?;
                    }
                }

                self.writes.insert(number, held);
            }
            Change::Remove { held } => {
                let erasing = Erasing { file, number };

                match backing {
                    Backing::Mounted(handler) => {
                        turn.to(handler).within(Due::Never).ask(&MountRemove { mount, path }, &erasing)?;
                    }
                    Backing::Stored(namespace) => {
                        turn.run(&Erase::new(namespace, path), &erasing)?;
                    }
                }

                self.removals.insert(number, held);
            }
            Change::Open { held, opener } => {
                let saving = Saving { file, number };

                match backing {
                    Backing::Mounted(handler) => {
                        let open = MountOpenStaged { number, mount, path };
                        turn.to(handler).within(Due::Never).ask(&open, &saving)?;
                    }
                    Backing::Stored(namespace) => {
                        turn.run(&Stage::open(number, namespace, path), &saving)?;
                    }
                }

                self.staging.insert(number, Stand::Opening(Opening { held, opener, backing }));
            }
        }

        Ok(())
    }

    /// Refuses each change waiting its turn in a mount of the kind `kind`, which what served it no longer does. The
    /// change that runs is answered as it would have been, and holds its file until it is.
    fn refuse_waiting(&mut self, kind: KindKey, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let of_kind = self.changing.iter_mut().filter(|(file, _)| file.mount.kind() == kind);
        let waiting: Vec<Change> = of_kind.flat_map(|(_, queued)| mem::take(queued)).collect();
        for change in waiting {
            Self::refuse(change, Refused::Unserved, turn)?;
        }

        Ok(())
    }

    /// Answers `change`, which has not run and will not, why.
    fn refuse(change: Change, refused: Refused, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match change {
            Change::Write { held, .. } => turn.answer(held, &refused.into())?,
            Change::Remove { held } => turn.answer(held, &refused.into())?,
            Change::Open { held, .. } => turn.answer(held, &refused.into())?,
        }

        Ok(())
    }

    /// The staged write open that `actor` is: its number, its file, and what it is written through; none when it is no
    /// staged write open.
    fn open_as(&self, actor: ErasedActorRef) -> Option<(u64, Changed, Backing)> {
        self.staging.iter().find_map(|(number, stand)| match stand {
            Stand::Open { staged, file, backing } if ErasedActorRef::from(*staged) == actor => {
                Some((*number, file.clone(), *backing))
            }
            Stand::Opening(_) | Stand::Open { .. } | Stand::Discarding => None,
        })
    }

    /// Answers the asker of the staged write `number` of `file`, now its `opening` is answered `written`: with the
    /// staged write, stood up beneath the root, or with why it did not open, when the file's next change runs.
    fn opened(
        &mut self,
        file: Changed,
        number: u64,
        opening: Opening,
        written: FileWritten,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let refused = match written {
            FileWritten::Written => return self.stand(file, number, opening, turn),
            FileWritten::ReadOnly => StagedOpened::ReadOnly,
            FileWritten::Unavailable => StagedOpened::Unavailable,
            FileWritten::Failed => StagedOpened::Failed,
        };
        turn.answer(opening.held, &refused)?;

        self.changed(file, turn)
    }

    /// Stands the staged write `number` of `file` up beneath the root, watched, and answers its asker with it.
    fn stand(&mut self, file: Changed, number: u64, opening: Opening, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Opening { held, opener, backing } = opening;
        let Ok(staged) = turn.spawn::<Staged>(&number, StagedConfig::new(number, opener, backing)) else {
            // Nothing stands to write or discard it, so it is discarded here before the file's next change runs.
            turn.answer(held, &StagedOpened::Failed)?;
            return self.discard(file, number, backing, turn);
        };
        turn.watch(staged);
        self.staging.insert(number, Stand::Open { staged, file, backing });
        turn.answer(held, &StagedOpened::Opened { staged })?;

        Ok(())
    }

    /// Discards the staged write `number` of `file`, which nothing else will, through what it was written through, and
    /// runs the file's next change once that is answered.
    fn discard(
        &mut self,
        file: Changed,
        number: u64,
        backing: Backing,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let saving = Saving { file, number };

        match backing {
            Backing::Mounted(handler) => {
                turn.to(handler).within(Due::Never).ask(&MountDiscardStaged { number }, &saving)?;
            }
            Backing::Stored(_) => {
                turn.run(&Stage::discard(number), &saving)?;
            }
        }

        self.staging.insert(number, Stand::Discarding);

        Ok(())
    }

    /// The number of the next request it runs, taken.
    const fn number(&mut self) -> u64 {
        let number = self.next;
        self.next += 1;

        number
    }
}
