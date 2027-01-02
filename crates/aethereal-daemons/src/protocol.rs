//! Protocols and mail kinds for [`Daemons`](crate::Daemons): [`Supervised`], [`DaemonsQuery`], and [`DaemonsControl`]
//! (ADR-0075).

use crate::{
    DEFAULT_STOP_GRACE_NANOS, DaemonEntry, DaemonId, DaemonPreset, DaemonSpec, DependencyRestart, HolderSummary,
    RestartPolicy, StopMode,
};
use aethereal_actor::{Fault, Turn, protocol};
use aethereal_data::{ActorPath, Digest, Json, KeyName, KindName, Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Graceful shutdown request sent by [`Daemons`](crate::Daemons) to a supervised child actor.
///
/// The receiving daemon should flush any in-flight state and call `turn.close()` (or [`acknowledge_stop`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.stop")]
pub struct Stop;

/// Minimal 1-message lifecycle protocol required of every actor supervised by [`Daemons`](crate::Daemons).
#[protocol(Stop)]
pub struct Supervised;

/// Standard [`Stop`] handler helper: closes the daemon cleanly on the current turn.
pub fn acknowledge_stop<A>(turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    turn.close();

    Ok(())
}

/// Lists every daemon currently tracked by [`Daemons`](crate::Daemons), sorted deterministically by `(kind, key)`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.daemons.list_daemons")]
#[tool(
    output = DaemonList,
    doc = "Lists every dynamic daemon tracked by `Daemons` with its kind, optional key, actor path, \
           lifecycle state, crash count, code status (`UpToDate` or `OutOfDate`), and live holders.",
)]
pub struct ListDaemons;

/// Answer to [`ListDaemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_list")]
pub struct DaemonList {
    pub daemons: Vec<DaemonEntry>,
}

/// Subscribes the sending actor to live [`DaemonEvent`] updates from [`Daemons`](crate::Daemons), starting with an
/// immediate [`DaemonEvent::Snapshot`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.subscribe_daemons")]
pub struct SubscribeDaemons;

/// Unsubscribes the sending actor from live [`DaemonEvent`] updates from [`Daemons`](crate::Daemons).
///
/// Idempotent when the sender is not currently subscribed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.unsubscribe_daemons")]
pub struct UnsubscribeDaemons;

/// Lifecycle transition pushed to subscribers of [`DaemonsQuery`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_event")]
pub enum DaemonEvent {
    /// Initial snapshot delivered immediately upon subscription.
    Snapshot { daemons: Vec<DaemonEntry> },
    /// A daemon started (or restarted) and entered `Running`.
    Started { id: DaemonId, path: ActorPath },
    /// A daemon exited and is no longer running (`clean` is true for graceful close, false for trap/termination).
    Stopped { id: DaemonId, clean: bool },
    /// A daemon exited unexpectedly and is scheduled to respawn after exponential backoff.
    Restarting { id: DaemonId, attempt: u32, next_at_nanos: u64 },
    /// A daemon tripped the crash-loop circuit breaker and will not auto-respawn.
    Faulted { id: DaemonId, crashes: u32, reason: Str },
    /// A daemon ignored [`Stop`] past its `stop_grace_nanos` under [`StopMode::Unused`] or [`StopMode::Cascade`].
    Unresponsive { id: DaemonId },
    /// A daemon moved onto or restarted into a newer published guest blob hash.
    Upgraded { id: DaemonId, running: Digest, head: Digest },
    /// All auto-start waves for `Library` publish `number` settled and folded into the engine table.
    PublishSynced { number: u64 },
}

/// Ambient read-only query protocol served at `path_as::<Daemons, DaemonsQuery>(())` for any actor declaring
/// `depends(Daemons as DaemonsQuery)`.
#[protocol(
    ListDaemons(answers = DaemonList),
    SubscribeDaemons,
    UnsubscribeDaemons,
)]
pub struct DaemonsQuery;

/// Starts a single published daemon beneath [`Daemons`](crate::Daemons).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.start_daemon")]
pub struct StartDaemon(pub DaemonSpec);

/// Answer to [`StartDaemon`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.start_result")]
pub enum StartResult {
    /// Daemon began cleanly and is now live at `path`.
    Started { path: ActorPath },
    /// Launch was refused, and every daemon this request had started is stopped again.
    Refused(StartRefused),
}

/// Why [`StartDaemon`] refused to launch a daemon.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.start_refused")]
pub enum StartRefused {
    /// No code is published in `Library` for this actor kind.
    NotPublished(KindName),
    /// The published kind does not declare `parent = Daemons`.
    WrongParent(KindName),
    /// The published kind does not opt into ADR-0076 `replaceable` lifecycle (`#[actor(parent = Daemons, replaceable)]`).
    NotReplaceable(KindName),
    /// The published kind does not handle the [`Supervised`] protocol (`Stop`).
    NotSupervised(KindName),
    /// A daemon with this `(kind, key)` is already tracked and not faulted.
    AlreadyRunning(DaemonId),
    /// The provided `key` JSON does not match the kind's singleton/instanced keying or `KeyName` rules.
    InvalidKey(Str),
    /// The provided `config` JSON does not conform to the published kind's `config_schema`.
    InvalidConfig(Str),
    /// A singleton `parent = Daemons` dependency declared by this kind is not published, ineligible, or unavailable.
    MissingDependency(KindName),
    /// Transitive singleton `parent = Daemons` dependencies declared by this kind form a cycle.
    Cycle(Vec<KindName>),
    /// A dependency declared by this kind is live under an incompatible protocol.
    IncompatibleDependency(KindName),
    /// The daemon's `begin` failed or trapped.
    BeginFailed(Str),
    /// The engine refused the spawn for another reason.
    SpawnRefused(Str),
}

/// Starts a batch of daemons in topological dependency waves across engine steps.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.start_batch")]
pub struct StartBatch(pub Vec<DaemonSpec>);

/// Answer to [`StartBatch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.batch_result")]
pub enum BatchResult {
    /// Every daemon in the batch began cleanly; `paths` matches the input spec order.
    Started { paths: Vec<ActorPath> },
    /// The batch was refused upfront, or failed during one of its startup waves and what it had started is stopped
    /// again.
    Refused(BatchRefused),
}

/// Why [`StartBatch`] refused or failed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.batch_refused")]
pub enum BatchRefused {
    /// Two specs in the batch named the same `(kind, key)`.
    Duplicate(DaemonId),
    /// Dependency edges among specs in the batch form a cycle.
    Cycle(Vec<DaemonId>),
    /// One spec failed upfront validation or a wave failed to spawn.
    SpecRefused { daemon: DaemonId, reason: StartRefused },
}

/// Stops a supervised daemon under the requested [`StopMode`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.stop_daemon")]
pub struct StopDaemon {
    pub kind: KindName,
    pub key: Option<KeyName>,
    pub mode: StopMode,
}

/// Answer to [`StopDaemon`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.stop_result")]
pub enum StopResult {
    /// The target daemon (and any cascaded dependents) ended cleanly or under forced termination.
    Stopped,
    /// The target daemon (or a cascaded dependent) ignored [`Stop`] past `stop_grace_nanos` under a non-force mode.
    Unresponsive,
    /// Shutdown was refused before sending [`Stop`].
    Refused(StopRefused),
}

/// Why [`StopDaemon`] was refused.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.stop_refused")]
pub enum StopRefused {
    /// No tracked daemon matches `(kind, key)`.
    NotRunning(DaemonId),
    /// Live actors outside `Daemons` rely on the daemon under [`StopMode::Unused`].
    InUse { holders: Vec<HolderSummary> },
    /// Another stop or restart operation is already in flight for this daemon.
    Busy(DaemonId),
}

/// Restarts a supervised daemon, waiting for the previous instance's `Ended` before spawning the replacement from
/// `Library`'s latest head.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.restart_daemon")]
pub struct RestartDaemon {
    pub kind: KindName,
    pub key: Option<KeyName>,
    pub mode: StopMode,
}

/// Answer to [`RestartDaemon`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.restart_result")]
pub enum RestartResult {
    /// Previous instance ended and replacement began cleanly at `path`.
    Restarted { path: ActorPath },
    /// Restart was refused or the replacement failed to start.
    Refused(RestartRefused),
}

/// Why [`RestartDaemon`] failed or was refused.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.restart_refused")]
pub enum RestartRefused {
    /// No tracked daemon matches `(kind, key)`.
    NotRunning(DaemonId),
    /// Live actors outside `Daemons` rely on the daemon under [`StopMode::Unused`].
    InUse { holders: Vec<HolderSummary> },
    /// Another stop or restart operation is already in flight for this daemon.
    Busy(DaemonId),
    /// The daemon ignored [`Stop`] past `stop_grace_nanos` under a non-force mode.
    Unresponsive(DaemonId),
    /// The replacement instance failed to spawn after the previous instance ended.
    RespawnFailed(StartRefused),
}

/// Registers or updates the launch [`DaemonPreset`] for `kind` at runtime.
///
/// Subsequent auto-starts and transitive dependency launches for `kind` use `preset`. Does not stop or restart an
/// already-running instance.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.configure_daemon")]
pub struct ConfigureDaemon {
    pub kind: KindName,
    pub preset: DaemonPreset,
}

/// Answer to [`ConfigureDaemon`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_configured")]
pub struct DaemonConfigured;

/// Capability-gated control protocol served by `Daemons`'s private child controller and handed out via
/// `Daemons::bootstrap`'s `Provides = (ProtocolRef<DaemonsControl>,)`.
#[protocol(
    StartDaemon(answers = StartResult),
    StartBatch(answers = BatchResult),
    StopDaemon(answers = StopResult),
    RestartDaemon(answers = RestartResult),
    ConfigureDaemon(answers = DaemonConfigured),
)]
pub struct DaemonsControl;

/// JSON tool input for `start_daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.daemons.start_daemon_input")]
#[tool(
    name = "start_daemon",
    output = DaemonStarted,
    doc = "Starts a published dynamic daemon beneath `Daemons`, encoding optional JSON `key` and `config` \
           against the published actor declaration and supervising it under `restart` and `on_dependency_restart`.",
)]
pub struct StartDaemonInput {
    /// Published actor kind name (`parent = Daemons`, speaking `Supervised`).
    pub kind: KindName,
    /// Optional key for instanced daemons (`null`/omitted for singletons).
    pub key: Option<Json>,
    /// Optional JSON configuration payload encoded against `config_schema`.
    pub config: Option<Json>,
    /// Supervision restart policy (`Permanent`, `Transient`, or `Temporary`; defaults to `Permanent`).
    pub restart: Option<RestartPolicy>,
    /// Dependent restart policy (`OneForOne` or `Cascade`; defaults to `OneForOne`).
    pub on_dependency_restart: Option<DependencyRestart>,
    /// Graceful shutdown timeout in nanoseconds (defaults to 5 seconds).
    pub stop_grace_nanos: Option<u64>,
}

impl From<StartDaemonInput> for DaemonSpec {
    fn from(input: StartDaemonInput) -> Self {
        Self {
            kind: input.kind,
            key: input.key,
            config: input.config,
            restart: input.restart.unwrap_or_default(),
            on_dependency_restart: input.on_dependency_restart.unwrap_or_default(),
            stop_grace_nanos: input.stop_grace_nanos.unwrap_or(DEFAULT_STOP_GRACE_NANOS),
            after: Vec::new(),
        }
    }
}

/// Tool output for `start_daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_started")]
pub struct DaemonStarted {
    pub path: ActorPath,
}

/// JSON tool input for `stop_daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.daemons.stop_daemon_input")]
#[tool(
    name = "stop_daemon",
    output = DaemonStopped,
    doc = "Stops a supervised daemon beneath `Daemons` under `mode` (`Unused`, `Cascade`, or `Force`; \
           defaults to `Unused`).",
)]
pub struct StopDaemonInput {
    /// Published actor kind name.
    pub kind: KindName,
    /// Optional key name for instanced daemons.
    pub key: Option<KeyName>,
    /// Shutdown mode (`Unused`, `Cascade`, or `Force`; defaults to `Unused`).
    pub mode: Option<StopMode>,
}

/// Tool output for `stop_daemon`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_stopped")]
pub struct DaemonStopped {
    /// `true` when the daemon ended; `false` when it timed out into `Unresponsive` under a non-force mode.
    pub stopped: bool,
}

/// JSON tool input for `restart_daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.daemons.restart_daemon_input")]
#[tool(
    name = "restart_daemon",
    output = DaemonRestarted,
    doc = "Restarts a supervised daemon beneath `Daemons`, waiting for the old instance to end before \
           spawning the replacement from `Library`'s latest head.",
)]
pub struct RestartDaemonInput {
    /// Published actor kind name.
    pub kind: KindName,
    /// Optional key name for instanced daemons.
    pub key: Option<KeyName>,
    /// Shutdown mode (`Unused`, `Cascade`, or `Force`; defaults to `Unused`).
    pub mode: Option<StopMode>,
}

/// Tool output for `restart_daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_restarted")]
pub struct DaemonRestarted {
    pub path: ActorPath,
}
