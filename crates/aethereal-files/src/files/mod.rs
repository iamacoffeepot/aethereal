//! The file capability's root (ADR-0032, ADR-0039, ADR-0054).

mod mounts;
#[cfg(test)]
mod tests;

use crate::staged::StagedConfig;
use crate::{
    EntriesListed, FileMount, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries, ListFiles,
    ListMounts, Mount, MountDiscardStaged, MountOpenStaged, MountRegistered, MountResolved, MountUnregistered,
    MountsListed, OpenStaged, RangeRead, ReadFile, ReadRange, RegisterMount, RemoveFile, ResolveMount, Staged,
    StagedOpened, StatFile, StatUsage, UnregisterMount, UsageStat, WriteFile, Writes,
};
use aethereal_actor::{
    ActorRef, Actors, Answered, Beginning, Bytes, Due, Ended, ErasedActorRef, Fault, Forwarded, Held, How, ProtocolRef,
    Reply, Spawn, Turn, actor,
};
use aethereal_data::{Bound, Encode, FilePath, Key, Kind, KindKey, Plain};
use mounts::{Mounts, Refused};
use std::collections::{BTreeMap, VecDeque};
use std::mem;

/// The file capability: reads, states, writes, removes, and lists files for every other actor, in the mounts registered
/// with it, by path (ADR-0032, ADR-0039, ADR-0054). An actor asks it a [`ReadFile`], a [`ReadRange`], a [`StatFile`], a
/// [`WriteFile`], a [`RemoveFile`], an [`OpenStaged`], a [`ListFiles`], a [`ListEntries`], or a [`StatUsage`] at its
/// typed path, `path::<Files>(())`, and is answered a [`FileRead`], a [`RangeRead`], a [`FileStat`], a [`FileWritten`],
/// a [`FileRemoved`], a [`StagedOpened`], a [`FilesListed`], an [`EntriesListed`], or a [`UsageStat`] once the work is
/// done.
///
/// It holds each request, asks it of the actor registered for the kind of its [`Mount`] with a [`RegisterMount`], and
/// answers it with what that came to; one that could not be done is answered `Failed`. What a mount does not allow is
/// answered in the turn that asks, with nothing asked of its actor: a write, a removal, or a staged write `ReadOnly`, a
/// listing [`FilesListed::NotListed`], a listing of entries [`EntriesListed::NotListed`], and a usage query
/// [`UsageStat::NotListed`]. A mount nothing serves is
/// `Unavailable`. It watches each actor registered, and once one ends serves none of its mounts.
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
    /// The files a change runs for, each by its mount and path, with the changes asked of it after that one, in the
    /// order asked. A file at one path in each of two mounts is two files, so neither's changes wait on the other's.
    changing: BTreeMap<Changed, VecDeque<Change>>,
    /// The writes it runs, each by its number.
    writes: BTreeMap<u64, Held<FileWritten>>,
    /// The removals it runs, each by its number.
    removals: BTreeMap<u64, Held<FileRemoved>>,
    /// The staged writes it has begun to open and not seen end, each by its number.
    staging: BTreeMap<u64, Stand>,
    /// The number of the next request it runs, which names a staged write to the actor it is written through.
    next: u64,
}

/// What the file capability is made from: the mounts it serves from its first turn on, none by default.
#[derive(Debug, Default, Bound)]
#[kind(name = "aether.files.config")]
pub struct FilesConfig {
    /// The mounts its host serves, each through an actor begun before it.
    mounts: Vec<RegisterMount>,
}

impl FilesConfig {
    /// The capability serving `mounts` from its first turn on: no request reaches it before they are registered, as
    /// one could if each were asked for by mail.
    #[must_use]
    pub const fn new(mounts: Vec<RegisterMount>) -> Self {
        Self { mounts }
    }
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
    /// Open beneath the root as `staged`, written through `handler`, its file running no other change until it ends.
    Open { staged: ActorRef<Staged>, file: Changed, handler: ProtocolRef<FileMount> },
    /// Ended with no one to discard it, and being discarded by the root.
    Discarding,
}

/// A staged write the root opens through `handler`: who asked it, held until it is answered, and the actor that opened
/// it.
#[derive(Bound)]
struct Opening {
    held: Held<StagedOpened>,
    opener: ErasedActorRef,
    handler: ProtocolRef<FileMount>,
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
            changing: BTreeMap::new(),
            writes: BTreeMap::new(),
            removals: BTreeMap::new(),
            staging: BTreeMap::new(),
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
    fn resolve_mount(&mut self, resolve: ResolveMount) -> Result<MountResolved, Fault> {
        Ok(self.mounts.resolve(resolve))
    }

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        let Ok(handler) = self.mounts.reads(&read.mount) else {
            return Ok(Reply::Now(FileRead::Unavailable));
        };

        Ok(Reply::Later(turn.forward(handler, &read, FileRead::Failed)?))
    }

    /// A read, a stat, or a listing is answered, as what it was asked of did. One too large to be put within the engine's
    /// budget for blobs, or to be read within its `read_limit`, reaches here unanswered, and is answered as one that
    /// failed.
    #[answer(FileRead, RangeRead, FileStat, FilesListed, EntriesListed, UsageStat)]
    fn found<A: Kind + Encode<Actors>>(
        &mut self,
        (answered, forwarded): (Answered<A>, Forwarded<A>),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        forwarded.answer(turn, answered)?;

        Ok(())
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        let Ok(handler) = self.mounts.reads(&read.mount) else {
            return Ok(Reply::Now(RangeRead::Unavailable));
        };

        Ok(Reply::Later(turn.forward(handler, &read, RangeRead::Failed)?))
    }

    /// A stat reads no bytes, so it runs on a file of any size and is never refused for the budget for blobs. It is no
    /// change of its file, so it runs at once, beside a change of that file in flight, and finds the file as it was or
    /// as that change left it.
    #[request]
    fn stat(&mut self, stat: StatFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        let Ok(handler) = self.mounts.reads(&stat.mount) else {
            return Ok(Reply::Now(FileStat::Unavailable));
        };

        Ok(Reply::Later(turn.forward(handler, &stat, FileStat::Failed)?))
    }

    #[request]
    fn list(&mut self, list: ListFiles, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        let handler = match self.mounts.lists(&list.mount) {
            Ok(handler) => handler,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };

        Ok(Reply::Later(turn.forward(handler, &list, FilesListed::Failed)?))
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries, turn: &mut Turn<'_, Self>) -> Result<Reply<EntriesListed>, Fault> {
        let handler = match self.mounts.lists_entries(&list.mount) {
            Ok(handler) => handler,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };

        Ok(Reply::Later(turn.forward(handler, &list, EntriesListed::Failed)?))
    }

    #[request]
    fn stat_usage(&mut self, stat: StatUsage, turn: &mut Turn<'_, Self>) -> Result<Reply<UsageStat>, Fault> {
        let handler = match self.mounts.lists_entries(&stat.mount) {
            Ok(handler) => handler,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };

        Ok(Reply::Later(turn.forward(handler, &stat, UsageStat::Failed)?))
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let WriteFile { mount, path, bytes, how } = write;
        let handler = match self.mounts.changes(&mount) {
            Ok(handler) => handler,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        self.change(Changed { mount, path }, Change::Write { held, bytes, how }, handler, turn)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn saved(
        &mut self,
        (answered, Saving { file, number }): (Answered<FileWritten>, Saving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let written = answered.unwrap_or(FileWritten::Failed);
        if let Some(held) = self.writes.remove(&number) {
            turn.answer(held, &written)?;
            return self.changed(file, turn);
        }

        // Not a write's: the opening of a staged write, or its discarding.
        match self.staging.remove(&number) {
            Some(Stand::Opening(opening)) => self.opened(file, number, opening, written, turn),
            // No step of a staged write open is the root's, so none answers here; it stands as it was.
            Some(open @ Stand::Open { .. }) => {
                self.staging.insert(number, open);
                Ok(())
            }
            Some(Stand::Discarding) | None => self.changed(file, turn),
        }
    }

    #[request]
    fn open_staged(&mut self, open: OpenStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<StagedOpened>, Fault> {
        let OpenStaged { mount, path } = open;
        let handler = match self.mounts.changes(&mount) {
            Ok(handler) => handler,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        let opener = turn.sender();
        self.change(Changed { mount, path }, Change::Open { held, opener }, handler, turn)?;

        Ok(Reply::Later(later))
    }

    /// A staged write has ended, and its file's next change runs; or an actor that served mounts has, and they are served
    /// no longer. What was asked of that actor the engine answers, as that it ended.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for kind in self.mounts.ended(ended.actor()) {
            self.refuse_waiting(kind, turn)?;
        }
        let Some((number, file, handler)) = self.open_as(ended.actor()) else {
            return Ok(());
        };

        // A staged write that closed was committed or discarded; one that failed, or ended before it was watched, may
        // have left what it held, so it is discarded before the file's next change runs.
        if matches!(ended.how(), How::Closed) {
            self.staging.remove(&number);
            return self.changed(file, turn);
        }

        self.discard(file, number, handler, turn)
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        let RemoveFile { mount, path } = remove;
        let handler = match self.mounts.changes(&mount) {
            Ok(handler) => handler,
            Err(refused) => return Ok(Reply::Now(refused.into())),
        };
        let (held, later) = turn.hold();
        self.change(Changed { mount, path }, Change::Remove { held }, handler, turn)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn erased(
        &mut self,
        (answered, Erasing { file, number }): (Answered<FileRemoved>, Erasing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let removed = answered.unwrap_or(FileRemoved::Failed);
        if let Some(held) = self.removals.remove(&number) {
            turn.answer(held, &removed)?;
        }

        self.changed(file, turn)
    }
}

impl Files {
    /// Runs `change` of `file` through `handler`, or queues it behind the change of it that runs.
    fn change(
        &mut self,
        file: Changed,
        change: Change,
        handler: ProtocolRef<FileMount>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(queued) = self.changing.get_mut(&file) {
            queued.push_back(change);
            return Ok(());
        }
        self.run(file.clone(), change, handler, turn)?;
        self.changing.insert(file, VecDeque::new());

        Ok(())
    }

    /// The change of `file` that ran is answered: the one asked after it runs only now, so the two never land out of
    /// order; with none waiting, the file leaves the map. The actor a change is asked of is found as it runs, so one
    /// its mount no longer takes is refused, and the one after it runs.
    fn changed(&mut self, file: Changed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while let Some(next) = self.changing.get_mut(&file).and_then(VecDeque::pop_front) {
            match self.mounts.changes(&file.mount) {
                Ok(handler) => return self.run(file, next, handler, turn),
                Err(refused) => Self::refuse(next, refused, turn)?,
            }
        }
        self.changing.remove(&file);

        Ok(())
    }

    /// Runs `change` of `file` through `handler`. What it asks is due `Never`, whatever its asker's deadline: the
    /// file's next change waits until this one is done, not until its asker has given up on it.
    fn run(
        &mut self,
        file: Changed,
        change: Change,
        handler: ProtocolRef<FileMount>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let number = self.number();
        let Changed { mount, path } = file.clone();
        match change {
            Change::Write { held, bytes, how } => {
                let write = WriteFile { mount, path, bytes, how };
                turn.to(handler).within(Due::Never).ask(&write, &Saving { file, number })?;
                self.writes.insert(number, held);
            }
            Change::Remove { held } => {
                let remove = RemoveFile { mount, path };
                turn.to(handler).within(Due::Never).ask(&remove, &Erasing { file, number })?;
                self.removals.insert(number, held);
            }
            Change::Open { held, opener } => {
                let open = MountOpenStaged { number, mount, path };
                turn.to(handler).within(Due::Never).ask(&open, &Saving { file, number })?;
                self.staging.insert(number, Stand::Opening(Opening { held, opener, handler }));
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

    /// The staged write open that `actor` is: its number, its file, and the actor it is written through; none when it
    /// is no staged write open.
    fn open_as(&self, actor: ErasedActorRef) -> Option<(u64, Changed, ProtocolRef<FileMount>)> {
        self.staging.iter().find_map(|(number, stand)| match stand {
            Stand::Open { staged, file, handler } if ErasedActorRef::from(*staged) == actor => {
                Some((*number, file.clone(), *handler))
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
        let Opening { held, opener, handler } = opening;
        let Ok(staged) = turn.spawn::<Staged>(&number, StagedConfig::new(number, opener, handler)) else {
            // Nothing stands to write or discard it, so it is discarded here before the file's next change runs.
            turn.answer(held, &StagedOpened::Failed)?;
            return self.discard(file, number, handler, turn);
        };
        turn.watch(staged);
        self.staging.insert(number, Stand::Open { staged, file, handler });
        turn.answer(held, &StagedOpened::Opened { staged })?;

        Ok(())
    }

    /// Discards the staged write `number` of `file`, which nothing else will, through the actor it was written through,
    /// and runs the file's next change once that is answered.
    fn discard(
        &mut self,
        file: Changed,
        number: u64,
        handler: ProtocolRef<FileMount>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(handler).within(Due::Never).ask(&MountDiscardStaged { number }, &Saving { file, number })?;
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
