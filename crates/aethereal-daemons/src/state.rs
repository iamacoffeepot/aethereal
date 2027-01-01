//! Supervision state structures owned by [`Daemons`](crate::Daemons) (ADR-0075, ADR-0076).
//!
//! Types holding host-only `Held<PublishSynced>` use `#[aethereal_data::kind(erase(without = "host"))]` so `Daemons`
//! preserves one identical layout and [`KindId`](aethereal_data::KindId) across host and `no_std` guest builds without
//! linking `aethereal-library` into guests (ADR-0006).

#[cfg(feature = "host")]
use crate::StopResult;
use crate::{BatchResult, DaemonId, DaemonSpec, DaemonState, RestartResult, StartResult, StopMode, Supervised};
use aethereal_actor::{Held, JobId, ProtocolRef};
use aethereal_data::{ActorPath, Bound, Digest, KindName, Plain, Str};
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

/// Multi-wave startup batch in progress across steps.
#[derive(Bound)]
pub(crate) struct BatchOp {
    pub held: Held<BatchResult>,
    pub specs: Vec<DaemonSpec>,
    pub ids: Vec<DaemonId>,
    pub waves: Vec<Vec<u32>>,
    pub next_wave: u32,
    pub started_paths: BTreeMap<u32, ActorPath>,
}

/// Multi-wave startup for a single [`StartDaemon`](crate::StartDaemon) whose missing transitive singleton dependencies
/// are brought up in earlier topological waves.
#[derive(Bound)]
pub(crate) struct StartWithDepsOp {
    pub target_index: u32,
    pub held: Held<StartResult>,
    pub specs: Vec<DaemonSpec>,
    pub ids: Vec<DaemonId>,
    pub waves: Vec<Vec<u32>>,
    pub next_wave: u32,
    pub started_paths: BTreeMap<u32, ActorPath>,
}

/// Multi-wave auto-start barrier triggered by `Library`'s `SyncPublish`.
///
/// After spawning the final wave, one additional `WaveTick` confirms every started daemon survived startup and folded
/// into the engine table before answering `PublishSynced::Ready`.
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Bound)]
pub(crate) struct SyncPublishOp {
    pub number: u64,
    pub held: Held<PublishSynced>,
    pub specs: Vec<DaemonSpec>,
    pub ids: Vec<DaemonId>,
    pub waves: Vec<Vec<u32>>,
    pub next_wave: u32,
    pub started_waves: Vec<Vec<DaemonId>>,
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
    /// Partial daemons from a failed `SyncPublish` have been rolled back; answer `PublishSynced::Failed`.
    RollbackSyncPublish { held: Held<PublishSynced>, kind: KindName, why: Str },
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
    Batch(BatchOp),
    StartWithDeps(StartWithDepsOp),
    SyncPublish(SyncPublishOp),
    CascadeStop(CascadeStopOp),
    RespawnWave(RespawnWaveOp),
}
