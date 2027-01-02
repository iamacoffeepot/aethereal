//! Native `aethereal-ui` `child { ... }` embedding and lifecycle coordination for standalone hot-reloadable
//! `ColonyPanel` (`guests/colony`) and `HistoryPanel` (`guests/history`) UI child actors (ADR-0054, ADR-0056,
//! ADR-0059).

use crate::Desk;
use crate::desk_state::{ActiveAgent, OpenAgentStage};
use crate::styles::WorkbenchTheme;
use aethereal_actor::{Fault, ProtocolRef, Spawn as _, Turn};
use aethereal_bloomery_agent::{ColonyControl, ColonySelectedAgent, GrantColony};
use aethereal_bloomery_stage::{
    COLONY_PANEL_KIND, ColonyPanelCommand, ColonyPanelConfig, ColonyPanelEvent, ColonyPanelProtocol,
    HISTORY_PANEL_KIND, HistoryPanelCommand, HistoryPanelConfig, HistoryPanelEvent, HistoryPanelProtocol, PanelTheme,
};
use aethereal_data::{Bound, KindName, Str};
use aethereal_render::draw_list::Callee;
use aethereal_render::frame::Frame;
use aethereal_ui::prelude::*;

/// Converts Desk's [`WorkbenchTheme`] into the wire [`PanelTheme`] synced to embedded child UI actors.
#[must_use]
pub const fn to_panel_theme(theme: WorkbenchTheme) -> PanelTheme {
    match theme {
        WorkbenchTheme::Sumi => PanelTheme::Sumi,
        WorkbenchTheme::Obsidian => PanelTheme::Obsidian,
        WorkbenchTheme::Kuro => PanelTheme::Kuro,
        WorkbenchTheme::Washi => PanelTheme::Washi,
    }
}

/// Frame binding captured from `Desk::begin` for spawning child UI panels (supports `Upgrades` default).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.panel_frame")]
pub enum PanelFrame {
    #[default]
    Unbound,
    Bound(Frame),
}

/// Lifecycle slot holding an embedded `ColonyPanel` child actor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.colony_panel_slot")]
pub enum ColonyPanelSlot {
    #[default]
    Idle,
    Active {
        called: Called,
        actor: ProtocolRef<ColonyPanelProtocol>,
    },
}

/// Lifecycle slot holding an embedded `HistoryPanel` child actor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.history_panel_slot")]
pub enum HistoryPanelSlot {
    #[default]
    Idle,
    Active {
        called: Called,
        actor: ProtocolRef<HistoryPanelProtocol>,
    },
}

/// Embedded standalone UI child panels owned by [`Desk`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.panel_slots")]
pub struct PanelSlots {
    pub frame: PanelFrame,
    pub mode: PinMode,
    pub next_key: u64,
    pub colony: ColonyPanelSlot,
    pub history: HistoryPanelSlot,
}

impl PanelSlots {
    /// Initializes empty child panel slots for `Desk`'s pinned frame and mode.
    #[must_use]
    pub const fn new(frame: Frame, mode: PinMode) -> Self {
        Self {
            frame: PanelFrame::Bound(frame),
            mode,
            next_key: 1,
            colony: ColonyPanelSlot::Idle,
            history: HistoryPanelSlot::Idle,
        }
    }
}

impl Desk {
    /// Initial viewport passed when spawning a stage-well `child { ... }` UI panel.
    fn stage_well_child_viewport(&self) -> Viewport {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let width = self.stage_well_width_pixels().max(1.0) as u32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let height = self.stage_well_overlay_height_pixels().max(1.0) as u32;
        let scale = f32::from(self.ui_scale_percent) / 100.0;
        Viewport::window(width, height, scale)
    }

    /// `Called` handle placed inside `Desk`'s `child { ... }` slot while the Colony panel is active and shown.
    #[must_use]
    pub fn colony_panel_slot_called(&self) -> Option<Called> {
        if !self.show_agent_stage_surface() {
            return None;
        }
        match &self.panel_slots.colony {
            ColonyPanelSlot::Idle => None,
            ColonyPanelSlot::Active { called, .. } => Some(called.clone()),
        }
    }

    /// `Called` handle placed inside `Desk`'s `child { ... }` slot while the History panel is active and shown.
    #[must_use]
    pub fn history_panel_slot_called(&self) -> Option<Called> {
        if !self.show_history_stage_surface() {
            return None;
        }
        match &self.panel_slots.history {
            HistoryPanelSlot::Idle => None,
            HistoryPanelSlot::Active { called, .. } => Some(called.clone()),
        }
    }

    /// Spawns `ColonyPanel` (`bloomery.colony.panel`) via `turn.spawn_named` if idle, or updates its focused agent.
    pub fn ensure_colony_panel(
        &mut self,
        selected: ColonySelectedAgent,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let ColonyPanelSlot::Active { actor, .. } = self.panel_slots.colony {
            turn.to(actor).send(&ColonyPanelCommand::SelectAgent { selected })?;
            return Ok(());
        }
        let PanelFrame::Bound(frame) = self.panel_slots.frame else {
            return Ok(());
        };
        let key = self.panel_slots.next_key;
        self.panel_slots.next_key = self.panel_slots.next_key.saturating_add(1);
        let kind = KindName::new(COLONY_PANEL_KIND);
        let config = ColonyPanelConfig {
            pin: PinConfig {
                frame,
                viewport: self.stage_well_child_viewport(),
                name: PinName::new("colony-panel"),
                mode: self.panel_slots.mode,
            },
            theme: to_panel_theme(self.theme),
            selected_agent: selected,
            colony: self.colony_binding,
            host: turn.me().protocol(),
        };
        if let Ok(actor) = turn.spawn_named::<ColonyPanelProtocol>(&kind, &key, &config) {
            let called = Called::named(Callee::named(&kind, &key), actor);
            self.panel_slots.colony = ColonyPanelSlot::Active { called, actor };
        }
        Ok(())
    }

    /// Closes the active `ColonyPanel` child actor when the Agent/Colony stage tab is closed.
    pub fn close_colony_panel(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ColonyPanelSlot::Active { actor, .. } = self.panel_slots.colony {
            turn.to(actor).send(&ColonyPanelCommand::Close)?;
            self.panel_slots.colony = ColonyPanelSlot::Idle;
        }
        Ok(())
    }

    /// Spawns `HistoryPanel` (`bloomery.history.panel`) via `turn.spawn_named` if idle, or focuses the current branch.
    pub fn ensure_history_panel(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let branch = if self.file_branch.is_empty() {
            Str::from_static("engine/main")
        } else {
            self.file_branch.clone()
        };
        if let HistoryPanelSlot::Active { actor, .. } = self.panel_slots.history {
            turn.to(actor).send(&HistoryPanelCommand::FocusBranch { branch })?;
            return Ok(());
        }
        let PanelFrame::Bound(frame) = self.panel_slots.frame else {
            return Ok(());
        };
        let key = self.panel_slots.next_key;
        self.panel_slots.next_key = self.panel_slots.next_key.saturating_add(1);
        let kind = KindName::new(HISTORY_PANEL_KIND);
        let config = HistoryPanelConfig {
            pin: PinConfig {
                frame,
                viewport: self.stage_well_child_viewport(),
                name: PinName::new("history-panel"),
                mode: self.panel_slots.mode,
            },
            theme: to_panel_theme(self.theme),
            initial_branch: branch,
            host: turn.me().protocol(),
        };
        if let Ok(actor) = turn.spawn_named::<HistoryPanelProtocol>(&kind, &key, &config) {
            let called = Called::named(Callee::named(&kind, &key), actor);
            self.panel_slots.history = HistoryPanelSlot::Active { called, actor };
        }
        Ok(())
    }

    /// Closes the active `HistoryPanel` child actor when the History stage lens is closed.
    pub fn close_history_panel(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let HistoryPanelSlot::Active { actor, .. } = self.panel_slots.history {
            turn.to(actor).send(&HistoryPanelCommand::Close)?;
            self.panel_slots.history = HistoryPanelSlot::Idle;
        }
        Ok(())
    }

    /// Forwards theme updates to any active child UI panel actors.
    pub fn sync_child_panel_theme(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let theme = to_panel_theme(self.theme);
        if let ColonyPanelSlot::Active { actor, .. } = self.panel_slots.colony {
            turn.to(actor).send(&ColonyPanelCommand::SetTheme { theme })?;
        }
        if let HistoryPanelSlot::Active { actor, .. } = self.panel_slots.history {
            turn.to(actor).send(&HistoryPanelCommand::SetTheme { theme })?;
        }
        Ok(())
    }

    /// Forwards UI scale updates to any active child UI panel actors.
    pub fn sync_child_panel_scale(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let scale = f32::from(self.ui_scale_percent) / 100.0;
        if let ColonyPanelSlot::Active { actor, .. } = self.panel_slots.colony {
            turn.to(actor).send(&ColonyPanelCommand::SetUiScale { scale })?;
        }
        if let HistoryPanelSlot::Active { actor, .. } = self.panel_slots.history {
            turn.to(actor).send(&HistoryPanelCommand::SetUiScale { scale })?;
        }
        Ok(())
    }

    /// Forwards a newly granted `ProtocolRef<ColonyControl>` capability directly to an active `ColonyPanel`.
    pub fn forward_colony_grant_to_panel(
        &self,
        colony: ProtocolRef<ColonyControl>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let ColonyPanelSlot::Active { actor, .. } = self.panel_slots.colony {
            turn.to(actor).send(&GrantColony { colony })?;
        }
        Ok(())
    }

    /// Handles outbound selection and action callbacks mailed directly from `ColonyPanel`.
    pub fn on_colony_panel_event(&mut self, event: ColonyPanelEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            ColonyPanelEvent::OpenAgentInDock { agent_id } => {
                self.close_agent_stage(turn)?;
                self.switch_active_agent(ActiveAgent::Agent(agent_id), turn)?;
            }
            ColonyPanelEvent::OpenAgentCode { agent_id, path } => {
                if let Some(code) = self.agent_code(agent_id) {
                    self.open_branch_file(code.branch, code.file, turn)?;
                } else if !path.is_empty() {
                    self.open_branch_file(self.file_branch.clone(), path, turn)?;
                }
            }
            ColonyPanelEvent::SelectedAgentChanged { selected } => {
                self.open_agent_stage = match selected {
                    ColonySelectedAgent::None => OpenAgentStage::None,
                    ColonySelectedAgent::Selected(agent_id) => OpenAgentStage::Agent(agent_id),
                };
            }
            ColonyPanelEvent::CloseRequested => {
                self.close_agent_stage(turn)?;
            }
        }
        Ok(())
    }

    /// Handles outbound agent-history actions mailed directly from `HistoryPanel`.
    pub fn on_history_panel_event(&mut self, event: HistoryPanelEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            HistoryPanelEvent::OpenAgentInDock { agent_id } => {
                self.restore_and_open_agent(agent_id, turn)?;
            }
            HistoryPanelEvent::ArchiveAgent { agent_id } => {
                self.archive_agent_by_id(u64::from(agent_id.raw()), turn)?;
            }
            HistoryPanelEvent::DeleteAgent { agent_id } => {
                self.delete_agent_by_id(u64::from(agent_id.raw()), turn)?;
            }
            HistoryPanelEvent::CloseRequested => {
                self.close_history_stage(turn)?;
            }
        }
        Ok(())
    }
}
