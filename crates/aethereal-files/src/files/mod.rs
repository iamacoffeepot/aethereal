//! The file capability's root (ADR-0032, ADR-0039, ADR-0054).

#[cfg(test)]
mod tests;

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
    EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries, ListFiles, Namespace,
    OpenStaged, RangeRead, ReadFile, ReadRange, RemoveFile, Staged, StagedOpened, StatFile, WriteFile, Writes,
};
use aethereal_actor::{ActorRef, Answered, Bytes, Ended, ErasedActorRef, Fault, Held, How, Later, Reply, Turn, actor};
use aethereal_data::{Bound, FilePath, Key, Plain};
use std::collections::{BTreeMap, VecDeque};

/// The file capability: reads, states, writes, removes, and lists files for every other actor, in named namespaces, by
/// path (ADR-0032, ADR-0039, ADR-0054). An actor asks it a [`ReadFile`], a [`ReadRange`], a [`StatFile`], a
/// [`WriteFile`], a [`RemoveFile`], an [`OpenStaged`], a [`ListFiles`], or a [`ListEntries`] at its typed path,
/// `path::<Files>(())`, and is answered a [`FileRead`], a [`RangeRead`], a [`FileStat`], a [`FileWritten`], a
/// [`FileRemoved`], a [`StagedOpened`], a [`FilesListed`], or an [`EntriesListed`] once the work is done.
///
/// It holds each request, runs a read, a stat, a write, a removal, the opening of a staged write, or a listing for it,
/// and answers it with what that came to; one the host could not run is answered `Failed`. A write, a removal, or a
/// staged write in a namespace that is not written is answered `ReadOnly`, a listing of one that is not listed
/// [`FilesListed::NotListed`], and a listing of the entries of one that is not written [`EntriesListed::NotListed`], in
/// the turn that asks, with no job run.
///
/// It runs one change of a file at a time, a write, a removal, or a staged write, which counts as one from its opening
/// until it ends: one asked of a file while another of it runs waits until that one is answered, or the staged write
/// has ended, so a file's changes land in the order they were asked, whichever of its threads a host would finish first
/// (ADR-0032, ADR-0039). A staged write open stands beneath it as a [`Staged`], which it watches.
#[derive(Bound)]
#[kind(name = "aether.files")]
pub struct Files {
    /// The reads it holds, each by the number of the job it ran for it.
    waiting: BTreeMap<u64, Held<FileRead>>,
    /// The ranged reads it holds, each by the number of the job it ran for it.
    parts: BTreeMap<u64, Held<RangeRead>>,
    /// The stats it holds, each by the number of the job it ran for it.
    stats: BTreeMap<u64, Held<FileStat>>,
    /// The files of a namespace written a change runs for, each by its namespace and path, with the changes asked of
    /// it after that one, in the order asked. A file of `Save` and one of `Cache` at the same path are two files, so
    /// neither's changes wait on the other's.
    changing: BTreeMap<Changed, VecDeque<Change>>,
    /// The writes it holds, each by the number of the job it runs or will run for it.
    writes: BTreeMap<u64, Held<FileWritten>>,
    /// The removals it holds, each by the number of the job it runs or will run for it.
    removals: BTreeMap<u64, Held<FileRemoved>>,
    /// The staged writes it has numbered and not seen end, each by its number.
    staging: BTreeMap<u64, Stand>,
    /// The listings it holds, each by the number of the job it ran for it.
    listing: BTreeMap<u64, Held<FilesListed>>,
    /// The listings of entries it holds, each by the number of the job it ran for it.
    entries: BTreeMap<u64, Held<EntriesListed>>,
    /// The number of the next job it runs, which also numbers each staged write asked of it.
    next: u64,
}

/// What the file capability is made from: nothing, its host's storage being the host's.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.config")]
pub struct FilesConfig;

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

/// A file of a namespace written, as its changes are run one at a time: its namespace, and its path in it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "aether.files.changed")]
pub struct Changed {
    namespace: Namespace,
    path: FilePath,
}

impl Key for Changed {}

/// What the file capability keeps for a write it runs, or the opening or discarding of a staged write: the file of a
/// namespace written it writes, which runs no other change until it is answered, and the number of the request or the
/// staged write it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.saving")]
pub struct Saving {
    file: Changed,
    number: u64,
}

/// What the file capability keeps for a removal it runs: the file of a namespace written it removes, which runs no
/// other change until it is answered, and which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.erasing")]
pub struct Erasing {
    file: Changed,
    number: u64,
}

/// A change of a file of a namespace written asked while another of it runs, waiting its turn: what it does, and the
/// number its asker is held by.
#[derive(Bound)]
enum Change {
    /// Write `bytes` to the file, as `how` says.
    Write { number: u64, bytes: Bytes, how: Writes },
    /// Remove the file.
    Remove { number: u64 },
    /// Open the staged write `number` of the file.
    Open { number: u64 },
}

/// Where a staged write the file capability has numbered stands.
#[derive(Bound)]
enum Stand {
    /// Asked by `opener`, held: waiting its turn, or opening.
    Asked { held: Held<StagedOpened>, opener: ErasedActorRef },
    /// Open beneath the root as `staged`, its file running no other change until it ends.
    Open { staged: ActorRef<Staged>, file: Changed },
    /// Ended with no one to discard it, and being discarded by the root.
    Discarding,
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
    fn begin(_: FilesConfig) -> Result<Self, Fault> {
        Ok(Self {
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

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Later<FileRead>, Fault> {
        let (held, later) = turn.hold();
        let number = self.number();
        turn.run(&Load::new(read.namespace, read.path), &Reading { number })?;
        self.waiting.insert(number, held);

        Ok(later)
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
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<Later<RangeRead>, Fault> {
        let (held, later) = turn.hold();
        let number = self.number();
        let range = read.range();
        turn.run(&LoadRange::new(read.namespace, read.path, range), &ReadingRange { number })?;
        self.parts.insert(number, held);

        Ok(later)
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

    /// A stat reads no bytes, so it runs on a file of any size and is never refused for the budget for blobs. It is no
    /// change of its file, so it runs at once, beside a change of that file in flight, and finds the file as it was or
    /// as that change left it.
    #[request]
    fn stat(&mut self, stat: StatFile, turn: &mut Turn<'_, Self>) -> Result<Later<FileStat>, Fault> {
        let (held, later) = turn.hold();
        let number = self.number();
        turn.run(&Inspect::new(stat.namespace, stat.path), &Inspecting { number })?;
        self.stats.insert(number, held);

        Ok(later)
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
        // `Save` and `Cache` are the namespaces written, each file of them keyed in the map of changes by its namespace
        // as well as its path. Making another namespace written stops this compiling until it is weighed here.
        match namespace {
            Namespace::Save | Namespace::Cache => {}
            Namespace::Assets | Namespace::Code => return Ok(Reply::Now(FileWritten::ReadOnly)),
        }
        let (held, later) = turn.hold();
        let number = self.number();
        self.writes.insert(number, held);
        self.change(Changed { namespace, path }, Change::Write { number, bytes, how }, turn)?;

        Ok(Reply::Later(later))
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
            Some(Stand::Asked { held, opener }) => self.opened(file, number, Asker { held, opener }, written, turn),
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
        let OpenStaged { namespace, path } = open;
        // As for a write: `Save` and `Cache` are the namespaces written.
        match namespace {
            Namespace::Save | Namespace::Cache => {}
            Namespace::Assets | Namespace::Code => return Ok(Reply::Now(StagedOpened::ReadOnly)),
        }
        let (held, later) = turn.hold();
        let number = self.number();
        self.staging.insert(number, Stand::Asked { held, opener: turn.sender() });
        self.change(Changed { namespace, path }, Change::Open { number }, turn)?;

        Ok(Reply::Later(later))
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((number, file)) = self.open_as(ended.actor()) else {
            return Ok(());
        };

        // A staged write that closed was committed or discarded; one that failed, or ended before it was watched, may
        // have left what it held, so it is discarded before the file's next change runs.
        if matches!(ended.how(), How::Closed) {
            self.staging.remove(&number);
            return self.changed(file, turn);
        }

        self.discard(file, number, turn)
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        let RemoveFile { namespace, path } = remove;
        // As for a write: `Save` and `Cache` are the namespaces written.
        match namespace {
            Namespace::Save | Namespace::Cache => {}
            Namespace::Assets | Namespace::Code => return Ok(Reply::Now(FileRemoved::ReadOnly)),
        }
        let (held, later) = turn.hold();
        let number = self.number();
        self.removals.insert(number, held);
        self.change(Changed { namespace, path }, Change::Remove { number }, turn)?;

        Ok(Reply::Later(later))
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
        if !list.namespace.is_listed() {
            return Ok(Reply::Now(FilesListed::NotListed));
        }
        let (held, later) = turn.hold();
        let number = self.number();
        turn.run(&Scan::new(list.namespace), &Scanning { number })?;
        self.listing.insert(number, held);

        Ok(Reply::Later(later))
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
        let ListEntries { namespace, prefix } = list;
        if !namespace.is_written() {
            return Ok(Reply::Now(EntriesListed::NotListed));
        }
        let (held, later) = turn.hold();
        let number = self.number();
        turn.run(&ScanEntries::new(namespace, prefix), &ScanningEntries { number })?;
        self.entries.insert(number, held);

        Ok(Reply::Later(later))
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

    /// Runs `change` of `file`, or queues it behind the change of it that runs.
    fn change(&mut self, file: Changed, change: Change, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(queued) = self.changing.get_mut(&file) {
            queued.push_back(change);
            return Ok(());
        }
        Self::run(file.clone(), change, turn)?;
        self.changing.insert(file, VecDeque::new());

        Ok(())
    }

    /// The change of `file` that ran is answered: the one asked after it runs only now, so the two never land out of
    /// order; with none waiting, the file leaves the map.
    fn changed(&mut self, file: Changed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(queued) = self.changing.get_mut(&file) else {
            return Ok(());
        };
        let Some(next) = queued.pop_front() else {
            self.changing.remove(&file);
            return Ok(());
        };

        Self::run(file, next, turn)
    }

    /// Runs the job that makes `change` of `file`, in the namespace it is in.
    fn run(file: Changed, change: Change, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Changed { namespace, path } = file.clone();
        match change {
            Change::Write { number, bytes, how } => {
                turn.run(&Save::new(namespace, path, bytes, how), &Saving { file, number })?;
            }
            Change::Remove { number } => {
                turn.run(&Erase::new(namespace, path), &Erasing { file, number })?;
            }
            Change::Open { number } => {
                turn.run(&Stage::open(number, namespace, path), &Saving { file, number })?;
            }
        }

        Ok(())
    }

    /// The number of the staged write open that `actor` is, and its file: none when it is no staged write open.
    fn open_as(&self, actor: ErasedActorRef) -> Option<(u64, Changed)> {
        self.staging.iter().find_map(|(number, stand)| stand.open_as(actor).map(|file| (*number, file.clone())))
    }

    /// Answers `asker` of the staged write `number` of `file`, now its opening is answered `written`: with the staged
    /// write, stood up beneath the root, or with why it did not open, when the file's next change runs.
    fn opened(
        &mut self,
        file: Changed,
        number: u64,
        asker: Asker,
        written: FileWritten,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let refused = match written {
            FileWritten::Written => return self.stand(file, number, asker, turn),
            FileWritten::ReadOnly => StagedOpened::ReadOnly,
            FileWritten::Unavailable => StagedOpened::Unavailable,
            FileWritten::Failed => StagedOpened::Failed,
        };
        turn.answer(asker.held, &refused)?;

        self.changed(file, turn)
    }

    /// Stands the staged write `number` of `file` up beneath the root, watched, and answers `asker` with it.
    fn stand(&mut self, file: Changed, number: u64, asker: Asker, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Asker { held, opener } = asker;
        let Ok(staged) = turn.spawn::<Staged>(&number, StagedConfig::new(number, opener)) else {
            // Nothing stands to write or discard it, so it is discarded here before the file's next change runs.
            turn.answer(held, &StagedOpened::Failed)?;
            return self.discard(file, number, turn);
        };
        turn.watch(staged);
        self.staging.insert(number, Stand::Open { staged, file });
        turn.answer(held, &StagedOpened::Opened { staged })?;

        Ok(())
    }

    /// Discards the staged write `number` of `file`, which nothing else will, and runs the file's next change once it
    /// is answered.
    fn discard(&mut self, file: Changed, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.run(&Stage::discard(number), &Saving { file, number })?;
        self.staging.insert(number, Stand::Discarding);

        Ok(())
    }

    /// The number of the next job it runs, taken.
    const fn number(&mut self) -> u64 {
        let number = self.next;
        self.next += 1;

        number
    }
}

/// Who asked a staged write the root opened: held until it is answered, and the actor that opened it.
struct Asker {
    held: Held<StagedOpened>,
    opener: ErasedActorRef,
}

impl Stand {
    /// The file whose staged write stands open as `actor`: none when it is not that one, or not open.
    fn open_as(&self, actor: ErasedActorRef) -> Option<&Changed> {
        match self {
            Self::Open { staged, file } if ErasedActorRef::from(*staged) == actor => Some(file),
            Self::Asked { .. } | Self::Open { .. } | Self::Discarding => None,
        }
    }
}
