//! Direct Bloomery daemon observability and control root ([`StudioDaemons`]) connecting [`Daemons`] and UI
//! subscribers without any `StageBus` proxy.

#[cfg(feature = "host")]
mod host;

use aethereal_actor::{ProtocolRef, Speaks, Subscribers, Top, actor};
use aethereal_daemons::{
    CodeStatus, DaemonEntry, DaemonEvent, DaemonId, DaemonState, DaemonsControl, HolderSummary, RestartRefused,
    RestartResult, StartRefused, StopMode, StopRefused, StopResult,
};
use aethereal_data::{Bound, Plain, Str, text};
use alloc::string::String;
use alloc::vec::Vec;

#[cfg(feature = "host")]
use aethereal_actor::{Answered, Beginning, Ended, Fault, Turn};
#[cfg(feature = "host")]
use aethereal_daemons::{DaemonList, Daemons, DaemonsQuery};

/// Connection status of [`StudioDaemons`] against [`Daemons`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemons_availability")]
pub enum DaemonsAvailability {
    /// No initial `DaemonEvent::Snapshot` has arrived yet for the current subscription window.
    #[default]
    Pending,
    /// Live `SubscribeDaemons` feed is connected and synchronized.
    Connected,
}

/// Pending or idle control operation state for one tracked daemon row.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemon_control_phase")]
pub enum DaemonControlPhase {
    #[default]
    Idle,
    Restarting,
    Stopping,
}

/// Last refusal or operational notice surfaced for a daemon control request.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemon_notice")]
pub enum DaemonNotice {
    #[default]
    None,
    Refused {
        message: Str,
    },
}

impl DaemonNotice {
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
#[kind(name = "bloomery.ops.daemon_record")]
pub struct DaemonRecord {
    pub entry: DaemonEntry,
    pub control_phase: DaemonControlPhase,
    pub notice: DaemonNotice,
}

/// Live snapshot of supervised user-space daemons pushed directly from [`StudioDaemons`] to subscribed UIs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemons_snapshot")]
pub struct DaemonsSnapshot {
    pub availability: DaemonsAvailability,
    pub revision: u64,
    pub daemons: Vec<DaemonRecord>,
    pub global_notice: DaemonNotice,
}

/// Control commands sent directly from UI subscribers (such as `Desk`) to [`StudioDaemons`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemon_action")]
pub enum DaemonAction {
    /// Requests a fresh `ListDaemons` read and clears transient refusal notices.
    Refresh,
    /// Requests `DaemonsControl::RestartDaemon` for `id` under `mode`.
    Restart { id: DaemonId, mode: StopMode },
    /// Requests `DaemonsControl::StopDaemon` for `id` under `mode`.
    Stop { id: DaemonId, mode: StopMode },
    /// Dismisses a per-daemon refusal notice on [`StudioDaemons`] so subsequent events do not restore it.
    DismissNotice { id: DaemonId },
    /// Dismisses the snapshot-level refusal notice on [`StudioDaemons`].
    DismissGlobalNotice,
}

/// Subscribes the sender to live [`DaemonsSnapshot`] pushes from [`StudioDaemons`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.subscribe_studio_daemons")]
pub struct SubscribeStudioDaemons;

/// Unsubscribes the sender from live [`DaemonsSnapshot`] pushes on [`StudioDaemons`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.unsubscribe_studio_daemons")]
pub struct UnsubscribeStudioDaemons;

/// Capability binding for [`StudioDaemons`] control operations (`RestartDaemon` / `StopDaemon`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.ops.daemons_control_binding")]
pub enum DaemonsControlBinding {
    /// Isolated read-only environment without a capability-gated `ProtocolRef<DaemonsControl>`.
    #[default]
    ReadOnly,
    /// Live control authority provided by `Daemons::bootstrap`.
    Control(ProtocolRef<DaemonsControl>),
}

/// Startup configuration for [`StudioDaemons`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.ops.studio_daemons.config")]
pub struct StudioDaemonsConfig {
    pub control: DaemonsControlBinding,
}

impl StudioDaemonsConfig {
    /// Builds a live configuration backed by `control` from `Daemons::bootstrap`.
    #[must_use]
    pub const fn with_control(control: ProtocolRef<DaemonsControl>) -> Self {
        Self { control: DaemonsControlBinding::Control(control) }
    }

    /// Builds a read-only configuration for isolated sandboxes without `DaemonsControl` authority.
    #[must_use]
    pub const fn read_only() -> Self {
        Self { control: DaemonsControlBinding::ReadOnly }
    }
}

/// Whether [`StudioDaemons`] currently holds an active `SubscribeDaemons` feed on `Daemons`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemons_feed_state")]
enum DaemonsFeedState {
    #[default]
    Unsubscribed,
    Subscribed,
}

/// Coalesced `ListDaemons` refresh state so bursts of `DaemonEvent` updates never flood `Daemons` with concurrent asks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemons_list_sync_phase")]
enum ListSyncPhase {
    #[default]
    Idle,
    InFlight,
    InFlightAndDirty,
}

/// Ask context for `ListDaemons` sent to `Daemons`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.reading_daemons_list")]
pub struct ReadingDaemonsList;

/// Ask context correlating an in-flight `RestartDaemon` request with its target [`DaemonId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.restarting_daemon")]
pub struct RestartingDaemon {
    pub id: DaemonId,
}

/// Ask context correlating an in-flight `StopDaemon` request with its target [`DaemonId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.stopping_daemon")]
pub struct StoppingDaemon {
    pub id: DaemonId,
}

/// Whether applying a [`DaemonEvent`] should also request a coalesced `ListDaemons` refresh for up-to-date
/// `CodeStatus`, `holders`, `generation`, and supervision metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListSyncNeeded {
    No,
    Refresh,
}

/// Pure reactive state projection maintained by [`StudioDaemons`] from [`DaemonEvent`] notifications,
/// `DaemonList` snapshots, and `DaemonsControl` replies.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.daemons_projection")]
pub struct DaemonsProjection {
    availability: DaemonsAvailability,
    revision: u64,
    entries: Vec<DaemonEntry>,
    control_phases: Vec<(DaemonId, DaemonControlPhase)>,
    notices: Vec<(DaemonId, DaemonNotice)>,
    global_notice: DaemonNotice,
}

impl DaemonsProjection {
    /// Marks the projection pending while detached from `Daemons` so the next subscriber awaits a fresh snapshot.
    pub fn mark_pending(&mut self) {
        self.availability = DaemonsAvailability::Pending;
    }

    /// Replaces the tracked entry list from a complete `DaemonList` or [`DaemonEvent::Snapshot`], preserving
    /// deterministic `(kind, key)` ordering and active control/notice state.
    pub fn apply_full_list(&mut self, mut entries: Vec<DaemonEntry>) {
        sort_entries(&mut entries);
        self.availability = DaemonsAvailability::Connected;
        self.entries = entries;
        self.notices.retain(|(id, _)| self.entries.iter().any(|entry| entry.id() == *id));
        self.revision = self.revision.saturating_add(1);
    }

    /// Applies one incremental [`DaemonEvent`] immediately and indicates whether a coalesced `ListDaemons` read
    /// should follow to refresh `CodeStatus`, `holders`, and `generation`.
    pub fn apply_event(&mut self, event: DaemonEvent) -> ListSyncNeeded {
        match event {
            DaemonEvent::Snapshot { daemons } => {
                self.apply_full_list(daemons);
                ListSyncNeeded::No
            }
            DaemonEvent::Started { id, path } => {
                self.availability = DaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.path = path;
                    entry.state = DaemonState::Running;
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Stopped { id, clean: _ } => {
                self.availability = DaemonsAvailability::Connected;
                let before = self.entries.len();
                self.entries.retain(|entry| entry.id() != id);
                self.notices.retain(|(existing, _)| existing != &id);
                if self.entries.len() != before {
                    self.revision = self.revision.saturating_add(1);
                }

                ListSyncNeeded::Refresh
            }
            DaemonEvent::Restarting { id, attempt, next_at_nanos } => {
                self.availability = DaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.state = DaemonState::Backoff { attempt, next_at_nanos };
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Faulted { id, crashes, reason } => {
                self.availability = DaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.crashes = crashes;
                    entry.state = DaemonState::Faulted { crashes, reason };
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Unresponsive { id } => {
                self.availability = DaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.state = DaemonState::Unresponsive;
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Upgraded { id, running: _, head: _ } => {
                self.availability = DaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.code_status = CodeStatus::UpToDate;
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::PublishSynced { number: _ } => {
                self.availability = DaemonsAvailability::Connected;
                ListSyncNeeded::Refresh
            }
        }
    }

    /// Marks `id` as having an in-flight `phase` control operation unless one is already pending.
    pub fn begin_control(&mut self, id: &DaemonId, phase: DaemonControlPhase) -> bool {
        if self.control_phases.iter().any(|(existing, _)| existing == id) {
            return false;
        }

        self.control_phases.push((id.clone(), phase));
        self.notices.retain(|(existing, _)| existing != id);
        self.global_notice = DaemonNotice::None;
        self.revision = self.revision.saturating_add(1);
        true
    }

    /// Records the outcome of a `RestartDaemon` request.
    pub fn finish_restart(&mut self, id: &DaemonId, outcome: Result<RestartResult, Str>) {
        self.control_phases.retain(|(existing, _)| existing != id);
        match outcome {
            Ok(RestartResult::Restarted { .. }) => {
                self.notices.retain(|(existing, _)| existing != id);
            }
            Ok(RestartResult::Refused(refused)) => {
                self.record_notice(id, format_restart_refused(&refused));
            }
            Err(message) => {
                self.record_notice(id, message);
            }
        }

        self.revision = self.revision.saturating_add(1);
    }

    /// Records the outcome of a `StopDaemon` request.
    pub fn finish_stop(&mut self, id: &DaemonId, outcome: Result<StopResult, Str>) {
        self.control_phases.retain(|(existing, _)| existing != id);
        match outcome {
            Ok(StopResult::Stopped) => {
                self.notices.retain(|(existing, _)| existing != id);
            }
            Ok(StopResult::Unresponsive) => {
                self.record_notice(
                    id,
                    Str::from_static(
                        "Daemon did not exit within its stop grace timeout and is now unresponsive. Use Force Stop to terminate it.",
                    ),
                );
            }
            Ok(StopResult::Refused(refused)) => {
                self.record_notice(id, format_stop_refused(&refused));
            }
            Err(message) => {
                self.record_notice(id, message);
            }
        }

        self.revision = self.revision.saturating_add(1);
    }

    /// Records an immediate refusal notice (such as read-only control refusal) for `id`.
    pub fn refuse_immediately(&mut self, id: &DaemonId, message: Str) {
        self.record_notice(id, message);
        self.revision = self.revision.saturating_add(1);
    }

    /// Clears transient refusal notices before a manual refresh.
    pub fn clear_notices_for_refresh(&mut self) -> bool {
        let had_notices = !self.notices.is_empty() || self.global_notice.is_refused();
        if had_notices {
            self.notices.clear();
            self.global_notice = DaemonNotice::None;
            self.revision = self.revision.saturating_add(1);
        }

        had_notices
    }

    /// Dismisses one per-daemon refusal notice.
    pub fn dismiss_notice(&mut self, id: &DaemonId) -> bool {
        let before = self.notices.len();
        self.notices.retain(|(existing, _)| existing != id);
        if self.notices.len() == before {
            false
        } else {
            self.revision = self.revision.saturating_add(1);
            true
        }
    }

    /// Dismisses the snapshot-level refusal notice.
    pub fn dismiss_global_notice(&mut self) -> bool {
        if self.global_notice.is_refused() {
            self.global_notice = DaemonNotice::None;
            self.revision = self.revision.saturating_add(1);
            true
        } else {
            false
        }
    }

    fn record_notice(&mut self, id: &DaemonId, message: Str) {
        let notice = DaemonNotice::Refused { message };
        if self.entries.iter().any(|entry| entry.id() == *id) {
            if let Some((_, existing)) = self.notices.iter_mut().find(|(existing_id, _)| existing_id == id) {
                *existing = notice;
            } else {
                self.notices.push((id.clone(), notice));
            }
        } else {
            self.global_notice = notice;
        }
    }

    /// Builds the [`DaemonsSnapshot`] pushed directly to subscribed UIs.
    #[must_use]
    pub fn snapshot(&self) -> DaemonsSnapshot {
        let daemons = self
            .entries
            .iter()
            .map(|entry| {
                let id = entry.id();
                let control_phase = self
                    .control_phases
                    .iter()
                    .find(|(existing, _)| *existing == id)
                    .map_or_else(DaemonControlPhase::default, |(_, phase)| *phase);
                let notice = self
                    .notices
                    .iter()
                    .find(|(existing, _)| *existing == id)
                    .map_or_else(DaemonNotice::default, |(_, notice)| notice.clone());
                DaemonRecord { entry: entry.clone(), control_phase, notice }
            })
            .collect();

        DaemonsSnapshot {
            availability: self.availability,
            revision: self.revision,
            daemons,
            global_notice: self.global_notice.clone(),
        }
    }
}

/// Guest-addressable host root actor serving live daemon telemetry and capability-gated control actions directly to
/// subscribed UIs (`path::<StudioDaemons>(())`), subscribing to `Daemons` strictly on demand while at least one UI
/// subscriber is attached.
#[derive(Bound)]
#[kind(name = "bloomery.ops.studio_daemons")]
pub struct StudioDaemons {
    control: DaemonsControlBinding,
    subscribers: Subscribers<(DaemonsSnapshot,)>,
    feed: DaemonsFeedState,
    list_sync: ListSyncPhase,
    projection: DaemonsProjection,
}

impl StudioDaemons {
    /// Number of currently attached UI subscribers.
    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.references().len()
    }

    /// Whether [`StudioDaemons`] is currently subscribed to `Daemons`'s live `DaemonEvent` feed.
    #[must_use]
    pub const fn is_feed_subscribed(&self) -> bool {
        matches!(self.feed, DaemonsFeedState::Subscribed)
    }

    /// Current projected daemon snapshot.
    #[must_use]
    pub fn snapshot(&self) -> DaemonsSnapshot {
        self.projection.snapshot()
    }
}

#[actor(parent = Top, depends(Daemons as DaemonsQuery), run(with = "host"))]
impl StudioDaemons {
    fn begin(config: StudioDaemonsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[tell]
    fn subscribe(
        &mut self,
        _: SubscribeStudioDaemons,
        turn: &mut Turn<'_, Self, Speaks<(DaemonsSnapshot,)>>,
    ) -> Result<(), Fault> {
        self.handle_subscribe(turn)
    }

    #[tell]
    fn unsubscribe(&mut self, _: UnsubscribeStudioDaemons, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unsubscribe(turn)
    }

    #[ended]
    fn subscriber_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_subscriber_ended(&ended, turn)
    }

    #[tell]
    fn on_daemon_event(&mut self, event: DaemonEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_daemon_event(event, turn)
    }

    #[answer]
    fn on_list_daemons(
        &mut self,
        answered: (Answered<DaemonList>, ReadingDaemonsList),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_list_daemons(answered, turn)
    }

    #[tell]
    fn on_action(&mut self, action: DaemonAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_action(action, turn)
    }

    #[answer]
    fn on_restart_result(
        &mut self,
        answered: (Answered<RestartResult>, RestartingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_restart_result(answered, turn)
    }

    #[answer]
    fn on_stop_result(
        &mut self,
        answered: (Answered<StopResult>, StoppingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_stop_result(answered, turn)
    }
}

fn sort_entries(entries: &mut [DaemonEntry]) {
    entries.sort_by(|left, right| left.kind.cmp(&right.kind).then_with(|| left.key.cmp(&right.key)));
}

fn format_daemon_id(id: &DaemonId) -> Str {
    id.key
        .as_ref()
        .map_or_else(|| Str::copy_str(id.kind.as_str()), |key| text!("{}:{}", id.kind.as_str(), key.as_str()))
}

fn format_holders_brief(holders: &[HolderSummary]) -> Str {
    let mut out = String::new();
    for (index, holder) in holders.iter().take(4).enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        if let Some(path) = &holder.path {
            out.push_str(path.as_str());
        } else {
            let id_text = text!("actor#{}", holder.actor.bits());
            out.push_str(id_text.as_str());
        }
    }
    if holders.len() > 4 {
        let more = text!(", +{} more", holders.len() - 4);
        out.push_str(more.as_str());
    }

    Str::from_owned(out)
}

fn format_holder_count(count: usize) -> Str {
    if count == 1 {
        Str::from_static("1 active holder")
    } else {
        text!("{count} active holders")
    }
}

/// Formats one [`StartRefused`] reason into concise human-readable text.
#[must_use]
pub fn format_start_refused(reason: &StartRefused) -> Str {
    match reason {
        StartRefused::NotPublished(kind) => text!("kind '{}' is not published in Library", kind.as_str()),
        StartRefused::WrongParent(kind) => text!("kind '{}' does not declare parent = Daemons", kind.as_str()),
        StartRefused::NotReplaceable(kind) => text!("kind '{}' is not replaceable", kind.as_str()),
        StartRefused::NotSupervised(kind) => text!("kind '{}' does not speak Supervised", kind.as_str()),
        StartRefused::AlreadyRunning(id) => text!("{} is already running", format_daemon_id(id)),
        StartRefused::InvalidKey(detail) => text!("invalid key: {}", detail.as_str()),
        StartRefused::InvalidConfig(detail) => text!("invalid config: {}", detail.as_str()),
        StartRefused::MissingDependency(kind) => text!("missing dependency '{}'", kind.as_str()),
        StartRefused::Cycle(kinds) => text!("dependency cycle across {} kinds", kinds.len()),
        StartRefused::IncompatibleDependency(kind) => text!("incompatible dependency '{}'", kind.as_str()),
        StartRefused::BeginFailed(detail) => text!("begin failed: {}", detail.as_str()),
        StartRefused::SpawnRefused(detail) => text!("spawn refused: {}", detail.as_str()),
    }
}

/// Formats one [`StopRefused`] reason into concise human-readable text.
#[must_use]
pub fn format_stop_refused(reason: &StopRefused) -> Str {
    match reason {
        StopRefused::NotRunning(id) => text!("Daemon {} is no longer running.", format_daemon_id(id)),
        StopRefused::InUse { holders } => {
            text!(
                "Cannot stop while relied on by {}: {}.",
                format_holder_count(holders.len()),
                format_holders_brief(holders)
            )
        }
        StopRefused::Busy(id) => text!("Another stop or restart is already in flight for {}.", format_daemon_id(id)),
    }
}

/// Formats one [`RestartRefused`] reason into concise human-readable text.
#[must_use]
pub fn format_restart_refused(reason: &RestartRefused) -> Str {
    match reason {
        RestartRefused::NotRunning(id) => text!("Daemon {} is no longer running.", format_daemon_id(id)),
        RestartRefused::InUse { holders } => {
            text!(
                "Cannot restart while relied on by {}: {}.",
                format_holder_count(holders.len()),
                format_holders_brief(holders)
            )
        }
        RestartRefused::Busy(id) => text!("Another stop or restart is already in flight for {}.", format_daemon_id(id)),
        RestartRefused::Unresponsive(id) => {
            text!("Daemon {} did not exit within its stop grace timeout and is now unresponsive.", format_daemon_id(id))
        }
        RestartRefused::RespawnFailed(start) => text!("Respawn failed: {}.", format_start_refused(start)),
    }
}

#[cfg(test)]
mod kind_tests {
    use super::{StudioDaemons, StudioDaemonsConfig};
    use aethereal_data::KindId;

    #[test]
    fn studio_daemons_kind_is_identical_with_and_without_host() {
        // Tripwire: catches a feature-gated field drifting `StudioDaemons` or `StudioDaemonsConfig` KindId between
        // host and guest builds.
        let actor_id = u64::from_le_bytes(KindId::of::<StudioDaemons>().plain_bytes());
        let config_id = u64::from_le_bytes(KindId::of::<StudioDaemonsConfig>().plain_bytes());
        assert_eq!(actor_id, 0x6e3c_a5c5_20a1_1f25);
        assert_eq!(config_id, 0x212d_f6b7_c278_dc9f);
    }
}
