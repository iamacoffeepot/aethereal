//! The store's root (ADR-0039).

mod launches;
mod shelves;

use crate::jobs::{
    Counted, Counting, Deliver, Delivered, Delivering, Issue, Issued, Issuing, Recall, Recalled, Recalling, Recount,
    Shelve, Shelved, Shelving, Source, Stock, Stocked, Stocking,
};
use crate::record::{ENTRIES_BUDGET_BYTES, NAMES_BUDGET_BYTES, Names, Recorded};
use crate::{
    Binary, CheckIn, CheckInDropped, CheckedIn, Held, Hold, Launch, LaunchCopy, Launched, ListStored, Pin, Pinned,
    Place, Placed, StoreConfig, StoreName, Stored, StoredBinary, Unpin, module_file,
};
use aethereal_actor::Held as Debt;
use aethereal_actor::{Answered, Beginning, Ended, ErasedActorRef, Fault, Later, Level, Turn, actor};
use aethereal_data::Digest;
use aethereal_data::{Bound, Budget, FilePath, Plain, from_bytes};
use launches::Launches;
use shelves::{Admitted, Launchable, Shelves};
use std::collections::{BTreeSet, VecDeque};
use std::mem;

/// The store: keeps binaries checked in from a path on the host's machine, each named by the BLAKE3 hash of its bytes,
/// under names that move to the latest build, pruned to a byte budget (ADR-0039). An actor asks it at its typed path,
/// `path::<Store>(())`: [`CheckIn`], [`CheckInDropped`], [`ListStored`], [`Pin`], [`Unpin`], [`Hold`], [`Launch`], and
/// [`Place`] (ADR-0040). Its bytes are never given back; a launch copy of an entry is, to run, and copies of entries
/// are placed in a launch's `Code`, each removed when its asker ends.
///
/// It reads its index from its host's stockroom as it begins, holding what it is asked until it has. It runs one job
/// of its stockroom at a time, so a removal is done before a later copy of the same bytes, and writes land in the
/// order they were made: check-ins, launch copies, placings, and their removals wait their turn, and the records each change
/// dirties are written together once the job before is done.
#[derive(Bound)]
#[kind(name = "aether.store")]
pub struct Store {
    config: StoreConfig,
    stage: Stage,
}

/// Why the store failed: it could not read its index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.uncounted")]
pub struct Uncounted;

/// Where the store is in beginning.
#[derive(Bound)]
enum Stage {
    /// Its index is being read: what it was asked, in the order asked, waits for it.
    Counting { asks: Vec<Ask> },
    /// Its index is read.
    Open { open: Box<Open> },
}

/// A request the store holds, with what it asked.
#[derive(Bound)]
enum Ask {
    CheckIn { debt: Debt<CheckedIn>, from: Source, name: StoreName },
    List { debt: Debt<Stored>, list: ListStored },
    Pin { debt: Debt<Pinned>, binary: Binary },
    Unpin { debt: Debt<Pinned>, binary: Binary },
    Hold { debt: Debt<Held>, hash: Digest, holder: ErasedActorRef },
    Launch { debt: Debt<Launched>, binary: Binary, asker: ErasedActorRef },
    Place { debt: Debt<Placed>, launch: u64, modules: Vec<Binary>, asker: ErasedActorRef },
}

/// A job of the stockroom waiting for the lane.
#[derive(Bound)]
enum Waiting {
    /// A check-in to `name` of the file `from` names, waiting for its copy.
    CheckIn { debt: Debt<CheckedIn>, from: Source, name: StoreName },
    /// The launch numbered `launch` of the entry `hash`, held already, waiting for its launch copy `copy` and its
    /// `Code`.
    Launch { debt: Debt<Launched>, hash: Digest, copy: LaunchCopy, launch: u64 },
    /// Entries waiting to be placed in the `Code` of the launch numbered `launch`, kept from pruning until copied.
    Place { debt: Debt<Placed>, launch: u64, hashes: Vec<Digest> },
    /// The launch copies and `Code` of an asker that has ended, waiting to be removed.
    Recall { copies: Vec<LaunchCopy>, codes: Vec<u64> },
}

/// The job of the stockroom the store is running.
#[derive(Bound)]
enum Lane {
    /// None.
    Idle,
    /// The copy of the check-in to `name`, which `debt` is answered with.
    Stocking { debt: Debt<CheckedIn>, name: StoreName },
    /// A write.
    Shelving,
    /// The launch copy of `hash` and the `Code` of the launch numbered `launch`, which `debt` is answered with.
    Issuing { debt: Debt<Launched>, hash: Digest, launch: u64 },
    /// The placing of `hashes`, which `debt` is answered with.
    Placing { debt: Debt<Placed>, hashes: Vec<Digest> },
    /// A removal of launch copies.
    Recalling,
}

/// What the store has changed and not yet written.
#[derive(Bound)]
enum Unwritten {
    /// Nothing.
    Clean,
    /// The records of `records`, the removal of `prune`, and the names file.
    Due { records: BTreeSet<Digest>, prune: BTreeSet<Digest> },
}

impl Unwritten {
    /// Notes that the record of `hash` changed.
    fn record(&mut self, hash: Digest) {
        match self {
            Self::Clean => *self = Self::Due { records: BTreeSet::from([hash]), prune: BTreeSet::new() },
            Self::Due { records, .. } => {
                records.insert(hash);
            }
        }
    }

    /// Notes that `hash` is to be removed: its record is not written.
    fn prune(&mut self, hash: Digest) {
        match self {
            Self::Clean => *self = Self::Due { records: BTreeSet::new(), prune: BTreeSet::from([hash]) },
            Self::Due { records, prune } => {
                records.remove(&hash);
                prune.insert(hash);
            }
        }
    }
}

/// The store once its index is read.
#[derive(Bound)]
struct Open {
    shelves: Shelves,
    lane: Lane,
    /// The jobs waiting for the lane, in the order asked.
    queue: VecDeque<Waiting>,
    unwritten: Unwritten,
    launches: Launches,
}

impl Open {
    /// Answers `ask`, or queues it for the lane when it is a check-in.
    fn take(&mut self, ask: Ask, turn: &mut Turn<'_, Store>) -> Result<(), Fault> {
        match ask {
            Ask::CheckIn { debt, from, name } => self.queue.push_back(Waiting::CheckIn { debt, from, name }),
            Ask::List { debt, list } => turn.answer(debt, &self.shelves.stored(list))?,
            Ask::Pin { debt, binary } => self.pin(debt, &binary, true, turn)?,
            Ask::Unpin { debt, binary } => self.pin(debt, &binary, false, turn)?,
            Ask::Hold { debt, hash, holder } => {
                let held = self.shelves.hold(hash, holder);
                if held == Held::Done {
                    turn.watch(holder);
                    self.unwritten.record(hash);
                }
                turn.answer(debt, &held)?;
            }
            Ask::Launch { debt, binary, asker } => self.launch(debt, &binary, asker, turn)?,
            Ask::Place { debt, launch, modules, asker } => self.place(debt, launch, modules, asker, turn)?,
        }

        Ok(())
    }

    /// Holds the entry `binary` names for `asker`, and queues its launch copy for the lane; or answers `debt` that
    /// it is not stored.
    fn launch(
        &mut self,
        debt: Debt<Launched>,
        binary: &Binary,
        asker: ErasedActorRef,
        turn: &mut Turn<'_, Store>,
    ) -> Result<(), Fault> {
        let Launchable::Held { hash, name } = self.shelves.launch(binary, asker) else {
            turn.answer(debt, &Launched::NotStored)?;
            return Ok(());
        };
        turn.watch(asker);
        self.unwritten.record(hash);
        let (copy, launch) = self.launches.hand(asker, &name);
        self.queue.push_back(Waiting::Launch { debt, hash, copy, launch });

        Ok(())
    }

    /// Resolves each binary in `modules` and queues their placing in the `Code` of `asker`'s launch numbered `launch`;
    /// or answers `debt` that the launch is not `asker`'s, or naming each binary not stored, placing none. Each entry
    /// is kept from pruning while queued, not held past its copy.
    fn place(
        &mut self,
        debt: Debt<Placed>,
        launch: u64,
        modules: Vec<Binary>,
        asker: ErasedActorRef,
        turn: &mut Turn<'_, Store>,
    ) -> Result<(), Fault> {
        if !self.launches.is_of(asker, launch) {
            turn.answer(debt, &Placed::NotLaunched)?;
            return Ok(());
        }
        let mut found = Vec::new();
        let mut missing = Vec::new();
        for binary in modules {
            match self.shelves.find(&binary) {
                Some(hash) => found.push(hash),
                None => missing.push(binary),
            }
        }
        if !missing.is_empty() {
            turn.answer(debt, &Placed::NotStored { modules: missing })?;
            return Ok(());
        }
        for hash in &found {
            self.shelves.touch(*hash);
            self.unwritten.record(*hash);
        }
        self.queue.push_back(Waiting::Place { debt, launch, hashes: found });

        Ok(())
    }

    /// Lets go of what `actor`, which has ended, held: its holds, and its launch copies and `Code`, queued for removal.
    fn ended(&mut self, actor: ErasedActorRef) {
        self.shelves.ended(actor);
        let (copies, codes) = self.launches.ended(actor);
        if !copies.is_empty() {
            self.queue.push_back(Waiting::Recall { copies, codes });
        }
    }

    /// Pins the entry `binary` names, or clears its pin, and answers `debt`.
    fn pin(
        &mut self,
        debt: Debt<Pinned>,
        binary: &Binary,
        pinned: bool,
        turn: &mut Turn<'_, Store>,
    ) -> Result<(), Fault> {
        let Some(hash) = self.shelves.set_pin(binary, pinned) else {
            return Ok(turn.answer(debt, &Pinned::NotStored)?);
        };
        self.unwritten.record(hash);
        turn.answer(debt, &Pinned::Done)?;

        Ok(())
    }

    /// Runs the next job of the stockroom when none is running: what is unwritten first, so a removal lands before a
    /// later copy of the same bytes, then the next job waiting.
    fn pump(&mut self, config: StoreConfig, turn: &mut Turn<'_, Store>) -> Result<(), Fault> {
        let is_busy = !matches!(self.lane, Lane::Idle);
        if is_busy {
            return Ok(());
        }
        if let Unwritten::Due { records, prune } = mem::replace(&mut self.unwritten, Unwritten::Clean) {
            let names = self.shelves.names();
            let buffer = Vec::from(turn.buffer(Names::room(names)));
            // The names file is put as a blob, as every name grows it. One the blobs have no room for leaves what is
            // due to be written with the next, and the jobs waiting go on meanwhile.
            match turn.put(Names::write(names, buffer)?) {
                Ok(names) => {
                    let shelve =
                        Shelve { prune: prune.into_iter().collect(), records: self.shelves.records(&records), names };
                    turn.run(&shelve, &Shelving)?;
                    self.lane = Lane::Shelving;
                    return Ok(());
                }
                Err(refused) => {
                    turn.log(Level::Warn, format_args!("the store's names file was not put to write: {refused:?}"));
                    self.unwritten = Unwritten::Due { records, prune };
                }
            }
        }
        let Some(waiting) = self.queue.pop_front() else {
            return Ok(());
        };
        let lane = match waiting {
            Waiting::CheckIn { debt, from, name } => {
                turn.run(&Stock { from, most_file_bytes: config.most_file_bytes }, &Stocking)?;
                Lane::Stocking { debt, name }
            }
            Waiting::Launch { debt, hash, copy, launch } => {
                turn.run(&Issue { hash, copy, launch }, &Issuing)?;
                Lane::Issuing { debt, hash, launch }
            }
            Waiting::Place { debt, launch, hashes } => {
                let unique: Vec<Digest> = hashes.iter().copied().collect::<BTreeSet<Digest>>().into_iter().collect();
                turn.run(&Deliver { launch, hashes: unique }, &Delivering)?;
                Lane::Placing { debt, hashes }
            }
            Waiting::Recall { copies, codes } => {
                turn.run(&Recall { copies, codes }, &Recalling)?;
                Lane::Recalling
            }
        };
        self.lane = lane;

        Ok(())
    }

    /// Answers the check-in whose copy came to `stocked`, fitting it into `most_bytes`.
    fn stocked(&mut self, stocked: Stocked, most_bytes: u64, turn: &mut Turn<'_, Store>) -> Result<(), Fault> {
        let (debt, name) = match mem::replace(&mut self.lane, Lane::Idle) {
            Lane::Stocking { debt, name } => (debt, name),
            // A copy is answered only while it runs, so this is never another job's lane.
            running @ (Lane::Idle | Lane::Shelving | Lane::Issuing { .. } | Lane::Placing { .. } | Lane::Recalling) => {
                self.lane = running;
                return Ok(());
            }
        };
        let checked_in = match stocked {
            Stocked::Copied { hash, bytes } => self.admit(hash, bytes, name, most_bytes),
            Stocked::Missing => CheckedIn::Missing,
            Stocked::NotAFile => CheckedIn::NotAFile,
            Stocked::TooLarge => CheckedIn::TooLarge,
            Stocked::Failed => CheckedIn::Failed,
        };
        turn.answer(debt, &checked_in)?;

        Ok(())
    }

    /// Answers the launch whose copy came to `issued`.
    fn issued(&mut self, issued: Issued, turn: &mut Turn<'_, Store>) -> Result<(), Fault> {
        let (debt, hash, launch) = match mem::replace(&mut self.lane, Lane::Idle) {
            Lane::Issuing { debt, hash, launch } => (debt, hash, launch),
            // A launch copy is answered only while it is made, so this is never another job's lane.
            running
            @ (Lane::Idle | Lane::Stocking { .. } | Lane::Shelving | Lane::Placing { .. } | Lane::Recalling) => {
                self.lane = running;
                return Ok(());
            }
        };
        let launched = match issued {
            Issued::Ready { program, code } => Launched::Ready { program, hash, code, launch },
            Issued::Failed => Launched::Failed,
        };
        turn.answer(debt, &launched)?;

        Ok(())
    }

    /// Answers the placing that came to `delivered`.
    fn delivered(&mut self, delivered: Delivered, turn: &mut Turn<'_, Store>) -> Result<(), Fault> {
        let (debt, hashes) = match mem::replace(&mut self.lane, Lane::Idle) {
            Lane::Placing { debt, hashes } => (debt, hashes),
            // A placing is answered only while it runs, so this is never another job's lane.
            running
            @ (Lane::Idle | Lane::Stocking { .. } | Lane::Shelving | Lane::Issuing { .. } | Lane::Recalling) => {
                self.lane = running;
                return Ok(());
            }
        };
        let placed = match delivered {
            Delivered::Done => {
                let paths = hashes
                    .into_iter()
                    .map(|hash| FilePath::parse(module_file(hash)))
                    .collect::<Result<Vec<FilePath>, _>>();
                paths.map_or(Placed::Failed, |paths| Placed::Ready { paths })
            }
            Delivered::Failed => Placed::Failed,
        };
        turn.answer(debt, &placed)?;

        Ok(())
    }

    /// Every entry queued to be placed in a launch's `Code`, kept from pruning until its copy runs.
    fn placing_hashes(&self) -> BTreeSet<Digest> {
        let mut protected = BTreeSet::new();
        for waiting in &self.queue {
            if let Waiting::Place { hashes, .. } = waiting {
                protected.extend(hashes.iter().copied());
            }
        }

        protected
    }

    /// Fits the copy of `hash` into the index, noting what it changed to write.
    fn admit(&mut self, hash: Digest, bytes: u64, name: StoreName, most_bytes: u64) -> CheckedIn {
        let protected = self.placing_hashes();
        match self.shelves.admit(hash, bytes, name, most_bytes, &protected) {
            Admitted::Stored { fresh, pruned } => {
                self.unwritten.record(hash);
                for gone in pruned {
                    self.unwritten.prune(gone);
                }
                CheckedIn::Stored(StoredBinary { hash, bytes, fresh })
            }
            Admitted::Full => {
                // The copy was new bytes, now in the stockroom and in no entry.
                self.unwritten.prune(hash);
                CheckedIn::Full
            }
        }
    }
}

impl Store {
    /// Answers `ask` once the index is read, or keeps it until then.
    fn take(&mut self, ask: Ask, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &mut self.stage {
            Stage::Counting { asks } => asks.push(ask),
            Stage::Open { open } => {
                open.take(ask, turn)?;
                open.pump(self.config, turn)?;
            }
        }

        Ok(())
    }
}

#[actor]
impl Store {
    fn begin(config: StoreConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.run(&Recount, &Counting)?;

        Ok(Self { config, stage: Stage::Counting { asks: Vec::new() } })
    }

    #[request]
    fn check_in(&mut self, check_in: CheckIn, turn: &mut Turn<'_, Self>) -> Result<Later<CheckedIn>, Fault> {
        let (debt, later) = turn.hold();
        let CheckIn { path, name } = check_in;
        self.take(Ask::CheckIn { debt, from: Source::Path(path), name }, turn)?;

        Ok(later)
    }

    #[request]
    fn check_in_dropped(
        &mut self,
        check_in: CheckInDropped,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<CheckedIn>, Fault> {
        let (debt, later) = turn.hold();
        let CheckInDropped { session, file, name } = check_in;
        self.take(Ask::CheckIn { debt, from: Source::Dropped { session, file }, name }, turn)?;

        Ok(later)
    }

    #[request]
    fn list_stored(&mut self, list: ListStored, turn: &mut Turn<'_, Self>) -> Result<Later<Stored>, Fault> {
        let (debt, later) = turn.hold();
        self.take(Ask::List { debt, list }, turn)?;

        Ok(later)
    }

    #[request]
    fn pin(&mut self, Pin { binary }: Pin, turn: &mut Turn<'_, Self>) -> Result<Later<Pinned>, Fault> {
        let (debt, later) = turn.hold();
        self.take(Ask::Pin { debt, binary }, turn)?;

        Ok(later)
    }

    #[request]
    fn unpin(&mut self, Unpin { binary }: Unpin, turn: &mut Turn<'_, Self>) -> Result<Later<Pinned>, Fault> {
        let (debt, later) = turn.hold();
        self.take(Ask::Unpin { debt, binary }, turn)?;

        Ok(later)
    }

    #[request]
    fn hold(&mut self, Hold { hash }: Hold, turn: &mut Turn<'_, Self>) -> Result<Later<Held>, Fault> {
        let (debt, later) = turn.hold();
        let holder = turn.sender();
        self.take(Ask::Hold { debt, hash, holder }, turn)?;

        Ok(later)
    }

    #[request]
    fn launch(&mut self, Launch { binary }: Launch, turn: &mut Turn<'_, Self>) -> Result<Later<Launched>, Fault> {
        let (debt, later) = turn.hold();
        let asker = turn.sender();
        self.take(Ask::Launch { debt, binary, asker }, turn)?;

        Ok(later)
    }

    #[request]
    fn place(&mut self, Place { launch, modules }: Place, turn: &mut Turn<'_, Self>) -> Result<Later<Placed>, Fault> {
        let (debt, later) = turn.hold();
        let asker = turn.sender();
        self.take(Ask::Place { debt, launch, modules, asker }, turn)?;

        Ok(later)
    }

    /// A holder has ended: its holds go, and its launch copies and `Code` are removed. Nothing is held and no launch
    /// copy handed out while the index is read, as each is taken only once it is.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Stage::Open { open } = &mut self.stage else {
            return Ok(());
        };
        open.ended(ended.actor());
        open.pump(self.config, turn)
    }

    #[answer]
    fn counted(
        &mut self,
        (answered, Counting): (Answered<Counted>, Counting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Counted::Read { entries, names }) = answered else {
            turn.log(Level::Error, format_args!("the store's index was not read: {answered:?}"));
            return Err(Fault::new(&Uncounted)?);
        };
        let entries = from_bytes::<Vec<Recorded>>(turn.read(&entries), &mut Budget::new(ENTRIES_BUDGET_BYTES));
        let names = from_bytes::<Names>(turn.read(&names), &mut Budget::new(NAMES_BUDGET_BYTES));
        let (Ok(entries), Ok(Names { names })) = (entries, names) else {
            turn.log(Level::Error, "the store's index does not read");
            return Err(Fault::new(&Uncounted)?);
        };
        let open = Open {
            shelves: Shelves::rebuilt(entries, names),
            lane: Lane::Idle,
            queue: VecDeque::new(),
            unwritten: Unwritten::Clean,
            launches: Launches::default(),
        };
        let Stage::Counting { asks } = mem::replace(&mut self.stage, Stage::Open { open: Box::new(open) }) else {
            return Ok(());
        };
        for ask in asks {
            self.take(ask, turn)?;
        }

        Ok(())
    }

    #[answer]
    fn stocked(
        &mut self,
        (answered, Stocking): (Answered<Stocked>, Stocking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Open { open } = &mut self.stage else {
            return Ok(());
        };
        let stocked = match answered {
            Answered::Yes(stocked) => stocked,
            Answered::No(_) => Stocked::Failed,
        };
        open.stocked(stocked, self.config.most_bytes, turn)?;
        open.pump(self.config, turn)
    }

    #[answer]
    fn shelved(
        &mut self,
        (answered, Shelving): (Answered<Shelved>, Shelving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Open { open } = &mut self.stage else {
            return Ok(());
        };
        open.lane = Lane::Idle;
        let is_done = matches!(answered, Answered::Yes(Shelved::Done));
        if !is_done {
            // The index stands, and what was due is not put back: a stockroom that keeps failing would be asked again
            // at once, without end. The names file is written whole by every write, so the next sets it right; a
            // record the stockroom missed is set right as its entry next changes, read back older until then; and an
            // entry it did not remove is found by the recount as the store next begins, unnamed, to be pruned again.
            turn.log(Level::Warn, format_args!("the store's stockroom was not all written: {answered:?}"));
        }
        open.pump(self.config, turn)
    }

    #[answer]
    fn issued(
        &mut self,
        (answered, Issuing): (Answered<Issued>, Issuing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Open { open } = &mut self.stage else {
            return Ok(());
        };
        let issued = match answered {
            Answered::Yes(issued) => issued,
            Answered::No(_) => Issued::Failed,
        };
        open.issued(issued, turn)?;
        open.pump(self.config, turn)
    }

    #[answer]
    fn delivered(
        &mut self,
        (answered, Delivering): (Answered<Delivered>, Delivering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Open { open } = &mut self.stage else {
            return Ok(());
        };
        let delivered = match answered {
            Answered::Yes(delivered) => delivered,
            Answered::No(_) => Delivered::Failed,
        };
        open.delivered(delivered, turn)?;
        open.pump(self.config, turn)
    }

    #[answer]
    fn recalled(
        &mut self,
        (answered, Recalling): (Answered<Recalled>, Recalling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Open { open } = &mut self.stage else {
            return Ok(());
        };
        open.lane = Lane::Idle;
        let is_done = matches!(answered, Answered::Yes(Recalled::Done));
        if !is_done {
            // A launch copy or a `Code` left behind is removed as the store next begins.
            turn.log(Level::Warn, format_args!("the store's launch copies were not all removed: {answered:?}"));
        }
        open.pump(self.config, turn)
    }
}
