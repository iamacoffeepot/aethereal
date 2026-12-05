//! What an actor asks the reactors' root and a view's runner, what it is answered, and what the two tell each other
//! (ADR-0065, §6).
//!
//! Every kind here crosses actor mail: bytes travel as a blob, [`Bytes`], and text of any length as a [`Utf8`], so a
//! fault's detail of any length crosses (ADR-0042, ADR-0062).

use crate::{ViewFaultReason, ViewName, ViewRef};
use aethereal_actor::{Bytes, Utf8};
use aethereal_data::{Bound, KindId, KindKey, Plain};
use aethereal_mobius_journal::{Blob, Ref, Seq};
use alloc::vec::Vec;

/// Answer the query whose bare bytes are `query` from the view `view`: asked of the view's runner at
/// `/reactors/view/<view>`, which answers on its own partition, or of [`Reactors`](crate::Reactors), which forwards it
/// there. Answered a [`ViewQueried`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.mobius.reactor.query_view")]
pub struct QueryView {
    /// The view asked.
    pub view: ViewName,
    /// The query, its bare bytes in the kind the view is asked.
    pub query: Bytes,
}

/// What became of a [`QueryView`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.mobius.reactor.view_queried")]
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

/// What the view bundle `bundle` declares: asked of [`Reactors`](crate::Reactors), and answered a
/// [`ViewBundleDescribed`], read from its `aethereal.mobius.views` section without running it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.describe_view_bundle")]
pub struct DescribeViewBundle {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
}

/// What became of a [`DescribeViewBundle`].
#[derive(Bound)]
#[kind(name = "aether.mobius.reactor.view_bundle_described")]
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
/// [`ReactorBundleDescribed`], read from its `aethereal.mobius.reactors` section without running it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.describe_reactor_bundle")]
pub struct DescribeReactorBundle {
    /// The bundle's `.wasm` bytes.
    pub bundle: Ref<Blob>,
}

/// What became of a [`DescribeReactorBundle`].
#[derive(Bound)]
#[kind(name = "aether.mobius.reactor.reactor_bundle_described")]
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
#[kind(name = "aether.mobius.reactor.deploy")]
pub struct Deploy {
    /// The view.
    pub view: ViewRef,
    /// The kinds its manifest says it folds.
    pub subscribes: Vec<KindKey>,
    /// Its bundle's `.wasm` bytes.
    pub wasm: Bytes,
    /// The entry it folds up to before it serves in place of none: the root's barrier as it deploys, and never further,
    /// so a view deployed again by a restart's replay is not folded past an entry a reaction has yet to run on.
    pub target: Seq,
}

/// Let go of every version of the view: told by the root to a runner whose view is no longer deployed. The runner stays,
/// answering every query [`ViewQueried::NotDeployed`], so the view can be deployed again under its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.retire")]
pub struct Retire;

/// Fold up to the entry at `to`, and no further: told by the root to each runner as it moves its barrier on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.advance")]
pub struct Advance {
    /// The furthest entry the view folds.
    pub to: Seq,
}

/// Swap in the warmed view `view` once it and the view serving have folded up to the same entry: told by the root,
/// between reactions, to a runner that said it was [`ViewWarmed`]. The runner pins that entry, the cutover, as the
/// order comes, the furthest either version is already bound to reach, and folds neither past it until they swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.swap")]
pub struct Swap {
    /// The view to swap in.
    pub view: ViewRef,
}

/// The view `name` serves a state folded up to `seq`: told by its runner to the root once it reaches its target, or as
/// soon as it has nothing that will.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.view_reached")]
pub struct ViewReached {
    /// The view.
    pub name: ViewName,
    /// How far it has folded.
    pub seq: Seq,
}

/// The view `view`, warming beside the one serving under `name`, has folded as far as the one serving: told by its
/// runner to the root, which answers [`Swap`] when no reaction is under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.view_warmed")]
pub struct ViewWarmed {
    /// The view's name.
    pub name: ViewName,
    /// The view warmed.
    pub view: ViewRef,
}

/// The view `view` serves under `name` from the entry `seq` on, the one before it let go: told by its runner to the
/// root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mobius.reactor.view_swapped")]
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
#[kind(name = "aether.mobius.reactor.view_faulted")]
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
