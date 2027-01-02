//! Supervision state structures owned by [`Daemons`](crate::Daemons) (ADR-0075, ADR-0076).
//!
//! Types holding host-only `Held<PublishSynced>` use `#[aethereal_data::kind(erase(without = "host"))]` so `Daemons`
//! preserves one identical layout and [`KindId`](aethereal_data::KindId) across host and `no_std` guest builds without
//! linking `aethereal-library` into guests (ADR-0006).

#[cfg(feature = "host")]
use crate::{BatchResult, StartResult, StopResult};
use crate::{DaemonId, DaemonSpec, DaemonState, RestartResult, StartRefused, StopMode, Supervised};
use aethereal_actor::{Held, JobId, ProtocolRef};
use aethereal_data::{ActorPath, Bound, Digest, KindName, Plain};
#[cfg(feature = "host")]
use aethereal_library::PublishSynced;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Pending `Sleep` job tracked alongside its monotonic generation counter so stale timer completions are ignored.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.daemons.scheduled_timer")]
pub(crate) struct ScheduledTimer {
    pub generation: u64,
    pub job: Option<JobId>,
}

/// In-flight stop or restart coordination attached to a tracked daemon.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.stop_tracking")]
pub(crate) enum StopTracking {
    /// No stop or restart operation is in flight for this daemon.
    #[default]
    Idle,
    /// Stopping as part of cascade operation `op_id` under `mode`.
    Stopping { op_id: u64, mode: StopMode },
}

#[cfg(feature = "host")]
impl StopTracking {
    /// Whether a stop or restart operation is currently in flight.
    pub(crate) const fn is_active(self) -> bool {
        matches!(self, Self::Stopping { .. })
    }
}

/// Per-daemon supervision state kept inside [`Daemons`](crate::Daemons).
#[derive(Bound)]
pub(crate) struct TrackedDaemon {
    pub id: DaemonId,
    pub spec: DaemonSpec,
    /// Stable logical path (`aether.daemons/<kind>` or `aether.daemons/<kind>:<key>`) bound to the current generation.
    pub path: ActorPath,
    pub singleton_deps: Vec<KindName>,
    /// Live concrete generation reference (`None` while in `Backoff` or `Faulted`).
    pub actor: Option<ProtocolRef<Supervised>>,
    pub state: DaemonState,
    pub generation: u64,
    pub crashes: u32,
    pub recent_crashes_nanos: Vec<u64>,
    pub timer: ScheduledTimer,
    pub last_blob_hash: Option<Digest>,
    pub stop: StopTracking,
}

/// A start of several daemons, in waves across steps.
#[derive(Bound)]
pub struct StartOp {
    pub starter: Starter,
    pub specs: Vec<DaemonSpec>,
    pub ids: Vec<DaemonId>,
    pub waves: Vec<Vec<u32>>,
    pub next_wave: u32,
    /// Where each daemon this start has started is, by its place in `ids`.
    pub started: BTreeMap<u32, ActorPath>,
    /// The daemons of `ids` an administrator had stopped, which starting them forgets.
    pub stopped_before: Vec<KindName>,
}

/// Who asked for a start, and is told how it went.
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Bound)]
pub enum Starter {
    /// A [`StartDaemon`](crate::StartDaemon) of the daemon at `target`, whose missing dependencies are the others.
    Daemon { held: Held<StartResult>, target: u32 },
    /// A [`StartBatch`](crate::StartBatch).
    Batch { held: Held<BatchResult> },
    /// `Library`'s `SyncPublish` of publish `number`.
    Publish { held: Held<PublishSynced>, number: u64 },
}

/// A start that was refused, told to its starter once what it had started is stopped.
#[derive(Bound)]
pub struct UndoneStart {
    pub starter: Starter,
    pub stopped_before: Vec<KindName>,
    /// The daemon that was refused.
    pub refused: DaemonId,
    pub reason: StartRefused,
}

/// Queued `SyncPublish` waiting for an in-flight publish barrier to settle.
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Bound)]
pub(crate) struct PendingSyncPublish {
    pub number: u64,
    pub kinds: Vec<KindName>,
    pub held: Held<PublishSynced>,
}

/// State kept while stopping a target daemon and its cascade dependents for `RestartDaemon`.
#[derive(Bound)]
pub(crate) struct RestartTargetState {
    pub target: DaemonId,
    pub target_spec: DaemonSpec,
    pub old_hash: Option<Digest>,
    pub held: Held<RestartResult>,
    pub respawn_dependents: Vec<DaemonSpec>,
}

/// What to do once all levels of a [`CascadeStopOp`] have ended.
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Bound)]
pub(crate) enum AfterCascadeStop {
    /// Answer a `StopDaemon` caller with `StopResult::Stopped` and mark stopped singletons administratively stopped.
    FinishStop { held: Held<StopResult> },
    /// Respawn `target`, answer `RestartDaemon`, and wave-respawn any saved cascade dependents.
    RestartTarget(Box<RestartTargetState>),
    /// Dependency crashed and is restarting; hold cascade dependents until `dependency` is `Running` again.
    WaitForDependency { dependency: KindName, respawn_dependents: Vec<DaemonSpec> },
    /// Tell the starter of a refused start, whose daemons these were.
    UndoStart(Box<UndoneStart>),
}

/// Reverse-topological stop sequence (1 level for single-daemon stop/restart, multiple levels for cascade).
#[derive(Bound)]
pub(crate) struct CascadeStopOp {
    pub levels: Vec<Vec<DaemonId>>,
    pub current_level: u32,
    pub waiting_in_level: Vec<DaemonId>,
    pub mode: StopMode,
    pub after_stop: AfterCascadeStop,
}

/// Forward-DAG wave respawn of cascade-dependents once their singleton dependency is live again.
#[derive(Bound)]
pub(crate) struct RespawnWaveOp {
    pub specs: Vec<DaemonSpec>,
    pub waves: Vec<Vec<u32>>,
    pub next_wave: u32,
}

/// Multi-step supervisor operation tracked by monotonic `op_id`.
#[derive(Bound)]
pub(crate) enum ActiveOp {
    Start(StartOp),
    CascadeStop(CascadeStopOp),
    RespawnWave(RespawnWaveOp),
}
