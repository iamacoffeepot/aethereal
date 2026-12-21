//! Lightweight multi-agent projection and command vocabulary shared across [`StageBus`](crate::StageBus),
//! `QueueBridge`, and `Desk`.

use aethereal_data::{Plain, Str};

/// Role of one projected Bloomery agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_role")]
pub enum StageAgentRole {
    Main,
    #[default]
    Agent,
}

/// Scope of one projected Bloomery agent (`General` or `Project(id)`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.agent_scope")]
pub enum StageAgentScope {
    #[default]
    General,
    Project(Str),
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
    pub id: u64,
    pub role: StageAgentRole,
    pub scope: StageAgentScope,
    pub title: Str,
    pub session: Str,
    pub generation: u64,
    pub branch: Str,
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
    },
    Rename {
        agent_id: u64,
        title: Str,
    },
    Rescope {
        agent_id: u64,
        scope: StageAgentScope,
    },
    SetPinned {
        agent_id: u64,
        pinned: bool,
    },
    SetRoster {
        agent_id: u64,
        roster: StageAgentRoster,
    },
    SwitchConfig {
        agent_id: u64,
        profile: Str,
        model: Str,
        thought_level: StageThoughtLevel,
    },
    Prompt {
        agent_id: u64,
        content: Str,
    },
    OpenGeneration {
        agent_id: u64,
        reason: Str,
    },
    Hibernate {
        agent_id: u64,
    },
    Compact {
        agent_id: u64,
    },
    ConfigureRuntime(StageAgentRuntimeSettings),
}
