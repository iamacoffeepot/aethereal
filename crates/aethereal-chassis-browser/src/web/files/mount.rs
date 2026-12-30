//! The browser's mount of every namespace, whose jobs wait on the page (ADR-0032, ADR-0039, ADR-0054).

use super::jobs::{List, ListEntries, Read, ReadPart, Remove, Stat, Write};
use aethereal_actor::{Actors, Answered, Fault, Held, Reply, Turn, actor};
use aethereal_data::{Bound, Encode, Kind, Plain};
use aethereal_files::{
    EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, MountCapabilities, MountCommitStaged,
    MountDiscardStaged, MountList, MountListEntries, MountOpenStaged, MountRead, MountReadRange, MountRemove,
    MountStat, MountWrite, MountWriteStaged, RangeRead, Writes,
};

/// What a [`BrowserMount`] is made from: nothing, as its jobs reach the page through the service its bootstrap serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.browser_mount_config")]
pub struct BrowserMountConfig;

/// Serves every namespace from the page, as an actor that speaks [`FileMount`](aethereal_files::FileMount): the browser
/// begins it beside [`Files`](aethereal_files::Files) and mounts the namespaces through it (ADR-0032, ADR-0039,
/// ADR-0054).
///
/// Everything a page does with a file is a promise, so it runs a job for each request, as many at once as are asked,
/// and answers the request as its job is answered. A write replaces its file whole as the page closes its stream, and a
/// staged write is one stream, held by what the jobs reach the page through until it is committed or discarded.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.browser_mount")]
pub struct BrowserMount;

/// What the mount keeps for a read: its request, held until its job is answered.
#[derive(Bound)]
#[kind(name = "aether.files.page_reading")]
pub struct Reading(Held<FileRead>);

/// What the mount keeps for a ranged read: its request, held until its job is answered.
#[derive(Bound)]
#[kind(name = "aether.files.page_reading_range")]
pub struct ReadingRange(Held<RangeRead>);

/// What the mount keeps for a stat: its request, held until its job is answered.
#[derive(Bound)]
#[kind(name = "aether.files.page_stating")]
pub struct Stating(Held<FileStat>);

/// What the mount keeps for a write, or a step of a staged write: its request, held until its job is answered.
#[derive(Bound)]
#[kind(name = "aether.files.page_writing")]
pub struct Writing(Held<FileWritten>);

/// What the mount keeps for a removal: its request, held until its job is answered.
#[derive(Bound)]
#[kind(name = "aether.files.page_removing")]
pub struct Removing(Held<FileRemoved>);

/// What the mount keeps for a listing: its request, held until its job is answered.
#[derive(Bound)]
#[kind(name = "aether.files.page_listing")]
pub struct Listing(Held<FilesListed>);

/// What the mount keeps for a listing of entries: its request, held until its job is answered.
#[derive(Bound)]
#[kind(name = "aether.files.page_listing_entries")]
pub struct ListingEntries(Held<EntriesListed>);

#[actor]
impl BrowserMount {
    fn begin(_: BrowserMountConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn read(&mut self, read: MountRead, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        let Some(namespace) = read.mount.as_namespace() else {
            return Ok(Reply::Now(FileRead::Unavailable));
        };
        let job = Read { namespace, path: read.path };
        let (held, later) = turn.hold();
        turn.run(&job, &Reading(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn read_range(&mut self, read: MountReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        let Some(namespace) = read.mount.as_namespace() else {
            return Ok(Reply::Now(RangeRead::Unavailable));
        };
        let job = ReadPart { namespace, path: read.path, range: read.range };
        let (held, later) = turn.hold();
        turn.run(&job, &ReadingRange(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn stat(&mut self, stat: MountStat, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        let Some(namespace) = stat.mount.as_namespace() else {
            return Ok(Reply::Now(FileStat::Unavailable));
        };
        let job = Stat { namespace, path: stat.path };
        let (held, later) = turn.hold();
        turn.run(&job, &Stating(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn write(&mut self, write: MountWrite, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let Some(namespace) = write.mount.as_namespace() else {
            return Ok(Reply::Now(FileWritten::Unavailable));
        };
        if !MountCapabilities::of(namespace).writable {
            return Ok(Reply::Now(FileWritten::ReadOnly));
        }
        let MountWrite { path, bytes, how, .. } = write;
        let job = match how {
            Writes::Whole => Write::Whole { namespace, path, bytes },
            Writes::Append => Write::Append { namespace, path, bytes },
        };
        let (held, later) = turn.hold();
        turn.run(&job, &Writing(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn remove(&mut self, remove: MountRemove, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        let Some(namespace) = remove.mount.as_namespace() else {
            return Ok(Reply::Now(FileRemoved::Unavailable));
        };
        if !MountCapabilities::of(namespace).writable {
            return Ok(Reply::Now(FileRemoved::ReadOnly));
        }
        let job = Remove { namespace, path: remove.path };
        let (held, later) = turn.hold();
        turn.run(&job, &Removing(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn list(&mut self, list: MountList, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        let Some(namespace) = list.mount.as_namespace() else {
            return Ok(Reply::Now(FilesListed::Unavailable));
        };
        if !MountCapabilities::of(namespace).listable {
            return Ok(Reply::Now(FilesListed::NotListed));
        }
        let job = List { namespace };
        let (held, later) = turn.hold();
        turn.run(&job, &Listing(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn list_entries(
        &mut self,
        list: MountListEntries,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EntriesListed>, Fault> {
        let Some(namespace) = list.mount.as_namespace() else {
            return Ok(Reply::Now(EntriesListed::Unavailable));
        };
        if !MountCapabilities::of(namespace).list_entries {
            return Ok(Reply::Now(EntriesListed::NotListed));
        }
        let job = ListEntries { namespace, prefix: list.prefix };
        let (held, later) = turn.hold();
        turn.run(&job, &ListingEntries(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn open_staged(&mut self, open: MountOpenStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let Some(namespace) = open.mount.as_namespace() else {
            return Ok(Reply::Now(FileWritten::Unavailable));
        };
        if !MountCapabilities::of(namespace).writable {
            return Ok(Reply::Now(FileWritten::ReadOnly));
        }
        let job = Write::Open { number: open.number, namespace, path: open.path };
        let (held, later) = turn.hold();
        turn.run(&job, &Writing(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let job = Write::Part { number: part.number, bytes: part.bytes };
        let (held, later) = turn.hold();
        turn.run(&job, &Writing(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn commit_staged(
        &mut self,
        commit: MountCommitStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let job = Write::Commit { number: commit.number };
        let (held, later) = turn.hold();
        turn.run(&job, &Writing(held))?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn discard_staged(
        &mut self,
        discard: MountDiscardStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let job = Write::Discard { number: discard.number };
        let (held, later) = turn.hold();
        turn.run(&job, &Writing(held))?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn was_read(
        &mut self,
        (answered, Reading(held)): (Answered<FileRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        settle(answered, held, FileRead::Failed, turn)
    }

    #[answer]
    fn was_read_range(
        &mut self,
        (answered, ReadingRange(held)): (Answered<RangeRead>, ReadingRange),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        settle(answered, held, RangeRead::Failed, turn)
    }

    #[answer]
    fn was_stated(
        &mut self,
        (answered, Stating(held)): (Answered<FileStat>, Stating),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        settle(answered, held, FileStat::Failed, turn)
    }

    #[answer]
    fn was_written(
        &mut self,
        (answered, Writing(held)): (Answered<FileWritten>, Writing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        settle(answered, held, FileWritten::Failed, turn)
    }

    #[answer]
    fn was_removed(
        &mut self,
        (answered, Removing(held)): (Answered<FileRemoved>, Removing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        settle(answered, held, FileRemoved::Failed, turn)
    }

    #[answer]
    fn was_listed(
        &mut self,
        (answered, Listing(held)): (Answered<FilesListed>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        settle(answered, held, FilesListed::Failed, turn)
    }

    #[answer]
    fn were_entries_listed(
        &mut self,
        (answered, ListingEntries(held)): (Answered<EntriesListed>, ListingEntries),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        settle(answered, held, EntriesListed::Failed, turn)
    }
}

/// Answers the request `held` with what its job answered, or `failed` when it answered nothing.
fn settle<A: Kind + Encode<Actors>>(
    answered: Answered<A>,
    held: Held<A>,
    failed: A,
    turn: &mut Turn<'_, BrowserMount>,
) -> Result<(), Fault> {
    let answer = match answered {
        Answered::Yes(answer) => answer,
        Answered::No(_) => failed,
    };
    turn.answer(held, &answer)?;

    Ok(())
}
