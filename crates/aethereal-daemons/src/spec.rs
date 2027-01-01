//! Typed daemon identities, launch specifications, supervision policies, and status snapshots (ADR-0075).

use aethereal_data::{ActorId, ActorPath, Budget, Digest, Json, KeyName, KindName, Plain, Str, TypedKey};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Default graceful shutdown timeout handed to a daemon after [`Stop`](crate::Stop): five seconds in nanoseconds.
pub const DEFAULT_STOP_GRACE_NANOS: u64 = 5_000_000_000;

/// Default initial exponential backoff before an automatic respawn: 100 milliseconds in nanoseconds.
pub const DEFAULT_BASE_BACKOFF_NANOS: u64 = 100_000_000;

/// Default maximum exponential backoff between automatic respawns: 30 seconds in nanoseconds.
pub const DEFAULT_MAX_BACKOFF_NANOS: u64 = 30_000_000_000;

/// Default sliding window for crash-loop circuit breaking: 10 seconds in nanoseconds.
pub const DEFAULT_CRASH_WINDOW_NANOS: u64 = 10_000_000_000;

/// Default crash count within [`DEFAULT_CRASH_WINDOW_NANOS`] that trips the circuit breaker.
pub const DEFAULT_MOST_CRASHES_IN_WINDOW: u32 = 5;

/// Identifies one supervised daemon instance beneath [`Daemons`](crate::Daemons): its published actor [`KindName`] and
/// optional [`KeyName`] (`None` for singletons, `Some` for keyed instances).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.daemons.daemon_id")]
pub struct DaemonId {
    pub kind: KindName,
    pub key: Option<KeyName>,
}

impl DaemonId {
    /// Identity of a singleton daemon (`key = ()`).
    #[must_use]
    pub const fn singleton(kind: KindName) -> Self {
        Self { kind, key: None }
    }

    /// Identity of an instanced daemon keyed by `key`.
    #[must_use]
    pub const fn instanced(kind: KindName, key: KeyName) -> Self {
        Self { kind, key: Some(key) }
    }

    /// Identity of an instanced daemon keyed by a typed key `K`.
    #[must_use]
    pub fn typed(kind: KindName, key: &impl TypedKey) -> Self {
        Self { kind, key: Some(key.to_name()) }
    }
}

/// How [`Daemons`](crate::Daemons) reacts when a supervised daemon exits unexpectedly.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.restart_policy")]
pub enum RestartPolicy {
    /// Respawn on any unexpected exit or trap with exponential backoff, tripping into [`DaemonState::Faulted`] if the
    /// crash-loop threshold is reached.
    #[default]
    Permanent,
    /// Respawn only on trap or fault; stay stopped if the daemon closed cleanly.
    Transient,
    /// Never automatically respawn after ending.
    Temporary,
}

/// How [`Daemons`](crate::Daemons) handles a daemon whose singleton dependency restarts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.dependency_restart")]
pub enum DependencyRestart {
    /// Keep the dependent running; requests sent during the dependency's brief restart return `Unanswered::Ended` and
    /// subsequent sends to the dependency's typed path route to the new instance automatically.
    #[default]
    OneForOne,
    /// Gracefully stop this dependent in reverse DAG order when its dependency restarts, then respawn it once the
    /// dependency is live again.
    Cascade,
}

/// How [`StopDaemon`](crate::StopDaemon) and [`RestartDaemon`](crate::RestartDaemon) treat live holders and grace
/// timeouts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.stop_mode")]
pub enum StopMode {
    /// Refuse with [`StopRefused::InUse`](crate::StopRefused::InUse) if any live actor outside `Daemons` relies on the
    /// daemon. On grace timeout, transition to [`DaemonState::Unresponsive`] without force-killing.
    #[default]
    Unused,
    /// Gracefully stop the reverse topological closure of dependent daemons leaf-first before stopping the target. On
    /// grace timeout, transition to [`DaemonState::Unresponsive`] without force-killing.
    Cascade,
    /// Send [`Stop`](crate::Stop) immediately regardless of live holders, and forcibly terminate the child via
    /// `turn.terminate_child` if it fails to exit within `stop_grace_nanos`.
    Force,
}

/// Current supervision lifecycle state of a tracked daemon entry.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_state")]
pub enum DaemonState {
    /// Queued in a multi-wave startup batch awaiting its wave.
    Starting,
    /// Live and responding to mail.
    Running,
    /// Waiting for an exponential backoff timer before automatic respawn.
    Backoff { attempt: u32, next_at_nanos: u64 },
    /// Graceful [`Stop`](crate::Stop) was sent and the supervisor is awaiting `Ended` (or grace expiry).
    Stopping,
    /// Failed to exit within `stop_grace_nanos` under [`StopMode::Unused`] or [`StopMode::Cascade`].
    Unresponsive,
    /// Automatic respawn halted after exceeding the crash-loop circuit breaker.
    Faulted { crashes: u32, reason: Str },
}

/// Summary of one live actor holding a reliance on a supervised daemon.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.holder_summary")]
pub struct HolderSummary {
    pub actor: ActorId,
    pub path: Option<ActorPath>,
}

/// Whether a live daemon's running guest code matches `Library`'s current published head for its kind.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.code_status")]
pub enum CodeStatus {
    /// Running code matches the published head (or the daemon is not currently live).
    UpToDate,
    /// Running code lags behind the published head; `pinned_by` names live actors relying on it.
    OutOfDate { running: Digest, head: Digest, pinned_by: Vec<HolderSummary> },
}

/// Snapshot of one daemon tracked by [`Daemons`](crate::Daemons), returned by [`ListDaemons`](crate::ListDaemons).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_entry")]
pub struct DaemonEntry {
    pub kind: KindName,
    pub key: Option<KeyName>,
    pub path: ActorPath,
    pub state: DaemonState,
    pub generation: u64,
    pub crashes: u32,
    pub restart: RestartPolicy,
    pub on_dependency_restart: DependencyRestart,
    pub dependencies: Vec<KindName>,
    pub code_status: CodeStatus,
    pub holders: Vec<HolderSummary>,
}

impl DaemonEntry {
    /// Typed [`DaemonId`] of this entry.
    #[must_use]
    pub fn id(&self) -> DaemonId {
        DaemonId { kind: self.kind.clone(), key: self.key.clone() }
    }
}

/// Launch specification for starting a dynamic daemon beneath [`Daemons`](crate::Daemons).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_spec")]
pub struct DaemonSpec {
    /// Published actor kind name (`parent = Daemons`, speaking [`Supervised`](crate::Supervised)).
    pub kind: KindName,
    /// Optional key for instanced daemons (`None` or JSON `null` for singletons; JSON string or unsigned integer for
    /// keyed daemons).
    pub key: Option<Json>,
    /// Optional JSON configuration encoded against the published kind's `config_schema`. When `None`, unit configs
    /// receive empty bytes and struct configs decode `{}`.
    pub config: Option<Json>,
    /// Supervision restart policy on unexpected exit.
    pub restart: RestartPolicy,
    /// Behavior when a singleton dependency restarts.
    pub on_dependency_restart: DependencyRestart,
    /// Graceful shutdown timeout in nanoseconds after sending [`Stop`](crate::Stop).
    pub stop_grace_nanos: u64,
    /// Explicit ordering dependencies for [`StartBatch`](crate::StartBatch), used when ordering keyed instances or
    /// non-declared edges.
    pub after: Vec<DaemonId>,
}

impl DaemonSpec {
    /// Default launch specification for a singleton daemon of `kind`.
    #[must_use]
    pub const fn singleton(kind: KindName) -> Self {
        Self {
            kind,
            key: None,
            config: None,
            restart: RestartPolicy::Permanent,
            on_dependency_restart: DependencyRestart::OneForOne,
            stop_grace_nanos: DEFAULT_STOP_GRACE_NANOS,
            after: Vec::new(),
        }
    }

    /// Default launch specification for an instanced daemon of `kind` under typed key `key`.
    #[must_use]
    pub fn instanced(kind: KindName, key: &impl TypedKey) -> Self {
        Self::with_key_name(kind, &key.to_name())
    }

    /// Default launch specification for an instanced daemon of `kind` under [`KeyName`] `key`.
    #[must_use]
    pub fn with_key_name(kind: KindName, key: &KeyName) -> Self {
        let mut quoted = alloc::string::String::with_capacity(key.as_str().len() + 2);
        quoted.push('"');
        quoted.push_str(key.as_str());
        quoted.push('"');
        let mut budget = Budget::new(quoted.len().saturating_add(128));
        let json = Json::parse_str(Str::from_owned(quoted), &mut budget).unwrap_or_else(|_| Json::null());

        Self { key: Some(json), ..Self::singleton(kind) }
    }

    /// Sets the raw JSON key value on this specification.
    #[must_use]
    pub fn with_key_json(mut self, key: Json) -> Self {
        self.key = Some(key);
        self
    }

    /// Sets the JSON configuration payload on this specification.
    #[must_use]
    pub fn with_config(mut self, config: Json) -> Self {
        self.config = Some(config);
        self
    }

    /// Sets the [`RestartPolicy`] on this specification.
    #[must_use]
    pub const fn with_restart(mut self, restart: RestartPolicy) -> Self {
        self.restart = restart;
        self
    }

    /// Sets the [`DependencyRestart`] policy on this specification.
    #[must_use]
    pub const fn with_dependency_restart(mut self, policy: DependencyRestart) -> Self {
        self.on_dependency_restart = policy;
        self
    }

    /// Sets the graceful shutdown timeout in nanoseconds.
    #[must_use]
    pub const fn with_stop_grace_nanos(mut self, stop_grace_nanos: u64) -> Self {
        self.stop_grace_nanos = stop_grace_nanos;
        self
    }

    /// Adds explicit startup ordering dependencies for [`StartBatch`](crate::StartBatch).
    #[must_use]
    pub fn with_after(mut self, after: Vec<DaemonId>) -> Self {
        self.after = after;
        self
    }
}

/// Default launch configuration and supervision policy for a singleton daemon kind used when auto-starting on
/// `Library` publish or starting missing transitive dependencies during [`StartDaemon`](crate::StartDaemon).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.daemon_preset")]
pub struct DaemonPreset {
    /// Optional JSON configuration encoded against the published kind's `config_schema`.
    pub config: Option<Json>,
    /// Supervision restart policy on unexpected exit.
    pub restart: RestartPolicy,
    /// Behavior when a singleton dependency restarts.
    pub on_dependency_restart: DependencyRestart,
    /// Graceful shutdown timeout in nanoseconds after sending [`Stop`](crate::Stop).
    pub stop_grace_nanos: u64,
}

impl Default for DaemonPreset {
    fn default() -> Self {
        Self {
            config: None,
            restart: RestartPolicy::Permanent,
            on_dependency_restart: DependencyRestart::OneForOne,
            stop_grace_nanos: DEFAULT_STOP_GRACE_NANOS,
        }
    }
}

impl DaemonPreset {
    /// Default launch preset (`config: None`, `Permanent`, `OneForOne`, 5-second stop grace).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            config: None,
            restart: RestartPolicy::Permanent,
            on_dependency_restart: DependencyRestart::OneForOne,
            stop_grace_nanos: DEFAULT_STOP_GRACE_NANOS,
        }
    }

    /// Sets the JSON configuration payload on this preset.
    #[must_use]
    pub fn with_config(mut self, config: Json) -> Self {
        self.config = Some(config);
        self
    }

    /// Sets the [`RestartPolicy`] on this preset.
    #[must_use]
    pub const fn with_restart(mut self, restart: RestartPolicy) -> Self {
        self.restart = restart;
        self
    }

    /// Sets the [`DependencyRestart`] policy on this preset.
    #[must_use]
    pub const fn with_dependency_restart(mut self, policy: DependencyRestart) -> Self {
        self.on_dependency_restart = policy;
        self
    }

    /// Sets the graceful shutdown timeout in nanoseconds on this preset.
    #[must_use]
    pub const fn with_stop_grace_nanos(mut self, stop_grace_nanos: u64) -> Self {
        self.stop_grace_nanos = stop_grace_nanos;
        self
    }

    /// Builds a singleton [`DaemonSpec`] for `kind` using this preset's configuration and policies.
    #[must_use]
    pub fn into_singleton_spec(self, kind: KindName) -> DaemonSpec {
        DaemonSpec {
            kind,
            key: None,
            config: self.config,
            restart: self.restart,
            on_dependency_restart: self.on_dependency_restart,
            stop_grace_nanos: self.stop_grace_nanos,
            after: Vec::new(),
        }
    }
}

/// Configuration settings for the [`Daemons`](crate::Daemons) supervisor root (`daemons` section, ADR-0028).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.settings")]
#[settings]
pub struct DaemonsSettings {
    /// Initial exponential backoff delay before the first automatic respawn, in nanoseconds.
    pub base_backoff_nanos: u64,
    /// Upper bound on exponential backoff delay between automatic respawns, in nanoseconds.
    pub max_backoff_nanos: u64,
    /// Sliding window length for crash-loop circuit breaking, in nanoseconds.
    pub crash_window_nanos: u64,
    /// Number of crashes within `crash_window_nanos` that trips a daemon into [`DaemonState::Faulted`].
    pub most_crashes_in_window: u32,
    /// Whether published replaceable [`Supervised`](crate::Supervised) singleton daemons automatically start during
    /// `Library`'s publish barrier. Defaults to `true`.
    pub autostart: bool,
    /// Per-kind launch presets applied when auto-starting published singleton daemons or missing transitive
    /// dependencies.
    pub presets: BTreeMap<KindName, DaemonPreset>,
}

impl Default for DaemonsSettings {
    fn default() -> Self {
        Self {
            base_backoff_nanos: DEFAULT_BASE_BACKOFF_NANOS,
            max_backoff_nanos: DEFAULT_MAX_BACKOFF_NANOS,
            crash_window_nanos: DEFAULT_CRASH_WINDOW_NANOS,
            most_crashes_in_window: DEFAULT_MOST_CRASHES_IN_WINDOW,
            autostart: true,
            presets: BTreeMap::new(),
        }
    }
}

impl DaemonsSettings {
    /// Sets whether published singleton daemons auto-start during `Library` publishes.
    #[must_use]
    pub const fn with_autostart(mut self, autostart: bool) -> Self {
        self.autostart = autostart;
        self
    }

    /// Registers a [`DaemonPreset`] for `kind` in these settings.
    #[must_use]
    pub fn with_preset(mut self, kind: KindName, preset: DaemonPreset) -> Self {
        self.presets.insert(kind, preset);
        self
    }
}
