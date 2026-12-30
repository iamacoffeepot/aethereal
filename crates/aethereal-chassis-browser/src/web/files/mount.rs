//! The browser's mount of every namespace, whose jobs wait on the page (ADR-0032, ADR-0039, ADR-0054).

use super::jobs::{List, ListEntries, Read, ReadPart, Remove, Stat, Write};
use aethereal_actor::{Actors, Answered, Fault, Forwarded, Reply, Turn, actor};
use aethereal_data::{Encode, Kind, Plain};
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

        Ok(Reply::Later(turn.forward_to_job(&job, FileRead::Failed)?))
    }

    #[request]
    fn read_range(&mut self, read: MountReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        let Some(namespace) = read.mount.as_namespace() else {
            return Ok(Reply::Now(RangeRead::Unavailable));
        };
        let job = ReadPart { namespace, path: read.path, range: read.range };

        Ok(Reply::Later(turn.forward_to_job(&job, RangeRead::Failed)?))
    }

    #[request]
    fn stat(&mut self, stat: MountStat, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        let Some(namespace) = stat.mount.as_namespace() else {
            return Ok(Reply::Now(FileStat::Unavailable));
        };
        let job = Stat { namespace, path: stat.path };

        Ok(Reply::Later(turn.forward_to_job(&job, FileStat::Failed)?))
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

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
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

        Ok(Reply::Later(turn.forward_to_job(&job, FileRemoved::Failed)?))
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

        Ok(Reply::Later(turn.forward_to_job(&job, FilesListed::Failed)?))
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

        Ok(Reply::Later(turn.forward_to_job(&job, EntriesListed::Failed)?))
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

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let job = Write::Part { number: part.number, bytes: part.bytes };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[request]
    fn commit_staged(
        &mut self,
        commit: MountCommitStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let job = Write::Commit { number: commit.number };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[request]
    fn discard_staged(
        &mut self,
        discard: MountDiscardStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let job = Write::Discard { number: discard.number };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[answer(FileRead, RangeRead, FileStat, FileWritten, FileRemoved, FilesListed, EntriesListed)]
    fn was_done<A: Kind + Encode<Actors>>(
        &mut self,
        (answered, forwarded): (Answered<A>, Forwarded<A>),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        forwarded.answer(turn, answered)?;

        Ok(())
    }
}
