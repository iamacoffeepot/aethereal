//! Direct `DaemonsQuery` subscription, capability-gated `DaemonsControl` dispatch, and `Settings -> Daemons`
//! view-model projection for [`Desk`].

use crate::Desk;
use crate::desk_state::SettingsTab;
use crate::styles::DaemonBadgeTone;
use aethereal_actor::{Answered, Fault, ProtocolRef, Turn, path_as};
use aethereal_daemons::{
    CodeStatus, DaemonEntry, DaemonEvent, DaemonId, DaemonList, DaemonState, Daemons, DaemonsControl, DaemonsQuery,
    DependencyRestart, HolderSummary, ListDaemons, RestartDaemon, RestartPolicy, RestartRefused, RestartResult,
    StartRefused, StopDaemon, StopMode, StopRefused, StopResult, SubscribeDaemons, UnsubscribeDaemons,
};
use aethereal_data::{Bound, Digest, Plain, Str, text};

/// Connection status of [`Desk`]'s direct [`DaemonsQuery`] subscription.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.daemons_availability")]
pub enum DaemonsAvailability {
    /// No initial `DaemonEvent::Snapshot` or `DaemonList` has arrived yet for the current subscription.
    #[default]
    Pending,
    /// Live `SubscribeDaemons` feed is connected and synchronized.
    Connected,
}

/// Pending or idle control operation state for one tracked daemon row.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.daemon_control_phase")]
pub enum DaemonControlPhase {
    #[default]
    Idle,
    Restarting,
    Stopping,
}

/// Last refusal or operational notice surfaced for a daemon control request.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.daemon_notice")]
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
#[kind(name = "bloomery.desk.daemon_record")]
pub struct DaemonRecord {
    pub entry: DaemonEntry,
    pub control_phase: DaemonControlPhase,
    pub notice: DaemonNotice,
}

/// Capability-gated binding to [`DaemonsControl`] granted directly to [`Desk`] by the host chassis.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.daemons_control_binding")]
pub enum DaemonsControlBinding {
    /// Host has not granted `ProtocolRef<DaemonsControl>` (for example in sandboxed or read-only sessions).
    #[default]
    ReadOnly,
    /// Host granted the unforgeable `ProtocolRef<DaemonsControl>` token pointing to `Daemons`'s private controller.
    Control(ProtocolRef<DaemonsControl>),
}

impl DaemonsControlBinding {
    /// Whether this desk holds live daemon control authority.
    #[must_use]
    pub const fn has_control(&self) -> bool {
        matches!(self, Self::Control(_))
    }

    /// Returns the granted [`ProtocolRef<DaemonsControl>`] when present.
    #[must_use]
    pub const fn control(&self) -> Option<ProtocolRef<DaemonsControl>> {
        match self {
            Self::ReadOnly => None,
            Self::Control(control) => Some(*control),
        }
    }
}

/// Host-to-[`Desk`] capability grant handing over `Daemons`'s unforgeable [`ProtocolRef<DaemonsControl>`] token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.grant_daemons_control")]
pub struct GrantDaemonsControl {
    pub control: ProtocolRef<DaemonsControl>,
}

/// Lifecycle phase of [`Desk`]'s on-demand subscription to [`Daemons`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.daemons_watch_phase")]
pub enum DaemonsWatchPhase {
    /// Settings modal is closed: zero subscription, zero `ListDaemons` calls, zero idle traffic.
    #[default]
    Unsubscribed,
    /// Settings modal is open: actively subscribed via `SubscribeDaemons` and listening for `DaemonEvent`.
    Subscribed,
}

/// Coalesced `ListDaemons` refresh state so bursts of `DaemonEvent` updates never flood `Daemons` with concurrent asks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.daemons_list_sync_phase")]
pub enum ListSyncPhase {
    #[default]
    Idle,
    InFlight,
    InFlightAndDirty,
}

/// Ask context for direct [`ListDaemons`] queries sent to [`Daemons`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.reading_daemons_list")]
pub struct DeskDaemonsList;

/// Ask context correlating an in-flight [`RestartDaemon`] request with its target [`DaemonId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.restarting_daemon")]
pub struct DeskRestartingDaemon {
    pub id: DaemonId,
}

/// Ask context correlating an in-flight [`StopDaemon`] request with its target [`DaemonId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.stopping_daemon")]
pub struct DeskStoppingDaemon {
    pub id: DaemonId,
}

/// Whether applying a [`DaemonEvent`] should also request a coalesced [`ListDaemons`] refresh for up-to-date
/// `CodeStatus`, `holders`, `generation`, and supervision metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListSyncNeeded {
    No,
    Refresh,
}

/// Reactive daemon supervision state owned directly by [`Desk`] while Settings is open.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.daemons_state")]
pub struct DaemonsState {
    pub watch: DaemonsWatchPhase,
    pub list_sync: ListSyncPhase,
    pub availability: DaemonsAvailability,
    pub revision: u64,
    pub entries: Vec<DaemonEntry>,
    pub control_phases: Vec<(DaemonId, DaemonControlPhase)>,
    pub notices: Vec<(DaemonId, DaemonNotice)>,
    pub global_notice: DaemonNotice,
}

impl DaemonsState {
    /// Replaces the tracked entry list from a complete [`DaemonList`] or [`DaemonEvent::Snapshot`], preserving
    /// deterministic `(kind, key)` ordering and active control/notice state.
    pub fn apply_full_list(&mut self, mut entries: Vec<DaemonEntry>) {
        sort_entries(&mut entries);
        self.availability = DaemonsAvailability::Connected;
        self.entries = entries;
        self.notices.retain(|(id, _)| self.entries.iter().any(|entry| entry.id() == *id));
        self.revision = self.revision.saturating_add(1);
    }

    /// Applies one incremental [`DaemonEvent`] immediately and indicates whether a coalesced [`ListDaemons`] read
    /// should follow to refresh `CodeStatus`, `holders`, and `generation`.
    fn apply_event(&mut self, event: DaemonEvent) -> ListSyncNeeded {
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

    /// Records the outcome of a [`RestartDaemon`] request.
    pub fn finish_restart(&mut self, id: &DaemonId, outcome: Result<RestartResult, Str>) {
        self.control_phases.retain(|(existing, _)| existing != id);
        match outcome {
            Ok(RestartResult::Restarted { .. }) => {
                self.notices.retain(|(existing, _)| existing != id);
            }
            Ok(RestartResult::Refused(refused @ RestartRefused::NotRunning(_))) => {
                self.global_notice = DaemonNotice::Refused { message: format_restart_refused(&refused) };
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

    /// Records the outcome of a [`StopDaemon`] request.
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
            Ok(StopResult::Refused(refused @ StopRefused::NotRunning(_))) => {
                self.global_notice = DaemonNotice::Refused { message: format_stop_refused(&refused) };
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
        if self.notices.len() != before {
            self.revision = self.revision.saturating_add(1);
            true
        } else {
            false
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

    /// Builds the projected [`DaemonRecord`] list in deterministic `(kind, key)` order.
    #[must_use]
    pub fn records(&self) -> Vec<DaemonRecord> {
        self.entries.iter().map(|entry| self.record_for(entry)).collect()
    }

    /// Builds one projected [`DaemonRecord`] at `index` when present.
    #[must_use]
    pub fn record_at(&self, index: usize) -> Option<DaemonRecord> {
        self.entries.get(index).map(|entry| self.record_for(entry))
    }

    fn record_for(&self, entry: &DaemonEntry) -> DaemonRecord {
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
}

/// Projected row rendered for one supervised daemon in `Settings -> Daemons`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonRowItem {
    pub id: u64,
    pub kind_label: Str,
    pub key_label: Str,
    pub state_label: Str,
    pub state_tone: DaemonBadgeTone,
    pub code_label: Str,
    pub code_tone: DaemonBadgeTone,
    pub meta_line: Str,
    pub detail_line: Str,
    pub has_detail_line: bool,
    pub fault_title: Str,
    pub fault_detail: Str,
    pub has_fault: bool,
    pub notice_detail: Str,
    pub has_notice: bool,
    pub restart_label: Str,
    pub restart_enabled: bool,
    pub stop_label: Str,
    pub stop_enabled: bool,
}

fn sort_entries(entries: &mut [DaemonEntry]) {
    entries.sort_by(|left, right| left.kind.cmp(&right.kind).then_with(|| left.key.cmp(&right.key)));
}

fn format_daemon_id(id: &DaemonId) -> Str {
    match &id.key {
        None => Str::copy_str(id.kind.as_str()),
        Some(key) => text!("{}:{}", id.kind.as_str(), key.as_str()),
    }
}

fn format_holders_brief(holders: &[HolderSummary]) -> Str {
    let mut out = String::new();
    for (index, holder) in holders.iter().take(4).enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        match &holder.path {
            Some(path) => out.push_str(path.as_str()),
            None => {
                let id_text = text!("actor#{}", holder.actor.bits());
                out.push_str(id_text.as_str());
            }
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

fn format_short_digest(digest: Digest) -> Str {
    let b = digest.bytes();
    text!("{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3])
}

fn format_restart_policy(policy: RestartPolicy) -> &'static str {
    match policy {
        RestartPolicy::Permanent => "Permanent",
        RestartPolicy::Transient => "Transient",
        RestartPolicy::Temporary => "Temporary",
    }
}

fn format_dependency_restart(policy: DependencyRestart) -> &'static str {
    match policy {
        DependencyRestart::OneForOne => "One-for-One",
        DependencyRestart::Cascade => "Cascade",
    }
}

fn format_state_badge(state: &DaemonState) -> (Str, DaemonBadgeTone) {
    match state {
        DaemonState::Starting => (Str::from_static("Starting"), DaemonBadgeTone::Starting),
        DaemonState::Running => (Str::from_static("Running"), DaemonBadgeTone::Running),
        DaemonState::Backoff { attempt, .. } => (text!("Backing Off (#{attempt})"), DaemonBadgeTone::Warning),
        DaemonState::Stopping => (Str::from_static("Stopping"), DaemonBadgeTone::Neutral),
        DaemonState::Unresponsive => (Str::from_static("Unresponsive"), DaemonBadgeTone::Danger),
        DaemonState::Faulted { .. } => (Str::from_static("Faulted"), DaemonBadgeTone::Danger),
    }
}

fn format_code_badge(status: &CodeStatus) -> (Str, DaemonBadgeTone) {
    match status {
        CodeStatus::UpToDate => (Str::from_static("Current"), DaemonBadgeTone::Neutral),
        CodeStatus::OutOfDate { .. } => (Str::from_static("Stale Code"), DaemonBadgeTone::Warning),
    }
}

fn format_holders_summary(holders: &[HolderSummary]) -> Str {
    text!("Holders: {}", format_holders_brief(holders).as_str())
}

fn format_detail_line(record: &DaemonRecord) -> Str {
    let mut parts: Vec<String> = Vec::new();
    let entry = &record.entry;

    if let CodeStatus::OutOfDate { running, head, pinned_by } = &entry.code_status {
        let running_hex = format_short_digest(*running);
        let head_hex = format_short_digest(*head);
        let stale = if pinned_by.is_empty() {
            text!("Code {} -> {}", running_hex.as_str(), head_hex.as_str())
        } else {
            text!("Code {} -> {} (pinned by {})", running_hex.as_str(), head_hex.as_str(), pinned_by.len())
        };
        parts.push(String::from(stale.as_str()));
    }

    if !entry.holders.is_empty() {
        parts.push(String::from(format_holders_summary(&entry.holders).as_str()));
    }

    if !entry.dependencies.is_empty() {
        let mut deps = String::from("Deps: ");
        for (index, dep) in entry.dependencies.iter().enumerate() {
            if index > 0 {
                deps.push_str(", ");
            }
            deps.push_str(dep.as_str());
        }
        parts.push(deps);
    }

    if parts.is_empty() {
        Str::empty()
    } else {
        Str::from_owned(parts.join(" · "))
    }
}

fn is_control_enabled(record: &DaemonRecord, has_control: bool) -> bool {
    has_control
        && record.control_phase == DaemonControlPhase::Idle
        && !matches!(record.entry.state, DaemonState::Starting | DaemonState::Stopping)
}

fn control_stop_mode(record: &DaemonRecord) -> StopMode {
    if matches!(record.entry.state, DaemonState::Unresponsive) {
        StopMode::Force
    } else {
        StopMode::Unused
    }
}

fn project_daemon_row(index: usize, record: &DaemonRecord, has_control: bool) -> DaemonRowItem {
    let entry = &record.entry;
    let key_label = match &entry.key {
        None => Str::from_static("(singleton)"),
        Some(key) => text!(":{}", key.as_str()),
    };
    let (state_label, state_tone) = format_state_badge(&entry.state);
    let (code_label, code_tone) = format_code_badge(&entry.code_status);

    let crashes_word = if entry.crashes == 1 {
        "crash"
    } else {
        "crashes"
    };
    let holders_word = if entry.holders.len() == 1 {
        "holder"
    } else {
        "holders"
    };
    let meta_line = if entry.dependencies.is_empty() {
        text!(
            "Gen {} · {} · {} · {} {} · {} {}",
            entry.generation,
            format_restart_policy(entry.restart),
            format_dependency_restart(entry.on_dependency_restart),
            entry.crashes,
            crashes_word,
            entry.holders.len(),
            holders_word
        )
    } else {
        let deps_word = if entry.dependencies.len() == 1 {
            "dep"
        } else {
            "deps"
        };
        text!(
            "Gen {} · {} · {} · {} {} · {} {} · {} {}",
            entry.generation,
            format_restart_policy(entry.restart),
            format_dependency_restart(entry.on_dependency_restart),
            entry.crashes,
            crashes_word,
            entry.holders.len(),
            holders_word,
            entry.dependencies.len(),
            deps_word
        )
    };

    let detail_line = format_detail_line(record);
    let has_detail_line = !detail_line.is_empty();

    let (has_fault, fault_title, fault_detail) = match &entry.state {
        DaemonState::Faulted { crashes, reason } => {
            let word = if *crashes == 1 {
                "crash"
            } else {
                "crashes"
            };
            (true, text!("Circuit breaker tripped ({crashes} {word})"), reason.clone())
        }
        _ => (false, Str::empty(), Str::empty()),
    };

    let has_notice = record.notice.is_refused();
    let notice_detail = record.notice.message();

    let enabled = is_control_enabled(record, has_control);
    let is_unresponsive = matches!(entry.state, DaemonState::Unresponsive);
    let restart_label = match record.control_phase {
        DaemonControlPhase::Restarting => Str::from_static("Restarting…"),
        DaemonControlPhase::Idle | DaemonControlPhase::Stopping => {
            if is_unresponsive {
                Str::from_static("Force Restart")
            } else {
                Str::from_static("Restart")
            }
        }
    };
    let stop_label = match record.control_phase {
        DaemonControlPhase::Stopping => Str::from_static("Stopping…"),
        DaemonControlPhase::Idle | DaemonControlPhase::Restarting => {
            if is_unresponsive {
                Str::from_static("Force Stop")
            } else {
                Str::from_static("Stop")
            }
        }
    };

    DaemonRowItem {
        id: u64::try_from(index).unwrap_or(u64::MAX),
        kind_label: Str::copy_str(entry.kind.as_str()),
        key_label,
        state_label,
        state_tone,
        code_label,
        code_tone,
        meta_line,
        detail_line,
        has_detail_line,
        fault_title,
        fault_detail,
        has_fault,
        notice_detail,
        has_notice,
        restart_label,
        restart_enabled: enabled,
        stop_label,
        stop_enabled: enabled,
    }
}

impl Desk {
    /// Whether this desk currently holds the host-granted [`ProtocolRef<DaemonsControl>`] capability.
    #[must_use]
    pub const fn can_control_daemons(&self) -> bool {
        self.daemons_control.has_control()
    }

    /// Current direct [`DaemonsControlBinding`] (`ReadOnly` vs `Control`).
    #[must_use]
    pub const fn daemons_control_binding(&self) -> DaemonsControlBinding {
        self.daemons_control
    }

    /// Current on-demand [`DaemonsWatchPhase`] (`Unsubscribed` while Settings is closed, `Subscribed` while open).
    #[must_use]
    pub const fn daemons_watch_phase(&self) -> DaemonsWatchPhase {
        self.daemons.watch
    }

    /// Current connection status of [`Desk`]'s direct [`DaemonsQuery`] subscription.
    #[must_use]
    pub const fn daemons_availability(&self) -> DaemonsAvailability {
        self.daemons.availability
    }

    /// Stores the host-granted [`ProtocolRef<DaemonsControl>`] capability token on [`Desk`].
    pub fn on_grant_daemons_control(&mut self, grant: GrantDaemonsControl) {
        self.daemons_control = DaemonsControlBinding::Control(grant.control);
    }

    /// Starts [`Desk`]'s direct [`DaemonsQuery`] subscription and initial coalesced `ListDaemons` read when Settings opens.
    pub fn open_daemons_subscription(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() || self.daemons.watch == DaemonsWatchPhase::Subscribed {
            return Ok(());
        }
        self.daemons.watch = DaemonsWatchPhase::Subscribed;
        self.daemons.availability = DaemonsAvailability::Pending;
        turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&SubscribeDaemons)?;

        self.request_daemons_list_sync(turn)
    }

    /// Ends [`Desk`]'s direct [`DaemonsQuery`] subscription immediately when Settings closes.
    pub fn close_daemons_subscription(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.daemons.watch == DaemonsWatchPhase::Unsubscribed {
            return Ok(());
        }
        self.daemons.watch = DaemonsWatchPhase::Unsubscribed;
        self.daemons.list_sync = ListSyncPhase::Idle;
        if !self.is_sandbox() {
            turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&UnsubscribeDaemons)?;
        }

        Ok(())
    }

    fn request_daemons_list_sync(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() || self.daemons.watch == DaemonsWatchPhase::Unsubscribed {
            return Ok(());
        }
        match self.daemons.list_sync {
            ListSyncPhase::Idle => {
                self.daemons.list_sync = ListSyncPhase::InFlight;
                turn.to(path_as::<Daemons, DaemonsQuery>(())).ask(&ListDaemons, &DeskDaemonsList)?;
            }
            ListSyncPhase::InFlight => {
                self.daemons.list_sync = ListSyncPhase::InFlightAndDirty;
            }
            ListSyncPhase::InFlightAndDirty => {}
        }

        Ok(())
    }

    /// Handles a live [`DaemonEvent`] delivered directly by [`Daemons`].
    pub fn on_daemon_event(&mut self, event: DaemonEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.daemons.watch == DaemonsWatchPhase::Unsubscribed {
            if !self.is_sandbox() {
                turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&UnsubscribeDaemons)?;
            }
            return Ok(());
        }
        let sync_needed = self.daemons.apply_event(event);
        if sync_needed == ListSyncNeeded::Refresh {
            self.request_daemons_list_sync(turn)?;
        }

        Ok(())
    }

    /// Handles a direct [`ListDaemons`] reply from [`Daemons`], dispatching one coalesced follow-up if dirty.
    pub fn on_daemons_list_answered(
        &mut self,
        answered: Answered<DaemonList>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.daemons.watch == DaemonsWatchPhase::Unsubscribed {
            self.daemons.list_sync = ListSyncPhase::Idle;
            return Ok(());
        }
        let dirty = self.daemons.list_sync == ListSyncPhase::InFlightAndDirty;
        self.daemons.list_sync = ListSyncPhase::Idle;

        if let Answered::Yes(DaemonList { daemons }) = answered {
            self.daemons.apply_full_list(daemons);
        }
        if dirty {
            self.request_daemons_list_sync(turn)?;
        }

        Ok(())
    }

    /// Handles a direct [`RestartDaemon`] reply from `Daemons`'s private controller.
    pub fn on_daemon_restarted(
        &mut self,
        id: DaemonId,
        answered: Answered<RestartResult>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(result) => Ok(result),
            Answered::No(unanswered) => Err(text!("Restart request did not complete ({unanswered:?}).")),
        };
        self.daemons.finish_restart(&id, outcome);

        self.request_daemons_list_sync(turn)
    }

    /// Handles a direct [`StopDaemon`] reply from `Daemons`'s private controller.
    pub fn on_daemon_stopped(
        &mut self,
        id: DaemonId,
        answered: Answered<StopResult>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(result) => Ok(result),
            Answered::No(unanswered) => Err(text!("Stop request did not complete ({unanswered:?}).")),
        };
        self.daemons.finish_stop(&id, outcome);

        self.request_daemons_list_sync(turn)
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Whether `Settings -> Daemons` is the active Settings tab.
    #[must_use]
    pub const fn is_settings_tab_daemons(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::Daemons)
    }

    /// Helper description shown below the `Settings -> Daemons` heading, noting read-only mode when control is absent.
    #[must_use]
    pub const fn settings_daemons_helper_copy(&self) -> &'static str {
        match self.daemons_control {
            DaemonsControlBinding::Control(_) => {
                "Supervised user-space WASM daemons shared across projects. Lifecycle state, code freshness, and live holders update reactively."
            }
            DaemonsControlBinding::ReadOnly => {
                "Supervised user-space WASM daemons (read-only view — restart and stop controls are unavailable in this session)."
            }
        }
    }

    /// Whether at least one daemon is currently tracked in the live projection.
    #[must_use]
    pub fn has_any_daemons(&self) -> bool {
        !self.daemons.entries.is_empty()
    }

    /// Quiet trailing count badge on the `Daemons` left-rail Settings tab (`"2"` when all run, `"1/2"` otherwise).
    #[must_use]
    pub fn settings_daemon_count_label(&self) -> Str {
        let entries = &self.daemons.entries;
        if entries.is_empty() {
            return Str::empty();
        }
        let running = entries.iter().filter(|entry| matches!(entry.state, DaemonState::Running)).count();
        if running == entries.len() {
            text!("{}", entries.len())
        } else {
            text!("{running}/{}", entries.len())
        }
    }

    /// Summary badge shown in the `Settings -> Daemons` section header when at least one daemon is tracked.
    #[must_use]
    pub fn settings_daemons_summary_label(&self) -> Str {
        let entries = &self.daemons.entries;
        if entries.is_empty() {
            return Str::empty();
        }
        let running = entries.iter().filter(|entry| matches!(entry.state, DaemonState::Running)).count();
        let stale = entries.iter().filter(|entry| matches!(entry.code_status, CodeStatus::OutOfDate { .. })).count();
        let faulted = entries
            .iter()
            .filter(|entry| matches!(entry.state, DaemonState::Faulted { .. } | DaemonState::Unresponsive))
            .count();

        if faulted > 0 {
            text!("{running}/{} running · {faulted} attention", entries.len())
        } else if stale > 0 {
            text!("{running}/{} running · {stale} stale", entries.len())
        } else {
            text!("{running}/{} running", entries.len())
        }
    }

    /// Empty-state message for `Settings -> Daemons` when zero daemons are tracked.
    #[must_use]
    pub const fn settings_daemons_empty_copy(&self) -> &'static str {
        match self.daemons.availability {
            DaemonsAvailability::Pending => "Connecting to the Daemons supervisor…",
            DaemonsAvailability::Connected => {
                "No supervised daemons are currently registered. Published singleton daemons start automatically when their bundle loads."
            }
        }
    }

    /// Whether a snapshot-level refusal notice is currently shown above the daemon list.
    #[must_use]
    pub const fn settings_daemons_has_global_notice(&self) -> bool {
        self.daemons.global_notice.is_refused()
    }

    /// Snapshot-level refusal detail message.
    #[must_use]
    pub fn settings_daemons_global_notice(&self) -> Str {
        self.daemons.global_notice.message()
    }

    /// Projected daemon rows for `Settings -> Daemons`, preserving deterministic `(kind, key)` order.
    #[must_use]
    pub fn daemon_rows(&self) -> Vec<DaemonRowItem> {
        let has_control = self.can_control_daemons();
        self.daemons
            .records()
            .iter()
            .enumerate()
            .map(|(index, record)| project_daemon_row(index, record, has_control))
            .collect()
    }

    /// Switches to `Settings -> Daemons`, ensuring the live [`DaemonsQuery`] subscription is active.
    pub fn select_settings_tab_daemons(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.settings_tab = SettingsTab::Daemons;
        if self.daemons.watch == DaemonsWatchPhase::Unsubscribed {
            return self.open_daemons_subscription(turn);
        }
        if self.daemons.availability == DaemonsAvailability::Pending {
            self.request_daemons_list_sync(turn)?;
        }

        Ok(())
    }

    /// Clears transient refusal notices and triggers a direct `ListDaemons` refresh against [`Daemons`].
    pub fn refresh_daemons(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.daemons.clear_notices_for_refresh();

        self.request_daemons_list_sync(turn)
    }

    /// Requests a direct `RestartDaemon` through [`Desk`]'s granted `ProtocolRef<DaemonsControl>` when enabled.
    pub fn restart_daemon_row(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(control) = self.daemons_control.control() else {
            return Ok(());
        };
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(record) = self.daemons.record_at(idx) else {
            return Ok(());
        };
        if !is_control_enabled(&record, true) {
            return Ok(());
        }
        let id = record.entry.id();
        let mode = control_stop_mode(&record);
        if !self.daemons.begin_control(&id, DaemonControlPhase::Restarting) {
            return Ok(());
        }
        turn.to(control)
            .ask(&RestartDaemon { kind: id.kind.clone(), key: id.key.clone(), mode }, &DeskRestartingDaemon { id })?;

        Ok(())
    }

    /// Requests a direct `StopDaemon` through [`Desk`]'s granted `ProtocolRef<DaemonsControl>` when enabled.
    pub fn stop_daemon_row(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(control) = self.daemons_control.control() else {
            return Ok(());
        };
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(record) = self.daemons.record_at(idx) else {
            return Ok(());
        };
        if !is_control_enabled(&record, true) {
            return Ok(());
        }
        let id = record.entry.id();
        let mode = control_stop_mode(&record);
        if !self.daemons.begin_control(&id, DaemonControlPhase::Stopping) {
            return Ok(());
        }
        turn.to(control)
            .ask(&StopDaemon { kind: id.kind.clone(), key: id.key.clone(), mode }, &DeskStoppingDaemon { id })?;

        Ok(())
    }

    /// Dismisses the refusal alert attached to the daemon at `index`.
    pub fn dismiss_daemon_notice(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some(id) = self.daemons.entries.get(idx).map(DaemonEntry::id) else {
            return;
        };
        self.daemons.dismiss_notice(&id);
    }

    /// Dismisses the snapshot-level refusal alert.
    pub fn dismiss_daemons_global_notice(&mut self) {
        self.daemons.dismiss_global_notice();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{ActorId, ActorPath, KeyName, KindName};

    fn entry(
        kind: &'static str,
        key: Option<&'static str>,
        path: &'static str,
        state: DaemonState,
        code_status: CodeStatus,
    ) -> DaemonEntry {
        DaemonEntry {
            kind: KindName::new(kind),
            key: key.map(KeyName::new),
            path: ActorPath::new(path),
            state,
            generation: 1,
            crashes: 0,
            restart: RestartPolicy::Permanent,
            on_dependency_restart: DependencyRestart::OneForOne,
            dependencies: Vec::new(),
            code_status,
            holders: Vec::new(),
        }
    }

    #[test]
    fn daemons_state_projects_snapshot_and_incremental_lifecycle_events() {
        // Catches broken deterministic sorting, missing incremental event mutations, or dropped CodeStatus/holders.
        let mut state = DaemonsState::default();
        assert_eq!(state.availability, DaemonsAvailability::Pending);

        let running_a =
            entry("z.daemon", Some("b"), "aether.daemons/z.daemon:b", DaemonState::Running, CodeStatus::UpToDate);
        let running_b = entry(
            "a.daemon",
            None,
            "aether.daemons/a.daemon",
            DaemonState::Running,
            CodeStatus::OutOfDate {
                running: Digest::of(b"v1"),
                head: Digest::of(b"v2"),
                pinned_by: vec![HolderSummary { actor: ActorId::new(9), path: None }],
            },
        );

        let sync = state.apply_event(DaemonEvent::Snapshot { daemons: vec![running_a, running_b] });
        assert_eq!(sync, ListSyncNeeded::No);
        assert_eq!(state.availability, DaemonsAvailability::Connected);
        let records = state.records();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].entry.kind.as_str(), "a.daemon");
        assert_eq!(records[1].entry.kind.as_str(), "z.daemon");

        let a_id = DaemonId::singleton(KindName::new("a.daemon"));
        assert_eq!(
            state.apply_event(DaemonEvent::Restarting { id: a_id.clone(), attempt: 2, next_at_nanos: 5_000 }),
            ListSyncNeeded::Refresh
        );
        assert_eq!(state.records()[0].entry.state, DaemonState::Backoff { attempt: 2, next_at_nanos: 5_000 });

        assert_eq!(state.apply_event(DaemonEvent::Unresponsive { id: a_id.clone() }), ListSyncNeeded::Refresh);
        assert_eq!(state.records()[0].entry.state, DaemonState::Unresponsive);

        assert_eq!(
            state.apply_event(DaemonEvent::Faulted {
                id: a_id.clone(),
                crashes: 4,
                reason: Str::from_static("trapped in turn"),
            }),
            ListSyncNeeded::Refresh
        );
        assert_eq!(
            state.records()[0].entry.state,
            DaemonState::Faulted { crashes: 4, reason: Str::from_static("trapped in turn") }
        );

        assert_eq!(
            state.apply_event(DaemonEvent::Upgraded {
                id: a_id.clone(),
                running: Digest::of(b"v2"),
                head: Digest::of(b"v2"),
            }),
            ListSyncNeeded::Refresh
        );
        assert_eq!(state.records()[0].entry.code_status, CodeStatus::UpToDate);

        assert_eq!(state.apply_event(DaemonEvent::Stopped { id: a_id, clean: true }), ListSyncNeeded::Refresh);
        assert_eq!(state.records().len(), 1);
        assert_eq!(state.records()[0].entry.kind.as_str(), "z.daemon");
    }

    #[test]
    fn daemons_state_tracks_control_phases_refusal_formatting_and_read_only_buttons() {
        // Catches concurrent duplicate control dispatch, lost InUse/NotRunning/RespawnFailed notices, or enabled
        // buttons in ReadOnly mode.
        let mut state = DaemonsState::default();
        let baker = DaemonId::singleton(KindName::new("ichor.mesh.baker"));
        state.apply_full_list(vec![entry(
            "ichor.mesh.baker",
            None,
            "aether.daemons/ichor.mesh.baker",
            DaemonState::Running,
            CodeStatus::UpToDate,
        )]);

        let ro_row = project_daemon_row(0, &state.records()[0], false);
        assert!(!ro_row.restart_enabled, "ReadOnly mode must disable Restart");
        assert!(!ro_row.stop_enabled, "ReadOnly mode must disable Stop");

        assert!(state.begin_control(&baker, DaemonControlPhase::Restarting));
        assert!(!state.begin_control(&baker, DaemonControlPhase::Stopping), "second concurrent op ignored");
        let busy_row = project_daemon_row(0, &state.records()[0], true);
        assert_eq!(busy_row.restart_label.as_str(), "Restarting…");
        assert!(!busy_row.restart_enabled);
        assert!(!busy_row.stop_enabled);

        let holder = HolderSummary { actor: ActorId::new(7), path: Some(ActorPath::new("screens/ichor.viewer:1")) };
        state.finish_restart(&baker, Ok(RestartResult::Refused(RestartRefused::InUse { holders: vec![holder] })));

        let after_refused = state.records();
        assert_eq!(after_refused[0].control_phase, DaemonControlPhase::Idle);
        assert!(after_refused[0].notice.is_refused());
        let detail = after_refused[0].notice.message();
        assert!(detail.as_str().contains("1 active holder"), "expected holder count in refusal: {detail}");
        assert!(detail.as_str().contains("screens/ichor.viewer:1"), "expected holder path in refusal: {detail}");

        assert!(state.dismiss_notice(&baker));
        assert_eq!(state.records()[0].notice, DaemonNotice::None);

        let missing = DaemonId::singleton(KindName::new("bloomery.gone"));
        assert!(state.begin_control(&missing, DaemonControlPhase::Stopping));
        state.finish_stop(&missing, Ok(StopResult::Refused(StopRefused::NotRunning(missing.clone()))));
        assert!(state.global_notice.is_refused());
        assert!(state.global_notice.message().as_str().contains("bloomery.gone"));

        assert!(state.dismiss_global_notice());
        assert_eq!(state.global_notice, DaemonNotice::None);

        assert!(state.begin_control(&baker, DaemonControlPhase::Restarting));
        state.finish_restart(
            &baker,
            Ok(RestartResult::Refused(RestartRefused::RespawnFailed(StartRefused::NotPublished(KindName::new(
                "ichor.mesh.baker",
            ))))),
        );
        assert!(state.records()[0].notice.message().as_str().contains("not published"));
    }
}
