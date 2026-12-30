//! Live runtime introspection kinds for [`Reactors`](crate::Reactors): `InspectReactors` and `ReactorsSnapshot`.
//!
//! Plain `no_std` data so tool specs, guest programs, and host workers can share the exact same snapshot types.

use crate::{ReactorName, ReactorRef, ReactorSet, ViewName, ViewRef};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_data::Plain;
use alloc::vec::Vec;

/// Asks [`Reactors`](crate::Reactors) for a live snapshot of its deployed views, reactors, and active reactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.inspect_reactors")]
pub struct InspectReactors;

/// Lifecycle phase of the [`Reactors`](crate::Reactors) root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.root_phase")]
pub enum ReactorRootPhase {
    /// Catching up from startup replay.
    Folding,
    /// Following live journal advances.
    Feeding,
    /// Shutting down.
    Stopping,
}

/// Active step at the [`Reactors`](crate::Reactors) barrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.root_step")]
pub enum ReactorRootStep {
    /// Caught up to the last read entry.
    Idle,
    /// Advancing view runners to `seq` before reacting.
    Advancing { seq: Seq },
    /// Running reactions at `seq`.
    Reacting { seq: Seq, running: u32, queued: u32 },
    /// Applying a `ReactorSet` deployment from `seq`.
    Deploying { seq: Seq },
}

/// Deployment state of one view slot in [`Reactors`](crate::Reactors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_deployment_status")]
pub enum ViewDeploymentStatus {
    /// Actively deployed under the current `ReactorSet`.
    Active(ViewRef),
    /// Removed from the latest `ReactorSet` but kept alive while a reactor still reads it.
    Retiring(ViewRef),
    /// Retired and no longer serving.
    Retired,
}

/// Shadow-warming cutover state of a replacement view version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_warm_status")]
pub enum ViewWarmStatus {
    /// No replacement version warming.
    Settled,
    /// Shadow-warming `ViewRef` from `Seq::ZERO` toward the barrier.
    Warming(ViewRef),
    /// Warmed up to the serving version and waiting for a quiet point between reactions to swap.
    Warmed(ViewRef),
    /// Executing the atomic cutover swap to `ViewRef`.
    Swapping(ViewRef),
}

/// Runtime status of one deployed view.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_runtime_status")]
pub struct ViewRuntimeStatus {
    pub name: ViewName,
    pub deployed: ViewDeploymentStatus,
    /// The version currently answering queries (`None` if not yet caught up or faulted).
    pub serving: Option<ViewRef>,
    pub warm: ViewWarmStatus,
    /// Furthest journal entry this view runner has folded.
    pub reached_seq: Seq,
    /// Entries behind the root's barrier (`barrier_seq - reached_seq`).
    pub lag_entries: u64,
}

/// Runtime status of one deployed reactor.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.reactor_runtime_status")]
pub struct ReactorRuntimeStatus {
    pub name: ReactorName,
    pub live: ReactorRef,
    /// `true` when its manifest loaded cleanly; `false` when its bundle failed validation.
    pub ready: bool,
    pub activated_seq: Seq,
    /// Replacement version waiting for its required views to finish warming before taking over.
    pub waiting_cutover: Option<ReactorRef>,
    /// Views that must finish warming before `waiting_cutover` takes over.
    pub waiting_views: Vec<ViewName>,
}

/// Execution phase of one in-flight reaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.active_reaction_phase")]
pub enum ActiveReactionPhase {
    Compiling,
    Running,
    Committing,
}

/// Status of one reaction currently in flight.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.active_reaction_status")]
pub struct ActiveReactionStatus {
    pub reactor: ReactorName,
    pub seq: Seq,
    pub state: ActiveReactionPhase,
}

/// Live snapshot of [`Reactors`](crate::Reactors): active `ReactorSet`, cursor/barrier progress, deployed views
/// (with shadow-warming and lag), deployed reactors (with pending cutovers), and in-flight reactions.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.reactors_snapshot")]
pub struct ReactorsSnapshot {
    /// Most recently applied `ReactorSet` artifact ref, if one has been deployed.
    pub reactor_set: Option<Ref<ReactorSet>>,
    pub phase: ReactorRootPhase,
    /// Furthest journal entry read by the root.
    pub read_seq: Seq,
    /// Furthest journal entry reactions and views have reached.
    pub barrier_seq: Seq,
    /// Entries buffered behind the barrier waiting to advance.
    pub pending_entries: u32,
    pub step: ReactorRootStep,
    pub views: Vec<ViewRuntimeStatus>,
    pub reactors: Vec<ReactorRuntimeStatus>,
    pub active_reactions: Vec<ActiveReactionStatus>,
}
