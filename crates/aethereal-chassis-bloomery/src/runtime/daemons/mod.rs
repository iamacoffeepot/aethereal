//! [`DaemonsBridge`]: host-side reactive observer and control bridge connecting [`Daemons`], [`StageBus`], and
//! `Desk`'s `Settings -> Daemons` tab.

#[cfg(test)]
mod tests;

use aethereal_actor::{Answered, Beginning, Fault, ProtocolRef, Turn, actor, path, path_as};
use aethereal_bloomery_stage::{
    StageBus, StageDaemonAction, StageDaemonControlPhase, StageDaemonNotice, StageDaemonRecord,
    StageDaemonsAvailability, StageDaemonsSnapshot, StageDaemonsSync, SubscribeDaemonsBridge,
};
use aethereal_daemons::{
    CodeStatus, DaemonEntry, DaemonEvent, DaemonId, DaemonList, DaemonState, Daemons, DaemonsControl, DaemonsQuery,
    HolderSummary, ListDaemons, RestartDaemon, RestartRefused, RestartResult, StartRefused, StopDaemon, StopRefused,
    StopResult, SubscribeDaemons,
};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

/// Coalesced `ListDaemons` refresh state so bursts of `DaemonEvent` updates never flood `Daemons` with concurrent asks.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.daemons_bridge.list_sync_phase")]
enum ListSyncPhase {
    #[default]
    Idle,
    InFlight,
    InFlightAndDirty,
}

/// Startup configuration carrying the capability-gated `ProtocolRef<DaemonsControl>` provided by `Daemons::bootstrap`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.daemons_bridge.config")]
pub struct DaemonsBridgeConfig {
    pub control: ProtocolRef<DaemonsControl>,
}

/// Ask context for [`ListDaemons`] sent to [`Daemons`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.daemons_bridge.reading_list")]
pub struct ReadingDaemonsList;

/// Ask context correlating an in-flight [`RestartDaemon`] request with its target [`DaemonId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.daemons_bridge.restarting_daemon")]
pub struct RestartingDaemon {
    pub id: DaemonId,
}

/// Ask context correlating an in-flight [`StopDaemon`] request with its target [`DaemonId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.daemons_bridge.stopping_daemon")]
pub struct StoppingDaemon {
    pub id: DaemonId,
}

/// Whether applying a [`DaemonEvent`] should also request a coalesced [`ListDaemons`] refresh for up-to-date
/// `CodeStatus`, `holders`, `generation`, and supervision metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListSyncNeeded {
    No,
    Refresh,
}

/// Pure reactive state projection maintained by [`DaemonsBridge`] from [`DaemonEvent`] notifications,
/// [`DaemonList`] snapshots, and [`DaemonsControl`] replies.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.daemons_bridge.projection")]
pub(crate) struct DaemonsProjection {
    availability: StageDaemonsAvailability,
    revision: u64,
    entries: Vec<DaemonEntry>,
    control_phases: Vec<(DaemonId, StageDaemonControlPhase)>,
    notices: Vec<(DaemonId, StageDaemonNotice)>,
    global_notice: StageDaemonNotice,
}

impl DaemonsProjection {
    /// Replaces the tracked entry list from a complete [`DaemonList`] or [`DaemonEvent::Snapshot`], preserving
    /// deterministic `(kind, key)` ordering and active control/notice state.
    pub(crate) fn apply_full_list(&mut self, mut entries: Vec<DaemonEntry>) {
        sort_entries(&mut entries);
        self.availability = StageDaemonsAvailability::Connected;
        self.entries = entries;
        self.notices.retain(|(id, _)| self.entries.iter().any(|entry| entry.id() == *id));
        self.revision = self.revision.saturating_add(1);
    }

    /// Applies one incremental [`DaemonEvent`] immediately and indicates whether a coalesced [`ListDaemons`] read
    /// should follow to refresh `CodeStatus`, `holders`, and `generation`.
    pub(crate) fn apply_event(&mut self, event: DaemonEvent) -> ListSyncNeeded {
        match event {
            DaemonEvent::Snapshot { daemons } => {
                self.apply_full_list(daemons);
                ListSyncNeeded::No
            }
            DaemonEvent::Started { id, path } => {
                self.availability = StageDaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.path = path;
                    entry.state = DaemonState::Running;
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Stopped { id, clean: _ } => {
                self.availability = StageDaemonsAvailability::Connected;
                let before = self.entries.len();
                self.entries.retain(|entry| entry.id() != id);
                self.notices.retain(|(existing, _)| existing != &id);
                if self.entries.len() != before {
                    self.revision = self.revision.saturating_add(1);
                }

                ListSyncNeeded::Refresh
            }
            DaemonEvent::Restarting { id, attempt, next_at_nanos } => {
                self.availability = StageDaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.state = DaemonState::Backoff { attempt, next_at_nanos };
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Faulted { id, crashes, reason } => {
                self.availability = StageDaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.crashes = crashes;
                    entry.state = DaemonState::Faulted { crashes, reason };
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Unresponsive { id } => {
                self.availability = StageDaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.state = DaemonState::Unresponsive;
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::Upgraded { id, running: _, head: _ } => {
                self.availability = StageDaemonsAvailability::Connected;
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id() == id) {
                    entry.code_status = CodeStatus::UpToDate;
                    self.revision = self.revision.saturating_add(1);
                }
                ListSyncNeeded::Refresh
            }
            DaemonEvent::PublishSynced { number: _ } => {
                self.availability = StageDaemonsAvailability::Connected;
                ListSyncNeeded::Refresh
            }
        }
    }

    /// Marks `id` as having an in-flight `phase` control operation unless one is already pending.
    pub(crate) fn begin_control(&mut self, id: &DaemonId, phase: StageDaemonControlPhase) -> bool {
        if self.control_phases.iter().any(|(existing, _)| existing == id) {
            return false;
        }
        self.control_phases.push((id.clone(), phase));
        self.notices.retain(|(existing, _)| existing != id);
        self.global_notice = StageDaemonNotice::None;
        self.revision = self.revision.saturating_add(1);
        true
    }

    /// Records the outcome of a [`RestartDaemon`] request.
    pub(crate) fn finish_restart(&mut self, id: &DaemonId, outcome: Result<RestartResult, Str>) {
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

    /// Records the outcome of a [`StopDaemon`] request.
    pub(crate) fn finish_stop(&mut self, id: &DaemonId, outcome: Result<StopResult, Str>) {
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

    /// Clears transient refusal notices before a manual refresh.
    pub(crate) fn clear_notices_for_refresh(&mut self) -> bool {
        let had_notices = !self.notices.is_empty() || self.global_notice.is_refused();
        if had_notices {
            self.notices.clear();
            self.global_notice = StageDaemonNotice::None;
            self.revision = self.revision.saturating_add(1);
        }
        had_notices
    }

    /// Dismisses one per-daemon refusal notice.
    pub(crate) fn dismiss_notice(&mut self, id: &DaemonId) -> bool {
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
    pub(crate) fn dismiss_global_notice(&mut self) -> bool {
        if self.global_notice.is_refused() {
            self.global_notice = StageDaemonNotice::None;
            self.revision = self.revision.saturating_add(1);
            true
        } else {
            false
        }
    }

    fn record_notice(&mut self, id: &DaemonId, message: Str) {
        let notice = StageDaemonNotice::Refused { message };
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

    /// Builds the [`StageDaemonsSnapshot`] pushed into [`StageBus`].
    #[must_use]
    pub(crate) fn snapshot(&self) -> StageDaemonsSnapshot {
        let daemons = self
            .entries
            .iter()
            .map(|entry| {
                let id = entry.id();
                let control_phase = self
                    .control_phases
                    .iter()
                    .find(|(existing, _)| *existing == id)
                    .map_or_else(StageDaemonControlPhase::default, |(_, phase)| *phase);
                let notice = self
                    .notices
                    .iter()
                    .find(|(existing, _)| *existing == id)
                    .map_or_else(StageDaemonNotice::default, |(_, notice)| notice.clone());
                StageDaemonRecord { entry: entry.clone(), control_phase, notice }
            })
            .collect();

        StageDaemonsSnapshot {
            availability: self.availability,
            revision: self.revision,
            daemons,
            global_notice: self.global_notice.clone(),
        }
    }
}

/// Host root actor subscribing to [`DaemonsQuery`] and forwarding [`StageDaemonAction`] requests from [`StageBus`]
/// through the capability-gated `ProtocolRef<DaemonsControl>`.
#[derive(Bound)]
#[kind(name = "bloomery.daemons_bridge")]
pub struct DaemonsBridge {
    control: ProtocolRef<DaemonsControl>,
    list_sync: ListSyncPhase,
    projection: DaemonsProjection,
}

impl DaemonsBridge {
    fn publish_snapshot(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let snapshot = self.projection.snapshot();
        turn.to(path::<StageBus>(())).send(&StageDaemonsSync { snapshot })?;

        Ok(())
    }

    fn request_list_sync(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.list_sync {
            ListSyncPhase::Idle => {
                self.list_sync = ListSyncPhase::InFlight;
                turn.to(path_as::<Daemons, DaemonsQuery>(())).ask(&ListDaemons, &ReadingDaemonsList)?;
            }
            ListSyncPhase::InFlight => {
                self.list_sync = ListSyncPhase::InFlightAndDirty;
            }
            ListSyncPhase::InFlightAndDirty => {}
        }

        Ok(())
    }
}

#[actor(depends(Daemons as DaemonsQuery, StageBus))]
impl DaemonsBridge {
    fn begin(config: DaemonsBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(())).send(&SubscribeDaemonsBridge)?;
        turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&SubscribeDaemons)?;

        Ok(Self { control: config.control, list_sync: ListSyncPhase::Idle, projection: DaemonsProjection::default() })
    }

    #[tell]
    fn on_daemon_event(&mut self, event: DaemonEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sync_needed = self.projection.apply_event(event);
        self.publish_snapshot(turn)?;
        if sync_needed == ListSyncNeeded::Refresh {
            self.request_list_sync(turn)?;
        }

        Ok(())
    }

    #[answer]
    fn on_list_daemons(
        &mut self,
        (answered, ReadingDaemonsList): (Answered<DaemonList>, ReadingDaemonsList),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let dirty = self.list_sync == ListSyncPhase::InFlightAndDirty;
        self.list_sync = ListSyncPhase::Idle;

        if let Answered::Yes(DaemonList { daemons }) = answered {
            self.projection.apply_full_list(daemons);
            self.publish_snapshot(turn)?;
        }
        if dirty {
            self.request_list_sync(turn)?;
        }

        Ok(())
    }

    #[tell]
    fn on_action(&mut self, action: StageDaemonAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            StageDaemonAction::Refresh => {
                if self.projection.clear_notices_for_refresh() {
                    self.publish_snapshot(turn)?;
                }
                self.request_list_sync(turn)
            }
            StageDaemonAction::Restart { id, mode } => {
                if !self.projection.begin_control(&id, StageDaemonControlPhase::Restarting) {
                    return Ok(());
                }
                self.publish_snapshot(turn)?;
                turn.to(self.control).ask(
                    &RestartDaemon { kind: id.kind.clone(), key: id.key.clone(), mode },
                    &RestartingDaemon { id },
                )?;
                Ok(())
            }
            StageDaemonAction::Stop { id, mode } => {
                if !self.projection.begin_control(&id, StageDaemonControlPhase::Stopping) {
                    return Ok(());
                }
                self.publish_snapshot(turn)?;
                turn.to(self.control)
                    .ask(&StopDaemon { kind: id.kind.clone(), key: id.key.clone(), mode }, &StoppingDaemon { id })?;
                Ok(())
            }
            StageDaemonAction::DismissNotice { id } => {
                if self.projection.dismiss_notice(&id) {
                    self.publish_snapshot(turn)?;
                }
                Ok(())
            }
            StageDaemonAction::DismissGlobalNotice => {
                if self.projection.dismiss_global_notice() {
                    self.publish_snapshot(turn)?;
                }
                Ok(())
            }
        }
    }

    #[answer]
    fn on_restart_result(
        &mut self,
        (answered, RestartingDaemon { id }): (Answered<RestartResult>, RestartingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(result) => Ok(result),
            Answered::No(unanswered) => Err(text!("Restart request did not complete ({unanswered:?}).")),
        };
        self.projection.finish_restart(&id, outcome);

        self.publish_snapshot(turn)?;
        self.request_list_sync(turn)
    }

    #[answer]
    fn on_stop_result(
        &mut self,
        (answered, StoppingDaemon { id }): (Answered<StopResult>, StoppingDaemon),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(result) => Ok(result),
            Answered::No(unanswered) => Err(text!("Stop request did not complete ({unanswered:?}).")),
        };
        self.projection.finish_stop(&id, outcome);

        self.publish_snapshot(turn)?;
        self.request_list_sync(turn)
    }
}

impl<H: Host> Bootstrap<H> for DaemonsBridge {
    const SECTION: &'static str = "daemons_bridge";
    type Settings = ();
    type Needs = (ProtocolRef<DaemonsControl>,);
    type Provides = ();

    async fn bootstrap((): (), (control,): Self::Needs, cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), DaemonsBridgeConfig { control })?;

        Ok(())
    }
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
pub(crate) fn format_start_refused(reason: &StartRefused) -> Str {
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
pub(crate) fn format_stop_refused(reason: &StopRefused) -> Str {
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
pub(crate) fn format_restart_refused(reason: &RestartRefused) -> Str {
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
