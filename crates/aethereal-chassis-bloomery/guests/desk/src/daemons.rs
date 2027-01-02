//! `Settings -> Daemons` view-model projection, state/code formatting, and direct [`StudioDaemons`] subscription and
//! command dispatch.

use crate::Desk;
use crate::desk_state::SettingsTab;
use crate::styles::DaemonBadgeTone;
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_ops::{
    DaemonAction, DaemonControlPhase, DaemonNotice, DaemonRecord, DaemonsAvailability, DaemonsSnapshot, StudioDaemons,
    SubscribeStudioDaemons, UnsubscribeStudioDaemons,
};
use aethereal_daemons::{CodeStatus, DaemonState, DependencyRestart, HolderSummary, RestartPolicy, StopMode};
use aethereal_data::{Digest, Str, text};

/// Direct subscription lifecycle against host [`StudioDaemons`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DaemonsSubscription {
    #[default]
    Unsubscribed,
    Subscribed,
}

/// Ephemeral live daemon telemetry and direct [`StudioDaemons`] subscription state owned by [`Desk`].
#[derive(Debug, Default)]
pub struct DaemonsWorkbenchState {
    pub snapshot: DaemonsSnapshot,
    pub subscription: DaemonsSubscription,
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
    let mut out = String::from("Holders: ");
    for (index, holder) in holders.iter().take(4).enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        match &holder.path {
            Some(path) => out.push_str(path.as_str()),
            None => {
                let fallback = text!("actor#{}", holder.actor.bits());
                out.push_str(fallback.as_str());
            }
        }
    }
    if holders.len() > 4 {
        let more = text!(", +{} more", holders.len() - 4);
        out.push_str(more.as_str());
    }

    Str::from_owned(out)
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

fn is_control_enabled(record: &DaemonRecord) -> bool {
    record.control_phase == DaemonControlPhase::Idle
        && !matches!(record.entry.state, DaemonState::Starting | DaemonState::Stopping)
}

fn control_stop_mode(record: &DaemonRecord) -> StopMode {
    if matches!(record.entry.state, DaemonState::Unresponsive) {
        StopMode::Force
    } else {
        StopMode::Unused
    }
}

fn project_daemon_row(index: usize, record: &DaemonRecord) -> DaemonRowItem {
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

    let enabled = is_control_enabled(record);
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
    /// Subscribes directly to [`StudioDaemons`] while the Settings modal is open so zero idle `Daemons` traffic occurs
    /// when Settings is closed.
    pub fn subscribe_daemons(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() || self.drawer_cache.daemons.subscription == DaemonsSubscription::Subscribed {
            return Ok(());
        }

        self.drawer_cache.daemons.subscription = DaemonsSubscription::Subscribed;
        self.drawer_cache.daemons.snapshot.availability = DaemonsAvailability::Pending;
        turn.to(path::<StudioDaemons>(())).send(&SubscribeStudioDaemons)?;
        Ok(())
    }

    /// Unsubscribes from [`StudioDaemons`] when the Settings modal closes.
    pub fn unsubscribe_daemons(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() || self.drawer_cache.daemons.subscription == DaemonsSubscription::Unsubscribed {
            return Ok(());
        }

        self.drawer_cache.daemons.subscription = DaemonsSubscription::Unsubscribed;
        turn.to(path::<StudioDaemons>(())).send(&UnsubscribeStudioDaemons)?;
        Ok(())
    }

    /// Applies one direct [`DaemonsSnapshot`] pushed by [`StudioDaemons`].
    pub fn on_daemons_snapshot(&mut self, snapshot: DaemonsSnapshot) {
        self.drawer_cache.daemons.snapshot = snapshot;
    }

    fn send_daemon_action(&self, action: &DaemonAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }

        turn.to(path::<StudioDaemons>(())).send(action)?;
        Ok(())
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Whether `Settings -> Daemons` is the active Settings tab.
    #[must_use]
    pub const fn is_settings_tab_daemons(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::Daemons)
    }

    /// Latest live daemon snapshot received directly from [`StudioDaemons`].
    #[must_use]
    pub fn daemons_snapshot(&self) -> &DaemonsSnapshot {
        &self.drawer_cache.daemons.snapshot
    }

    /// Whether at least one daemon is currently tracked in the live snapshot.
    #[must_use]
    pub fn has_any_daemons(&self) -> bool {
        !self.drawer_cache.daemons.snapshot.daemons.is_empty()
    }

    /// Quiet trailing count badge on the `Daemons` left-rail Settings tab (`"2"` when all run, `"1/2"` otherwise).
    #[must_use]
    pub fn settings_daemon_count_label(&self) -> Str {
        let total = self.drawer_cache.daemons.snapshot.daemons.len();
        let running = self
            .drawer_cache
            .daemons
            .snapshot
            .daemons
            .iter()
            .filter(|record| matches!(record.entry.state, DaemonState::Running))
            .count();
        if running == total {
            text!("{total}")
        } else {
            text!("{running}/{total}")
        }
    }

    /// Concise header status summary shown when at least one daemon is registered.
    #[must_use]
    pub fn settings_daemons_summary_label(&self) -> Str {
        let daemons = &self.drawer_cache.daemons.snapshot.daemons;
        if daemons.is_empty() {
            return Str::empty();
        }
        let running = daemons.iter().filter(|record| matches!(record.entry.state, DaemonState::Running)).count();
        let stale =
            daemons.iter().filter(|record| matches!(record.entry.code_status, CodeStatus::OutOfDate { .. })).count();
        let faulted = daemons
            .iter()
            .filter(|record| matches!(record.entry.state, DaemonState::Faulted { .. } | DaemonState::Unresponsive))
            .count();

        if faulted > 0 {
            text!("{running}/{} running · {faulted} attention", daemons.len())
        } else if stale > 0 {
            text!("{running}/{} running · {stale} stale", daemons.len())
        } else {
            text!("{running}/{} running", daemons.len())
        }
    }

    /// Empty-state message for `Settings -> Daemons` when zero daemons are tracked.
    #[must_use]
    pub fn settings_daemons_empty_copy(&self) -> &'static str {
        match self.drawer_cache.daemons.snapshot.availability {
            DaemonsAvailability::Pending => "Connecting to the Daemons supervisor…",
            DaemonsAvailability::Connected => {
                "No supervised daemons are currently registered. Published singleton daemons start automatically when their bundle loads."
            }
        }
    }

    /// Whether a snapshot-level refusal notice is currently shown above the daemon list.
    #[must_use]
    pub fn settings_daemons_has_global_notice(&self) -> bool {
        self.drawer_cache.daemons.snapshot.global_notice.is_refused()
    }

    /// Snapshot-level refusal detail message.
    #[must_use]
    pub fn settings_daemons_global_notice(&self) -> Str {
        self.drawer_cache.daemons.snapshot.global_notice.message()
    }

    /// Projected daemon rows for `Settings -> Daemons`, preserving deterministic `(kind, key)` order.
    #[must_use]
    pub fn daemon_rows(&self) -> Vec<DaemonRowItem> {
        self.drawer_cache
            .daemons
            .snapshot
            .daemons
            .iter()
            .enumerate()
            .map(|(index, record)| project_daemon_row(index, record))
            .collect()
    }

    /// Switches to `Settings -> Daemons`, subscribing directly to [`StudioDaemons`] if not yet attached.
    pub fn select_settings_tab_daemons(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.settings_tab = SettingsTab::Daemons;
        self.subscribe_daemons(turn)
    }

    /// Triggers a manual `ListDaemons` refresh directly on [`StudioDaemons`].
    pub fn refresh_daemons(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribe_daemons(turn)?;
        self.send_daemon_action(&DaemonAction::Refresh, turn)
    }

    /// Requests a restart for the daemon at `index` when its controls are currently enabled.
    pub fn restart_daemon_row(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(record) = self.drawer_cache.daemons.snapshot.daemons.get(idx) else {
            return Ok(());
        };
        if !is_control_enabled(record) {
            return Ok(());
        }
        let id = record.entry.id();
        let mode = control_stop_mode(record);

        self.send_daemon_action(&DaemonAction::Restart { id, mode }, turn)
    }

    /// Requests a stop for the daemon at `index` when its controls are currently enabled.
    pub fn stop_daemon_row(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(record) = self.drawer_cache.daemons.snapshot.daemons.get(idx) else {
            return Ok(());
        };
        if !is_control_enabled(record) {
            return Ok(());
        }
        let id = record.entry.id();
        let mode = control_stop_mode(record);

        self.send_daemon_action(&DaemonAction::Stop { id, mode }, turn)
    }

    /// Dismisses the refusal alert attached to the daemon at `index`.
    pub fn dismiss_daemon_notice(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(record) = self.drawer_cache.daemons.snapshot.daemons.get_mut(idx) else {
            return Ok(());
        };
        let id = record.entry.id();
        record.notice = DaemonNotice::None;

        self.send_daemon_action(&DaemonAction::DismissNotice { id }, turn)
    }

    /// Dismisses the snapshot-level refusal alert.
    pub fn dismiss_daemons_global_notice(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.daemons.snapshot.global_notice = DaemonNotice::None;
        self.send_daemon_action(&DaemonAction::DismissGlobalNotice, turn)
    }
}
