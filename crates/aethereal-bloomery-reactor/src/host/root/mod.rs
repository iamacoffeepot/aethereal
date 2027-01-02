//! The reactors' root: it follows the journal, deploys views and reactors as their head moves, moves every view to
//! each entry a reactor reacts to before it runs the reactor, and commits what each reaction came to (ADR-0065, §6).

mod appends;
mod deploy;
mod follow;
mod reaction;
mod reactions;

pub use reaction::{AskingView, Reaction, ReactionConfig, ReactionFinished, ReadingBatch, StartReaction, ViewFailed};

use super::compiler::ReactorBundleCompiled;
use super::mail::{
    AwaitBarrier, AwaitView, BarrierReached, DescribeReactorBundle, DescribeViewBundle, QueryView,
    ReactorBundleDescribed, UnwatchView, ViewAvailable, ViewBundleDescribed, ViewFaulted, ViewQueried, ViewReached,
    ViewSwapped, ViewUpdated, ViewWarmed, ViewWatched, WatchView,
};
use super::runner::{RegisterWatch, RemoveWatch, ViewRunner};
use super::settings::ReactorConfig;
use crate::depths::Depths;
use crate::reactors::{
    ActiveReaction, ActiveState, BarrierWaiter, Bundle, Commit, Compiled, ConfigArtifact, Cutover, Deployed, Deploying,
    Deployment, Form, HeldRequest, Outcome, Paging, PendingSpawn, Phase, Reactors, ReactorsDeclared, Serving, Startup,
    Step, Trouble, Version, ViewSlot, ViewWaiter, ViewsDeclared, Waiter, Warm,
};
use crate::{
    ActiveReactionPhase, ActiveReactionStatus, Cursors, ReactorRootPhase, ReactorRootStep, ReactorRuntimeStatus,
    ReactorsSnapshot, ViewDeploymentStatus, ViewName, ViewRef, ViewRuntimeStatus, ViewWarmStatus,
};
use aethereal_actor::guard::Child;
use aethereal_actor::{
    ActorRef, Answered, Beginning, Ended, Fault, Held, Later, ProtocolRef, Speaks, Stop, Turn, path,
};
use aethereal_bloomery_journal::{
    Advanced, Appended, ArtifactRead, EntriesRead, GetHead, HeadIs, Journal, Lane, Listen, Seq,
};
use aethereal_data::{Digest, Plain};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::mem;

impl ViewSlot {
    /// Whether a version of the view warms, to swap in for the one serving.
    const fn is_warming(&self) -> bool {
        !matches!(self.warm, Warm::Settled)
    }

    /// The version running, when one is: deployed, or retiring while a reactor still reads it.
    const fn active(&self) -> Option<ViewRef> {
        match self.deployed {
            Deployment::Active(view) | Deployment::Retiring(view) => Some(view),
            Deployment::Retired => None,
        }
    }

    /// Whether the set the head points at no longer names the view, while a reactor still reads it.
    const fn is_retiring(&self) -> bool {
        matches!(self.deployed, Deployment::Retiring(_))
    }

    /// The runner a reaction asks, when a version of the view runs and one serves. A runner whose version
    /// failed holds a query while a new one warms, which swaps in only between reactions: a reaction asking it would
    /// wait on itself.
    fn serving(&self) -> Option<ActorRef<ViewRunner>> {
        let is_active = self.active().is_some();
        let is_serving = self.live != Serving::Nothing;

        (is_active && is_serving).then_some(self.runner)
    }
}

impl Version {
    /// The views it reads.
    fn reads(&self) -> &[ViewName] {
        match &self.form {
            Form::Ready { manifest, .. } => &manifest.reads,
            Form::Broken => &[],
        }
    }
}

/// Why the root stopped: the journal did not answer it the log's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.unheaded")]
pub struct Unheaded;

/// Why the root stopped: the log after `seq` could not be read, or its next entry does not fold, which a root that
/// carried on past it would leave out of what it knows of every reactor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.unfolded")]
pub struct Unfolded {
    /// The position of the last entry folded.
    pub seq: Seq,
}

/// Why the root stopped: a batch it made to commit did not fit the engine's budget for blobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.unput")]
pub struct Unput;

/// What the root keeps for its ask of the log's head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.heading")]
pub struct Heading;

/// What the root keeps for its read of the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.paging")]
pub struct PagingLog;

/// What the root keeps for its append.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.appending")]
pub struct Appending;

/// What the root keeps for a one-time reactor bundle compilation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.compiling")]
pub struct Compiling {
    /// The digest of the reactor bundle being compiled.
    pub digest: Digest,
}

/// What the root keeps for a query it forwards to a view's runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.asking")]
pub enum Asking {
    /// The query `number` it forwards.
    Forward { number: u64 },
}

/// What the root keeps for a [`WatchView`] it forwards to a view's runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.watching")]
pub struct Watching {
    /// Correlation token indexing `watch_forwards`.
    pub number: u64,
}

/// What the root keeps for a read of an artifact: what it read it for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.fetching")]
pub enum Fetching {
    /// The deployment the entry at `seq` moved the head to.
    Set { seq: Seq },
    /// The bundle `digest` names.
    Bundle { digest: Digest },
    /// The static reactor config artifact `digest` names.
    Config { digest: Digest },
}

impl Reactors {
    /// Listens for the log's advances, asks its head, and subscribes to `Stop`.
    pub(crate) fn handle_begin(
        ReactorConfig { bounds, views, reactors }: ReactorConfig,
        turn: &mut Beginning<'_, Self>,
    ) -> Result<Self, Fault> {
        let view_compiler = views.map(|views| turn.take(views)).transpose()?;
        let reactor_compiler = reactors.map(|reactors| turn.take(reactors)).transpose()?;
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &Heading)?;
        turn.subscribe::<Stop>();

        Ok(Self {
            config: bounds,
            view_compiler,
            reactor_compiler,
            compilers: 0,
            phase: Phase::Folding,
            startup: Startup::Asking,
            paging: Paging::Idle,
            cursors: Cursors::new(),
            depths: Depths::new(),
            read: Seq::ZERO,
            pending: VecDeque::new(),
            barrier: Seq::ZERO,
            step: Step::Idle,
            current_set: None,
            views: BTreeMap::new(),
            deployed: BTreeMap::new(),
            bundles: BTreeMap::new(),
            configs: BTreeMap::new(),
            compiled: BTreeMap::new(),
            reactions: BTreeMap::new(),
            forwards: BTreeMap::new(),
            watch_forwards: BTreeMap::new(),
            held: VecDeque::new(),
            view_waiters: Vec::new(),
            barrier_waiters: Vec::new(),
            lane: Lane::default(),
            next: 0,
        })
    }

    /// Forwards the query to the view's runner, which answers it, once the root has replayed the log it began with:
    /// not deployed at once when no such view is.
    pub(crate) fn handle_query_view(
        &mut self,
        query: QueryView,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ViewQueried>, Fault> {
        let (held, later) = turn.hold();
        if self.is_replaying() {
            self.held.push_back(HeldRequest::Query { query, held });
            return Ok(later);
        }
        self.forward(&query, held, turn)?;

        Ok(later)
    }

    /// Forwards a reactive watch subscription to the view's runner carrying the original subscriber so updates push
    /// directly without hopping through [`Reactors`].
    pub fn handle_watch_view(
        &mut self,
        watch: WatchView,
        turn: &mut Turn<'_, Self, Speaks<(ViewUpdated,)>>,
    ) -> Result<Later<ViewWatched>, Fault> {
        let subscriber = *turn.from();
        turn.unguarded(|turn| {
            let (held, later) = turn.hold();
            if self.is_replaying() {
                self.held.push_back(HeldRequest::Watch { subscriber, watch, held });
                return Ok(later);
            }
            self.forward_watch(subscriber, &watch, held, turn)?;

            Ok(later)
        })
    }

    /// Forwards a watch cancellation to the view's runner carrying the sender's [`ActorId`](aethereal_data::ActorId) for ownership checks.
    pub fn handle_unwatch_view(&mut self, unwatch: UnwatchView, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.phase == Phase::Stopping {
            return Ok(());
        }
        let Some(runner) = self.views.get(&unwatch.view).map(|slot| slot.runner) else {
            return Ok(());
        };
        let subscriber = turn.sender().id();
        turn.to(runner).send(&RemoveWatch { subscriber, watch: unwatch.watch })?;

        Ok(())
    }

    pub(crate) fn handle_describe_view_bundle(
        &mut self,
        DescribeViewBundle { bundle }: DescribeViewBundle,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ViewBundleDescribed>, Fault> {
        let (held, later) = turn.hold();
        self.want_bundle(bundle.digest(), Waiter::DescribeViews(held), turn)?;

        Ok(later)
    }

    pub(crate) fn handle_describe_reactor_bundle(
        &mut self,
        DescribeReactorBundle { bundle }: DescribeReactorBundle,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ReactorBundleDescribed>, Fault> {
        let (held, later) = turn.hold();
        self.want_bundle(bundle.digest(), Waiter::DescribeReactors(held), turn)?;

        Ok(later)
    }

    /// Holds until startup replay has finished and `request.view` is actively deployed, or answers immediately.
    pub fn handle_await_view(
        &mut self,
        request: AwaitView,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ViewAvailable>, Fault> {
        let (held, later) = turn.hold();
        if self.phase == Phase::Stopping {
            turn.answer(held, &ViewAvailable::Stopping)?;
            return Ok(later);
        }
        let available =
            !self.is_replaying() && self.views.get(&request.view).is_some_and(|slot| slot.active().is_some());
        if available {
            turn.answer(held, &ViewAvailable::Ready)?;
            return Ok(later);
        }
        self.view_waiters.push(ViewWaiter { view: request.view, held });

        Ok(later)
    }

    /// Holds until startup replay has finished, the barrier reached `request.through`, and every active view has
    /// folded through `request.through`, or answers immediately.
    pub fn handle_await_barrier(
        &mut self,
        request: AwaitBarrier,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<BarrierReached>, Fault> {
        let (held, later) = turn.hold();
        if self.barrier_ready(request.through) {
            turn.answer(held, &BarrierReached { barrier: self.barrier })?;
            return Ok(later);
        }
        self.barrier_waiters.push(BarrierWaiter { through: request.through, held });

        Ok(later)
    }

    /// Builds a live snapshot of deployed views, reactors, and active reactions without blocking.
    #[must_use]
    pub fn handle_inspect_reactors(&self) -> ReactorsSnapshot {
        let phase = match self.phase {
            Phase::Folding => ReactorRootPhase::Folding,
            Phase::Feeding => ReactorRootPhase::Feeding,
            Phase::Stopping => ReactorRootPhase::Stopping,
        };
        let step = match &self.step {
            Step::Idle => ReactorRootStep::Idle,
            Step::Advancing { entry } => ReactorRootStep::Advancing { seq: entry.seq },
            Step::Reacting { entry, queue, running } => ReactorRootStep::Reacting {
                seq: entry.seq,
                running: *running,
                queued: u32::try_from(queue.len()).unwrap_or(u32::MAX),
            },
            Step::Deploying { seq, .. } => ReactorRootStep::Deploying { seq: *seq },
        };
        let views = self
            .views
            .iter()
            .map(|(name, slot)| {
                let deployed = match slot.deployed {
                    Deployment::Active(view) => ViewDeploymentStatus::Active(view),
                    Deployment::Retiring(view) => ViewDeploymentStatus::Retiring(view),
                    Deployment::Retired => ViewDeploymentStatus::Retired,
                };
                let serving = match slot.live {
                    Serving::Nothing => None,
                    Serving::View(view) => Some(view),
                };
                let warm = match slot.warm {
                    Warm::Settled => ViewWarmStatus::Settled,
                    Warm::Warming(view) => ViewWarmStatus::Warming(view),
                    Warm::Warmed(view) => ViewWarmStatus::Warmed(view),
                    Warm::Swapping(view) => ViewWarmStatus::Swapping(view),
                };
                ViewRuntimeStatus {
                    name: *name,
                    deployed,
                    serving,
                    warm,
                    reached_seq: slot.reached,
                    lag_entries: self.barrier.value().saturating_sub(slot.reached.value()),
                }
            })
            .collect();
        let reactors = self
            .deployed
            .iter()
            .map(|(name, deployed)| {
                let (waiting_cutover, waiting_views) = match &deployed.cutover {
                    Cutover::Settled => (None, Vec::new()),
                    Cutover::Waiting { next, views } => (Some(next.reference), views.iter().copied().collect()),
                };
                ReactorRuntimeStatus {
                    name: *name,
                    live: deployed.live.reference,
                    ready: matches!(deployed.live.form, Form::Ready { .. }),
                    activated_seq: deployed.activated,
                    waiting_cutover,
                    waiting_views,
                }
            })
            .collect();
        let active_reactions = self
            .reactions
            .values()
            .map(|active| ActiveReactionStatus {
                reactor: active.reactor,
                seq: active.seq,
                state: match active.state {
                    ActiveState::Compiling => ActiveReactionPhase::Compiling,
                    ActiveState::Running { .. } => ActiveReactionPhase::Running,
                    ActiveState::Committing => ActiveReactionPhase::Committing,
                },
            })
            .collect();

        ReactorsSnapshot {
            reactor_set: self.current_set,
            phase,
            read_seq: self.read,
            barrier_seq: self.barrier,
            pending_entries: u32::try_from(self.pending.len()).unwrap_or(u32::MAX),
            step,
            views,
            reactors,
            active_reactions,
        }
    }

    /// The log moved on: it is read up to its new head.
    pub(crate) fn handle_advanced(
        &mut self,
        Advanced { head }: Advanced,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.lane.advanced(head);

        self.pump(turn)
    }

    pub(crate) fn handle_view_reached(
        &mut self,
        ViewReached { name, seq }: ViewReached,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        if let Some(slot) = self.views.get_mut(&name) {
            slot.reached = slot.reached.max(seq);
        }

        turn.unguarded(|turn| self.pump(turn))
    }

    pub(crate) fn handle_view_warmed(
        &mut self,
        ViewWarmed { name, view }: ViewWarmed,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        if let Some(slot) = self.views.get_mut(&name)
            && slot.warm == Warm::Warming(view)
        {
            slot.warm = Warm::Warmed(view);
        }

        turn.unguarded(|turn| self.pump(turn))
    }

    pub(crate) fn handle_view_swapped(
        &mut self,
        swapped: ViewSwapped,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        turn.unguarded(|turn| {
            self.swapped(swapped, turn)?;

            self.pump(turn)
        })
    }

    pub(crate) fn handle_view_faulted(
        &mut self,
        faulted: &ViewFaulted,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        turn.unguarded(|turn| {
            self.view_failed(faulted, turn)?;

            self.pump(turn)
        })
    }

    /// A [`Reaction`] child finished and handed back its terminal batch for the append lane.
    pub(crate) fn handle_reaction_finished(
        &mut self,
        finished: ReactionFinished,
        turn: &mut Turn<'_, Self, Child<Reaction>>,
    ) -> Result<(), Fault> {
        turn.unguarded(|turn| {
            self.on_reaction_finished(finished);

            self.pump(turn)
        })
    }

    /// A watched [`Reaction`] child ended before reporting [`ReactionFinished`]: commit a fault so the barrier does
    /// not stall.
    pub(crate) fn handle_child_ended(&mut self, ended: &Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_child_ended(ended, turn)?;

        self.pump(turn)
    }

    /// The program is stopping: every cached compiled bundle handle is released, every query held is answered that its
    /// view is not deployed, and nothing more starts.
    pub(crate) fn handle_stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.phase = Phase::Stopping;
        for active in mem::take(&mut self.reactions).into_values() {
            if let ActiveState::Running { child } = active.state {
                turn.interrupt(child)?;
            }
        }
        for compiled in mem::take(&mut self.compiled).into_values() {
            if let Compiled::Ready(code) = compiled {
                let _ = turn.give(code)?;
            }
        }
        for request in mem::take(&mut self.held) {
            match request {
                HeldRequest::Query { held, .. } => turn.answer(held, &ViewQueried::NotDeployed)?,
                HeldRequest::Watch { held, .. } => turn.answer(held, &ViewWatched::NotDeployed)?,
            }
        }
        for waiter in mem::take(&mut self.view_waiters) {
            turn.answer(waiter.held, &ViewAvailable::Stopping)?;
        }
        for waiter in mem::take(&mut self.barrier_waiters) {
            turn.answer(waiter.held, &BarrierReached { barrier: self.barrier })?;
        }

        Ok(())
    }

    pub(crate) fn handle_headed(
        &mut self,
        (answered, Heading): (Answered<HeadIs>, Heading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            turn.log(aethereal_actor::Level::Error, format_args!("the journal did not answer the reactors their head"));
            return Err(Fault::new(&Unheaded)?);
        };
        self.startup = Startup::At(head);
        self.lane.advanced(head);

        self.pump(turn)
    }

    pub(crate) fn handle_paged(
        &mut self,
        (answered, PagingLog): (Answered<EntriesRead>, PagingLog),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.page_read(answered, turn)?;

        self.pump(turn)
    }

    pub(crate) fn handle_appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(_) => Appended::Failed,
        };
        self.landed(appended, turn)?;

        self.pump(turn)
    }

    pub(crate) fn handle_fetched(
        &mut self,
        (answered, fetching): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => ArtifactRead::Failed,
        };
        match fetching {
            Fetching::Set { seq } => self.set_read(seq, read, turn)?,
            Fetching::Bundle { digest } => self.bundle_read(digest, read, turn)?,
            Fetching::Config { digest } => self.config_read(digest, read, turn)?,
        }

        self.pump(turn)
    }

    pub(crate) fn handle_compiled(
        &mut self,
        (answered, Compiling { digest }): (Answered<ReactorBundleCompiled>, Compiling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.bundle_compiled(digest, answered, turn)?;

        self.pump(turn)
    }

    pub(crate) fn handle_asked(
        &mut self,
        (answered, Asking::Forward { number }): (Answered<ViewQueried>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.forwards.remove(&number) else {
            return Ok(());
        };
        let queried = match answered {
            Answered::Yes(queried) => queried,
            Answered::No(_) => ViewQueried::NotDeployed,
        };
        turn.answer(held, &queried)?;

        self.pump(turn)
    }

    pub fn handle_watched(
        &mut self,
        (answered, Watching { number }): (Answered<ViewWatched>, Watching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.watch_forwards.remove(&number) else {
            return Ok(());
        };
        let watched = match answered {
            Answered::Yes(watched) => watched,
            Answered::No(_) => ViewWatched::NotDeployed,
        };
        turn.answer(held, &watched)?;

        self.pump(turn)
    }
}

impl Reactors {
    /// Reads the log on, moves the barrier as far as it goes, appends what waits, and forwards the queries held once
    /// the log it began with is replayed.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.follow(turn)?;
        self.drive(turn)?;
        self.append_next(turn)?;
        // What the barrier took from `pending` may leave room for the next page.
        self.follow(turn)?;

        self.forward_held(turn)?;

        self.notify_waiters(turn)
    }

    /// Whether the root has yet to replay the log it began with: it waits for its head, folds the log up to it, or has
    /// not yet moved its barrier there, or a view deployed has not yet reached it. A view whose version failed tells
    /// the root it reached its target all the same, so it holds nothing back. A root that is stopping replays nothing
    /// more.
    fn is_replaying(&self) -> bool {
        match (self.phase, self.startup) {
            (Phase::Stopping, _) => false,
            (_, Startup::Asking) | (Phase::Folding, _) => true,
            (Phase::Feeding, Startup::At(head)) => {
                let is_short = self.barrier < head;
                let is_view_behind = self.views.values().any(|slot| slot.active().is_some() && slot.reached < head);

                is_short || is_view_behind
            }
        }
    }

    /// Whether the root has finished startup replay, moved its barrier through `through`, and every active view has
    /// reached `through` and finished warming (or the root is stopping).
    fn barrier_ready(&self, through: Seq) -> bool {
        match (self.phase, self.startup) {
            (Phase::Stopping, _) => true,
            (_, Startup::Asking) | (Phase::Folding, _) => false,
            (Phase::Feeding, Startup::At(head)) => {
                let target = through.max(head);
                let is_short = self.barrier < target;
                let is_view_behind = self
                    .views
                    .values()
                    .any(|slot| slot.active().is_some() && (slot.reached < target || slot.is_warming()));

                !is_short && !is_view_behind
            }
        }
    }

    /// Answers any [`AwaitView`] and [`AwaitBarrier`] waiters whose conditions now hold.
    fn notify_waiters(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_replaying() && !self.view_waiters.is_empty() {
            let mut remaining = Vec::new();
            for waiter in mem::take(&mut self.view_waiters) {
                if self.views.get(&waiter.view).is_some_and(|slot| slot.active().is_some()) {
                    turn.answer(waiter.held, &ViewAvailable::Ready)?;
                } else {
                    remaining.push(waiter);
                }
            }
            self.view_waiters = remaining;
        }

        if !self.barrier_waiters.is_empty() {
            let mut remaining = Vec::new();
            for waiter in mem::take(&mut self.barrier_waiters) {
                if self.barrier_ready(waiter.through) {
                    turn.answer(waiter.held, &BarrierReached { barrier: self.barrier })?;
                } else {
                    remaining.push(waiter);
                }
            }
            self.barrier_waiters = remaining;
        }

        Ok(())
    }

    /// Forwards the queries held, in the order asked, once the root has replayed the log it began with.
    fn forward_held(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_replaying() {
            return Ok(());
        }
        for request in mem::take(&mut self.held) {
            match request {
                HeldRequest::Query { query, held } => self.forward(&query, held, turn)?,
                HeldRequest::Watch { subscriber, watch, held } => self.forward_watch(subscriber, &watch, held, turn)?,
            }
        }

        Ok(())
    }

    /// Forwards `query` to its view's runner, which answers `held`: not deployed at once when no such view is, or the
    /// program is stopping.
    fn forward(&mut self, query: &QueryView, held: Held<ViewQueried>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let runner = self.views.get(&query.view).filter(|slot| slot.active().is_some()).map(|slot| slot.runner);
        let Some(runner) = runner.filter(|_| self.phase != Phase::Stopping) else {
            turn.answer(held, &ViewQueried::NotDeployed)?;
            return Ok(());
        };
        let number = self.next;
        self.next += 1;
        turn.to(runner).ask(query, &Asking::Forward { number })?;
        self.forwards.insert(number, held);

        Ok(())
    }

    /// Forwards `watch` to its view's runner, passing `subscriber` so updates push directly to the watcher.
    fn forward_watch(
        &mut self,
        subscriber: ProtocolRef<(ViewUpdated,)>,
        watch: &WatchView,
        held: Held<ViewWatched>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let runner = self.views.get(&watch.view).filter(|slot| slot.active().is_some()).map(|slot| slot.runner);
        let Some(runner) = runner.filter(|_| self.phase != Phase::Stopping) else {
            turn.answer(held, &ViewWatched::NotDeployed)?;
            return Ok(());
        };
        let number = self.next;
        self.next += 1;
        turn.to(runner).ask(&RegisterWatch { subscriber, query: watch.query.clone() }, &Watching { number })?;
        self.watch_forwards.insert(number, held);

        Ok(())
    }
}
