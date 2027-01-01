//! The [`Daemons`] kernel root actor declaration and its state types (ADR-0075, ADR-0076).
//!
//! Every build sees [`Daemons`] (with `Controller` erased in non-`host` builds via `erase(without = "host")`), so WASM
//! guests can depend on `aethereal-daemons` with `default-features = false` to declare
//! `#[actor(parent = Daemons, replaceable)]` and address ambient [`DaemonsQuery`](crate::DaemonsQuery) at
//! `path::<Daemons>(())` without linking any host supervisor runtime.

use crate::{
    BatchResult, DaemonEvent, DaemonId, DaemonList, DaemonSpec, DaemonState, DaemonsSettings, ListDaemons,
    RestartResult, StopMode, StopResult, SubscribeDaemons, Supervised,
};
use aethereal_actor::{ActorRef, Held, JobId, ProtocolRef, Speaks, Subscribers, actor};
use aethereal_data::{ActorPath, Bound, Digest, KindName, Plain};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
#[cfg(feature = "host")]
use {
    crate::StartResult,
    crate::supervisor::controller::{ControlRestart, ControlStart, ControlStartBatch, ControlStop, Controller},
    aethereal_actor::{
        Answered, Beginning, Ended, Fault, Reply, Slept, Turn,
        guard::{Child, Itself},
    },
};

/// Purpose of a scheduled `Sleep` timer held by [`Daemons`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.timer_purpose")]
pub enum TimerPurpose {
    /// Exponential backoff wait before automatic crash respawn.
    Backoff,
    /// Graceful shutdown deadline after sending `Stop`.
    StopGrace,
}

/// Correlation context carried by every `Sleep` job scheduled by [`Daemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.timer_context")]
pub struct TimerContext {
    pub id: DaemonId,
    pub generation: u64,
    pub purpose: TimerPurpose,
}

/// Self-sent step barrier advancing a multi-wave startup or cascade respawn after `Table` folds in the previous wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.wave_tick")]
pub struct WaveTick {
    pub op_id: u64,
}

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

impl StopTracking {
    /// Whether a stop or restart operation is currently in flight.
    #[cfg(feature = "host")]
    pub(crate) const fn is_active(self) -> bool {
        matches!(self, Self::Stopping { .. })
    }
}

/// Per-daemon supervision state kept inside [`Daemons`].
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
#[derive(Bound)]
pub(crate) enum AfterCascadeStop {
    /// Answer a `StopDaemon` caller with `StopResult::Stopped`.
    FinishStop { held: Held<StopResult> },
    /// Respawn `target`, answer `RestartDaemon`, and wave-respawn any saved cascade dependents.
    RestartTarget(Box<RestartTargetState>),
    /// Dependency crashed and is restarting; hold cascade dependents until `dependency` is `Running` again.
    WaitForDependency { dependency: KindName, respawn_dependents: Vec<DaemonSpec> },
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
    CascadeStop(CascadeStopOp),
    RespawnWave(RespawnWaveOp),
}

/// Singleton kernel root supervising dynamic shared replaceable WASM daemons (ADR-0075, ADR-0076).
///
/// Ambient `path::<Daemons>(())` accepts only [`DaemonsQuery`](crate::DaemonsQuery) (`ListDaemons` and
/// `SubscribeDaemons`). Control requests ([`DaemonsControl`](crate::DaemonsControl)) are served by a private child
/// controller whose `ProtocolRef<DaemonsControl>` is handed out by `Daemons::bootstrap`.
///
/// Attempting to send a control request to ambient `path::<Daemons>(())` fails to compile:
///
/// ```compile_fail,E0277
/// use aethereal_actor::{Fault, Turn, actor, path};
/// use aethereal_daemons::{DaemonSpec, Daemons, StartDaemon};
/// use aethereal_data::{KindName, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.rogue")]
/// struct Rogue;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.rogue_ctx")]
/// struct Ctx;
///
/// #[actor(depends(Daemons))]
/// impl Rogue {
///     fn begin(_: Rogue) -> Result<Self, Fault> {
///         Ok(Self)
///     }
///
///     #[tell]
///     fn try_start(&mut self, _: Rogue, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
///         let spec = DaemonSpec::singleton(KindName::new("aether.doc.target"));
///         turn.to(path::<Daemons>(())).ask(&StartDaemon(spec), &Ctx)?;
///         Ok(())
///     }
/// }
/// ```
#[aethereal_data::kind(name = "aether.daemons", erase(without = "host"))]
#[derive(Bound)]
pub struct Daemons {
    pub(crate) settings: DaemonsSettings,
    pub(crate) controller: ActorRef<Controller>,
    pub(crate) subscribers: Subscribers<(DaemonEvent,)>,
    pub(crate) daemons: BTreeMap<ActorPath, TrackedDaemon>,
    pub(crate) ops: BTreeMap<u64, ActiveOp>,
    pub(crate) waiting_cascade_respawns: BTreeMap<KindName, Vec<DaemonSpec>>,
    pub(crate) next_op: u64,
}

#[actor(spawns(Supervised, Controller), run(with = "host"))]
impl Daemons {
    fn begin(settings: DaemonsSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(settings, turn)
    }

    #[request]
    fn list_daemons(&mut self, _: ListDaemons, turn: &mut Turn<'_, Self>) -> Result<DaemonList, Fault> {
        self.handle_list_daemons(turn)
    }

    #[tell]
    fn subscribe_daemons(
        &mut self,
        _: SubscribeDaemons,
        turn: &mut Turn<'_, Self, Speaks<(DaemonEvent,)>>,
    ) -> Result<(), Fault> {
        self.handle_subscribe_daemons(turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_start(
        &mut self,
        request: ControlStart,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<StartResult>, Fault> {
        self.handle_start(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_start_batch(
        &mut self,
        request: ControlStartBatch,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<BatchResult>, Fault> {
        self.handle_start_batch(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_stop(
        &mut self,
        request: ControlStop,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<StopResult>, Fault> {
        self.handle_stop(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[request]
    fn control_restart(
        &mut self,
        request: ControlRestart,
        turn: &mut Turn<'_, Self, Child<Controller>>,
    ) -> Result<Reply<RestartResult>, Fault> {
        self.handle_restart(request.0, turn)
    }

    #[cfg(feature = "host")]
    #[tell]
    fn wave_tick(&mut self, tick: WaveTick, turn: &mut Turn<'_, Self, Itself>) -> Result<(), Fault> {
        self.handle_wave_tick(tick.op_id, turn)
    }

    #[answer]
    fn timer_fired(
        &mut self,
        (answered, context): (Answered<Slept>, TimerContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_timer_fired(answered, context, turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ended(ended, turn)
    }
}
