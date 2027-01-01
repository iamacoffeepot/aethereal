//! Live user-space daemon observability and control snapshot types bridged between host `DaemonsBridge`,
//! [`StageBus`](crate::StageBus), and `Desk` (`Settings -> Daemons`).

use aethereal_daemons::{DaemonEntry, DaemonId, StopMode};
use aethereal_data::{Plain, Str};

/// Connection status of host `DaemonsBridge` against [`Daemons`](aethereal_daemons::Daemons).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.daemons_availability")]
pub enum StageDaemonsAvailability {
    /// No initial `DaemonEvent::Snapshot` has arrived yet.
    #[default]
    Pending,
    /// Live `SubscribeDaemons` feed is connected and synchronized.
    Connected,
}

/// Pending or idle control operation state for one tracked daemon row.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.daemon_control_phase")]
pub enum StageDaemonControlPhase {
    #[default]
    Idle,
    Restarting,
    Stopping,
}

/// Last refusal or operational notice surfaced for a daemon control request.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.daemon_notice")]
pub enum StageDaemonNotice {
    #[default]
    None,
    Refused {
        message: Str,
    },
}

impl StageDaemonNotice {
    /// Whether this notice carries a refusal message.
    #[must_use]
    pub const fn is_refused(&self) -> bool {
        matches!(self, Self::Refused { .. })
    }

    /// Refusal text when present, or empty string when `None`.
    #[must_use]
    pub fn message(&self) -> Str {
        match self {
            Self::None => Str::empty(),
            Self::Refused { message } => message.clone(),
        }
    }
}

/// One supervised daemon tracked by `Daemons`, paired with live Studio control phase and refusal feedback.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.daemon_record")]
pub struct StageDaemonRecord {
    pub entry: DaemonEntry,
    pub control_phase: StageDaemonControlPhase,
    pub notice: StageDaemonNotice,
}

/// Live snapshot of supervised user-space daemons pushed from host `DaemonsBridge` into [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.daemons_snapshot")]
pub struct StageDaemonsSnapshot {
    pub availability: StageDaemonsAvailability,
    pub revision: u64,
    pub daemons: Vec<StageDaemonRecord>,
    pub global_notice: StageDaemonNotice,
}

/// Control commands forwarded from [`StageBus`](crate::StageBus) to host `DaemonsBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.daemon_action")]
pub enum StageDaemonAction {
    /// Requests a fresh `ListDaemons` read and clears transient refusal notices.
    Refresh,
    /// Requests `DaemonsControl::RestartDaemon` for `id` under `mode`.
    Restart { id: DaemonId, mode: StopMode },
    /// Requests `DaemonsControl::StopDaemon` for `id` under `mode`.
    Stop { id: DaemonId, mode: StopMode },
    /// Dismisses a per-daemon refusal notice on `DaemonsBridge` so subsequent events do not restore it.
    DismissNotice { id: DaemonId },
    /// Dismisses the snapshot-level refusal notice on `DaemonsBridge`.
    DismissGlobalNotice,
}

/// Subscription sent by host `DaemonsBridge` to receive [`StageDaemonAction`] commands from [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_daemons_bridge")]
pub struct SubscribeDaemonsBridge;

/// Host-to-`StageBus` live daemon snapshot sync emitted by `DaemonsBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.daemons_sync")]
pub struct StageDaemonsSync {
    pub snapshot: StageDaemonsSnapshot,
}
