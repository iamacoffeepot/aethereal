//! Core multi-agent identifier, role, scope, roster-bucket, phase, and configuration vocabulary.

use aethereal_bloomery_llm::{AgentProfileName, IdError, ModelId, SessionId};
use aethereal_data::{Plain, Str, text};

/// Session ID prefix used by isolated multi-agent sessions (`agent-<id>-g<gen>`).
pub const AGENT_SESSION_PREFIX: &str = "agent-";

/// Default maximum number of non-sticky idle agents kept on the Active bar before spilling to Recent history.
pub const DEFAULT_ACTIVE_LRU_CAP: u32 = 8;

/// Stable numeric identifier for one durable Bloomery agent across all of its session generations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.agent_id")]
pub struct AgentId(pub u64);

impl AgentId {
    /// Reserved root identifier for Main.
    pub const MAIN: Self = Self(0);

    /// Derives the ACP [`SessionId`] for `generation` of this agent (`agent-<id>-g<generation>`).
    ///
    /// # Errors
    ///
    /// Returns [`IdError`] if the formatted identifier exceeds [`SessionId`] bounds.
    pub fn session_id(self, generation: u64) -> Result<SessionId, IdError> {
        SessionId::from_text(text!("{AGENT_SESSION_PREFIX}{}-g{generation}", self.0))
    }
}

/// Whether `session` belongs to a multi-agent session created via [`AgentCreated`](super::AgentCreated) or [`AgentGenerationOpened`](super::AgentGenerationOpened).
#[must_use]
pub fn is_agent_session(session: &SessionId) -> bool {
    session.as_str().starts_with(AGENT_SESSION_PREFIX)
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

/// Whether an agent belongs to a specific project stage or to the general workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_scope")]
pub enum AgentScope {
    #[default]
    General,
    Project(Str),
}

impl AgentScope {
    /// Parses a user/tool scope string (`None`, empty, `"general"`, or `"workspace"` map to [`Self::General`]).
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Self::General;
        };
        if trimmed.eq_ignore_ascii_case("general") || trimmed.eq_ignore_ascii_case("workspace") {
            return Self::General;
        }
        Self::Project(Str::copy_str(trimmed))
    }

    /// Short display/wire label for this scope.
    #[must_use]
    pub fn label(&self) -> Str {
        match self {
            Self::General => Str::from_static("general"),
            Self::Project(project) => project.clone(),
        }
    }
}

/// Visibility bucket of an agent in Bloomery's roster.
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

/// Durable execution phase of an agent's active session generation.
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

/// Model selection for an agent: either the ACP provider's default or an explicit validated [`ModelId`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_model_choice")]
pub enum AgentModelChoice {
    #[default]
    ProviderDefault,
    Explicit(ModelId),
}

impl AgentModelChoice {
    /// Parses an optional raw model identifier (`None`, empty, or `"default"` yields [`Self::ProviderDefault`]).
    ///
    /// # Errors
    ///
    /// Returns [`IdError`] if a non-empty string fails [`ModelId::parse`].
    pub fn parse_optional(raw: Option<&str>) -> Result<Self, IdError> {
        let Some(trimmed) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(Self::ProviderDefault);
        };
        if trimmed.eq_ignore_ascii_case("default") {
            return Ok(Self::ProviderDefault);
        }
        Ok(Self::Explicit(ModelId::parse(trimmed)?))
    }

    /// Explicit model string, or empty string when [`Self::ProviderDefault`].
    #[must_use]
    pub fn wire_label(&self) -> Str {
        match self {
            Self::ProviderDefault => Str::empty(),
            Self::Explicit(id) => Str::copy_str(id.as_str()),
        }
    }
}

/// Reasoning effort selection for an agent.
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
    /// Parses a thought-level string (`"low"`, `"medium"`, `"high"`, or `"default"`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
            return Some(Self::ProviderDefault);
        }
        if trimmed.eq_ignore_ascii_case("low") {
            return Some(Self::Low);
        }
        if trimmed.eq_ignore_ascii_case("medium") {
            return Some(Self::Medium);
        }
        if trimmed.eq_ignore_ascii_case("high") {
            return Some(Self::High);
        }
        None
    }

    /// Lowercase wire name, or `None` when [`Self::ProviderDefault`].
    #[must_use]
    pub const fn explicit_str(self) -> Option<&'static str> {
        match self {
            Self::ProviderDefault => None,
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
        }
    }
}

/// Active provider, model, and reasoning-effort configuration for an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_config")]
pub struct AgentConfig {
    pub profile: AgentProfileName,
    pub model: AgentModelChoice,
    pub thought_level: AgentThoughtLevel,
}
