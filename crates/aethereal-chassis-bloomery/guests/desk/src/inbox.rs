//! Unified `Human` actor `Inbox` view-model, typed inbox entries (`Patch`, `Needs You`, `CompileError`,
//! `CircuitBreaker`), `<- Back to Inbox` return bar, and full-width `Inbox` Center Stage (Bloomery ADR-0006 §2.4).

use crate::Desk;
use crate::desk_state::ActiveAgent;
use crate::items::{DrawerTab, StageLens};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_stage::{
    AgentId, HumanInbox, InboxEntryId, InboxEntryKind as ColonyInboxEntryKind, PaneId, PatchId, QueuedPatch,
    StageBusCommand, StageColonyAction, StageId, StageInputKind, StageViewerAction, is_human_actor_path,
};
use aethereal_data::Kind;
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;

/// Kind of one typed message delivered to `HumanActor`'s `Inbox` (Bloomery ADR-0006 §2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxEntryKind {
    /// Escalation or decision request from an agent (`Needs You`).
    Message,
    /// Failed self-edit build diagnostic referencing an agent's `codeBranch` source file.
    CompileError { file_path: Str, diagnostic: Str },
    /// Autonomous agent-to-agent turn safety cap reached.
    CircuitBreaker { turns_used: u32, turn_cap: u32 },
}

/// One non-patch typed entry stored in Desk's `HumanInbox` projection (live `stage_hub.patches` are bridged
/// dynamically alongside these entries until Wave 3 cuts over to `AgentBus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxEntry {
    pub id: u64,
    pub sender_id: Option<AgentId>,
    pub sender_name: Str,
    pub project: StageId,
    pub title: Str,
    pub summary: Str,
    pub kind: InboxEntryKind,
    pub unread: bool,
    pub resolved: bool,
}

/// Single quiet `<- Back to Inbox` return strip state at the top of Chat (Bloomery ADR-0006 §2.4).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum InboxReturnBar {
    #[default]
    Hidden,
    Active {
        from_label: Str,
    },
}

impl InboxReturnBar {
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Active { .. })
    }

    pub fn clear(&mut self) {
        *self = Self::Hidden;
    }
}

/// Declarative view projection for one non-patch typed alert card in `Inbox` (both panel tab and Center Stage).
#[derive(Debug, Clone)]
pub struct InboxAlertItem {
    pub id: u64,
    pub sender_label: Str,
    pub kind_label: Str,
    pub title: Str,
    pub summary: Str,
    pub action_label: Str,
    pub unread: bool,
    pub dot_colour: Colour,
}

/// Ephemeral `HumanInbox` UI state owned inside `Desk::drawer_cache`.
#[derive(Debug)]
pub struct InboxWorkbenchState {
    pub entries: Vec<InboxEntry>,
    pub next_id: u64,
    pub return_bar: InboxReturnBar,
    pub stage_tab_open: bool,
}

impl Default for InboxWorkbenchState {
    fn default() -> Self {
        Self { entries: Vec::new(), next_id: 1, return_bar: InboxReturnBar::Hidden, stage_tab_open: false }
    }
}

impl Desk {
    /// Appends a typed `Message` (`Needs You`) escalation into `Human`'s `Inbox` and returns its entry id.
    pub fn push_inbox_message(
        &mut self,
        sender_id: Option<AgentId>,
        sender_name: Str,
        project: StageId,
        title: Str,
        summary: Str,
    ) -> u64 {
        self.push_inbox_entry(sender_id, sender_name, project, title, summary, InboxEntryKind::Message)
    }

    /// Appends a typed `CompileError` diagnostic entry into `Human`'s `Inbox` and returns its entry id.
    pub fn push_inbox_compile_error(
        &mut self,
        sender_id: Option<AgentId>,
        sender_name: Str,
        project: StageId,
        file_path: Str,
        diagnostic: Str,
    ) -> u64 {
        let title = text!("Compile error in {}", file_path.as_str());
        let summary = diagnostic.clone();
        self.push_inbox_entry(
            sender_id,
            sender_name,
            project,
            title,
            summary,
            InboxEntryKind::CompileError { file_path, diagnostic },
        )
    }

    /// Appends a typed `CircuitBreaker` guardrail alert into `Human`'s `Inbox` and returns its entry id.
    pub fn push_inbox_circuit_breaker(
        &mut self,
        sender_id: Option<AgentId>,
        sender_name: Str,
        project: StageId,
        turns_used: u32,
        turn_cap: u32,
    ) -> u64 {
        let title = text!("Turn cap reached ({turns_used}/{turn_cap})");
        let summary = Str::from_static("Autonomous agent turns paused by colony guardrail.");
        self.push_inbox_entry(
            sender_id,
            sender_name,
            project,
            title,
            summary,
            InboxEntryKind::CircuitBreaker { turns_used, turn_cap },
        )
    }

    fn push_inbox_entry(
        &mut self,
        sender_id: Option<AgentId>,
        sender_name: Str,
        project: StageId,
        title: Str,
        summary: Str,
        kind: InboxEntryKind,
    ) -> u64 {
        let id = self.drawer_cache.inbox.next_id.max(1);
        self.drawer_cache.inbox.next_id = id.saturating_add(1);
        self.drawer_cache.inbox.entries.push(InboxEntry {
            id,
            sender_id,
            sender_name,
            project,
            title,
            summary,
            kind,
            unread: true,
            resolved: false,
        });
        id
    }

    /// Total unread count across the unified `HumanInbox` (live pending patches + colony patches + unread alerts),
    /// matching both the side-panel `Inbox` tab and Center `InboxStage`.
    #[must_use]
    pub fn inbox_unread_count(&self) -> usize {
        let alerts = self.drawer_cache.inbox.entries.iter().filter(|e| !e.resolved && e.unread).count();
        self.unified_patch_count() + alerts
    }

    /// Count of deduplicated pending patches across `stage_hub.patches` and `stage_hub.colony.patches`.
    #[must_use]
    pub fn unified_patch_count(&self) -> usize {
        let mut count = self.stage_hub.patches.len();
        for colony_patch in &self.stage_hub.colony.patches {
            let pid = colony_patch.patch.patch_id.raw();
            if !self.stage_hub.patches.iter().any(|p| p.id == pid) {
                count = count.saturating_add(1);
            }
        }
        count
    }

    #[must_use]
    pub fn has_inbox_alerts(&self) -> bool {
        !self.inbox_alert_items().is_empty()
    }

    #[must_use]
    pub fn has_any_inbox_items(&self) -> bool {
        self.has_filtered_patches() || self.has_inbox_alerts()
    }

    /// Projects active non-patch typed inbox alerts respecting the current scope filter (`All` vs active project).
    #[must_use]
    pub fn inbox_alert_items(&self) -> Vec<InboxAlertItem> {
        let active_stage = self.active_stage_id();
        let filter_current = self.is_queue_filter_current();
        let palette = styles::chrome(self.theme);
        self.drawer_cache
            .inbox
            .entries
            .iter()
            .filter(|entry| !entry.resolved && (!filter_current || entry.project == active_stage))
            .map(|entry| {
                let (kind_label, action_label, dot_colour) = match &entry.kind {
                    InboxEntryKind::Message => {
                        (Str::from_static("Needs You"), Str::from_static("Open Chat"), palette.status_needs_you)
                    }
                    InboxEntryKind::CompileError { .. } => {
                        (Str::from_static("Compile Error"), Str::from_static("Open Code"), palette.dot_danger)
                    }
                    InboxEntryKind::CircuitBreaker { .. } => {
                        (Str::from_static("Guardrail"), Str::from_static("Open Chat"), palette.dot_working)
                    }
                };
                InboxAlertItem {
                    id: entry.id,
                    sender_label: entry.sender_name.clone(),
                    kind_label,
                    title: entry.title.clone(),
                    summary: entry.summary.clone(),
                    action_label,
                    unread: entry.unread,
                    dot_colour,
                }
            })
            .collect()
    }

    /// Whether the single quiet `<- Back to Inbox` strip is visible at the top of `ChatPane`.
    #[must_use]
    pub fn show_back_to_inbox_bar(&self) -> bool {
        self.drawer_cache.inbox.return_bar.is_active()
    }

    /// Whether the closable Center `Inbox` Stage tab is currently open in `LensStrip`.
    #[must_use]
    pub fn has_open_inbox_stage(&self) -> bool {
        self.drawer_cache.inbox.stage_tab_open
    }

    #[must_use]
    pub fn is_inbox_lens_active(&self) -> bool {
        self.active_lens == StageLens::Inbox && self.has_open_inbox_stage()
    }

    #[must_use]
    pub fn show_inbox_stage_surface(&self) -> bool {
        self.is_inbox_lens_active()
    }
}

impl Desk {
    /// Synchronizes live `HumanInbox` entries pushed from host `AgentBridge` into Desk's inbox projection.
    pub fn sync_colony_inbox_entries(&mut self) {
        const COLONY_ENTRY_OFFSET: u64 = 1_000_000;
        let colony_entries = self.stage_hub.colony.inbox.entries.clone();
        self.drawer_cache.inbox.entries.retain(|entry| entry.id < COLONY_ENTRY_OFFSET);
        for entry in colony_entries {
            if entry.kind == ColonyInboxEntryKind::Patch {
                continue;
            }
            let (sender_id, sender_name) = if is_human_actor_path(&entry.sender) {
                (None, Str::from_static("Human"))
            } else if let Some(agent) = self.stage_hub.colony.agents.iter().find(|a| a.path == entry.sender) {
                (Some(agent.agent_id), self.agent_title_by_id(agent.agent_id))
            } else {
                (None, text!("{}", entry.sender))
            };
            let project = sender_id
                .and_then(|id| self.stage_hub.colony.agents.iter().find(|a| a.agent_id == id).map(|a| a.project))
                .unwrap_or_else(|| self.active_stage_id());
            let kind = match entry.kind {
                ColonyInboxEntryKind::CompileError => InboxEntryKind::CompileError {
                    file_path: entry
                        .attachments
                        .first()
                        .map_or_else(|| Str::from_static("agent.rs"), |l| l.label.clone()),
                    diagnostic: entry.body.clone(),
                },
                ColonyInboxEntryKind::CircuitBreaker => InboxEntryKind::CircuitBreaker {
                    turns_used: self.stage_hub.colony.circuit_breaker_hops,
                    turn_cap: self.stage_hub.colony.max_autonomous_hops,
                },
                ColonyInboxEntryKind::Message | ColonyInboxEntryKind::Patch | ColonyInboxEntryKind::Artifact(_) => {
                    InboxEntryKind::Message
                }
            };
            self.drawer_cache.inbox.entries.push(InboxEntry {
                id: COLONY_ENTRY_OFFSET.saturating_add(entry.id.raw()),
                sender_id,
                sender_name,
                project,
                title: entry.title,
                summary: entry.body,
                kind,
                unread: !entry.read,
                resolved: entry.resolved,
            });
        }
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Opens an `Inbox` alert: jumps into the sender agent's `Chat` (and Code Stage for compile errors) and surfaces
    /// the single quiet `<- Back to Inbox` return bar at the top of Chat.
    pub fn open_inbox_alert(&mut self, turn: &mut Turn<'_, Self>, entry_id: u64) -> Result<(), Fault> {
        let Some(entry) = self.drawer_cache.inbox.entries.iter_mut().find(|e| e.id == entry_id) else {
            return Ok(());
        };
        entry.unread = false;
        let sender_id = entry.sender_id;
        let project = entry.project;
        let title = entry.title.clone();
        let is_compile_error = matches!(entry.kind, InboxEntryKind::CompileError { .. });
        if entry_id >= 1_000_000 {
            let live_id = InboxEntryId::new(entry_id - 1_000_000);
            self.send_stage_command(
                &StageBusCommand::Colony(StageColonyAction::MarkInboxRead { entry_id: live_id }),
                turn,
            )?;
        }

        if self.active_stage_id() != project {
            self.select_stage(project, turn)?;
        }
        if let Some(agent_id) = sender_id {
            self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
            if is_compile_error {
                self.open_agent_code_stage(turn, u64::from(agent_id.raw()))?;
            }
        }
        self.drawer_tab = DrawerTab::Chat;
        self.queue_open = false;
        if !self.right_panel_open() {
            self.enter_direct_mode(turn)?;
        }
        self.drawer_cache.inbox.return_bar = InboxReturnBar::Active { from_label: title };
        Ok(())
    }

    /// Dismisses a non-patch alert from `Inbox` and notifies `AgentBridge` when backed by `HumanInbox`.
    pub fn dismiss_inbox_alert(&mut self, turn: &mut Turn<'_, Self>, entry_id: u64) -> Result<(), Fault> {
        if let Some(entry) = self.drawer_cache.inbox.entries.iter_mut().find(|e| e.id == entry_id) {
            entry.resolved = true;
            entry.unread = false;
        }
        if entry_id >= 1_000_000 {
            let live_id = InboxEntryId::new(entry_id - 1_000_000);
            self.send_stage_command(
                &StageBusCommand::Colony(StageColonyAction::ResolveInboxEntry { entry_id: live_id }),
                turn,
            )?;
        }
        Ok(())
    }

    /// Opens a typed `Patch` in the deployed `PatchStage` (`Input = Patch`, Bloomery ADR-0006 §2.3).
    pub fn open_patch_stage(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.close_popovers();
        let project = self.active_stage_id();
        self.send_stage_command(
            &StageBusCommand::Viewer(StageViewerAction::OpenPatchStage {
                pane: PaneId::PRIMARY,
                project,
                patch_id: id,
            }),
            turn,
        )?;
        self.sync_stage_rect(turn)
    }

    /// Dismisses a patch from the queue and resolves any matching `HumanInbox` entry.
    pub fn discard_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.send_stage_command(&StageBusCommand::DiscardPatch(id), turn)?;
        self.send_stage_command(
            &StageBusCommand::Colony(StageColonyAction::ResolvePatch { patch_id: PatchId::new(id) }),
            turn,
        )?;
        self.sync_stage_rect(turn)
    }

    /// Opens the real `Human` mailbox actor source file (`human_source_path`) from the repository tree (loading
    /// `BranchView` automatically if the Files tab has not been opened yet — never substituting a fake stub).
    pub fn open_human_code(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let path = if self.stage_hub.colony.human_source_path.is_empty() {
            Str::from_static("human.rs")
        } else {
            self.stage_hub.colony.human_source_path.clone()
        };
        if self.active_file_branch_root().is_some() {
            self.open_file_path_at_line(path, None, turn)?;
        } else {
            let branch = if self.file_branch.is_empty() {
                Str::from_static("engine/main")
            } else {
                self.file_branch.clone()
            };
            self.file_status = text!("Loading {}…", path.as_str());
            self.open_file_tab_with_lines(
                branch,
                path.clone(),
                Vec::new(),
                None,
                crate::desk_state::OpenFileDiffMode::File,
                turn,
            )?;
            self.drawer_cache.pending_open_file = Some((path, None));
            self.request_file_browser_root(turn)?;
        }
        self.sync_stage_rect(turn)
    }

    /// Returns from an agent's `Chat` back to the Right Panel `Inbox` tab (single quiet return bar action).
    pub fn return_to_inbox(&mut self) {
        self.drawer_cache.inbox.return_bar.clear();
        self.drawer_tab = DrawerTab::Queue;
        self.queue_open = true;
    }

    /// Opens `HumanInbox` in the deployed `InboxStage` (`Input = HumanInbox`, Bloomery ADR-0006 §2.4), falling back
    /// to Desk's lightweight overlay when `ViewerBridge` has not deployed `InboxStage` (such as isolated Desk tests).
    pub fn open_inbox_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let has_deployed_inbox = self
            .stage_hub
            .viewer
            .stages
            .iter()
            .any(|stage| stage.input == StageInputKind::BlobKind(<HumanInbox as Kind>::NAME));
        if has_deployed_inbox {
            self.close_popovers();
            let project = self.active_stage_id();
            self.send_stage_command(
                &StageBusCommand::Viewer(StageViewerAction::OpenInboxStage { pane: PaneId::PRIMARY, project }),
                turn,
            )?;
            return self.sync_stage_rect(turn);
        }
        self.drawer_cache.inbox.stage_tab_open = true;
        self.set_active_lens(StageLens::Inbox, turn)?;
        self.sync_stage_rect(turn)
    }

    pub fn select_inbox_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.has_open_inbox_stage() {
            return Ok(());
        }
        self.set_active_lens(StageLens::Inbox, turn)?;
        self.sync_stage_rect(turn)
    }

    pub fn close_inbox_stage_tab(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_cache.inbox.stage_tab_open = false;
        if self.active_lens == StageLens::Inbox {
            let next = self.fallback_lens_after_close();
            self.set_active_lens(next, turn)?;
        }
        self.sync_stage_rect(turn)
    }
}

/// Computes `(files, added, removed)` totals for one [`QueuedPatch`], preferring exact pre-truncation `diff_stats`.
#[must_use]
pub fn patch_diff_totals(patch: &QueuedPatch) -> (usize, usize, usize) {
    if patch.diff_stats.is_populated() {
        return (
            usize::try_from(patch.diff_stats.files).unwrap_or(usize::MAX),
            usize::try_from(patch.diff_stats.added).unwrap_or(usize::MAX),
            usize::try_from(patch.diff_stats.removed).unwrap_or(usize::MAX),
        );
    }
    let mut files = 0usize;
    let mut added = 0usize;
    let mut removed = 0usize;
    for line in &patch.diff_lines {
        let text = line.as_str();
        if text.starts_with("+++ ") {
            files = files.saturating_add(1);
        } else if text.starts_with('+') && !text.starts_with("+++") {
            added = added.saturating_add(1);
        } else if text.starts_with('-') && !text.starts_with("---") {
            removed = removed.saturating_add(1);
        }
    }
    (files, added, removed)
}

/// Compact inline Domain Review Card badge rendered on Inbox patch cards when attached.
#[must_use]
pub fn queue_patch_domain_badge(patch: &QueuedPatch) -> Str {
    let Some(first) = patch.review_cards.first() else {
        return Str::empty();
    };
    let badge = first.badge_text();
    if patch.review_cards.len() > 1 {
        text!("{} +{}", badge.as_str(), patch.review_cards.len() - 1)
    } else {
        badge
    }
}
