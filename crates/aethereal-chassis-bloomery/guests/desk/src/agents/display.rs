//! Read-only multi-agent UI view getters, status colours, labels, and sidebar/stage projections for [`Desk`].

use crate::Desk;
use crate::desk_state::{ActiveAgent, AgentConnectionNotice, DraftAgentTab};
use crate::items::{ActiveAgentCardItem, AgentStageTimelineItem, StageLens};
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_stage::{
    StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope, StageAgentSummary, StageThoughtLevel,
};
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;

impl Desk {
    /// Whether the right chat dock header agent bar should be displayed.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn show_agent_bar(&self) -> bool {
        true
    }

    /// Currently active uninitialized draft tab, if [`Desk::active_agent`] is [`ActiveAgent::Draft`].
    #[must_use]
    pub fn active_draft_tab(&self) -> Option<&DraftAgentTab> {
        let draft_id = self.active_agent.draft_id()?;
        self.draft_agent_tabs.iter().find(|tab| tab.id == draft_id)
    }

    /// Whether the provider picker is locked for the current chat (editable before first send, locked once live).
    #[must_use]
    pub fn is_active_provider_locked(&self) -> bool {
        match self.active_agent {
            ActiveAgent::None | ActiveAgent::Draft(_) => false,
            ActiveAgent::Main => !self.thread.is_empty() || self.state.waits(),
            ActiveAgent::Agent(_) => true,
        }
    }

    /// Currently active background agent summary from `stage_hub.agents`, if not on Main.
    #[must_use]
    pub fn active_agent_summary(&self) -> Option<&StageAgentSummary> {
        let id = self.active_agent.agent_id()?;
        self.stage_hub.agents.iter().find(|agent| agent.id == id)
    }

    /// Agent summary currently popped out to `StageLens::Agent`, if any.
    #[must_use]
    pub fn stage_agent_summary(&self) -> Option<&StageAgentSummary> {
        let id = self.open_agent_stage.agent_id()?;
        self.stage_hub.agents.iter().find(|agent| agent.id == id)
    }

    /// Status dot colour for the active agent in the right chat header.
    /// Unified status dot colour for `Main` across header, sidebar, and switcher dropdown.
    #[must_use]
    pub fn main_agent_dot_colour(&self) -> Colour {
        if self.is_waiting() && self.active_agent.is_main() {
            self.working_dot_colour()
        } else {
            styles::chrome(self.theme).ink_muted
        }
    }

    /// Empty-state card heading tailored to the active agent, Draft tab, or unselected empty state.
    #[must_use]
    pub fn empty_state_title_label(&self) -> Str {
        if self.active_agent.is_none() {
            return Str::from_static("Select or create an agent");
        }
        if let Some(draft) = self.active_draft_tab() {
            return draft.title.clone();
        }
        self.active_agent_summary()
            .map_or_else(|| Str::from_static("Select or create an agent"), |agent| agent.title.clone())
    }

    /// Empty-state card description tailored to the active agent, Draft tab, or unselected empty state.
    #[must_use]
    pub fn empty_state_body_label(&self) -> Str {
        if self.active_agent.is_none() {
            return Str::from_static(
                "Create a Project or Agent from the Projects sidebar, or pick an existing agent from the switcher above.",
            );
        }
        if self.active_agent.is_draft() {
            return Str::from_static(
                "Draft tab — no branch or session initialized yet. Pick provider, model, and effort below, or start typing.",
            );
        }
        self.active_agent_summary().map_or_else(
            || {
                Str::from_static(
                    "Click the stage to play directly, sketch or pin elements on screen, or message an agent on its own branch.",
                )
            },
            |agent| {
                let scope = match agent.scope {
                    StageAgentScope::General => Str::from_static("top level"),
                    StageAgentScope::Project(project) => text!("{project}"),
                };
                text!("Isolated agent on {} ({scope}). Changes queue into Ready to Review.", agent.branch)
            },
        )
    }

    /// Empty-state card shortcut hint tailored to active agent vs unselected state.
    #[must_use]
    pub fn empty_state_hint_label(&self) -> Str {
        if self.active_agent.is_none() {
            Str::from_static("Projects + creates a Project · Per-project + spawns an Agent or Stage")
        } else if self.active_agent.is_main() {
            Str::from_static("F1 Play Mode · Alt X-Ray · /compact · /state <name>")
        } else {
            Str::from_static("/compact · /hibernate · Ready to Review on submit")
        }
    }

    /// Icon tint colour for active vs inactive Agent Bar icon buttons.
    #[must_use]
    pub fn agent_bar_glyph_colour(&self, active: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.accent_ink
        } else {
            palette.ink_secondary
        }
    }

    #[must_use]
    pub fn agent_pop_glyph_colour(&self) -> Colour {
        self.agent_bar_glyph_colour(false)
    }

    #[must_use]
    pub fn show_stage_agent_empty(&self) -> bool {
        self.stage_agent_timeline.is_empty()
    }

    /// Colour representing one [`StageAgentPhase`].
    #[must_use]
    pub fn agent_phase_colour(&self, phase: StageAgentPhase) -> Colour {
        let palette = styles::chrome(self.theme);
        match phase {
            StageAgentPhase::Running => self.working_dot_colour(),
            StageAgentPhase::Faulted => palette.dot_danger,
            StageAgentPhase::Stopped | StageAgentPhase::Idle => palette.ink_muted,
        }
    }

    /// Open patch ID belonging to the active agent's branch, if any.
    #[must_use]
    pub fn active_agent_open_patch_id(&self) -> Option<u64> {
        let agent = self.active_agent_summary()?;
        self.stage_hub.patches.iter().find(|patch| patch.branch == agent.branch).map(|patch| patch.id)
    }

    /// Whether the currently viewed chat tab has a live running turn.
    #[must_use]
    pub fn is_active_chat_running(&self) -> bool {
        match self.active_agent {
            ActiveAgent::None => false,
            ActiveAgent::Main | ActiveAgent::Draft(_) => self.state.waits(),
            ActiveAgent::Agent(agent_id) => {
                self.state.waits()
                    || self
                        .stage_hub
                        .agents
                        .iter()
                        .any(|agent| agent.id == agent_id && agent.phase == StageAgentPhase::Running)
            }
        }
    }

    /// Whether the currently viewed chat tab should show the quiet read-only footer instead of the live composer.
    #[must_use]
    pub fn is_active_agent_readonly(&self) -> bool {
        if let Some(agent) = self.active_agent_summary() {
            if agent.roster == StageAgentRoster::Archived || agent.phase == StageAgentPhase::Faulted {
                return true;
            }
        }
        false
    }

    /// Quiet status copy inside the read-only footer for archived or provider-disconnected chats.
    #[must_use]
    pub fn readonly_footer_label(&self) -> &'static str {
        if let Some(agent) = self.active_agent_summary() {
            if agent.roster == StageAgentRoster::Archived {
                return "Archived · Read-only transcript";
            }
            if agent.phase == StageAgentPhase::Faulted {
                return "Unavailable on provider · Read-only transcript";
            }
        }
        "Read-only transcript"
    }

    /// Action button label inside the quiet read-only footer.
    #[must_use]
    pub fn readonly_footer_action_label(&self) -> &'static str {
        if self.active_agent_summary().is_some_and(|agent| agent.roster == StageAgentRoster::Archived) {
            "Restore"
        } else {
            "New chat"
        }
    }

    /// Whether the inline rename editor is visible beneath the agent bar.
    #[must_use]
    pub const fn is_renaming_agent(&self) -> bool {
        self.agent_rename.is_editing()
    }

    /// Current text inside the inline agent rename editor.
    #[must_use]
    pub fn agent_rename_draft(&self) -> String {
        String::from(self.agent_rename.draft())
    }

    /// Whether the degraded connection banner is visible in the right chat dock.
    #[must_use]
    pub const fn show_agent_notice_banner(&self) -> bool {
        self.agent_notice.is_visible()
    }

    /// Whether the degraded connection banner uses the severe warning tint.
    #[must_use]
    pub const fn agent_notice_severe(&self) -> bool {
        self.agent_notice.is_severe()
    }

    /// Human-readable status text shown inside the degraded connection banner.
    #[must_use]
    pub fn agent_notice_text(&self) -> Str {
        match &self.agent_notice {
            AgentConnectionNotice::Healthy => Str::empty(),
            AgentConnectionNotice::Hibernated => Str::from_static("Hibernated · Next message wakes session"),
            AgentConnectionNotice::Detached { reason } => {
                if reason.is_empty() {
                    Str::from_static("Session detached · Transcript preserved")
                } else {
                    text!("Detached: {reason}")
                }
            }
            AgentConnectionNotice::ProviderUnavailable { detail } => {
                if detail.is_empty() {
                    Str::from_static("Provider unavailable · Transcript preserved")
                } else {
                    text!("Provider unavailable: {detail}")
                }
            }
            AgentConnectionNotice::AuthRequired { detail } => {
                if detail.is_empty() {
                    Str::from_static("Sign-in required · Transcript preserved")
                } else {
                    text!("Sign-in required: {detail}")
                }
            }
        }
    }

    /// Label for the recovery action button in the degraded connection banner.
    #[must_use]
    pub fn agent_notice_action_label(&self) -> &'static str {
        if self.agent_notice.is_detached() {
            "Continue"
        } else {
            "Retry"
        }
    }

    /// Whether the degraded connection banner should show a recovery action button.
    #[must_use]
    pub const fn show_agent_notice_action(&self) -> bool {
        self.agent_notice.is_severe()
    }

    /// Compact clickable background agent cards shown inside Main's chat dock when agents are active.
    #[must_use]
    pub fn main_active_agent_cards(&self) -> Vec<ActiveAgentCardItem> {
        if !self.active_agent.is_main() || self.is_on_void() {
            return Vec::new();
        }
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| {
                agent.role != StageAgentRole::Main
                    && (agent.phase == StageAgentPhase::Running
                        || (agent.roster == StageAgentRoster::Active && agent.open_patch_count > 0))
            })
            .take(4)
            .map(|agent| {
                let meta = agent
                    .recent_steps
                    .last()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| agent.detail.clone());
                ActiveAgentCardItem {
                    id: u64::from(agent.id.raw()),
                    title: agent.title.clone(),
                    meta,
                    dot_colour: self.agent_phase_colour(agent.phase),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn show_main_active_agent_cards(&self) -> bool {
        !self.main_active_agent_cards().is_empty()
    }

    /// Whether the full-stage `StageLens::Agent` tab is present in the Stage Lens Strip.
    #[must_use]
    pub const fn has_open_agent_stage_tab(&self) -> bool {
        self.open_agent_stage.is_open()
    }

    /// Whether `StageLens::Agent` is currently selected.
    #[must_use]
    pub fn is_agent_lens_active(&self) -> bool {
        matches!(self.active_lens, StageLens::Agent { .. }) && self.open_agent_stage.is_open()
    }

    /// Whether the full-stage Agent overlay covers the stage well.
    #[must_use]
    pub fn show_agent_stage_surface(&self) -> bool {
        self.is_agent_lens_active()
    }

    /// Tab label in the Stage Lens Strip for the popped-out `StageLens::Agent`.
    #[must_use]
    pub fn agent_stage_tab_label(&self) -> Str {
        self.stage_agent_summary().map_or_else(
            || Str::from_static("Agent"),
            |agent| {
                if agent.title.as_str().starts_with("Agent") {
                    agent.title.clone()
                } else {
                    text!("Agent: {}", agent.title)
                }
            },
        )
    }

    /// Title shown in the full-stage `StageLens::Agent` header.
    #[must_use]
    pub fn stage_agent_title(&self) -> Str {
        self.stage_agent_summary().map_or_else(|| Str::from_static("Agent"), |agent| agent.title.clone())
    }

    /// Metadata subtitle (`branch · profile · phase`) shown in the full-stage `StageLens::Agent` header.
    #[must_use]
    pub fn stage_agent_meta(&self) -> Str {
        self.stage_agent_summary().map_or_else(Str::empty, |agent| {
            let phase = match agent.phase {
                StageAgentPhase::Idle => "Idle",
                StageAgentPhase::Running => "Running",
                StageAgentPhase::Stopped => "Stopped",
                StageAgentPhase::Faulted => "Faulted",
            };
            let model_label = if agent.model.is_empty() {
                agent.profile.as_str()
            } else {
                agent.model.as_str()
            };
            let thought = match agent.thought_level {
                StageThoughtLevel::ProviderDefault => "default",
                StageThoughtLevel::Low => "low",
                StageThoughtLevel::Medium => "med",
                StageThoughtLevel::High => "high",
            };
            text!("{} · gen {} · {model_label} ({thought}) · {phase}", agent.branch, agent.session.generation)
        })
    }

    /// Append-only timeline items rendered inside `StageLens::Agent`.
    #[must_use]
    pub fn stage_agent_timeline_items(&self) -> Vec<AgentStageTimelineItem> {
        self.stage_agent_timeline.clone()
    }
}
