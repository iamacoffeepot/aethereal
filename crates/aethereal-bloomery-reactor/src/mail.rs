//! What an actor asks the reactors' root and a view's runner, what it is answered, and what the two tell each other
//! (ADR-0065, §6).
//!
//! Every kind here crosses actor mail: bytes travel as a blob, [`Bytes`], and text of any length as a [`Utf8`], so a
//! fault's detail of any length crosses (ADR-0042, ADR-0062).

use crate::{Subscription, ViewFaultReason, ViewName, ViewRef};
use aethereal_actor::{Bytes, Utf8};
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_data::{Bound, Key, KindId, KindKey, Plain};
use alloc::vec::Vec;

/// Answer the query whose bare bytes are `query` from the view `view`: asked of the view's runner at
/// `/reactors/view/<view>`, which answers on its own partition, or of [`Reactors`](crate::Reactors), which forwards it
/// there. Answered a [`ViewQueried`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.reactor.query_view")]
pub struct QueryView {
    /// The view asked.
    pub view: ViewName,
    /// The query, its bare bytes in the kind the view is asked.
    pub query: Bytes,
}

/// What became of a [`QueryView`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.reactor.view_queried")]
pub enum ViewQueried {
    /// The view's answer, of this kind, its bare bytes.
    Answer {
        /// The key of the answer's kind.
        kind_key: KindKey,
        /// The id of the answer's kind.
        kind_id: KindId,
        /// The answer's bare bytes.
        payload: Bytes,
    },
    /// The view refused the query.
    Fault {
        /// Why, as text in a blob.
        detail: Utf8,
    },
    /// No view of that name is deployed: none ever was, it was retired, or the program is stopping.
    NotDeployed,
    /// The view is deployed, but its version failed and no version warms to replace it.
    Faulted,
}

/// Identifies an active reactive query subscription on a view's runner (ADR-0065).
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
#[kind(name = "bloomery.reactor.watch_id")]
pub struct WatchId(u64);

impl WatchId {
    /// Builds a watch identifier from its raw counter value.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The underlying numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Subscribe to reactive query updates for `query` on `view`: asked of the view's runner at `/reactors/view/<view>`
/// directly or of [`Reactors`](crate::Reactors), which forwards it to the runner carrying the subscriber's
/// [`ProtocolRef`](aethereal_actor::ProtocolRef) so updates push directly from the runner. Answered a [`ViewWatched`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.reactor.watch_view")]
pub struct WatchView {
    /// The view to watch.
    pub view: ViewName,
    /// The query, its bare bytes in the kind the view is asked.
    pub query: Bytes,
}

/// What became of a [`WatchView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_watched")]
pub enum ViewWatched {
    /// Subscription registered; [`ViewUpdated`] notifications will carry `watch`.
    Watching {
        /// Identifier for this subscription, used to correlate updates and to [`UnwatchView`].
        watch: WatchId,
    },
    /// No view of that name is deployed: none ever was, it was retired, or the program is stopping.
    NotDeployed,
    /// The view is deployed, but its version failed with none warming to replace it, or its watch limit was reached.
    Faulted,
}

/// Cancel an active [`WatchView`] subscription owned by the sender: told directly to `/reactors/view/<view>` or via
/// [`Reactors`](crate::Reactors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.unwatch_view")]
pub struct UnwatchView {
    /// The watched view.
    pub view: ViewName,
    /// The subscription identifier returned in [`ViewWatched::Watching`].
    pub watch: WatchId,
}

/// A deduplicated reactive query update pushed directly from a view's runner to a watching actor when the watch
/// initializes, when a matching fold or shadow swap changes the answer digest, or when the view faults or retires.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.reactor.view_updated")]
pub struct ViewUpdated {
    /// The subscription identifier returned in [`ViewWatched::Watching`].
    pub watch: WatchId,
    /// The view that produced this update.
    pub view: ViewName,
    /// The journal sequence the serving view had folded through when producing this update.
    pub seq: Seq,
    /// The query answer or terminal view status.
    pub answer: ViewQueried,
}

/// Waits until [`Reactors`](crate::Reactors) has finished startup replay and `view` is actively deployed, or until
/// [`Reactors`](crate::Reactors) stops. Answered a [`ViewAvailable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.await_view")]
pub struct AwaitView {
    /// The view to wait for.
    pub view: ViewName,
}

/// What became of an [`AwaitView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_available")]
pub enum ViewAvailable {
    /// The view is actively deployed and ready to accept [`WatchView`] and [`QueryView`].
    Ready,
    /// [`Reactors`](crate::Reactors) is stopping before the view was deployed.
    Stopping,
}

/// Waits until [`Reactors`](crate::Reactors) has finished startup replay, moved its barrier through `through`, and
/// every active view has reached `through` (or [`Reactors`](crate::Reactors) stops). Answered a [`BarrierReached`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.await_barrier")]
pub struct AwaitBarrier {
    /// Journal sequence that the barrier and all active views must reach.
    pub through: Seq,
}

/// Confirmation that [`Reactors`](crate::Reactors) reached at least the awaited sequence (or is stopping).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.barrier_reached")]
pub struct BarrierReached {
    /// Barrier sequence at the moment the waiter was answered.
    pub barrier: Seq,
}

/// What the view bundle `bundle` declares: asked of [`Reactors`](crate::Reactors), and answered a
/// [`ViewBundleDescribed`], read from its `bloomery.views` section without running it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.describe_view_bundle")]
pub struct DescribeViewBundle {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
}

/// What became of a [`DescribeViewBundle`].
#[derive(Bound)]
#[kind(name = "bloomery.reactor.view_bundle_described")]
pub enum ViewBundleDescribed {
    /// The bundle's [`ViewBundleManifest`](crate::ViewBundleManifest), packed as plain data.
    Found {
        /// The manifest's plain bytes.
        manifest: Bytes,
    },
    /// The journal keeps no blob of that digest.
    Missing,
    /// The blob is not a view module, or its manifest does not read.
    Invalid {
        /// Why, as text in a blob.
        detail: Utf8,
    },
    /// The journal could not read it.
    Failed,
}

/// What the reactor bundle `bundle` declares: asked of [`Reactors`](crate::Reactors), and answered a
/// [`ReactorBundleDescribed`], read from its `bloomery.reactors` section without running it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.describe_reactor_bundle")]
pub struct DescribeReactorBundle {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
}

/// What became of a [`DescribeReactorBundle`].
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reactor_bundle_described")]
pub enum ReactorBundleDescribed {
    /// The bundle's [`ReactorBundleManifest`](crate::ReactorBundleManifest), packed as plain data.
    Found {
        /// The manifest's plain bytes.
        manifest: Bytes,
    },
    /// The journal keeps no blob of that digest.
    Missing,
    /// The blob is not a reactor module, or its manifest does not read.
    Invalid {
        /// Why, as text in a blob.
        detail: Utf8,
    },
    /// The journal could not read it.
    Failed,
}

/// Run the view `view`, which folds the kinds `subscribes`, from the bundle whose `.wasm` bytes are `wasm`: told by
/// the root to a view's runner. A runner with no view serving makes it its view once it has folded up to `target`, the
/// root's barrier as it deployed it, however far the root has moved its barrier since; one serving another warms it
/// beside that one, from the log's start, until the root tells it to [`Swap`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.reactor.deploy")]
pub struct Deploy {
    /// The view.
    pub view: ViewRef,
    /// What its manifest says it subscribes to.
    pub subscribes: Vec<Subscription>,
    /// Its bundle's `.wasm` bytes.
    pub wasm: Bytes,
    /// The entry it folds up to before it serves in place of none: the root's barrier as it deploys, and never further,
    /// so a view deployed again by a restart's replay is not folded past an entry a reaction has yet to run on.
    pub target: Seq,
}

/// Let go of every version of the view: told by the root to a runner whose view is no longer deployed. The runner stays,
/// answering every query [`ViewQueried::NotDeployed`], so the view can be deployed again under its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.retire")]
pub struct Retire;

/// Fold up to the entry at `to`, and no further: told by the root to each runner as it moves its barrier on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.advance")]
pub struct Advance {
    /// The furthest entry the view folds.
    pub to: Seq,
}

/// Swap in the warmed view `view` once it and the view serving have folded up to the same entry: told by the root,
/// between reactions, to a runner that said it was [`ViewWarmed`]. The runner pins that entry, the cutover, as the
/// order comes, the furthest either version is already bound to reach, and folds neither past it until they swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.swap")]
pub struct Swap {
    /// The view to swap in.
    pub view: ViewRef,
}

/// The view `name` serves a state folded up to `seq`: told by its runner to the root once it reaches its target, or as
/// soon as it has nothing that will.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_reached")]
pub struct ViewReached {
    /// The view.
    pub name: ViewName,
    /// How far it has folded.
    pub seq: Seq,
}

/// The view `view`, warming beside the one serving under `name`, has folded as far as the one serving: told by its
/// runner to the root, which answers [`Swap`] when no reaction is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_warmed")]
pub struct ViewWarmed {
    /// The view's name.
    pub name: ViewName,
    /// The view warmed.
    pub view: ViewRef,
}

/// The view `view` serves under `name` from the entry `seq` on, the one before it let go: told by its runner to the
/// root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_swapped")]
pub struct ViewSwapped {
    /// The view's name.
    pub name: ViewName,
    /// The view now serving.
    pub view: ViewRef,
    /// The entry both had folded up to as it swapped.
    pub seq: Seq,
}

/// The view `view` under `name` failed at the entry `entry`: told by its runner to the root, which records it as a
/// [`ViewFault`](crate::ViewFault). A view serving answers [`ViewQueried::Faulted`] unless a version warms to
/// replace it; one warming beside one serving is let go, and the one serving stays.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.reactor.view_faulted")]
pub struct ViewFaulted {
    /// The view's name.
    pub name: ViewName,
    /// The view that failed.
    pub view: ViewRef,
    /// The entry it failed at.
    pub entry: Seq,
    /// Why.
    pub reason: ViewFaultReason,
    /// What failed, as text in a blob.
    pub detail: Utf8,
}
