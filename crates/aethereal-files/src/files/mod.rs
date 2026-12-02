//! The file capability's root (ADR-0032, ADR-0039, ADR-0054).

#[cfg(test)]
mod tests;

use crate::erase::Erase;
use crate::load::Load;
use crate::load_range::LoadRange;
use crate::save::Save;
use crate::scan::Scan;
use crate::{
    FileRead, FileRemoved, FileWritten, FilesListed, ListFiles, Namespace, RangeRead, ReadFile, ReadRange, RemoveFile,
    WriteFile, Writes,
};
use aethereal_actor::{Answered, Bytes, Fault, Held, Later, Reply, Turn, actor};
use aethereal_data::{Bound, FilePath, Plain};
use std::collections::{BTreeMap, VecDeque};

/// The file capability: reads, writes, removes, and lists files for every other actor, in named namespaces, by path
/// (ADR-0032, ADR-0039, ADR-0054). An actor asks it a [`ReadFile`], a [`ReadRange`], a [`WriteFile`], a
/// [`RemoveFile`], or a [`ListFiles`] at its typed path, `path::<Files>(())`, and is answered a [`FileRead`], a
/// [`RangeRead`], a [`FileWritten`], a [`FileRemoved`], or a [`FilesListed`] once the work is done.
///
/// It holds each request, runs a read, a write, a removal, or a listing for it, and answers it with what that came to;
/// one the host could not run is answered `Failed`. A write or a removal in a namespace that is not written is answered
/// [`FileWritten::ReadOnly`] or [`FileRemoved::ReadOnly`], and a listing of one that is not listed
/// [`FilesListed::NotListed`], in the turn that asks, with no job run.
///
/// It runs one change of a file at a time, a write or a removal: one asked of a file while another of it runs waits
/// until that one is answered, so a file's changes land in the order they were asked, whichever of its threads a host
/// would finish first (ADR-0032, ADR-0039).
#[derive(Bound)]
#[kind(name = "aether.files")]
pub struct Files {
    /// The reads it holds, each by the number of the job it ran for it.
    waiting: BTreeMap<u64, Held<FileRead>>,
    /// The ranged reads it holds, each by the number of the job it ran for it.
    parts: BTreeMap<u64, Held<RangeRead>>,
    /// The files of [`Namespace::Save`] a change runs for, each with the changes asked of it after that one, in the
    /// order asked. `Save` is the one namespace written.
    changing: BTreeMap<FilePath, VecDeque<Change>>,
    /// The writes it holds, each by the number of the job it runs or will run for it.
    writes: BTreeMap<u64, Held<FileWritten>>,
    /// The removals it holds, each by the number of the job it runs or will run for it.
    removals: BTreeMap<u64, Held<FileRemoved>>,
    /// The listings it holds, each by the number of the job it ran for it.
    listing: BTreeMap<u64, Held<FilesListed>>,
    /// The number of the next job it runs.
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

/// What the file capability keeps for a write it runs: the path of the file of [`Namespace::Save`] it writes, which
/// runs no other change until it is answered, and which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.saving")]
pub struct Saving {
    path: FilePath,
    number: u64,
}

/// What the file capability keeps for a removal it runs: the path of the file of [`Namespace::Save`] it removes,
/// which runs no other change until it is answered, and which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.erasing")]
pub struct Erasing {
    path: FilePath,
    number: u64,
}

/// A change of a file of [`Namespace::Save`] asked while another of it runs, waiting its turn: what it does, and the
/// number its asker is held by.
#[derive(Bound)]
enum Change {
    /// Write `bytes` to the file, as `how` says.
    Write { number: u64, bytes: Bytes, how: Writes },
    /// Remove the file.
    Remove { number: u64 },
}

/// What the file capability keeps for a listing it runs: which request it was run for.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.scanning")]
pub struct Scanning {
    number: u64,
}

#[actor]
impl Files {
    fn begin(_: FilesConfig) -> Result<Self, Fault> {
        Ok(Self {
            waiting: BTreeMap::new(),
            parts: BTreeMap::new(),
            changing: BTreeMap::new(),
            writes: BTreeMap::new(),
            removals: BTreeMap::new(),
            listing: BTreeMap::new(),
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

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let WriteFile { namespace, path, bytes, how } = write;
        // `Save` is the one namespace written, so it alone has the map of changes its jobs run in. Making another
        // namespace written stops this compiling until that namespace is given changes of its own.
        match namespace {
            Namespace::Save => {}
            Namespace::Assets | Namespace::Code => return Ok(Reply::Now(FileWritten::ReadOnly)),
        }
        let (held, later) = turn.hold();
        let number = self.number();
        self.writes.insert(number, held);
        self.change(path, Change::Write { number, bytes, how }, turn)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn saved(
        &mut self,
        (answered, Saving { path, number }): (Answered<FileWritten>, Saving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let written = match answered {
            Answered::Yes(written) => written,
            Answered::No(_) => FileWritten::Failed,
        };
        if let Some(held) = self.writes.remove(&number) {
            turn.answer(held, &written)?;
        }

        self.changed(path, turn)
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        let RemoveFile { namespace, path } = remove;
        // As for a write: `Save` is the one namespace written.
        match namespace {
            Namespace::Save => {}
            Namespace::Assets | Namespace::Code => return Ok(Reply::Now(FileRemoved::ReadOnly)),
        }
        let (held, later) = turn.hold();
        let number = self.number();
        self.removals.insert(number, held);
        self.change(path, Change::Remove { number }, turn)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn erased(
        &mut self,
        (answered, Erasing { path, number }): (Answered<FileRemoved>, Erasing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let removed = match answered {
            Answered::Yes(removed) => removed,
            Answered::No(_) => FileRemoved::Failed,
        };
        if let Some(held) = self.removals.remove(&number) {
            turn.answer(held, &removed)?;
        }

        self.changed(path, turn)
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

    /// Runs `change` of the file of [`Namespace::Save`] at `path`, or queues it behind the change of it that runs.
    fn change(&mut self, path: FilePath, change: Change, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(queued) = self.changing.get_mut(&path) {
            queued.push_back(change);
            return Ok(());
        }
        Self::run(path.clone(), change, turn)?;
        self.changing.insert(path, VecDeque::new());

        Ok(())
    }

    /// The change of the file at `path` that ran is answered: the one asked after it runs only now, so the two never
    /// land out of order; with none waiting, the file leaves the map.
    fn changed(&mut self, path: FilePath, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(queued) = self.changing.get_mut(&path) else {
            return Ok(());
        };
        let Some(next) = queued.pop_front() else {
            self.changing.remove(&path);
            return Ok(());
        };

        Self::run(path, next, turn)
    }

    /// Runs the job that makes `change` of the file of [`Namespace::Save`] at `path`.
    fn run(path: FilePath, change: Change, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match change {
            Change::Write { number, bytes, how } => {
                let save = Save::new(Namespace::Save, path.clone(), bytes, how);
                turn.run(&save, &Saving { path, number })?;
            }
            Change::Remove { number } => {
                turn.run(&Erase::new(Namespace::Save, path.clone()), &Erasing { path, number })?;
            }
        }

        Ok(())
    }

    /// The number of the next job it runs, taken.
    const fn number(&mut self) -> u64 {
        let number = self.next;
        self.next += 1;

        number
    }
}
