//! The actor that serves the browser's mounts, whose jobs wait on the page (ADR-0032, ADR-0039, ADR-0054).

use super::jobs;
use aethereal_actor::{Actors, Answered, Fault, Forwarded, Reply, Turn, actor};
use aethereal_data::{Encode, Kind, Plain};
use aethereal_files::{
    EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries, ListFiles,
    MountCapabilities, MountCommitStaged, MountDiscardStaged, MountOpenStaged, MountWriteStaged, RangeRead, ReadFile,
    ReadRange, RemoveFile, StatFile, StatUsage, UsageStat, WriteFile, Writes,
};

/// What a [`BrowserMount`] is made from: nothing, as its jobs reach the page through the service its bootstrap serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.browser_mount_config")]
pub struct BrowserMountConfig;

/// Serves each of the browser's four mounts from the page, as an actor that speaks
/// [`FileMount`](aethereal_files::FileMount): the browser begins it beside [`Files`](aethereal_files::Files) and
/// registers it for them (ADR-0032, ADR-0039, ADR-0054).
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
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        let job = jobs::Read { mount: read.mount, path: read.path };

        Ok(Reply::Later(turn.forward_to_job(&job, FileRead::Failed)?))
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        let range = read.range();
        let job = jobs::ReadPart { mount: read.mount, path: read.path, range };

        Ok(Reply::Later(turn.forward_to_job(&job, RangeRead::Failed)?))
    }

    #[request]
    fn stat(&mut self, stat: StatFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        let job = jobs::Stat { mount: stat.mount, path: stat.path };

        Ok(Reply::Later(turn.forward_to_job(&job, FileStat::Failed)?))
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if !MountCapabilities::of(&write.mount).writable {
            return Ok(Reply::Now(FileWritten::ReadOnly));
        }
        let WriteFile { mount, path, bytes, how } = write;
        let job = match how {
            Writes::Whole => jobs::Write::Whole { mount, path, bytes },
            Writes::Append => jobs::Write::Append { mount, path, bytes },
        };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        if !MountCapabilities::of(&remove.mount).writable {
            return Ok(Reply::Now(FileRemoved::ReadOnly));
        }
        let job = jobs::Remove { mount: remove.mount, path: remove.path };

        Ok(Reply::Later(turn.forward_to_job(&job, FileRemoved::Failed)?))
    }

    #[request]
    fn list(&mut self, list: ListFiles, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        if !MountCapabilities::of(&list.mount).listable {
            return Ok(Reply::Now(FilesListed::NotListed));
        }
        let job = jobs::List { mount: list.mount };

        Ok(Reply::Later(turn.forward_to_job(&job, FilesListed::Failed)?))
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries, turn: &mut Turn<'_, Self>) -> Result<Reply<EntriesListed>, Fault> {
        if !MountCapabilities::of(&list.mount).list_entries {
            return Ok(Reply::Now(EntriesListed::NotListed));
        }
        let job = jobs::ListEntries { mount: list.mount, prefix: list.prefix };

        Ok(Reply::Later(turn.forward_to_job(&job, EntriesListed::Failed)?))
    }

    #[request]
    fn stat_usage(&mut self, stat: StatUsage, turn: &mut Turn<'_, Self>) -> Result<Reply<UsageStat>, Fault> {
        if !MountCapabilities::of(&stat.mount).list_entries {
            return Ok(Reply::Now(UsageStat::NotListed));
        }
        let job = jobs::StatUsage { mount: stat.mount, prefix: stat.prefix };

        Ok(Reply::Later(turn.forward_to_job(&job, UsageStat::Failed)?))
    }

    #[request]
    fn open_staged(&mut self, open: MountOpenStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if !MountCapabilities::of(&open.mount).writable {
            return Ok(Reply::Now(FileWritten::ReadOnly));
        }
        let job = jobs::Write::Open { number: open.number, mount: open.mount, path: open.path };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let job = jobs::Write::Part { number: part.number, bytes: part.bytes };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[request]
    fn commit_staged(
        &mut self,
        commit: MountCommitStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let job = jobs::Write::Commit { number: commit.number };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[request]
    fn discard_staged(
        &mut self,
        discard: MountDiscardStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let job = jobs::Write::Discard { number: discard.number };

        Ok(Reply::Later(turn.forward_to_job(&job, FileWritten::Failed)?))
    }

    #[answer(FileRead, RangeRead, FileStat, FileWritten, FileRemoved, FilesListed, EntriesListed, UsageStat)]
    fn was_done<A: Kind + Encode<Actors>>(
        &mut self,
        (answered, forwarded): (Answered<A>, Forwarded<A>),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        forwarded.answer(turn, answered)?;

        Ok(())
    }
}
