//! Guest-addressable marker, config, and actor interface for [`Reactors`] (ADR-0006, ADR-0059, ADR-0065).
//!
//! Under `mail` without `host`, `Reactors`, `ReactorConfig`, and their host-resource-bearing state fields erase their
//! host-only handles/actor references while preserving exact wire `KindId`s, so actor guests (such as `Desk`) address
//! `path::<Reactors>(())` for [`QueryView`], [`DescribeViewBundle`], and [`DescribeReactorBundle`] without linking the
//! host-side view/reactor runtime.

use crate::depths::Depths;
use crate::inspect::{InspectReactors, ReactorsSnapshot};
use crate::mail::{
    AwaitBarrier, AwaitView, BarrierReached, DescribeReactorBundle, DescribeViewBundle, QueryView,
    ReactorBundleDescribed, UnwatchView, ViewAvailable, ViewBundleDescribed, ViewQueried, ViewUpdated, ViewWatched,
    WatchView,
};
use crate::{
    Cursors, Emission, ReactorBundleManifest, ReactorManifest, ReactorName, ReactorRef, ReactorSet, ViewBundleManifest,
    ViewName, ViewRef,
};
use aethereal_actor::{ActorRef, Bytes, Given, Handle, Held, Later, ProtocolRef, Speaks, actor};
use aethereal_bloomery_journal::{Entry, Lane, Ref, Seq, Symbol};
use aethereal_data::{Bound, Digest, KindId, KindKey, Plain, Str};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;

#[cfg(feature = "host")]
use crate::host::{
    Appending, Asking, Compiling, Fetching, Heading, PagingLog, Reaction, ReactionFinished, ReactorBundleCode,
    ReactorBundleCompiled, ReactorBundleCompiler, ReactorCompiler, ViewCompiler, ViewFaulted, ViewReached, ViewRunner,
    ViewSwapped, ViewWarmed, Watching,
};
#[cfg(feature = "host")]
use aethereal_actor::guard::Child;
#[cfg(feature = "host")]
use aethereal_actor::{Answered, Beginning, Ended, Fault, Stop, Turn};
#[cfg(feature = "host")]
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactRead, EntriesRead, HeadIs, Journal};

/// The reactors' root's bounds: the head it deploys from, its bounds, and those it runs each reaction and view within.
/// How many bundles its executors keep compiled is its host's.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.reactor.reactor_bounds")]
pub struct ReactorBounds {
    /// The symbol of the head whose moves deploy views and reactors.
    pub reactor_set_symbol: Symbol,
    /// The most reactions in flight at once, for one entry.
    pub most_concurrent_reactions: u32,
    /// The most events one reaction emits.
    pub most_intents_per_reaction: u32,
    /// The most times one reactor may already appear on an entry's causal chain.
    pub most_loop_iterations: u32,
    /// The most causes an entry a reactor reacts to stands behind (acyclic causal DAG ceiling).
    pub most_causal_depth: u32,
    /// What each view's runner is made from.
    pub view: ViewConfig,
    /// The fuel each reaction is given.
    pub reactor_fuel_limit: u64,
    /// The most bytes a reaction's linear memory grows to.
    pub reactor_memory_limit_bytes: u64,
    /// The most bytes a fault's detail keeps.
    pub most_fault_detail_bytes: u32,
}

/// Whether and how a view's runner captures and restores materialized snapshots (ADR-0065).
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.reactor.view_snapshots")]
pub enum ViewSnapshots {
    /// Snapshots are disabled; views always fold from `Seq::ZERO`.
    Disabled,
    /// Restores from the latest verified snapshot on open and captures a new snapshot after folding at least
    /// `every_entries` entries (bounded to `most_bytes`).
    Enabled {
        /// Non-zero entry interval between snapshots.
        every_entries: u32,
        /// Non-zero maximum snapshot payload bytes accepted for saving or loading.
        most_bytes: u64,
    },
}

/// What a view's runner runs its view within: its batches, its fuel and memory, its snapshots, and its faults' details.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.reactor.view_config")]
pub struct ViewConfig {
    /// The most entries it reads, and folds, in one call.
    pub catchup_batch_size: u32,
    /// The fuel its view is given for each call.
    pub fuel_limit: u64,
    /// The most bytes its view's linear memory grows to.
    pub memory_limit_bytes: u64,
    /// The most bytes a fault's detail keeps.
    pub most_fault_detail_bytes: u32,
    /// Snapshot capture and restore policy.
    pub snapshots: ViewSnapshots,
}

/// What the reactors' root is made from: its bounds, and the compilers its host hands it, none on a host that compiles
/// no bundle, where every view and every reaction faults that it serves no executor (ADR-0010, ADR-0065).
#[aethereal_data::kind(name = "bloomery.reactor.reactor_config", erase(without = "host"))]
#[derive(Bound)]
pub struct ReactorConfig {
    pub bounds: ReactorBounds,
    /// What compiles views' bundles, a share of which each view's runner keeps.
    pub views: Option<Given<ViewCompiler>>,
    /// What compiles reactors' bundles.
    pub reactors: Option<Given<ReactorCompiler>>,
}

/// The reactors' root: the singleton that deploys views and reactors and runs them over the journal, at
/// `path::<Reactors>(())` (ADR-0065).
///
/// An actor asks it to [`QueryView`], forwarded to the view's runner, and to [`DescribeViewBundle`] and
/// [`DescribeReactorBundle`], answered from the bundle's section without running it. Under `mail` without `host`, its
/// host-side handles are erased so guest screens address it as a marker without linking the host runtime.
#[aethereal_data::kind(name = "bloomery.reactor.reactors", erase(without = "host"))]
#[derive(Bound)]
pub struct Reactors {
    pub(crate) config: ReactorBounds,
    pub(crate) view_compiler: Option<Handle<ViewCompiler>>,
    pub(crate) reactor_compiler: Option<Handle<ReactorCompiler>>,
    pub(crate) compilers: u64,
    pub(crate) phase: Phase,
    pub(crate) startup: Startup,
    pub(crate) paging: Paging,
    pub(crate) cursors: Cursors,
    pub(crate) depths: Depths,
    pub(crate) read: Seq,
    pub(crate) pending: VecDeque<Entry>,
    pub(crate) barrier: Seq,
    pub(crate) step: Step,
    pub current_set: Option<Ref<ReactorSet>>,
    pub(crate) views: BTreeMap<ViewName, ViewSlot>,
    pub(crate) deployed: BTreeMap<ReactorName, Deployed>,
    pub(crate) bundles: BTreeMap<Digest, Bundle>,
    pub(crate) configs: BTreeMap<Digest, ConfigArtifact>,
    pub(crate) compiled: BTreeMap<Digest, Compiled>,
    pub(crate) reactions: BTreeMap<u64, ActiveReaction>,
    pub(crate) forwards: BTreeMap<u64, Held<ViewQueried>>,
    pub(crate) watch_forwards: BTreeMap<u64, Held<ViewWatched>>,
    pub(crate) held: VecDeque<HeldRequest>,
    pub view_waiters: Vec<ViewWaiter>,
    pub barrier_waiters: Vec<BarrierWaiter>,
    pub(crate) lane: Lane<Commit>,
    pub(crate) next: u64,
}

/// One [`AwaitView`] held until its named view becomes active or the root stops.
#[derive(Bound)]
pub struct ViewWaiter {
    pub view: ViewName,
    pub held: Held<ViewAvailable>,
}

/// One [`AwaitBarrier`] held until the root barrier and every active view reach `through`.
#[derive(Bound)]
pub struct BarrierWaiter {
    pub through: Seq,
    pub held: Held<BarrierReached>,
}

/// A query or watch request held until the root has replayed the log it began with.
#[derive(Bound)]
pub enum HeldRequest {
    Query { query: QueryView, held: Held<ViewQueried> },
    Watch { subscriber: ProtocolRef<(ViewUpdated,)>, watch: WatchView, held: Held<ViewWatched> },
}

/// Where the root is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Phase {
    Folding,
    Feeding,
    Stopping,
}

/// The log's head as the root began.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Startup {
    Asking,
    At(Seq),
}

/// The root's read of the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Paging {
    Idle,
    Asked,
}

/// Where the root stands at the entry after its barrier.
#[derive(Bound)]
pub enum Step {
    Idle,
    Advancing { entry: Entry },
    Reacting { entry: Entry, queue: VecDeque<ReactorName>, running: u32 },
    Deploying { seq: Seq, stage: Deploying },
}

/// How far a deployment has been read.
#[derive(Bound)]
pub enum Deploying {
    Set { reference: Option<Ref<ReactorSet>> },
    Bundles { set: ReactorSet, troubles: BTreeMap<Digest, Trouble>, config_troubles: BTreeMap<Digest, Trouble> },
}

/// Why a bundle could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Trouble {
    Missing,
    Failed,
}

/// A view as the root knows it.
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Bound)]
pub struct ViewSlot {
    pub(crate) runner: ActorRef<ViewRunner>,
    pub(crate) deployed: Deployment,
    pub(crate) live: Serving,
    pub(crate) warm: Warm,
    pub(crate) reached: Seq,
}

/// Whether a view is deployed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Deployment {
    Active(ViewRef),
    Retiring(ViewRef),
    Retired,
}

/// The version of a view serving.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Serving {
    Nothing,
    View(ViewRef),
}

/// Where the version of a view warming stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Warm {
    Settled,
    Warming(ViewRef),
    Warmed(ViewRef),
    Swapping(ViewRef),
}

/// A reactor deployed: the version reacting, any version waiting to take over, and the entry it was added at.
#[derive(Bound)]
pub struct Deployed {
    pub(crate) live: Version,
    pub(crate) cutover: Cutover,
    pub(crate) activated: Seq,
}

/// One version of a reactor.
#[derive(Bound)]
pub struct Version {
    pub(crate) reference: ReactorRef,
    pub(crate) loop_budget: u32,
    pub(crate) form: Form,
}

/// What a version of a reactor is, as its bundle declares it.
#[derive(Bound)]
pub enum Form {
    Ready { manifest: Box<ReactorManifest>, config: Option<Bytes> },
    Broken,
}

/// Whether a reactor's next version waits to take over.
#[derive(Bound)]
pub enum Cutover {
    Settled,
    Waiting { next: Box<Version>, views: BTreeSet<ViewName> },
}

/// What the root knows of a bundle.
#[derive(Bound)]
pub enum Bundle {
    Loading { waiters: Vec<Waiter> },
    Known { wasm: Bytes, views: ViewsDeclared, reactors: ReactorsDeclared },
}

/// What the root knows of a static reactor configuration artifact.
#[derive(Bound)]
pub enum ConfigArtifact {
    Loading,
    Known { kind_key: KindKey, kind_id: KindId, payload: Bytes },
}

/// Compilation state of a reactor bundle cached by digest.
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Bound)]
pub enum Compiled {
    Compiling { waiting: Vec<PendingSpawn> },
    Ready(Handle<ReactorBundleCode>),
}

/// A reaction waiting for its bundle's one-time compilation to finish before spawning its reaction child.
#[derive(Bound)]
pub struct PendingSpawn {
    pub(crate) number: u64,
    pub(crate) reactor: ReactorName,
    pub(crate) reference: ReactorRef,
    pub(crate) entry: Entry,
    pub(crate) reads: Vec<ViewName>,
    pub(crate) emits: Vec<Emission>,
    pub(crate) config: Option<Bytes>,
}

/// What a bundle declares of views.
#[derive(Bound)]
pub enum ViewsDeclared {
    Read(ViewBundleManifest),
    Invalid(Str),
}

/// What a bundle declares of reactors.
#[derive(Bound)]
pub enum ReactorsDeclared {
    Read(ReactorBundleManifest),
    Invalid(Str),
}

/// What waits for a bundle.
#[derive(Bound)]
pub enum Waiter {
    Deploy,
    DescribeViews(Held<ViewBundleDescribed>),
    DescribeReactors(Held<ReactorBundleDescribed>),
}

/// A reaction under way: its reactor, the entry it reacts to, the views its manifest reads, and where it stands.
#[derive(Bound)]
pub struct ActiveReaction {
    pub(crate) reactor: ReactorName,
    pub(crate) seq: Seq,
    pub(crate) reads: Vec<ViewName>,
    pub(crate) state: ActiveState,
}

/// Where an active reaction stands in [`Reactors`].
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Bound)]
pub enum ActiveState {
    Compiling,
    Running { child: ActorRef<Reaction> },
    Committing,
}

/// What an append the root makes commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Commit {
    Reaction { number: u64, outcome: Outcome },
    Record,
}

/// Whether a reaction's commit holds what it emitted, or its fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.reaction_outcome")]
pub enum Outcome {
    Output,
    Fault,
}

#[actor(depends(Journal), spawns(ViewRunner, Reaction, ReactorBundleCompiler), run(with = "host"))]
impl Reactors {
    fn begin(config: ReactorConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[request]
    fn query_view(&mut self, query: QueryView, turn: &mut Turn<'_, Self>) -> Result<Later<ViewQueried>, Fault> {
        self.handle_query_view(query, turn)
    }

    #[request]
    fn watch_view(
        &mut self,
        watch: WatchView,
        turn: &mut Turn<'_, Self, Speaks<(ViewUpdated,)>>,
    ) -> Result<Later<ViewWatched>, Fault> {
        self.handle_watch_view(watch, turn)
    }

    #[tell]
    fn unwatch_view(&mut self, unwatch: UnwatchView, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unwatch_view(unwatch, turn)
    }

    #[request]
    fn describe_view_bundle(
        &mut self,
        describe: DescribeViewBundle,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ViewBundleDescribed>, Fault> {
        self.handle_describe_view_bundle(describe, turn)
    }

    #[request]
    fn describe_reactor_bundle(
        &mut self,
        describe: DescribeReactorBundle,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<ReactorBundleDescribed>, Fault> {
        self.handle_describe_reactor_bundle(describe, turn)
    }

    #[request]
    fn inspect_reactors(&mut self, _: InspectReactors) -> Result<ReactorsSnapshot, Fault> {
        Ok(self.handle_inspect_reactors())
    }

    #[request]
    fn await_view(&mut self, request: AwaitView, turn: &mut Turn<'_, Self>) -> Result<Later<ViewAvailable>, Fault> {
        self.handle_await_view(request, turn)
    }

    #[request]
    fn await_barrier(
        &mut self,
        request: AwaitBarrier,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<BarrierReached>, Fault> {
        self.handle_await_barrier(request, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn advanced(&mut self, advanced: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_advanced(advanced, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn view_reached(
        &mut self,
        reached: ViewReached,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        self.handle_view_reached(reached, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn view_warmed(&mut self, warmed: ViewWarmed, turn: &mut Turn<'_, Self, Child<ViewRunner>>) -> Result<(), Fault> {
        self.handle_view_warmed(warmed, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn view_swapped(
        &mut self,
        swapped: ViewSwapped,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        self.handle_view_swapped(swapped, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn view_faulted(
        &mut self,
        faulted: ViewFaulted,
        turn: &mut Turn<'_, Self, Child<ViewRunner>>,
    ) -> Result<(), Fault> {
        self.handle_view_faulted(&faulted, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn reaction_finished(
        &mut self,
        finished: ReactionFinished,
        turn: &mut Turn<'_, Self, Child<Reaction>>,
    ) -> Result<(), Fault> {
        self.handle_reaction_finished(finished, turn)
    }

    #[ended]
    fn child_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_child_ended(&ended, turn)
    }

    #[on]
    fn stop(&mut self, stop: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_stop(stop, turn)
    }

    #[answer]
    fn headed(&mut self, answered: (Answered<HeadIs>, Heading), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_headed(answered, turn)
    }

    #[answer]
    fn paged(&mut self, answered: (Answered<EntriesRead>, PagingLog), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_paged(answered, turn)
    }

    #[answer]
    fn appended(&mut self, answered: (Answered<Appended>, Appending), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_appended(answered, turn)
    }

    #[answer]
    fn fetched(
        &mut self,
        answered: (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_fetched(answered, turn)
    }

    #[answer]
    fn compiled(
        &mut self,
        answered: (Answered<ReactorBundleCompiled>, Compiling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_compiled(answered, turn)
    }

    #[answer]
    fn asked(&mut self, answered: (Answered<ViewQueried>, Asking), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_asked(answered, turn)
    }

    #[answer]
    fn watched(&mut self, answered: (Answered<ViewWatched>, Watching), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_watched(answered, turn)
    }
}

#[cfg(test)]
mod kind_tests {
    use super::{ReactorConfig, Reactors};
    use aethereal_data::KindId;

    #[test]
    fn the_reactors_kind_is_the_same_with_and_without_host() {
        // Catches a field of `Reactors` or `ReactorConfig` gated on a feature, or an erased copy laid out apart from
        // the host one: a guest built with `mail` alone that lists `Reactors` in its `depends` would name a kind its
        // host has none of.
        // Tripwire: the ids of `Reactors` and `ReactorConfig`, identical with `host` and with `mail` alone, which
        // `cargo xtask check` builds and tests both ways.
        assert_eq!(u64::from_le_bytes(KindId::of::<Reactors>().plain_bytes()), 0x9535_5c4c_8701_b2a5);
        assert_eq!(u64::from_le_bytes(KindId::of::<ReactorConfig>().plain_bytes()), 0xb6bf_efad_b2e7_0c11);
    }
}
