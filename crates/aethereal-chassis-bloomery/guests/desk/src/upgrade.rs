//! Background stage-upgrade status tracking, quiet titlebar rebuilding status, and Tier 3 one-click agent port prompt
//! dispatch for [`Desk`].

use crate::Desk;
use crate::items::{DrawerTab, QueuedMessage};
use crate::outgoing::Markup;
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_stage::{HeadRef, ProjectId, StageBusCommand, StageId, StageUpgradeNotice, StageUpgradeState};
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;
use core::fmt::Write as _;

/// Calm prompt shown when an automatic background Sabi rebuild fails for an out-of-date stage.
pub const STAGE_UPGRADE_FAILED_PROMPT: &str = "This project is out of date with this Bloomery version and failed to rebuild automatically — want me to port & rebuild it?";

/// Status of one tracked stage-upgrade entry inside [`Desk`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageUpgradeEntryStatus {
    Rebuilding,
    Failed { diagnostics: Str, diagnostic_lines: Vec<Str>, diagnostics_open: bool },
}

/// One stage currently rebuilding in the background or awaiting a user-triggered agent port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageUpgradeEntry {
    pub stage: ProjectId,
    pub kind: Str,
    pub branch: HeadRef,
    pub crate_dir: Str,
    pub status: StageUpgradeEntryStatus,
}

/// Which failed stage-upgrade card is currently open in Desk's Chat pane.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum SelectedUpgradeCard {
    #[default]
    None,
    Stage(ProjectId),
}

/// Ephemeral stage-upgrade workbench state stored in [`Desk`]'s view cache.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StageUpgradeWorkbench {
    entries: Vec<StageUpgradeEntry>,
    selected: SelectedUpgradeCard,
    porting: Vec<ProjectId>,
    /// The user's own guests this Bloomery ships other versions of.
    kept: Vec<Str>,
}

impl StageUpgradeWorkbench {
    /// Applies one incoming [`StageUpgradeNotice`] from `StageBus`.
    pub fn apply_notice(&mut self, notice: StageUpgradeNotice) {
        match notice.state {
            StageUpgradeState::Rebuilding { stage, kind, branch, crate_dir } => {
                self.clear_porting(stage);
                let entry =
                    StageUpgradeEntry { stage, kind, branch, crate_dir, status: StageUpgradeEntryStatus::Rebuilding };
                self.upsert(entry);
                if matches!(&self.selected, SelectedUpgradeCard::Stage(open) if *open == stage) {
                    self.selected = self.next_failed_selection();
                }
            }
            StageUpgradeState::Failed { stage, kind, branch, crate_dir, diagnostics } => {
                self.clear_porting(stage);
                let diagnostic_lines = split_diagnostic_lines(diagnostics.as_str());
                let entry = StageUpgradeEntry {
                    stage,
                    kind,
                    branch,
                    crate_dir,
                    status: StageUpgradeEntryStatus::Failed { diagnostics, diagnostic_lines, diagnostics_open: false },
                };
                self.upsert(entry);
                if matches!(self.selected, SelectedUpgradeCard::None) {
                    self.selected = SelectedUpgradeCard::Stage(stage);
                }
            }
            StageUpgradeState::Ready { stage } => {
                self.clear_porting(stage);
                self.remove(stage);
            }
            StageUpgradeState::Kept { guests } => self.kept = guests,
        }
    }

    /// Records that `stage` is actively being ported by an agent so it stays visible in Projects until mounted.
    pub fn mark_porting(&mut self, stage: ProjectId) {
        if !self.porting.contains(&stage) {
            self.porting.push(stage);
        }
    }

    /// Clears `stage` from the porting list once it mounts live or is archived/deleted.
    pub fn clear_porting(&mut self, stage: ProjectId) {
        self.porting.retain(|item| *item != stage);
    }

    /// Whether `stage` currently has a user-triggered agent port in progress.
    #[must_use]
    pub fn is_porting(&self, stage: ProjectId) -> bool {
        self.porting.contains(&stage)
    }

    /// All projects currently being ported by an agent while not yet mounted live.
    #[must_use]
    pub fn porting_stages(&self) -> &[ProjectId] {
        &self.porting
    }

    /// Removes any tracked upgrade entry for `stage_name` and moves the open card selection if needed.
    pub fn remove(&mut self, stage: ProjectId) -> Option<StageUpgradeEntry> {
        let pos = self.entries.iter().position(|entry| entry.stage == stage)?;
        let removed = self.entries.remove(pos);
        if matches!(&self.selected, SelectedUpgradeCard::Stage(open) if *open == stage) {
            self.selected = self.next_failed_selection();
        }
        Some(removed)
    }

    /// All tracked rebuilding or failed stage upgrades in insertion order.
    #[must_use]
    pub fn entries(&self) -> &[StageUpgradeEntry] {
        &self.entries
    }

    /// Currently selected failed stage-upgrade entry, if any.
    #[must_use]
    pub fn selected_failed(&self) -> Option<&StageUpgradeEntry> {
        let SelectedUpgradeCard::Stage(target) = &self.selected else {
            return None;
        };
        self.entries
            .iter()
            .find(|entry| entry.stage == *target && matches!(entry.status, StageUpgradeEntryStatus::Failed { .. }))
    }

    /// Mutable access to the currently selected failed stage-upgrade entry, if any.
    pub fn selected_failed_mut(&mut self) -> Option<&mut StageUpgradeEntry> {
        let SelectedUpgradeCard::Stage(target) = &self.selected else {
            return None;
        };
        let target_stage = *target;
        self.entries
            .iter_mut()
            .find(|entry| entry.stage == target_stage && matches!(entry.status, StageUpgradeEntryStatus::Failed { .. }))
    }

    /// Selects a failed stage-upgrade entry by `stage_name`.
    pub fn select_failed(&mut self, stage: ProjectId) -> bool {
        let exists = self
            .entries
            .iter()
            .any(|entry| entry.stage == stage && matches!(entry.status, StageUpgradeEntryStatus::Failed { .. }));
        if exists {
            self.selected = SelectedUpgradeCard::Stage(stage);
        }
        exists
    }

    /// Whether `stage_name` is currently in `Rebuilding` state.
    #[must_use]
    pub fn is_rebuilding(&self, stage: ProjectId) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.stage == stage && matches!(entry.status, StageUpgradeEntryStatus::Rebuilding))
    }

    /// Whether `stage_name` is currently in `Failed` state.
    #[must_use]
    pub fn is_failed(&self, stage: ProjectId) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.stage == stage && matches!(entry.status, StageUpgradeEntryStatus::Failed { .. }))
    }

    /// The user's own guests this Bloomery ships other versions of.
    #[must_use]
    pub fn kept(&self) -> &[Str] {
        &self.kept
    }

    /// Number of stages currently rebuilding in the background.
    #[must_use]
    pub fn rebuilding_count(&self) -> usize {
        self.entries.iter().filter(|entry| matches!(entry.status, StageUpgradeEntryStatus::Rebuilding)).count()
    }

    fn upsert(&mut self, entry: StageUpgradeEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|item| item.stage == entry.stage) {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
    }

    fn next_failed_selection(&self) -> SelectedUpgradeCard {
        self.entries
            .iter()
            .find(|entry| matches!(entry.status, StageUpgradeEntryStatus::Failed { .. }))
            .map_or(SelectedUpgradeCard::None, |entry| SelectedUpgradeCard::Stage(entry.stage))
    }
}

/// One monospace line inside the collapsible/capped Sabi compiler diagnostics box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageUpgradeDiagnosticLine {
    pub index: u64,
    pub text: Str,
}

/// Builds a concise, self-contained Desk agent prompt instructing the agent to migrate an out-of-date stage crate to
/// the current Bloomery Studio API, rebuild with Sabi, and re-deploy/queue for review.
#[must_use]
pub fn build_stage_port_prompt(stage_name: &str, kind: &str, branch: &str, crate_dir: &str, diagnostics: &str) -> Str {
    let mut prompt = String::new();
    let _ =
        write!(prompt, "Port and rebuild the out-of-date stage `{stage_name}` for the current Bloomery Studio API.");
    if !kind.trim().is_empty() {
        let _ = write!(prompt, "\n- Actor kind: `{}`", kind.trim());
    }
    if !branch.trim().is_empty() {
        let _ = write!(prompt, "\n- Source branch: `{}`", branch.trim());
    }
    if !crate_dir.trim().is_empty() {
        let _ = write!(prompt, "\n- Crate directory: `{}`", crate_dir.trim());
    }
    prompt.push_str(
        "\n\nInstructions:\n1. Inspect the stage crate source and migrate it to compile cleanly against the current Bloomery Studio API (implement `aethereal_bloomery_stage::Stage`, invoke `aethereal_bloomery_stage::stage!(MyStage);`, declare `#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]` which automatically wires the narrow `StageBus: StageGuest` dependency and `StageActor` handlers for `StageControl` and `Unpin`, and call `stage::begin(&stage, turn)?` / `stage::publish(self, turn)?` without hardcoding `ProjectId` or `STAGE_ID`).\n2. Rebuild with Sabi and verify the updated stage compiles cleanly.\n3. Compile with `build` and send the verified patch for review via your session-local `send_patch` tool.",
    );
    let trimmed_diag = diagnostics.trim();
    if !trimmed_diag.is_empty() {
        let _ = write!(prompt, "\n\nSabi compiler diagnostics from the automatic rebuild:\n```\n{trimmed_diag}\n```");
    }
    Str::from_owned(prompt)
}

fn split_diagnostic_lines(raw: &str) -> Vec<Str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    trimmed.lines().map(Str::copy_str).collect()
}

#[aethereal_ui::events]
impl Desk {
    /// Applies one incoming [`StageUpgradeNotice`] without stealing focus from Void/Desk or raising a red fault banner.
    /// One about an archived or deleted project is dropped.
    pub fn apply_stage_upgrade_notice(&mut self, notice: StageUpgradeNotice) {
        let is_put_away = notice.state.stage().is_some_and(|project| {
            let stage = StageId::Project(project);
            self.is_stage_archived(stage) || self.is_stage_deleted(stage)
        });
        if is_put_away {
            return;
        }
        self.drawer_cache.stage_upgrades.apply_notice(notice);
    }

    /// Tracked stage-upgrade entries (for tests and view helpers).
    #[must_use]
    pub fn stage_upgrade_entries(&self) -> &[StageUpgradeEntry] {
        self.drawer_cache.stage_upgrades.entries()
    }

    /// Whether any stage is currently rebuilding in the background or awaiting an agent port.
    #[must_use]
    pub fn has_stage_upgrades(&self) -> bool {
        !self.drawer_cache.stage_upgrades.entries().is_empty()
    }

    /// Whether `stage_name` is currently rebuilding in the background.
    #[must_use]
    pub fn is_stage_rebuilding(&self, stage: ProjectId) -> bool {
        self.drawer_cache.stage_upgrades.is_rebuilding(stage)
    }

    /// Whether `stage` failed automatic upgrade rebuild and awaits user action.
    #[must_use]
    pub fn is_stage_upgrade_failed(&self, stage: ProjectId) -> bool {
        self.drawer_cache.stage_upgrades.is_failed(stage)
    }

    /// Whether `stage` is currently being ported by a project-scoped agent after a failed upgrade.
    #[must_use]
    pub fn is_stage_porting(&self, stage: ProjectId) -> bool {
        self.drawer_cache.stage_upgrades.is_porting(stage)
    }

    /// Projects currently being ported by an agent while not yet mounted live.
    #[must_use]
    pub fn porting_stage_ids(&self) -> &[ProjectId] {
        self.drawer_cache.stage_upgrades.porting_stages()
    }

    /// Number of stages currently rebuilding in the background.
    #[must_use]
    pub fn rebuilding_stages_count(&self) -> usize {
        self.drawer_cache.stage_upgrades.rebuilding_count()
    }

    /// Whether one or more stages are currently rebuilding in the background.
    #[must_use]
    pub fn has_rebuilding_stages(&self) -> bool {
        self.rebuilding_stages_count() > 0
    }

    /// Whether the titlebar says how the last upgrade stands: what still rebuilds, or what it left as the user's.
    #[must_use]
    pub fn shows_upgrade_status(&self) -> bool {
        let is_keeping = !self.drawer_cache.stage_upgrades.kept().is_empty();

        self.has_rebuilding_stages() || is_keeping
    }

    /// Quiet non-interactive status label rendered in the titlebar while stages rebuild in the background, and once
    /// none does, while the user's own guests stand where this Bloomery ships other versions.
    #[must_use]
    pub fn upgrade_status_label(&self) -> Str {
        match self.rebuilding_stages_count() {
            0 => match self.drawer_cache.stage_upgrades.kept() {
                [] => Str::empty(),
                [only] => text!("Update available: {only}"),
                kept => text!("{} updates available", kept.len()),
            },
            1 => Str::from_static("Rebuilding 1 stage…"),
            count => text!("Rebuilding {count} stages…"),
        }
    }

    /// Muted status dot colour paired with [`Desk::upgrade_status_label`].
    #[must_use]
    pub fn rebuilding_stage_dot_colour(&self) -> Colour {
        Colour { alpha: 0.65, ..styles::chrome(self.theme).ink_muted }
    }

    /// Whether the calm inline stage-upgrade failure card is visible in Desk's Chat pane.
    #[must_use]
    pub fn show_stage_upgrade_card(&self) -> bool {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed() else {
            return false;
        };
        let on_void = self.is_on_void();
        let on_failed_project = self.active_stage_id() == StageId::Project(entry.stage);

        on_void || on_failed_project
    }

    /// Header title for the open failed stage-upgrade card (`<stage-name> · Out of date`).
    #[must_use]
    pub fn stage_upgrade_card_title(&self) -> Str {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed() else {
            return Str::empty();
        };
        text!("{} · Out of date", entry.stage.codename())
    }

    /// Concise guidance prompt shown inside the failed stage-upgrade card.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn stage_upgrade_card_prompt(&self) -> &'static str {
        STAGE_UPGRADE_FAILED_PROMPT
    }

    /// Compact provenance metadata line (`kind`, `branch`, `crate`) for the selected failed stage.
    #[must_use]
    pub fn stage_upgrade_card_meta(&self) -> Str {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed() else {
            return Str::empty();
        };
        let mut parts: Vec<Str> = Vec::new();
        if !entry.kind.is_empty() {
            parts.push(text!("kind: {}", entry.kind));
        }
        parts.push(text!("branch: {}", entry.branch));
        if !entry.crate_dir.is_empty() {
            parts.push(text!("crate: {}", entry.crate_dir));
        }
        if parts.is_empty() {
            return Str::empty();
        }
        let joined = parts.iter().map(Str::as_str).collect::<Vec<_>>().join(" · ");
        Str::from_owned(joined)
    }

    /// Whether provenance metadata is non-empty for the open upgrade card.
    #[must_use]
    pub fn stage_upgrade_has_meta(&self) -> bool {
        !self.stage_upgrade_card_meta().is_empty()
    }

    /// Whether the selected failed stage has Sabi compiler diagnostics to display.
    #[must_use]
    pub fn stage_upgrade_has_diagnostics(&self) -> bool {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed() else {
            return false;
        };
        match &entry.status {
            StageUpgradeEntryStatus::Failed { diagnostic_lines, .. } => !diagnostic_lines.is_empty(),
            StageUpgradeEntryStatus::Rebuilding => false,
        }
    }

    /// Whether the collapsible Sabi diagnostics box is currently expanded.
    #[must_use]
    pub fn stage_upgrade_diagnostics_open(&self) -> bool {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed() else {
            return false;
        };
        match &entry.status {
            StageUpgradeEntryStatus::Failed { diagnostic_lines, diagnostics_open, .. } => {
                *diagnostics_open && !diagnostic_lines.is_empty()
            }
            StageUpgradeEntryStatus::Rebuilding => false,
        }
    }

    /// Toggle button label for the collapsible compiler diagnostics box.
    #[must_use]
    pub fn stage_upgrade_diagnostics_toggle_label(&self) -> Str {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed() else {
            return Str::empty();
        };
        match &entry.status {
            StageUpgradeEntryStatus::Failed { diagnostic_lines, diagnostics_open, .. } => {
                if *diagnostics_open {
                    Str::from_static("Hide diagnostics")
                } else {
                    text!("Show diagnostics ({} lines)", diagnostic_lines.len())
                }
            }
            StageUpgradeEntryStatus::Rebuilding => Str::empty(),
        }
    }

    /// Diagnostic lines for the capped scrollable diagnostics box.
    #[must_use]
    pub fn stage_upgrade_diagnostic_lines(&self) -> Vec<StageUpgradeDiagnosticLine> {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed() else {
            return Vec::new();
        };
        match &entry.status {
            StageUpgradeEntryStatus::Failed { diagnostic_lines, .. } => diagnostic_lines
                .iter()
                .enumerate()
                .map(|(idx, line)| StageUpgradeDiagnosticLine { index: idx as u64, text: line.clone() })
                .collect(),
            StageUpgradeEntryStatus::Rebuilding => Vec::new(),
        }
    }

    /// Opens the failed-upgrade project directly as Desk's active stage, selects its upgrade card, and reveals Chat.
    pub fn select_failed_stage_upgrade_by_name(
        &mut self,
        stage: ProjectId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !self.drawer_cache.stage_upgrades.select_failed(stage) {
            return Ok(());
        }
        self.select_stage(StageId::Project(stage), turn)?;
        self.drawer_tab = DrawerTab::Chat;
        self.chat_open = true;
        if !self.right_panel_open() {
            self.restore();
            self.sync_stage_rect(turn)?;
        }
        Ok(())
    }

    /// Toggles the collapsible compiler diagnostics box on the open failed stage-upgrade card.
    pub fn toggle_stage_upgrade_diagnostics(&mut self) {
        let Some(entry) = self.drawer_cache.stage_upgrades.selected_failed_mut() else {
            return;
        };
        if let StageUpgradeEntryStatus::Failed { diagnostics_open, .. } = &mut entry.status {
            *diagnostics_open = !*diagnostics_open;
        }
    }

    /// Dismisses the currently open failed stage-upgrade notice cleanly, returning to Void if viewing that unmounted stage.
    pub fn dismiss_failed_stage_upgrade(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let selected = self.drawer_cache.stage_upgrades.selected_failed().map(|entry| entry.stage);
        let Some(stage) = selected else {
            return Ok(());
        };
        let _ = self.drawer_cache.stage_upgrades.remove(stage);
        self.drawer_cache.stage_upgrades.clear_porting(stage);
        self.send_stage_command(&StageBusCommand::DismissStageUpgrade(stage), turn)?;
        let viewing_dismissed = self.active_stage_id() == StageId::Project(stage);
        let is_live = self.stage_hub.stages.iter().any(|item| item.id == StageId::Project(stage));
        if viewing_dismissed && !is_live {
            self.select_stage(StageId::Void, turn)?;
        }
        Ok(())
    }

    /// Opens the failed-upgrade project directly and dispatches a pre-seeded migration prompt into a chat scoped to
    /// that project (never Void's `Main` chat).
    pub fn port_failed_stage_with_agent(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let selected = self.drawer_cache.stage_upgrades.selected_failed().map(|entry| entry.stage);
        let Some(stage) = selected else {
            return Ok(());
        };
        let Some(entry) = self.drawer_cache.stage_upgrades.remove(stage) else {
            return Ok(());
        };
        self.drawer_cache.stage_upgrades.mark_porting(stage);
        let diagnostics = match entry.status {
            StageUpgradeEntryStatus::Failed { diagnostics, .. } => diagnostics,
            StageUpgradeEntryStatus::Rebuilding => Str::empty(),
        };
        let prompt = build_stage_port_prompt(
            entry.stage.pin_label().as_str(),
            entry.kind.as_str(),
            entry.branch.to_ref_name().as_str(),
            entry.crate_dir.as_str(),
            diagnostics.as_str(),
        );
        self.send_stage_command(&StageBusCommand::DismissStageUpgrade(stage), turn)?;
        self.select_stage(StageId::Project(stage), turn)?;
        self.ensure_project_scoped_chat_for(stage, turn)?;
        self.drawer_tab = DrawerTab::Chat;
        self.chat_open = true;
        if !self.right_panel_open() {
            self.restore();
            self.sync_stage_rect(turn)?;
        }

        let id = self.next_queued_message_id;
        self.next_queued_message_id = self.next_queued_message_id.saturating_add(1);
        let queued = QueuedMessage {
            id,
            text: prompt,
            attachments: Str::empty(),
            strokes: Vec::new(),
            pins: Vec::new(),
            media: Vec::new(),
            pin_sources: Vec::new(),
            pin_viewers: Vec::new(),
        };
        if self.is_active_chat_running() {
            self.queued_messages.push(queued);
            return Ok(());
        }
        self.send(queued, Markup::Taken, turn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuilding_count_tracks_only_rebuilding_entries_across_transitions() {
        // Catches titlebar rebuilding counts counting failed upgrades or failing to drop back to zero on Ready.
        let mut workbench = StageUpgradeWorkbench::default();
        assert_eq!(workbench.rebuilding_count(), 0);

        workbench.apply_notice(StageUpgradeNotice {
            state: StageUpgradeState::Rebuilding {
                stage: ProjectId::new(10),
                kind: Str::from_static("bloomery.arcade"),
                branch: HeadRef::EngineMain,
                crate_dir: Str::from_static("crates/arcade"),
            },
        });
        assert_eq!(workbench.rebuilding_count(), 1);

        workbench.apply_notice(StageUpgradeNotice {
            state: StageUpgradeState::Rebuilding {
                stage: ProjectId::new(11),
                kind: Str::from_static("bloomery.runner"),
                branch: HeadRef::EngineMain,
                crate_dir: Str::from_static("crates/runner"),
            },
        });
        assert_eq!(workbench.rebuilding_count(), 2);

        workbench.apply_notice(StageUpgradeNotice {
            state: StageUpgradeState::Failed {
                stage: ProjectId::new(10),
                kind: Str::from_static("bloomery.arcade"),
                branch: HeadRef::EngineMain,
                crate_dir: Str::from_static("crates/arcade"),
                diagnostics: Str::from_static("error[E0433]: unresolved import"),
            },
        });
        assert_eq!(workbench.rebuilding_count(), 1);
        assert_eq!(workbench.selected_failed().map(|entry| entry.stage), Some(ProjectId::new(10)));

        workbench.apply_notice(StageUpgradeNotice { state: StageUpgradeState::Ready { stage: ProjectId::new(11) } });
        assert_eq!(workbench.rebuilding_count(), 0);
        assert_eq!(workbench.selected_failed().map(|entry| entry.stage), Some(ProjectId::new(10)));
    }
}
