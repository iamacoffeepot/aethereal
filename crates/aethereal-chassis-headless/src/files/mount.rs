//! The actor that serves the native host's mounts, and the workers it hands its requests out to (ADR-0032, ADR-0072).

use super::directories::DirectoriesConfig;
use super::staging::{Staging, Stagings};
use super::worker::{DiskWorker, DiskWorkerConfig, StageOnDisk, StagingStep};
use aethereal_actor::{
    ActorRef, Actors, Answered, Beginning, Due, Ended, ErasedActorRef, Fault, Forwarded, Handle, Held, Reply, Spawn,
    Turn, Unanswered, actor,
};
use aethereal_data::{Bound, Encode, Kind};
use aethereal_files::{
    EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries, ListFiles,
    MountCapabilities, MountCommitStaged, MountDiscardStaged, MountOpenStaged, MountWriteStaged, RangeRead, ReadFile,
    ReadRange, RemoveFile, StatFile, StatUsage, UsageStat, WriteFile,
};
use std::collections::{BTreeSet, VecDeque};

/// Serves each of the host's four mounts from a directory of its disk, as an actor that speaks
/// [`FileMount`](aethereal_files::FileMount): the host begins it beside [`Files`](aethereal_files::Files) and registers
/// it for them (ADR-0032, ADR-0039, ADR-0054).
///
/// Nothing it does waits on the disk. It hands each request to one of its blocking workers that is idle, making them as
/// they are first needed up to as many as its config says, and keeps the rest in the order asked until one is, so as
/// many files are read at once as it has workers and a slow one holds up no other. It has one request with a worker at
/// a time, so none is dropped from a worker's bounded inbox (ADR-0072). A worker that ends is replaced, and what it was
/// asked is answered failed.
///
/// A write goes to a sibling of its file, synced, and renamed over the file, so a reader sees the file as it was or as
/// it is written, never half of it. An append is written after the file's end where it is, and synced before it is
/// answered. A removal unlinks the file and syncs its directory before it is answered. A staged write is written to a
/// sibling of its file part by part, one step of it at a time, and synced and renamed over the file as it is committed;
/// as the mount ends, the sibling of each still open is removed.
///
/// It checks what a mount allows, as `Files` does before it asks, since an actor that holds it could ask it directly.
#[derive(Bound)]
#[kind(name = "aether.files.directories_mount")]
pub struct DirectoriesMount {
    config: DirectoriesConfig,
    /// How many workers it has made, which numbers the next.
    made: u64,
    /// How many of them have not ended.
    live: u32,
    /// The workers with nothing asked of them.
    idle: Vec<ActorRef<DiskWorker>>,
    /// What waits for a worker, in the order asked.
    waiting: VecDeque<Work>,
    /// The staged writes a worker does a step of, by number.
    stepping: BTreeSet<u64>,
    stagings: Handle<Stagings>,
}

/// A request waiting for a worker, for its asker, held until it is answered.
#[derive(Bound)]
enum Work {
    Read {
        held: Held<FileRead>,
        read: ReadFile,
    },
    ReadRange {
        held: Held<RangeRead>,
        read: ReadRange,
    },
    Stat {
        held: Held<FileStat>,
        stat: StatFile,
    },
    Write {
        held: Held<FileWritten>,
        write: WriteFile,
    },
    Remove {
        held: Held<FileRemoved>,
        remove: RemoveFile,
    },
    List {
        held: Held<FilesListed>,
        list: ListFiles,
    },
    ListEntries {
        held: Held<EntriesListed>,
        list: ListEntries,
    },
    StatUsage {
        held: Held<UsageStat>,
        stat: StatUsage,
    },
    /// Opens a staged write.
    Open {
        held: Held<FileWritten>,
        staging: Staging,
    },
    /// Does `step` of the staged write `number`, which was opened before.
    Step {
        held: Held<FileWritten>,
        number: u64,
        step: StagingStep,
    },
}

impl Work {
    /// The staged write it is a step of: none for any other request.
    const fn staged(&self) -> Option<u64> {
        match self {
            Self::Open { staging, .. } => Some(staging.number),
            Self::Step { number, .. } => Some(*number),
            Self::Read { .. }
            | Self::ReadRange { .. }
            | Self::Stat { .. }
            | Self::Write { .. }
            | Self::Remove { .. }
            | Self::List { .. }
            | Self::ListEntries { .. }
            | Self::StatUsage { .. } => None,
        }
    }
}

/// What the mount keeps for a write a worker does beside its request: the worker, and what it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
pub struct Writing {
    worker: ActorRef<DiskWorker>,
    of: Written,
}

/// What a worker writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Written {
    /// A file, whole or at its end.
    File,
    /// A step of the staged write `number`, which is as `then` says once the step is answered.
    Step { number: u64, then: Then },
}

/// What a staged write is once a step of it has been answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Then {
    /// Open when the step was written, and otherwise not: its opening.
    OpenIfWritten,
    /// Open, whatever became of the step: a part.
    Open,
    /// Ended, whatever became of the step: a commit or a discard.
    Ended,
}

impl Then {
    /// What a staged write is after `step`.
    const fn after(step: &StagingStep) -> Self {
        match step {
            StagingStep::Open => Self::OpenIfWritten,
            StagingStep::Part { .. } => Self::Open,
            StagingStep::Commit | StagingStep::Discard => Self::Ended,
        }
    }

    /// Whether it is open, its step answered as written when `is_written`.
    const fn is_open(self, is_written: bool) -> bool {
        match self {
            Self::OpenIfWritten => is_written,
            Self::Open => true,
            Self::Ended => false,
        }
    }
}

#[actor(spawns(DiskWorker))]
impl DirectoriesMount {
    fn begin(config: DirectoriesConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let stagings = turn.keep(Stagings::new(config.directories.clone()))?;

        Ok(Self {
            made: 0,
            live: 0,
            idle: Vec::new(),
            waiting: VecDeque::new(),
            stepping: BTreeSet::new(),
            stagings,
            config,
        })
    }

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        let (held, later) = turn.hold();
        self.enlist(Work::Read { held, read }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        let (held, later) = turn.hold();
        self.enlist(Work::ReadRange { held, read }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn stat(&mut self, stat: StatFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        let (held, later) = turn.hold();
        self.enlist(Work::Stat { held, stat }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        if !MountCapabilities::of(&write.mount).writable {
            return Ok(Reply::Now(FileWritten::ReadOnly));
        }
        let (held, later) = turn.hold();
        self.enlist(Work::Write { held, write }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        if !MountCapabilities::of(&remove.mount).writable {
            return Ok(Reply::Now(FileRemoved::ReadOnly));
        }
        let (held, later) = turn.hold();
        self.enlist(Work::Remove { held, remove }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn list(&mut self, list: ListFiles, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        if !MountCapabilities::of(&list.mount).listable {
            return Ok(Reply::Now(FilesListed::NotListed));
        }
        let (held, later) = turn.hold();
        self.enlist(Work::List { held, list }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries, turn: &mut Turn<'_, Self>) -> Result<Reply<EntriesListed>, Fault> {
        if !MountCapabilities::of(&list.mount).list_entries {
            return Ok(Reply::Now(EntriesListed::NotListed));
        }
        let (held, later) = turn.hold();
        self.enlist(Work::ListEntries { held, list }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn stat_usage(&mut self, stat: StatUsage, turn: &mut Turn<'_, Self>) -> Result<Reply<UsageStat>, Fault> {
        if !MountCapabilities::of(&stat.mount).list_entries {
            return Ok(Reply::Now(UsageStat::NotListed));
        }
        let (held, later) = turn.hold();
        self.enlist(Work::StatUsage { held, stat }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn open_staged(&mut self, open: MountOpenStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let MountOpenStaged { number, mount, path } = open;
        if !MountCapabilities::of(&mount).writable {
            return Ok(Reply::Now(FileWritten::ReadOnly));
        }
        let (held, later) = turn.hold();
        self.enlist(Work::Open { held, staging: Staging { number, mount, path } }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let MountWriteStaged { number, bytes } = part;

        self.step(number, StagingStep::Part { bytes }, turn)
    }

    #[request]
    fn commit_staged(
        &mut self,
        commit: MountCommitStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        self.step(commit.number, StagingStep::Commit, turn)
    }

    #[request]
    fn discard_staged(
        &mut self,
        discard: MountDiscardStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        self.step(discard.number, StagingStep::Discard, turn)
    }

    /// A worker has answered: its request is answered as it did. A listing larger than the engine's `read_limit` reaches
    /// here unreadable, and is answered as one that failed.
    #[answer(FileRead, RangeRead, FileStat, FileRemoved, FilesListed, EntriesListed, UsageStat)]
    fn was_done<A: Kind + Encode<Actors>>(
        &mut self,
        (answered, forwarded): (Answered<A>, Forwarded<A, ActorRef<DiskWorker>>),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_gone = is_gone(&answered);
        let worker = forwarded.answer(turn, answered)?;

        self.settle(worker, is_gone, turn)
    }

    #[answer]
    fn was_written(
        &mut self,
        (answered, forwarded): (Answered<FileWritten>, Forwarded<FileWritten, Writing>),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_gone = is_gone(&answered);
        let is_written = matches!(answered, Answered::Yes(FileWritten::Written));
        let Writing { worker, of } = forwarded.answer(turn, answered)?;
        if let Written::Step { number, then } = of {
            self.stepping.remove(&number);
            if !then.is_open(is_written) {
                turn.open(&mut self.stagings)?.forget(number);
            }
        }

        self.settle(worker, is_gone, turn)
    }

    /// A worker has ended, as one whose turn panicked does: another is made in its place when a request needs it.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.idle.retain(|worker| ErasedActorRef::from(*worker) != ended.actor());
        self.live = self.live.saturating_sub(1);

        self.hand_out(turn)
    }
}

impl DirectoriesMount {
    /// Whether a worker can take a request: one is idle, or one more may be made.
    const fn has_room(&self) -> bool {
        !self.idle.is_empty() || self.live < self.config.workers
    }

    /// A worker with nothing asked of it: the one idle for the least time, or a new one. A worker is made as a request
    /// first needs it, never as the mount begins, since it watches the mount, which is not live until it has begun.
    fn free_worker(&mut self, turn: &mut Turn<'_, Self>) -> Result<ActorRef<DiskWorker>, Fault> {
        if let Some(worker) = self.idle.pop() {
            return Ok(worker);
        }
        let number = self.made;
        let DirectoriesConfig { directories, most_bytes, .. } = &self.config;
        let config = DiskWorkerConfig { number, directories: directories.clone(), most_bytes: *most_bytes };
        let worker = turn.spawn::<DiskWorker>(&number, config).map_err(|_| Fault::bare::<DiskWorkerConfig>())?;
        turn.watch(worker);
        self.made += 1;
        self.live += 1;

        Ok(worker)
    }

    /// Does `step` of the staged write `number`, for the asker of the request the turn handles.
    fn step(&mut self, number: u64, step: StagingStep, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let (held, later) = turn.hold();
        self.enlist(Work::Step { held, number, step }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Keeps `work` behind what waits already, and hands out what the idle workers can take.
    fn enlist(&mut self, work: Work, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.waiting.push_back(work);

        self.hand_out(turn)
    }

    /// Hands each request waiting that may run to a worker, in the order asked, while one can take it.
    fn hand_out(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while self.has_room() {
            let Some(work) = self.next_work() else {
                return Ok(());
            };
            let worker = self.free_worker(turn)?;
            self.hand(work, worker, turn)?;
        }

        Ok(())
    }

    /// The first request waiting that may run, taken: a step of a staged write waits while another step of it runs, so
    /// its steps are done in the order asked, whichever workers do them.
    fn next_work(&mut self) -> Option<Work> {
        let stepping = &self.stepping;
        let is_free = |work: &Work| work.staged().is_none_or(|number| !stepping.contains(&number));
        let at = self.waiting.iter().position(is_free)?;

        self.waiting.remove(at)
    }

    /// Asks `worker` to do `work`. It is due `Never`, whatever its asker's deadline: a worker is idle again once it has
    /// answered, not once its asker has given up on it (ADR-0041).
    fn hand(&mut self, work: Work, worker: ActorRef<DiskWorker>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match work {
            Work::Read { held, read } => {
                turn.to(worker).within(Due::Never).ask(&read, &Forwarded::new(held, FileRead::Failed, worker))?;
            }
            Work::ReadRange { held, read } => {
                turn.to(worker).within(Due::Never).ask(&read, &Forwarded::new(held, RangeRead::Failed, worker))?;
            }
            Work::Stat { held, stat } => {
                turn.to(worker).within(Due::Never).ask(&stat, &Forwarded::new(held, FileStat::Failed, worker))?;
            }
            Work::Write { held, write } => {
                let writing = Writing { worker, of: Written::File };
                let forwarded = Forwarded::new(held, FileWritten::Failed, writing);
                turn.to(worker).within(Due::Never).ask(&write, &forwarded)?;
            }
            Work::Remove { held, remove } => {
                turn.to(worker).within(Due::Never).ask(&remove, &Forwarded::new(held, FileRemoved::Failed, worker))?;
            }
            Work::List { held, list } => {
                turn.to(worker).within(Due::Never).ask(&list, &Forwarded::new(held, FilesListed::Failed, worker))?;
            }
            Work::ListEntries { held, list } => {
                turn.to(worker).within(Due::Never).ask(&list, &Forwarded::new(held, EntriesListed::Failed, worker))?;
            }
            Work::StatUsage { held, stat } => {
                turn.to(worker).within(Due::Never).ask(&stat, &Forwarded::new(held, UsageStat::Failed, worker))?;
            }
            Work::Open { held, staging } => {
                turn.open(&mut self.stagings)?.insert(staging.clone());
                self.hand_step(held, &StageOnDisk { staging, step: StagingStep::Open }, worker, turn)?;
            }
            Work::Step { held, number, step } => {
                let Some(staging) = turn.open(&mut self.stagings)?.get(number).cloned() else {
                    self.idle.push(worker);
                    turn.answer(held, &unopened(&step))?;
                    return Ok(());
                };
                self.hand_step(held, &StageOnDisk { staging, step }, worker, turn)?;
            }
        }

        Ok(())
    }

    /// Asks `worker` to do the step `stage`, and no worker another step of its staged write until it is answered.
    fn hand_step(
        &mut self,
        held: Held<FileWritten>,
        stage: &StageOnDisk,
        worker: ActorRef<DiskWorker>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let number = stage.staging.number;
        let writing = Writing { worker, of: Written::Step { number, then: Then::after(&stage.step) } };
        let forwarded = Forwarded::new(held, FileWritten::Failed, writing);
        turn.to(worker).within(Due::Never).ask(stage, &forwarded)?;
        self.stepping.insert(number);

        Ok(())
    }

    /// Hands `worker`, whose request is answered, what waits. One that `is_gone` takes nothing more, and is replaced once
    /// its ending is shown.
    fn settle(&mut self, worker: ActorRef<DiskWorker>, is_gone: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !is_gone {
            self.idle.push(worker);
        }

        self.hand_out(turn)
    }
}

/// Whether the worker that was to answer has ended instead.
const fn is_gone<A>(answered: &Answered<A>) -> bool {
    matches!(answered, Answered::No(Unanswered::Ended | Unanswered::Failed))
}

/// What `step` of a staged write that is not open comes to: one discarded is discarded already, and any other fails.
const fn unopened(step: &StagingStep) -> FileWritten {
    match step {
        StagingStep::Discard => FileWritten::Written,
        StagingStep::Open | StagingStep::Part { .. } | StagingStep::Commit => FileWritten::Failed,
    }
}
