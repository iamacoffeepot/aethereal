//! A view's runner: the thin sync coordinator beneath the reactors' root that keeps one view, buffers queries and
//! interleaves catch-up with bounded query batches, manages snapshot I/O jobs, and delegates all WebAssembly execution
//! to private blocking [`ViewWorker`] children on the host's blocking crew (ADR-0065, §6, ADR-0072).

mod version;
mod watch;
mod worker;

use super::compiler::{ViewBundleCompiled, ViewBundleCompiler};
use super::executor::{ViewBundleCode, ViewCompiler};
use super::mail::{
    Advance, Deploy, QueryView, Retire, Swap, UnwatchView, ViewFaulted, ViewQueried, ViewReached, ViewSwapped,
    ViewUpdated, ViewWarmed, ViewWatched, WatchView,
};
use super::settings::ViewConfig;
use super::snapshot::{ViewSnapshotLoaded, ViewSnapshotSaved};
use crate::host::{cut, put_text};
use crate::reactors::Reactors;
use crate::{Subscription, ViewFaultReason, ViewName, ViewRef};
use aethereal_actor::guard::Parent;
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Fault, Given, Handle, Held, Later, Level, ProtocolRef, Speaks, Stop,
    Turn, actor,
};
use aethereal_bloomery_journal::{ArtifactRead, EntriesRead, ErasedRef, Journal, SchemaRead, Seq};
use aethereal_data::{Bound, Digest, Plain, Str};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::mem;

use watch::{
    CachedQueryAnswer, Dispatched, FoldImpact, InflightQuery, QueryCache, SentState, WatchDispatch, WatchRegistry,
    sent_state_of,
};
pub use watch::{RegisterWatch, RemoveWatch};
pub use worker::{
    FoldEntries, OpenView, QueryBatch, ResumeArtifacts, ResumeSchema, TakeSnapshot, ViewWorker, ViewWorkerConfig,
    WorkerFold, WorkerOpened, WorkerQueried, WorkerQueryOutcome, WorkerSnapshot,
};

/// What a view's runner is made from: its view's name, what it runs its view within, and its share of what compiles
/// views' bundles, none on a host that compiles none.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_runner_config")]
pub struct ViewRunnerConfig {
    /// The view's name, its key beneath the root.
    pub name: ViewName,
    /// Its batches, fuel, memory, and faults' details.
    pub view: ViewConfig,
    /// What compiles its versions' bundles.
    pub compiler: Option<Given<ViewCompiler>>,
}

/// A view's runner, at `/reactors/view/<name>` beneath [`Reactors`] (ADR-0065, ADR-0072).
///
/// `ViewRunner` is a thin sync coordinator: it never executes WebAssembly on the step thread. Each deployed version
/// compiles once on a blocking [`ViewBundleCompiler`] child, loads and verifies any optional host snapshot via
/// `Runner::Io`, and spawns a private blocking [`ViewWorker`] child that owns its [`ViewInstance`](crate::ViewInstance)
/// across its lifetime. `ViewRunner` keeps at most one request in flight to each `ViewWorker` at any time, alternating
/// paged journal folds with bounded query batches so continuous queries never starve catch-up and external bursts never
/// overflow the worker's blocking inbox.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_runner")]
pub struct ViewRunner {
    /// The view's name, its key beneath the root.
    name: ViewName,
    /// What it runs its view within.
    view: ViewConfig,
    /// What compiles its versions' bundles, a share of which each of its compilers keeps: none on a host that compiles
    /// none.
    compiler: Option<Handle<ViewCompiler>>,
    /// The key of the next compiler it stands up.
    pub(in crate::host) compilers: u64,
    /// The furthest entry the root has told it to fold.
    target: Seq,
    /// The furthest entry it has told the root it reached.
    reported: Seq,
    /// The version serving.
    live: Slot,
    /// The version warming beside it.
    warming: Slot,
    /// Whether the root has said to swap the version warming in, and at which entry.
    swap: Order,
    /// The queries waiting for the version serving, in the order asked.
    queries: VecDeque<Waiting>,
    /// Active reactive query subscriptions grouped by query digest.
    watches: WatchRegistry,
    /// Bounded same-state query cache for the serving version.
    query_cache: QueryCache,
    /// Alternates query batches and fold pages when both are pending so neither starves the other.
    next_turn: NextTurn,
    /// Whether the root has told it what to run yet.
    lifecycle: Lifecycle,
    /// Whether the host has a snapshot store service available.
    snapshot_store: SnapshotStoreState,
    /// The generation of the next version.
    next: u64,
}

/// Which kind of work the serving version runs next when both queued queries and unfaulted catch-up pages wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum NextTurn {
    /// Run a bounded query batch first, then switch to `Fold`.
    Query,
    /// Run a catch-up fold page first, then switch to `Query`.
    Fold,
}

/// Whether the host serves a [`ViewSnapshotStore`](crate::ViewSnapshotStore) for this runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum SnapshotStoreState {
    /// Not yet probed.
    Unknown,
    /// Confirmed present.
    Available,
    /// Host serves no snapshot store; skip future snapshot I/O.
    Absent,
}

/// Whether the root has told a runner what to run: it spawns the runner and tells it to [`Deploy`] in one turn, but
/// the runner is seated, and asked directly, before that mail reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Lifecycle {
    /// Spawned, told nothing yet: a query waits for the version it is about to be told to deploy.
    AwaitingDeploy,
    /// Told to deploy or retire at least once: what it holds says what a query meets.
    Deployed,
}

/// A place for a version of the view.
#[derive(Bound)]
enum Slot {
    Empty,
    Held(Box<Version>),
}

/// Whether the root has said to swap in the version warming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Order {
    Unordered,
    /// The root said to swap in `view`, which swaps in once it and the version serving have folded up to `cutover`,
    /// neither folding past it until then.
    Ordered {
        view: ViewRef,
        cutover: Seq,
    },
}

/// What a runner does with a query that comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Availability {
    /// It answers it from the version serving, or from the one warming once that serves.
    Accepting,
    /// It has no version.
    NotDeployed,
    /// Its version failed, and none warms.
    Faulted,
}

/// A query waiting for the version serving.
#[derive(Bound)]
struct Waiting {
    held: Held<ViewQueried>,
    query: Bytes,
    query_digest: Digest,
}

/// One version of the view: its module, the kinds it folds, and where its blocking worker stands.
#[derive(Bound)]
struct Version {
    view: ViewRef,
    subscribes: Vec<Subscription>,
    /// Its own, so what a job, read, or worker reply of a version let go answers is told apart from its successor.
    generation: u64,
    /// The furthest entry it has folded.
    at: Seq,
    /// The entry it serves from at the earliest when it warms with none serving: the deployment's pin.
    initial_target: Seq,
    stage: Stage,
    /// Whether the root has been told it is warmed.
    warmed: Told,
    /// The position of the last snapshot captured or restored for this version.
    snapshot_at: Seq,
    /// Whether this view version supports `View::snapshot`.
    snapshot_support: SnapshotSupport,
    /// Whether a background `SaveViewSnapshot` job is currently in flight for this version.
    saving_snapshot: SavingSnapshot,
}

/// Whether the root has been told a version is warmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Told {
    No,
    Yes,
}

/// Whether a view version implements `View::snapshot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum SnapshotSupport {
    Unknown,
    Supported,
    Unavailable,
}

/// Whether a snapshot save job is currently in flight for a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum SavingSnapshot {
    Idle,
    InFlight,
}

/// Where a version's worker and instance stand.
#[derive(Bound)]
enum Stage {
    /// Its bundle is compiling on a blocking [`ViewBundleCompiler`] child.
    Compiling { compiler: ActorRef<ViewBundleCompiler> },
    /// Its bundle is compiled and a stored snapshot is being looked up on `Runner::Io`.
    LoadingSnapshot { code: Handle<ViewBundleCode> },
    /// A stored snapshot was loaded and its journal entry fingerprint at `at_seq` is being verified.
    VerifyingSnapshot { code: Handle<ViewBundleCode>, at_seq: Seq, entry_digest: Digest, bytes: Bytes },
    /// Its private [`ViewWorker`] is instantiating the module (and optionally restoring a snapshot) off the step thread.
    Opening { worker: ActorRef<ViewWorker>, snapshot_at: Option<Seq> },
    /// Its [`ViewWorker`] is live with nothing in flight.
    Idle { worker: ActorRef<ViewWorker> },
    /// Its [`ViewWorker`] is idle while a page of the log is read from `Journal`.
    Paging { worker: ActorRef<ViewWorker> },
    /// Its [`ViewWorker`] is running [`FoldEntries`] or [`ResumeArtifacts`] for a batch up to `through`.
    Folding { worker: ActorRef<ViewWorker>, through: Seq, through_digest: Option<Digest> },
    /// Its fold of a batch up to `through` waits for journal artifact reads before resuming its [`ViewWorker`].
    Reading {
        worker: ActorRef<ViewWorker>,
        through: Seq,
        through_digest: Option<Digest>,
        targets: Vec<ErasedRef>,
        slots: Vec<Read>,
        next_ask: u32,
        remaining: u32,
    },
    /// Its [`ViewWorker`] is running a bounded [`QueryBatch`] (live version only).
    Querying { worker: ActorRef<ViewWorker>, inflight: Vec<InflightQuery> },
    /// Its [`ViewWorker`] is capturing a snapshot at `through` before returning to `Idle`.
    Snapshotting { worker: ActorRef<ViewWorker>, through: Seq, entry_digest: Digest },
    /// Its fold of a batch up to `through` waits for one stored schema from [`Journal`] before resuming [`ViewWorker`].
    ReadingSchema { worker: ActorRef<ViewWorker>, through: Seq, through_digest: Option<Digest> },
    /// It failed, and holds nothing.
    Faulted,
}

/// One read of a fold's round.
#[derive(Bound)]
enum Read {
    Waiting,
    Found(Bytes),
    Missing,
}

/// Which of the runner's versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Live,
    Warming,
}

/// What a runner keeps for the bundle compilation of the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.compiling_view")]
pub struct CompilingView {
    pub generation: u64,
}

/// What a runner keeps for opening the blocking [`ViewWorker`] of the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.opening_view")]
pub struct OpeningView {
    pub generation: u64,
}

/// What a runner keeps for a read of the log for the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.paging_view")]
pub struct PagingView {
    pub generation: u64,
}

/// What a runner keeps for an in-flight fold or artifact resumption on the [`ViewWorker`] of `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.folding_view")]
pub struct FoldingView {
    pub generation: u64,
}

/// What a runner keeps for the `index`th read of the round of a fold of the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.fetching_view")]
pub struct FetchingView {
    pub generation: u64,
    pub index: u32,
}

/// What a runner keeps while reading a prior-layout schema for the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.fetching_view_schema")]
pub struct FetchingViewSchema {
    pub generation: u64,
}

/// What a runner keeps for a bounded query batch in flight on the [`ViewWorker`] of `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.querying_view")]
pub struct QueryingView {
    pub generation: u64,
}

/// What a runner keeps for a snapshot capture in flight on the [`ViewWorker`] of `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.snapshotting_view")]
pub struct SnapshottingView {
    pub generation: u64,
}

/// What a runner keeps while loading a stored snapshot for the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.loading_view_snapshot")]
pub struct LoadingViewSnapshot {
    pub generation: u64,
}

/// What a runner keeps while persisting a captured snapshot for the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.saving_view_snapshot")]
pub struct SavingViewSnapshot {
    pub generation: u64,
}

#[actor(parent = Reactors, key = ViewName, depends(Journal), spawns(ViewBundleCompiler, ViewWorker))]
impl ViewRunner {
    /// Begins with no view: the root tells it to [`Deploy`] one, and `Stop` interrupts any running workers.
    fn begin(
        ViewRunnerConfig { name, view, compiler }: ViewRunnerConfig,
        turn: &mut Beginning<'_, Self>,
    ) -> Result<Self, Fault> {
        let compiler = compiler.map(|compiler| turn.take(compiler)).transpose()?;
        turn.subscribe::<Stop>();

        Ok(Self {
            name,
            view,
            compiler,
            compilers: 0,
            target: Seq::ZERO,
            reported: Seq::ZERO,
            live: Slot::Empty,
            warming: Slot::Empty,
            swap: Order::Unordered,
            queries: VecDeque::new(),
            watches: WatchRegistry::new(),
            query_cache: QueryCache::Empty,
            next_turn: NextTurn::Query,
            lifecycle: Lifecycle::AwaitingDeploy,
            snapshot_store: SnapshotStoreState::Unknown,
            next: 0,
        })
    }

    #[request]
    fn query_view(&mut self, query: QueryView, turn: &mut Turn<'_, Self>) -> Result<Later<ViewQueried>, Fault> {
        let (held, later) = turn.hold();
        let availability = if query.view == self.name {
            self.availability()
        } else {
            Availability::NotDeployed
        };
        match availability {
            Availability::Accepting => {
                let query_digest = Digest::of(turn.read(&query.query));
                if let Some(cached) = self.cached_query(query_digest) {
                    turn.answer(
                        held,
                        &ViewQueried::Answer {
                            kind_key: cached.kind_key,
                            kind_id: cached.kind_id,
                            payload: cached.payload.clone(),
                        },
                    )?;
                    return Ok(later);
                }
                self.queries.push_back(Waiting { held, query: query.query, query_digest });
                self.pump(turn)?;
            }
            Availability::NotDeployed => turn.answer(held, &ViewQueried::NotDeployed)?,
            Availability::Faulted => turn.answer(held, &ViewQueried::Faulted)?,
        }

        Ok(later)
    }

    #[request]
    fn watch_view(
        &mut self,
        watch: WatchView,
        turn: &mut Turn<'_, Self, Speaks<(ViewUpdated,)>>,
    ) -> Result<Later<ViewWatched>, Fault> {
        let subscriber = *turn.from();
        turn.unguarded(|turn| {
            let (held, later) = turn.hold();
            if watch.view != self.name {
                turn.answer(held, &ViewWatched::NotDeployed)?;
                return Ok(later);
            }
            self.register_watch_for(subscriber, watch.query, held, turn)?;

            Ok(later)
        })
    }

    #[tell]
    fn unwatch_view(&mut self, unwatch: UnwatchView, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if unwatch.view != self.name {
            return Ok(());
        }
        let subscriber = turn.sender().id();
        self.watches.remove(subscriber, unwatch.watch);

        Ok(())
    }

    #[request]
    fn register_watch(
        &mut self,
        register: RegisterWatch,
        turn: &mut Turn<'_, Self, Parent>,
    ) -> Result<Later<ViewWatched>, Fault> {
        turn.unguarded(|turn| {
            let (held, later) = turn.hold();
            self.register_watch_for(register.subscriber, register.query, held, turn)?;

            Ok(later)
        })
    }

    #[tell]
    fn remove_watch(&mut self, remove: RemoveWatch, _turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        self.watches.remove(remove.subscriber, remove.watch);

        Ok(())
    }

    #[ended]
    fn subscriber_ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.watches.remove_subscriber(ended.actor().id());

        Ok(())
    }

    #[tell]
    fn deploy(&mut self, deploy: Deploy, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        self.lifecycle = Lifecycle::Deployed;

        turn.unguarded(|turn| {
            self.deployed(deploy, turn)?;

            self.pump(turn)
        })
    }

    #[tell]
    fn retire(&mut self, Retire: Retire, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        self.lifecycle = Lifecycle::Deployed;

        turn.unguarded(|turn| {
            self.retire_all(turn)?;

            self.pump(turn)
        })
    }

    #[on]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.lifecycle = Lifecycle::Deployed;
        self.retire_all(turn)
    }

    #[tell]
    fn advance(&mut self, Advance { to }: Advance, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        self.target = self.target.max(to);

        turn.unguarded(|turn| self.pump(turn))
    }

    #[tell]
    fn swap(&mut self, Swap { view }: Swap, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        // The cutover is pinned where either version is already bound to reach, and no further, so both meet there
        // while the root goes on moving the target.
        if let Slot::Held(warming) = &self.warming
            && warming.view == view
        {
            let cutover = self.live.horizon(self.target).max(warming.horizon(self.target)).min(self.target);
            self.swap = Order::Ordered { view, cutover };
        }

        turn.unguarded(|turn| self.pump(turn))
    }

    #[answer]
    fn compiled(
        &mut self,
        (answered, CompilingView { generation }): (Answered<ViewBundleCompiled>, CompilingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.compiled_view(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn opened(
        &mut self,
        (answered, OpeningView { generation }): (Answered<WorkerOpened>, OpeningView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_worker_opened(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn paged(
        &mut self,
        (answered, PagingView { generation }): (Answered<EntriesRead>, PagingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.is_verifying_snapshot(generation) {
            self.handle_snapshot_verified(generation, answered, turn)?;
        } else {
            self.page_read(generation, answered, turn)?;
        }

        self.pump(turn)
    }

    #[answer]
    fn folded(
        &mut self,
        (answered, FoldingView { generation }): (Answered<WorkerFold>, FoldingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_worker_folded(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn fetched(
        &mut self,
        (answered, FetchingView { generation, index }): (Answered<ArtifactRead>, FetchingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.artifact_read(generation, index, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn fetched_schema(
        &mut self,
        (answered, FetchingViewSchema { generation }): (Answered<SchemaRead>, FetchingViewSchema),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.schema_read(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn queried(
        &mut self,
        (answered, QueryingView { generation }): (Answered<WorkerQueried>, QueryingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_worker_queried(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn snapshotted(
        &mut self,
        (answered, SnapshottingView { generation }): (Answered<WorkerSnapshot>, SnapshottingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_worker_snapshotted(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn snapshot_loaded(
        &mut self,
        (answered, LoadingViewSnapshot { generation }): (Answered<ViewSnapshotLoaded>, LoadingViewSnapshot),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_snapshot_loaded(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn snapshot_saved(
        &mut self,
        (answered, SavingViewSnapshot { generation }): (Answered<ViewSnapshotSaved>, SavingViewSnapshot),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_snapshot_saved(generation, answered, turn);

        Ok(())
    }
}

impl Slot {
    /// The furthest entry the version held is bound to reach before it stops, given the target `target`: none when
    /// none is held.
    fn horizon(&self, target: Seq) -> Seq {
        match self {
            Self::Held(version) => version.horizon(target),
            Self::Empty => Seq::ZERO,
        }
    }
}

impl Version {
    /// The furthest entry it is bound to reach before it stops, given the target `target`: the end of the batch it
    /// folds, reads, or snapshots for, or the target while a page is read for it.
    fn horizon(&self, target: Seq) -> Seq {
        match self.stage {
            Stage::Folding { through, .. }
            | Stage::Reading { through, .. }
            | Stage::ReadingSchema { through, .. }
            | Stage::Snapshotting { through, .. } => through,
            Stage::Paging { .. } => target,
            Stage::Idle { .. }
            | Stage::Querying { .. }
            | Stage::Opening { .. }
            | Stage::Compiling { .. }
            | Stage::LoadingSnapshot { .. }
            | Stage::VerifyingSnapshot { .. }
            | Stage::Faulted => self.at,
        }
    }

    /// Whether it has failed.
    const fn is_faulted(&self) -> bool {
        matches!(self.stage, Stage::Faulted)
    }

    /// Whether it is home with nothing in flight, at `seq`.
    fn is_idle_at(&self, seq: Seq) -> bool {
        matches!(self.stage, Stage::Idle { .. }) && self.at == seq
    }
}

impl ViewRunner {
    /// What it does with a query that comes: one serves or warms, or it holds a version that failed, or none, or it
    /// has yet to be told what to deploy, which it holds the query for.
    fn availability(&self) -> Availability {
        if self.lifecycle == Lifecycle::AwaitingDeploy {
            return Availability::Accepting;
        }

        match (&self.live, &self.warming) {
            (Slot::Empty, Slot::Empty) => Availability::NotDeployed,
            (Slot::Held(live), Slot::Empty) if live.is_faulted() => Availability::Faulted,
            // A version serving that has not failed, or any version warming.
            (Slot::Held(_), _) | (Slot::Empty, Slot::Held(_)) => Availability::Accepting,
        }
    }

    /// The furthest entry a version folds now: the cutover while a swap is ordered, and otherwise the target.
    const fn reach(&self) -> Seq {
        match self.swap {
            Order::Ordered { cutover, .. } => cutover,
            Order::Unordered => self.target,
        }
    }

    /// The version `role` names, when one is held.
    fn slot(&mut self, role: Role) -> Option<&mut Version> {
        let slot = match role {
            Role::Live => &mut self.live,
            Role::Warming => &mut self.warming,
        };
        match slot {
            Slot::Held(version) => Some(version),
            Slot::Empty => None,
        }
    }

    /// Which version is of the generation `generation`: none when it has been let go, so what its job, read, or worker
    /// reply answers is ignored.
    fn role(&self, generation: u64) -> Option<Role> {
        let is = |slot: &Slot| matches!(slot, Slot::Held(version) if version.generation == generation);
        if is(&self.live) {
            return Some(Role::Live);
        }
        if is(&self.warming) {
            return Some(Role::Warming);
        }

        None
    }

    /// Looks up `query_digest` in the same-state cache when the serving version is idle, caught up to `self.reach()`,
    /// and has no earlier queued queries waiting ahead of an incoming query.
    fn cached_query(&self, query_digest: Digest) -> Option<&CachedQueryAnswer> {
        if !self.queries.is_empty() {
            return None;
        }
        let Slot::Held(live) = &self.live else {
            return None;
        };
        let is_ready = matches!(live.stage, Stage::Idle { .. }) && live.at >= self.reach();
        if !is_ready {
            return None;
        }

        self.query_cache.get(live.generation, query_digest)
    }

    /// Registers a watch on this runner for `subscriber`, answering `held` before pumping any initial push.
    fn register_watch_for(
        &mut self,
        subscriber: ProtocolRef<(ViewUpdated,)>,
        query: Bytes,
        held: Held<ViewWatched>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match self.availability() {
            Availability::Accepting => {
                let query_digest = Digest::of(turn.read(&query));
                let Some(watch) = self.watches.insert(subscriber, query, query_digest, turn) else {
                    turn.log(
                        Level::Warn,
                        format_args!("the view {} reached its active watch limit ({})", self.name, watch::MOST_WATCHES),
                    );
                    turn.answer(held, &ViewWatched::Faulted)?;
                    return Ok(());
                };
                turn.answer(held, &ViewWatched::Watching { watch })?;
                self.pump(turn)?;
            }
            Availability::NotDeployed => turn.answer(held, &ViewWatched::NotDeployed)?,
            Availability::Faulted => turn.answer(held, &ViewWatched::Faulted)?,
        }

        Ok(())
    }

    /// Interrupts and releases every warming and live version, answers all in-flight and queued queries
    /// `NotDeployed`, notifies active watchers, and resets `reported`.
    fn retire_all(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let seq = match &self.live {
            Slot::Held(live) => live.at,
            Slot::Empty => self.target,
        };
        self.release(Role::Warming, turn)?;
        let inflight = self.release(Role::Live, turn)?;
        self.swap = Order::Unordered;
        self.reported = Seq::ZERO;
        self.query_cache.clear();
        for slot in inflight {
            for Waiting { held, .. } in slot.waiters {
                turn.answer(held, &ViewQueried::NotDeployed)?;
            }
        }
        for Waiting { held, .. } in mem::take(&mut self.queries) {
            turn.answer(held, &ViewQueried::NotDeployed)?;
        }
        self.watches.notify_all_terminal(self.name, seq, &ViewQueried::NotDeployed, SentState::NotDeployed, turn)?;
        self.watches.clear();

        Ok(())
    }

    /// Swaps in the version warming when it is due, tells the root how far the view serving has folded, and runs the
    /// work each version is free for: in that order, so the queries a version warming held are answered by it on the
    /// turn it serves, and no query delays telling the root the view reached its target.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.swap_when_due(turn)?;
        self.report(turn)?;
        self.work(Role::Live, turn)?;

        self.work(Role::Warming, turn)
    }

    /// Tells the root the view serving has reached its target: once the version serving has folded up to it, or at
    /// once when nothing will, no version serving or warming, or the one serving having failed; never before it has
    /// been told what to deploy, when it holds no version only because the deployment has yet to reach it.
    fn report(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.lifecycle == Lifecycle::AwaitingDeploy {
            return Ok(());
        }

        let reached = match &self.live {
            Slot::Held(live) => match live.stage {
                Stage::Faulted => true,
                Stage::Idle { .. } | Stage::Querying { .. } => live.at == self.target,
                Stage::Compiling { .. }
                | Stage::LoadingSnapshot { .. }
                | Stage::VerifyingSnapshot { .. }
                | Stage::Opening { .. }
                | Stage::Paging { .. }
                | Stage::Folding { .. }
                | Stage::Reading { .. }
                | Stage::ReadingSchema { .. }
                | Stage::Snapshotting { .. } => false,
            },
            Slot::Empty => matches!(self.warming, Slot::Empty),
        };

        if reached && self.reported < self.target {
            self.reported = self.target;
            let parent = turn.parent();
            turn.to(parent).send(&ViewReached { name: self.name, seq: self.target })?;
        }

        Ok(())
    }

    /// The version warming, once it is home: made the one serving when none is and it has folded up to the entry its
    /// deployment pinned; and otherwise said to the root to be warmed once it has folded as far as the one serving, and
    /// swapped in once the root says so and both have folded up to the cutover, or the one serving failed.
    fn swap_when_due(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let name = self.name;
        let swap = self.swap;
        let Slot::Held(warming) = &mut self.warming else {
            return Ok(());
        };
        if !matches!(warming.stage, Stage::Idle { .. }) {
            return Ok(());
        }
        let view = warming.view;

        let Slot::Held(live) = &self.live else {
            if warming.at >= warming.initial_target {
                return self.swapped(turn);
            }
            return Ok(());
        };

        // Against a version serving that failed, which folds no further, the one warming is warmed at its pin.
        let warm_at = if live.is_faulted() {
            warming.initial_target
        } else {
            live.at
        };
        let is_untold = warming.warmed == Told::No;
        let is_caught_up = warming.at >= warm_at;
        if is_untold && is_caught_up {
            warming.warmed = Told::Yes;
            let parent = turn.parent();
            turn.to(parent).send(&ViewWarmed { name, view })?;
        }

        // The one serving swaps out only between its own folds and query batches, and at the cutover, so no answer is
        // given from a state the root did not see both at.
        let Order::Ordered { view: ordered, cutover } = swap else {
            return Ok(());
        };
        let is_ordered = ordered == view;
        let is_warmed = warming.at == cutover;
        let is_settled = live.is_faulted() || live.is_idle_at(cutover);
        if is_ordered && is_warmed && is_settled {
            return self.swapped(turn);
        }

        Ok(())
    }

    /// Makes the version warming the one serving, letting the one before it go, and tells the root.
    fn swapped(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = self.release(Role::Live, turn)?;
        self.live = mem::replace(&mut self.warming, Slot::Empty);
        self.swap = Order::Unordered;
        self.query_cache.clear();
        self.watches.mark_all_pending();
        let Slot::Held(live) = &self.live else {
            return Ok(());
        };
        let swapped = ViewSwapped { name: self.name, view: live.view, seq: live.at };
        let parent = turn.parent();
        turn.to(parent).send(&swapped)?;

        Ok(())
    }

    /// Lets go of the version `role` names, interrupting and closing any blocking child or dropping any compiled code
    /// handle it owns. Returns any in-flight queries if the version was in `Stage::Querying`.
    fn release(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<Vec<InflightQuery>, Fault> {
        let slot = match role {
            Role::Live => &mut self.live,
            Role::Warming => &mut self.warming,
        };
        let Slot::Held(version) = mem::replace(slot, Slot::Empty) else {
            return Ok(Vec::new());
        };

        drop_stage(version.stage, turn)
    }

    /// The version `role` names failed at `entry`, for `reason`: it holds nothing more, and the root is told. One
    /// warming beside one serving is let go, the one serving staying; one warming with none serving stays as the
    /// failed version, so the view answers that it faulted rather than that it is not deployed. Once nothing serves or
    /// warms, the queries waiting are answered that it faulted.
    fn fault(
        &mut self,
        role: Role,
        reason: ViewFaultReason,
        entry: Seq,
        detail: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let name = self.name;
        let most = usize::try_from(self.view.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let view = version.view;
        let stage = mem::replace(&mut version.stage, Stage::Faulted);
        let inflight = drop_stage(stage, turn)?;
        for slot in inflight.into_iter().rev() {
            for waiting in slot.waiters.into_iter().rev() {
                self.queries.push_front(waiting);
            }
        }
        if role == Role::Live {
            self.query_cache.clear();
        }

        if role == Role::Warming {
            let failed = mem::replace(&mut self.warming, Slot::Empty);
            if matches!(self.live, Slot::Empty) {
                self.live = failed;
            }
            self.swap = Order::Unordered;
        }
        if self.availability() == Availability::Faulted {
            for Waiting { held, .. } in mem::take(&mut self.queries) {
                turn.answer(held, &ViewQueried::Faulted)?;
            }
            self.watches.notify_all_terminal(name, entry, &ViewQueried::Faulted, SentState::Faulted, turn)?;
        }

        turn.log(Level::Warn, format_args!("the view {name} failed at entry {}: {detail}", entry.value()));
        let kept = cut(detail, most);
        let Ok(detail) = put_text(&kept, turn) else {
            return Ok(());
        };
        let parent = turn.parent();
        turn.to(parent).send(&ViewFaulted { name, view, entry, reason, detail })?;

        Ok(())
    }
}

/// Releases any resource handle or interrupts and closes any blocking child owned by `stage`.
fn drop_stage(stage: Stage, turn: &mut Turn<'_, ViewRunner>) -> Result<Vec<InflightQuery>, Fault> {
    match stage {
        Stage::Compiling { compiler } => {
            turn.interrupt(compiler)?;
            Ok(Vec::new())
        }
        Stage::LoadingSnapshot { code } | Stage::VerifyingSnapshot { code, .. } => {
            let _ = turn.give(code)?;
            Ok(Vec::new())
        }
        Stage::Opening { worker, .. }
        | Stage::Idle { worker }
        | Stage::Paging { worker }
        | Stage::Folding { worker, .. }
        | Stage::Reading { worker, .. }
        | Stage::ReadingSchema { worker, .. }
        | Stage::Snapshotting { worker, .. } => {
            turn.interrupt(worker)?;
            Ok(Vec::new())
        }
        Stage::Querying { worker, inflight } => {
            turn.interrupt(worker)?;
            Ok(inflight)
        }
        Stage::Faulted => Ok(Vec::new()),
    }
}
