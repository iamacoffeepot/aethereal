//! Core multi-agent identifier, role, scope, roster-bucket, phase, and configuration vocabulary.

pub use aethereal_bloomery_journal::{AgentId, AgentSessionId, HeadRef, ProjectId, StageId, SwarmRunId};
use aethereal_bloomery_llm::{AgentProfileName, IdError, ModelId, SessionId};
use aethereal_data::{Plain, Str, text};

/// Default maximum number of non-sticky idle agents kept on the Active bar before spilling to Recent history.
pub const DEFAULT_ACTIVE_LRU_CAP: u32 = 8;

/// Formats a typed [`AgentSessionId`] into the generic [`SessionId`] wire token at the `aethereal-bloomery-llm` boundary.
///
/// # Errors
///
/// Returns [`IdError`] if the formatted wire key exceeds [`SessionId`] bounds.
pub fn agent_wire_session_id(session: AgentSessionId) -> Result<SessionId, IdError> {
    SessionId::from_text(session.wire_session_key())
}

/// Structural role of an agent. Both `Main` and `Agent` receive the full isolated workbench; `Main` additionally
/// receives agent-orchestration tools (`spawn_agent`, `list_agents`, `read_agent_transcript`) and is sticky on the
/// Active bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_role")]
pub enum AgentRole {
    Main,
    #[default]
    Agent,
}

impl AgentRole {
    /// Lowercase wire/display name for this role.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Agent => "agent",
        }
    }
}

/// Whether an agent belongs to a specific isolated project stage or to the general workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_scope")]
pub enum AgentScope {
    #[default]
    General,
    Project(ProjectId),
}

impl AgentScope {
    /// Converts a workspace [`StageId`] into an [`AgentScope`] (`Void` -> `General`).
    #[must_use]
    pub const fn from_stage(stage: StageId) -> Self {
        match stage {
            StageId::Void => Self::General,
            StageId::Project(project) => Self::Project(project),
        }
    }

    /// Converts an optional positive numeric project id (for external tool boundaries) into an [`AgentScope`].
    #[must_use]
    pub const fn from_project_number(project: Option<u32>) -> Self {
        match project {
            Some(n) if n > 0 => Self::Project(ProjectId::new(n)),
            _ => Self::General,
        }
    }

    /// Short display label for this scope.
    #[must_use]
    pub fn label(self) -> Str {
        match self {
            Self::General => Str::from_static("general"),
            Self::Project(project) => text!("{project}"),
        }
    }
}

/// Visibility bucket of an agent in Bloomery'''s roster.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_roster_state")]
pub enum AgentRosterState {
    #[default]
    Active,
    Recent,
    Archived,
    Deleted,
}

impl AgentRosterState {
    /// Lowercase wire/display name for this bucket.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Recent => "recent",
            Self::Archived => "archived",
            Self::Deleted => "deleted",
        }
    }
}

/// Durable execution phase of an agent'''s active session generation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_phase")]
pub enum AgentPhase {
    #[default]
    Idle,
    Running,
    Stopped,
    Faulted,
}

impl AgentPhase {
    /// Lowercase wire/display name for this phase.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Faulted => "faulted",
        }
    }
}

/// Model selection for an agent: either the ACP provider'''s default or an explicit validated [`ModelId`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_model_choice")]
pub enum AgentModelChoice {
    #[default]
    ProviderDefault,
    Explicit(ModelId),
}

impl AgentModelChoice {
    /// Parses a model string (`None` or empty maps to [`Self::ProviderDefault`]).
    ///
    /// # Errors
    ///
    /// Returns [`IdError`] if a non-empty explicit model string is not a valid [`ModelId`].
    pub fn parse(raw: Option<&str>) -> Result<Self, IdError> {
        let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(Self::ProviderDefault);
        };
        Ok(Self::Explicit(ModelId::parse(trimmed)?))
    }

    /// Borrowed model string when an explicit model is chosen.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::ProviderDefault => None,
            Self::Explicit(model) => Some(model.as_str()),
        }
    }
}

/// Reasoning effort / thought level configured on an agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_thought_level")]
pub enum AgentThoughtLevel {
    #[default]
    ProviderDefault,
    Low,
    Medium,
    High,
}

impl AgentThoughtLevel {
    /// Parses a thought level string (empty/unknown defaults to [`Self::ProviderDefault`]).
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(trimmed) = raw.map(str::trim) else {
            return Self::ProviderDefault;
        };
        if trimmed.eq_ignore_ascii_case("low") {
            Self::Low
        } else if trimmed.eq_ignore_ascii_case("medium") || trimmed.eq_ignore_ascii_case("med") {
            Self::Medium
        } else if trimmed.eq_ignore_ascii_case("high") {
            Self::High
        } else {
            Self::ProviderDefault
        }
    }

    /// Lowercase wire/display name for this thought level.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProviderDefault => "default",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// Provider, model, and effort configuration carried on agent lifecycle events.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_config")]
pub struct AgentConfig {
    pub profile: AgentProfileName,
    pub model: AgentModelChoice,
    pub thought_level: AgentThoughtLevel,
}
