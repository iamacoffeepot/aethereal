//! The reactors' root: it follows the journal, deploys views and reactors as their head moves, moves every view to
//! each entry a reactor reacts to before it runs the reactor, and commits what each reaction came to (ADR-0065, §6).

mod appends;
mod deploy;
mod depths;
mod follow;
mod reaction;
mod reactions;

pub use reaction::{
    AskingView, CancelReaction, Reaction, ReactionConfig, ReactionFinished, ReadingBatch, StartReaction, ViewFailed,
};

use super::compiler::{ReactorBundleCompiled, ReactorBundleCompiler};
use super::executor::{ReactorBundleCode, ReactorCompiler, ViewCompiler};
use super::mail::{
    DescribeReactorBundle, DescribeViewBundle, QueryView, ReactorBundleDescribed, ViewBundleDescribed, ViewFaulted,
    ViewQueried, ViewReached, ViewSwapped, ViewWarmed,
};
use super::runner::ViewRunner;
use super::settings::{ReactorBounds, ReactorConfig};
use crate::{
    Cursors, Emission, ReactorBundleManifest, ReactorManifest, ReactorName, ReactorRef, ViewBundleManifest, ViewName,
    ViewRef,
};
use aethereal_actor::guard::Child;
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Fault, Handle, Held, Later, Stop, Turn, actor, path,
};
use aethereal_bloomery_journal::{
    Advanced, Appended, ArtifactRead, EntriesRead, Entry, GetHead, HeadIs, Journal, Lane, Listen, Seq,
};
use aethereal_data::{Bound, Digest, KindId, KindKey, Plain, Str};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;
use core::mem;
use depths::Depths;

/// The reactors' root: the singleton that deploys views and reactors and runs them over the journal, at
/// `path::<Reactors>(())` (ADR-0065).
///
/// It follows the [`Journal`]: as it begins it listens for the log's advances, reads the log from its start up to its
/// head, folding each reactor's [`Cursors`] and each entry's depth of causes, then reads it again from the start, so
/// every deployment and every view is rebuilt as the log made it while no reaction a reactor committed is run again.
///
/// Each move of the `Head<ReactorSet>` its config names deploys the [`ReactorSet`](crate::ReactorSet) it points at, at
/// that entry: each view's runner, a [`ViewRunner`] at `/reactors/view/<name>`, is spawned or told to warm a new
/// version or let its view go, and each reactor is added, upgraded, or removed. A set one of whose reactors reads a
/// view the set does not name is refused whole, the deployment before it standing, with a
/// [`ReactorFault`](crate::ReactorFault) for each such reactor. A reactor added reacts only to entries after the one
/// that added it, never to the log before it; one upgraded keeps its cursor. A reactor upgraded with a view it reads,
/// in the same move or while that view still warms, keeps its old version until the view's new version swaps in, and
/// both change over at the same entry; a view the set removes that such an old version reads runs on until no version
/// reacting reads it.
///
/// It moves through the log by a barrier, in two phases. It finds the next entry that moves the deployment's head or
/// that a reactor subscribes to and has not yet reacted to, tells every view's runner to [`Advance`](super::Advance)
/// to it, and waits until every view the reactors that react to it read has reached it; then, every view pinned there,
/// it spawns each reaction as an isolated [`Reaction`] child actor (at most `most_concurrent_reactions` at once),
/// sharing a bundle compiled once on a [`ReactorBundleCompiler`] through the host's
/// [`ReactorExecutor`](crate::ReactorExecutor).
/// Each [`Reaction`] executes directly on the engine's worker threads, fanning out its reads directly to the journal
/// and its queries directly to the views' runners, which answer from the state at that entry and no later. A reaction
/// to an entry whose causal chain re-enters the reactor more than `most_loop_iterations` times or runs deeper than
/// `most_causal_depth` is refused as a loop, a query of a view its manifest does not
/// read as undeclared, and one of a view that does not answer as unavailable. What a reaction emitted is checked with
/// [`verify_reaction_output`](crate::verify_reaction_output) and committed in one batch with the reactor's
/// [`ReactorAdvanced`](crate::ReactorAdvanced) through the entry; a reaction that fails commits its
/// [`ReactorFault`](crate::ReactorFault) with that advance, so the entry is not reacted to again. Only once every
/// reaction to the entry is committed does it move on. Entries no reactor reacts to move every view on at once.
///
/// An actor asks it to [`QueryView`], forwarded to the view's runner, and to [`DescribeViewBundle`] and
/// [`DescribeReactorBundle`], answered from the bundle's section without running it. A query that comes while the root
/// replays the log it began with is held until its barrier has passed that log's head and every view deployed has
/// reached it, so a view is not answered missing, or from part of the log, only because the root has yet to deploy it
/// again or move it on.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reactors")]
pub struct Reactors {
    config: ReactorBounds,
    /// What compiles views' bundles, a share of which each view's runner keeps: none on a host that compiles none.
    view_compiler: Option<Handle<ViewCompiler>>,
    /// What compiles reactors' bundles, a share of which each of its compilers keeps: none on a host that compiles
    /// none.
    reactor_compiler: Option<Handle<ReactorCompiler>>,
    /// The key of the next reactor bundle's compiler it stands up.
    compilers: u64,
    phase: Phase,
    /// The log's head as the root began, once the journal has answered it: what it folds up to before it runs.
    startup: Startup,
    /// Its read of the log.
    paging: Paging,
    /// How far each reactor has reacted, read from the whole log.
    cursors: Cursors,
    /// How deep in causes each entry is.
    depths: Depths,
    /// The furthest entry read into `pending`, as it reads the log again from its start.
    read: Seq,
    /// The entries read past the barrier, in order.
    pending: VecDeque<Entry>,
    /// The furthest entry every reaction to which is committed and every deployment by which is made.
    barrier: Seq,
    /// Where the root stands at the entry after its barrier.
    step: Step,
    /// Each view deployed, or once deployed, by its name: its runner, and what the root knows of it.
    views: BTreeMap<ViewName, ViewSlot>,
    /// Each reactor deployed, by its name.
    deployed: BTreeMap<ReactorName, Deployed>,
    /// What it knows of each bundle it has read, by its digest, while it is deployed or read.
    bundles: BTreeMap<Digest, Bundle>,
    /// Pre-fetched static reactor configuration artifacts cached by digest, pruned alongside `bundles`.
    configs: BTreeMap<Digest, ConfigArtifact>,
    /// Compiled reactor bundles cached by digest, pruned alongside `bundles`.
    compiled: BTreeMap<Digest, Compiled>,
    /// The reactions under way, each by its number.
    reactions: BTreeMap<u64, ActiveReaction>,
    /// The queries forwarded to a view's runner, each by its number, waiting for its answer.
    forwards: BTreeMap<u64, Held<ViewQueried>>,
    /// The queries that came while it replays the log it began with, in the order asked.
    held: VecDeque<HeldQuery>,
    /// The root's appends, in the order made, each for what it commits; its head is the log's as the root last heard
    /// it.
    lane: Lane<Commit>,
    /// The number of the next reaction or forward.
    next: u64,
}

/// A query held until the root has replayed the log it began with.
#[derive(Bound)]
struct HeldQuery {
    query: QueryView,
    held: Held<ViewQueried>,
}

/// Where the root is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Phase {
    /// It folds the log up to the head it began at, running nothing.
    Folding,
    /// It reads the log again from its start, and runs what it reads.
    Feeding,
    /// The program is stopping: it starts nothing more.
    Stopping,
}

/// The log's head as the root began.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Startup {
    /// The journal has yet to answer it.
    Asking,
    /// It is this.
    At(Seq),
}

/// The root's read of the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Paging {
    Idle,
    Asked,
}

/// Where the root stands at the entry after its barrier.
#[derive(Bound)]
enum Step {
    /// Nothing is under way.
    Idle,
    /// The views move to `entry`, and the root waits for those the reactions to it read.
    Advancing { entry: Entry },
    /// The reactions to `entry` run, the views pinned at it: `queue` waiting, `running` under way.
    Reacting { entry: Entry, queue: VecDeque<ReactorName>, running: u32 },
    /// The deployment the entry at `seq` moved the head to is being read and made.
    Deploying { seq: Seq, stage: Deploying },
}

/// How far a deployment has been read.
#[derive(Bound)]
enum Deploying {
    /// The set is being read.
    Set,
    /// The bundles and static config artifacts the set names are being read, those that could not be noted in
    /// `troubles` / `config_troubles`.
    Bundles { set: crate::ReactorSet, troubles: BTreeMap<Digest, Trouble>, config_troubles: BTreeMap<Digest, Trouble> },
}

/// Why a bundle could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Trouble {
    /// The journal keeps no blob of it.
    Missing,
    /// The journal could not read it.
    Failed,
}

/// A view as the root knows it: its runner, the version deployed, the one serving, the one warming, and how far the
/// one serving has folded.
#[derive(Bound)]
struct ViewSlot {
    runner: ActorRef<ViewRunner>,
    deployed: Deployment,
    live: Serving,
    warm: Warm,
    reached: Seq,
}

/// Whether a view is deployed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Deployment {
    /// The set the head points at deploys this version.
    Active(ViewRef),
    /// The set the head points at no longer names the view, but a reactor's version reacting still reads it, so this
    /// version runs on, folding and serving, until none does: a reactor upgraded off it waits for a view its new
    /// version reads to swap in, and keeps its old version, which reads this one, if that view fails as it warms.
    Retiring(ViewRef),
    Retired,
}

/// The version of a view serving.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Serving {
    Nothing,
    View(ViewRef),
}

/// Where the version of a view warming stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Warm {
    /// None warms.
    Settled,
    /// This version warms.
    Warming(ViewRef),
    /// This version has folded up to the one serving, and waits for the root to say to swap.
    Warmed(ViewRef),
    /// The root has said to swap this version in, and waits for its runner to say it has.
    Swapping(ViewRef),
}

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

/// A reactor deployed: the version reacting, any version waiting to take over, and the entry it was added at.
#[derive(Bound)]
struct Deployed {
    live: Version,
    cutover: Cutover,
    /// The entry whose move added it: it reacts only to entries after it.
    activated: Seq,
}

/// One version of a reactor.
#[derive(Bound)]
struct Version {
    reference: ReactorRef,
    loop_budget: u32,
    form: Form,
}

/// What a version of a reactor is, as its bundle declares it.
#[derive(Bound)]
enum Form {
    /// It reacts as its manifest declares, with its pre-fetched static config artifact bytes (when configured).
    Ready { manifest: Box<ReactorManifest>, config: Option<Bytes> },
    /// Its bundle or static config could not be read, or does not match its manifest: it reacts to nothing.
    Broken,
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

/// Whether a reactor's next version waits to take over.
#[derive(Bound)]
enum Cutover {
    Settled,
    /// `next` takes over once each of `views` has swapped in its new version.
    Waiting {
        next: Box<Version>,
        views: BTreeSet<ViewName>,
    },
}

/// What the root knows of a bundle.
#[derive(Bound)]
enum Bundle {
    /// Its blob is being read, for these.
    Loading { waiters: Vec<Waiter> },
    /// Its bytes, and what they declare.
    Known { wasm: Bytes, views: ViewsDeclared, reactors: ReactorsDeclared },
}

/// What the root knows of a static reactor configuration artifact.
#[derive(Bound)]
enum ConfigArtifact {
    /// Its artifact is being read from the journal.
    Loading,
    /// Its kind and plain bytes, cached for every reaction of reactors binding this digest.
    Known { kind_key: KindKey, kind_id: KindId, payload: Bytes },
}

/// Compilation state of a reactor bundle cached by digest.
#[derive(Bound)]
enum Compiled {
    /// One compile is in flight on a compiler; these reactions spawn once it lands.
    Compiling { waiting: Vec<PendingSpawn> },
    /// Compiled once and shareable into every [`Reaction`] child actor.
    Ready(Handle<ReactorBundleCode>),
}

/// A reaction waiting for its bundle's one-time compilation to finish before spawning its [`Reaction`] child.
#[derive(Bound)]
struct PendingSpawn {
    number: u64,
    reactor: ReactorName,
    reference: ReactorRef,
    entry: Entry,
    reads: Vec<ViewName>,
    emits: Vec<Emission>,
    config: Option<Bytes>,
}

/// What a bundle declares of views.
#[derive(Bound)]
enum ViewsDeclared {
    Read(ViewBundleManifest),
    Invalid(Str),
}

/// What a bundle declares of reactors.
#[derive(Bound)]
enum ReactorsDeclared {
    Read(ReactorBundleManifest),
    Invalid(Str),
}

/// What waits for a bundle.
#[derive(Bound)]
enum Waiter {
    /// The deployment being made.
    Deploy,
    /// A description of its views asked.
    DescribeViews(Held<ViewBundleDescribed>),
    /// A description of its reactors asked.
    DescribeReactors(Held<ReactorBundleDescribed>),
}

/// A reaction under way: its reactor, the entry it reacts to, the views its manifest reads, and where it stands.
#[derive(Bound)]
struct ActiveReaction {
    reactor: ReactorName,
    seq: Seq,
    reads: Vec<ViewName>,
    state: ActiveState,
}

/// Where an active reaction stands in [`Reactors`].
#[derive(Bound)]
enum ActiveState {
    /// Waiting for its reactor bundle's one-time compilation.
    Compiling,
    /// Running as its own [`Reaction`] child actor.
    Running { child: ActorRef<Reaction> },
    /// Its terminal batch is queued or appending to the journal.
    Committing,
}

/// What an append the root makes commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Commit {
    /// What the reaction of this number came to.
    Reaction { number: u64, outcome: Outcome },
    /// A fault the root records.
    Record,
}

/// Whether a reaction's commit holds what it emitted, or its fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.reaction_outcome")]
pub enum Outcome {
    Output,
    Fault,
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

#[actor(depends(Journal), spawns(ViewRunner, Reaction, ReactorBundleCompiler))]
impl Reactors {
    /// Listens for the log's advances, asks its head, and subscribes to `Stop`.
    fn begin(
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
            views: BTreeMap::new(),
            deployed: BTreeMap::new(),
            bundles: BTreeMap::new(),
            configs: BTreeMap::new(),
            compiled: BTreeMap::new(),
            reactions: BTreeMap::new(),
            forwards: BTreeMap::new(),
            held: VecDeque::new(),
            lane: Lane::default(),
            next: 0,
        })
    }

    /// Forwards the query to the view's runner, which answers it, once the root has replayed the log it began with:
    /// not deployed at once when no such view is.
    #[request]
    fn query_view(&mut self, query: QueryView, turn: &mut Turn<'_, Self>) -> Result<Later<ViewQueried>, Fault> {
        let (held, later) = turn.hold();
        if self.is_replaying() {
            self.held.push_back(HeldQuery { query, held });
            return Ok(later);
        }
        self.forward(&query, held, turn)?;

        Ok(later)
    }

    #[request]
    fn describe_view_bundle(
        &mut self,
        DescribeViewBundle { bundle }: DescribeViewBundle,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ViewBundleDescribed>, Fault> {
        let (held, later) = turn.hold();
        self.want_bundle(bundle.digest(), Waiter::DescribeViews(held), turn)?;

        Ok(later)
    }

    #[request]
    fn describe_reactor_bundle(
        &mut self,
        DescribeReactorBundle { bundle }: DescribeReactorBundle,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ReactorBundleDescribed>, Fault> {
        let (held, later) = turn.hold();
        self.want_bundle(bundle.digest(), Waiter::DescribeReactors(held), turn)?;

        Ok(later)
    }

    /// The log moved on: it is read up to its new head.
    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.lane.advanced(head);

        self.pump(turn)
    }

    #[tell]
    fn view_reached(
        &mut self,
        ViewReached { name, seq }: ViewReached,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        if let Some(slot) = self.views.get_mut(&name) {
            slot.reached = slot.reached.max(seq);
        }

        turn.unguarded(|turn| self.pump(turn))
    }

    #[tell]
    fn view_warmed(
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

    #[tell]
    fn view_swapped(
        &mut self,
        swapped: ViewSwapped,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        turn.unguarded(|turn| {
            self.swapped(swapped, turn)?;

            self.pump(turn)
        })
    }

    #[tell]
    fn view_faulted(
        &mut self,
        faulted: ViewFaulted,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        turn.unguarded(|turn| {
            self.view_failed(&faulted, turn)?;

            self.pump(turn)
        })
    }

    /// A [`Reaction`] child finished and handed back its terminal batch for the append lane.
    #[tell]
    fn reaction_finished(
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
    #[ended]
    fn child_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_child_ended(&ended, turn)?;

        self.pump(turn)
    }

    /// The program is stopping: every cached compiled bundle handle is released, every query held is answered that its
    /// view is not deployed, and nothing more starts.
    #[on]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.phase = Phase::Stopping;
        for active in mem::take(&mut self.reactions).into_values() {
            if let ActiveState::Running { child } = active.state {
                turn.interrupt(child)?;
                turn.to(child).send(&CancelReaction)?;
            }
        }
        for compiled in mem::take(&mut self.compiled).into_values() {
            if let Compiled::Ready(code) = compiled {
                let _ = turn.give(code)?;
            }
        }
        for HeldQuery { held, .. } in mem::take(&mut self.held) {
            turn.answer(held, &ViewQueried::NotDeployed)?;
        }

        Ok(())
    }

    #[answer]
    fn headed(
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

    #[answer]
    fn paged(
        &mut self,
        (answered, PagingLog): (Answered<EntriesRead>, PagingLog),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.page_read(answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn appended(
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

    #[answer]
    fn fetched(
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

    #[answer]
    fn compiled(
        &mut self,
        (answered, Compiling { digest }): (Answered<ReactorBundleCompiled>, Compiling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.bundle_compiled(digest, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn asked(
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

        self.forward_held(turn)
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

    /// Forwards the queries held, in the order asked, once the root has replayed the log it began with.
    fn forward_held(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_replaying() {
            return Ok(());
        }
        for HeldQuery { query, held } in mem::take(&mut self.held) {
            self.forward(&query, held, turn)?;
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
}
