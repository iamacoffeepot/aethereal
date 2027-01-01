//! Durable journal event kinds driving Bloomery's unified multi-agent lifecycle.

use super::{AgentConfig, AgentId, AgentRole, AgentRosterState, AgentScope, HeadRef};
use crate::ElementSource;
use aethereal_bloomery_llm::{MediaRef, SessionId};
use aethereal_data::{Migrate, Plain, Str};
use alloc::vec::Vec;

/// Durable journal event creating a new agent and optionally kicking off its initial prompt.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_created")]
pub struct AgentCreated {
    pub agent_id: AgentId,
    pub session: SessionId,
    pub generation: u32,
    pub branch: HeadRef,
    pub role: AgentRole,
    pub scope: AgentScope,
    pub title: Str,
    pub config: AgentConfig,
    pub initial_prompt: Option<Str>,
    /// Staged media attachments (viewport screenshots, step-recording frames) traveling with `initial_prompt`.
    #[migrate(default)]
    pub initial_media: Vec<MediaRef>,
    /// System prompt from the agent's own `#[agent(prompt = "...")]` / archetype definition (never project-driven).
    #[migrate(default)]
    pub system_prompt: Str,
}

/// Durable journal event renaming an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_renamed")]
pub struct AgentRenamed {
    pub agent_id: AgentId,
    pub title: Str,
}

/// Durable journal event moving an agent between `General` and a `Project(id)` scope.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_rescoped")]
pub struct AgentRescoped {
    pub agent_id: AgentId,
    pub scope: AgentScope,
}

/// Durable journal event pinning or unpinning an agent on the Active bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_pinned")]
pub struct AgentPinned {
    pub agent_id: AgentId,
    pub pinned: bool,
}

/// Durable journal event updating an agent's provider, model, or effort configuration.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_config_changed")]
pub struct AgentConfigChanged {
    pub agent_id: AgentId,
    pub config: AgentConfig,
}

/// Durable journal event moving an agent between `Active`, `Recent`, `Archived`, and `Deleted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_roster_changed")]
pub struct AgentRosterChanged {
    pub agent_id: AgentId,
    pub state: AgentRosterState,
}

/// Durable journal event opening `generation` (`gen + 1`) for an existing agent (for resume, recovery, provider switch,
/// or a fresh Main thread).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_generation_opened")]
pub struct AgentGenerationOpened {
    pub agent_id: AgentId,
    pub session: SessionId,
    pub generation: u32,
    pub branch: HeadRef,
    pub config: AgentConfig,
    pub reason: Str,
}

/// Durable journal event delivering a user prompt to a specific agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_prompted")]
pub struct AgentPrompted {
    pub agent_id: AgentId,
    pub content: Str,
    pub media: Vec<MediaRef>,
    /// Optional X-ray element source spans attached to this prompt for Turn-1 code snippet injection.
    #[migrate(default)]
    pub sources: Vec<ElementSource>,
}

/// Durable journal event associating a Ready-to-Review patch with the agent whose branch produced it.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_patch_linked")]
pub struct AgentPatchLinked {
    pub agent_id: AgentId,
    pub patch_id: u64,
    pub title: Str,
    pub branch: HeadRef,
}

/// Durable journal event marking a linked Ready-to-Review patch as closed (merged or discarded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent_patch_closed")]
pub struct AgentPatchClosed {
    pub agent_id: AgentId,
    pub patch_id: u64,
}
