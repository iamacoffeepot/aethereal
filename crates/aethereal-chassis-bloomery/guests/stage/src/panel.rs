//! Shared `child { ... }` UI panel contracts connecting `Desk` with standalone hot-reloadable panel guests
//! (`aethereal-bloomery-colony` and `aethereal-bloomery-history`) without guest-on-guest `cdylib` dependencies
//! (ADR-0054, ADR-0056, ADR-0059).

use aethereal_actor::{ProtocolRef, protocol};
use aethereal_bloomery_agent::{AgentId, ColonyBinding, ColonySelectedAgent, GrantColony};
use aethereal_data::{Bound, Plain, Str};
use aethereal_ui::{PinConfig, Resize, Unfocus};

/// Declared actor kind name exported by `aethereal-bloomery-colony` (`ColonyPanel`).
pub const COLONY_PANEL_KIND: &str = "bloomery.colony.panel";

/// Declared actor kind name exported by `aethereal-bloomery-history` (`HistoryPanel`).
pub const HISTORY_PANEL_KIND: &str = "bloomery.history.panel";

/// Theme selection synced from `Desk` to embedded child UI panels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.panel.theme")]
pub enum PanelTheme {
    #[default]
    Sumi,
    Obsidian,
    Kuro,
    Washi,
}

/// Startup configuration passed by `Desk` when spawning `ColonyPanel` via `turn.spawn_named`.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "bloomery.colony.panel_config")]
pub struct ColonyPanelConfig {
    pub pin: PinConfig,
    pub theme: PanelTheme,
    pub selected_agent: ColonySelectedAgent,
    pub colony: ColonyBinding,
    pub host: ProtocolRef<ColonyPanelHost>,
}

/// Lightweight focus, appearance, and lifecycle commands sent from `Desk` to `ColonyPanel`.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.colony.panel_command")]
pub enum ColonyPanelCommand {
    /// Focuses a specific colony agent inside the inspector panel.
    SelectAgent { selected: ColonySelectedAgent },
    /// Applies a theme switch from `Desk`.
    SetTheme { theme: PanelTheme },
    /// Applies a UI scale update from `Desk`.
    SetUiScale { scale: f32 },
    /// Closes the child panel cleanly when `Desk` hides or dismisses the stage tab.
    Close,
}

/// Named protocol proven when `Desk` spawns `ColonyPanel` via `turn.spawn_named::<ColonyPanelProtocol>`.
#[protocol(Resize, Unfocus, ColonyPanelCommand, GrantColony)]
pub struct ColonyPanelProtocol;

/// Outbound callback notifications sent directly from `ColonyPanel` back to `Desk`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.panel_event")]
pub enum ColonyPanelEvent {
    /// Opens the inspected agent inside `Desk`'s docked chat rail.
    OpenAgentInDock { agent_id: AgentId },
    /// Opens the agent's source file inside `Desk`'s file viewer.
    OpenAgentCode { agent_id: AgentId, path: Str },
    /// Reports that the user selected a different agent inside the Colony panel.
    SelectedAgentChanged { selected: ColonySelectedAgent },
    /// Requests that `Desk` close the Colony stage tab.
    CloseRequested,
}

/// Parent host protocol passed to `ColonyPanel` so it mails selection callbacks directly back to `Desk`.
#[protocol(ColonyPanelEvent)]
pub struct ColonyPanelHost;

/// Startup configuration passed by `Desk` when spawning `HistoryPanel` via `turn.spawn_named`.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "bloomery.history.panel_config")]
pub struct HistoryPanelConfig {
    pub pin: PinConfig,
    pub theme: PanelTheme,
    pub initial_branch: Str,
    pub host: ProtocolRef<HistoryPanelHost>,
}

/// Lightweight focus, appearance, and lifecycle commands sent from `Desk` to `HistoryPanel`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.history.panel_command")]
pub enum HistoryPanelCommand {
    /// Applies a theme switch from `Desk`.
    SetTheme { theme: PanelTheme },
    /// Applies a UI scale update from `Desk`.
    SetUiScale { scale: f32 },
    /// Focuses a specific source branch head (for example `engine/main` or `branch/...`).
    FocusBranch { branch: Str },
    /// Closes the child panel cleanly when `Desk` dismisses the History lens.
    Close,
}

/// Named protocol proven when `Desk` spawns `HistoryPanel` via `turn.spawn_named::<HistoryPanelProtocol>`.
#[protocol(Resize, Unfocus, HistoryPanelCommand)]
pub struct HistoryPanelProtocol;

/// Outbound callback notifications sent directly from `HistoryPanel` back to `Desk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.history.panel_event")]
pub enum HistoryPanelEvent {
    /// Restores and opens an agent from History inside `Desk`'s docked chat rail.
    OpenAgentInDock { agent_id: AgentId },
    /// Archives an agent from the History browser.
    ArchiveAgent { agent_id: AgentId },
    /// Soft-deletes an agent from the History browser while preserving its immutable journal.
    DeleteAgent { agent_id: AgentId },
    /// Requests that `Desk` close the History lens.
    CloseRequested,
}

/// Parent host protocol passed to `HistoryPanel` so it mails selection callbacks directly back to `Desk`.
#[protocol(HistoryPanelEvent)]
pub struct HistoryPanelHost;
