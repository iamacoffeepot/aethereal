//! Lightweight multi-agent projection and command vocabulary shared across [`StageBus`](crate::StageBus),
//! `QueueBridge`, and `Desk`.

use aethereal_bloomery_journal::{AgentId, AgentSessionId, HeadRef, ProjectId};
use aethereal_bloomery_llm::MediaRef;
use aethereal_data::{Plain, Str, text};

/// Role of one projected Bloomery agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_role")]
pub enum StageAgentRole {
    Main,
    #[default]
    Agent,
}

/// Scope of one projected Bloomery agent (`General` or `Project(ProjectId)`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_scope")]
pub enum StageAgentScope {
    #[default]
    General,
    Project(ProjectId),
}

/// Roster visibility bucket of one projected Bloomery agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_roster")]
pub enum StageAgentRoster {
    #[default]
    Active,
    Recent,
    Archived,
    Deleted,
}

/// Durable execution phase of one projected Bloomery agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_phase")]
pub enum StageAgentPhase {
    #[default]
    Idle,
    Running,
    Stopped,
    Faulted,
}

/// Reasoning effort selection carried across [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.thought_level")]
pub enum StageThoughtLevel {
    #[default]
    ProviderDefault,
    Low,
    Medium,
    High,
}

/// Idle hibernation policy configurable from Bloomery Preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.hibernation_policy")]
pub enum StageHibernationPolicy {
    /// Keep idle ACP subprocesses alive until explicitly closed or cancelled.
    Off,
    /// Stop idle ACP subprocesses after this many seconds of inactivity.
    AfterSeconds(u32),
}

impl Default for StageHibernationPolicy {
    fn default() -> Self {
        Self::AfterSeconds(300)
    }
}

/// User-configured multi-agent runtime settings synchronized between `Desk` and `QueueBridge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_runtime_settings")]
pub struct StageAgentRuntimeSettings {
    pub idle_hibernation: StageHibernationPolicy,
    pub auto_compact_on_hibernate: bool,
    pub active_lru_cap: u32,
}

impl Default for StageAgentRuntimeSettings {
    fn default() -> Self {
        Self {
            idle_hibernation: StageHibernationPolicy::default(),
            auto_compact_on_hibernate: false,
            active_lru_cap: 8,
        }
    }
}

/// Authoritative multi-agent roster entry pushed from `QueueBridge` through [`StageBus`](crate::StageBus) to `Desk`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_summary")]
pub struct StageAgentSummary {
    pub id: AgentId,
    pub role: StageAgentRole,
    pub scope: StageAgentScope,
    pub title: Str,
    pub session: AgentSessionId,
    pub branch: HeadRef,
    pub phase: StageAgentPhase,
    pub roster: StageAgentRoster,
    pub pinned: bool,
    pub sticky: bool,
    pub behind_main: bool,
    pub open_patch_count: u32,
    pub profile: Str,
    pub model: Str,
    pub thought_level: StageThoughtLevel,
    pub detail: Str,
    pub recent_steps: Vec<Str>,
    pub stream_preview: Str,
    pub elapsed_seconds: u32,
}

/// User-initiated multi-agent lifecycle commands routed from `Desk` through [`StageBus`](crate::StageBus) to
/// `QueueBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_action")]
pub enum StageAgentAction {
    Create {
        title: Str,
        scope: StageAgentScope,
        profile: Str,
        model: Str,
        thought_level: StageThoughtLevel,
        initial_prompt: Option<Str>,
        /// Staged media attachments (viewport screenshots, step-recording frames) traveling with `initial_prompt`.
        initial_media: Vec<MediaRef>,
        /// Archetype / `#[agent(prompt = "...")]` system prompt for this agent (never derived from project folder).
        system_prompt: Str,
    },
    Rename {
        agent_id: AgentId,
        title: Str,
    },
    Rescope {
        agent_id: AgentId,
        scope: StageAgentScope,
    },
    SetPinned {
        agent_id: AgentId,
        pinned: bool,
    },
    SetRoster {
        agent_id: AgentId,
        roster: StageAgentRoster,
    },
    SwitchConfig {
        agent_id: AgentId,
        profile: Str,
        model: Str,
        thought_level: StageThoughtLevel,
    },
    Prompt {
        agent_id: AgentId,
        content: Str,
        media: Vec<MediaRef>,
        sources: Vec<aethereal_ui::SourceLocation>,
    },
    OpenGeneration {
        agent_id: AgentId,
        reason: Str,
    },
    Hibernate {
        agent_id: AgentId,
    },
    Stop {
        agent_id: AgentId,
    },
    Compact {
        agent_id: AgentId,
    },
    ConfigureRuntime(StageAgentRuntimeSettings),
}

/// Outcome of applying a [`StageAgentAction`] in-memory (standalone `StageHub` or offscreen sandbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageAgentApplyOutcome {
    /// Action did not mutate any agent or runtime setting.
    Unchanged,
    /// Action updated an existing agent or runtime setting.
    Updated,
    /// Action created a new worker agent with the given identifier.
    Created(AgentId),
}

/// Applies one [`StageAgentAction`] in-memory against an agent roster and runtime settings.
///
/// Shared by standalone `StageHub` (when no `QueueBridge` is attached) and sandboxed `Desk` instances so
/// offscreen UI sandboxes support the full multi-agent lifecycle locally without mutating live engine state.
pub fn apply_stage_agent_action(
    agents: &mut Vec<StageAgentSummary>,
    runtime_settings: &mut StageAgentRuntimeSettings,
    available_profiles: &[Str],
    action: &StageAgentAction,
) -> StageAgentApplyOutcome {
    match action {
        StageAgentAction::Create { title, scope, profile, model, thought_level, .. } => {
            let next_id = agents.iter().map(|item| item.id).max().unwrap_or(AgentId::MAIN).next();
            agents.push(build_created_agent(
                next_id,
                title,
                *scope,
                profile,
                model,
                *thought_level,
                available_profiles,
            ));
            StageAgentApplyOutcome::Created(next_id)
        }
        StageAgentAction::Rename { agent_id, title } => {
            let trimmed = title.as_str().trim();
            if trimmed.is_empty() {
                StageAgentApplyOutcome::Unchanged
            } else if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                agent.title = Str::copy_str(trimmed);
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::Rescope { agent_id, scope } => {
            if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                agent.scope = *scope;
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::SetPinned { agent_id, pinned } => {
            if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                agent.pinned = *pinned;
                agent.sticky = *pinned;
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::ConfigureRuntime(settings) => {
            *runtime_settings = *settings;
            StageAgentApplyOutcome::Updated
        }
        StageAgentAction::SetRoster { agent_id, roster } => {
            if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                agent.roster = *roster;
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::SwitchConfig { agent_id, profile, model, thought_level } => {
            if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                if !profile.is_empty() {
                    agent.profile = profile.clone();
                }
                agent.model = model.clone();
                agent.thought_level = *thought_level;
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::Hibernate { agent_id } => {
            if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                agent.roster = StageAgentRoster::Recent;
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::Stop { agent_id } => {
            if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                agent.phase = StageAgentPhase::Idle;
                agent.detail = Str::from_static("Stopped by user");
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::Compact { agent_id } => {
            if let Some(agent) = agents.iter_mut().find(|item| item.id == *agent_id) {
                agent.session = agent.session.next_generation();
                StageAgentApplyOutcome::Updated
            } else {
                StageAgentApplyOutcome::Unchanged
            }
        }
        StageAgentAction::Prompt { .. } | StageAgentAction::OpenGeneration { .. } => StageAgentApplyOutcome::Unchanged,
    }
}

fn build_created_agent(
    next_id: AgentId,
    title: &Str,
    scope: StageAgentScope,
    profile: &Str,
    model: &Str,
    thought_level: StageThoughtLevel,
    available_profiles: &[Str],
) -> StageAgentSummary {
    let trimmed = title.as_str().trim();
    let label = if trimmed.is_empty() {
        text!("Agent {}", next_id.raw())
    } else {
        Str::copy_str(trimmed)
    };
    let eff_profile = if profile.is_empty() {
        available_profiles.first().cloned().unwrap_or_else(|| Str::from_static("agy"))
    } else {
        profile.clone()
    };
    StageAgentSummary {
        id: next_id,
        role: StageAgentRole::Agent,
        scope,
        title: label,
        session: next_id.session(1),
        branch: HeadRef::DeskAgent(next_id),
        phase: StageAgentPhase::Idle,
        roster: StageAgentRoster::Active,
        pinned: false,
        sticky: false,
        behind_main: false,
        open_patch_count: 0,
        profile: eff_profile,
        model: model.clone(),
        thought_level,
        detail: Str::from_static("Ready on isolated branch"),
        recent_steps: Vec::new(),
        stream_preview: Str::empty(),
        elapsed_seconds: 0,
    }
}
