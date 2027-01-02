//! Query, answer, and read-model snapshot types projected by [`AgentView`](super::AgentView).

use super::{AgentConfig, AgentId, AgentPhase, AgentRole, AgentRosterState, AgentScope, HeadRef};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_llm::{AgentProfileName, SessionId, ToolCallInput, ToolName, TurnStopReason};
use aethereal_bloomery_tree::Commit;
use aethereal_data::{ActorPath, Plain, Str};
use alloc::vec::Vec;

/// One Ready-to-Review patch linked to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_linked_patch")]
pub struct LinkedPatch {
    pub patch_id: u64,
    pub title: Str,
    pub branch: HeadRef,
    pub open: bool,
}

/// One session generation belonging to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_generation")]
pub struct AgentGeneration {
    pub generation: u32,
    pub session: SessionId,
    pub branch: HeadRef,
    pub profile: AgentProfileName,
}

/// One append-only display entry in an agent's transcript timeline.
///
/// Unlike `SessionState::prompt`, which replaces compacted entries with summary messages, [`AgentView`](super::AgentView) keeps this
/// timeline strictly append-only across [`SessionCompacted`](aethereal_bloomery_llm::SessionCompacted) and [`AgentGenerationOpened`](super::AgentGenerationOpened) so the user can always
/// scroll back through earlier turns above compaction and generation dividers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_timeline_item")]
pub enum AgentTimelineItem {
    UserTurn {
        seq: Seq,
        recorded_at_millis: u64,
        generation: u32,
        content: Str,
        attachment_count: u32,
    },
    ToolStep {
        seq: Seq,
        recorded_at_millis: u64,
        generation: u32,
        tool_use_id: Str,
        tool_name: ToolName,
        input: ToolCallInput,
        summary: Str,
        is_error: bool,
    },
    AssistantTurn {
        seq: Seq,
        recorded_at_millis: u64,
        generation: u32,
        text: Str,
        stop_reason: TurnStopReason,
    },
    CompactionDivider {
        seq: Seq,
        recorded_at_millis: u64,
        generation: u32,
        through_seq: Seq,
        summary: Str,
    },
    GenerationHandoff {
        seq: Seq,
        recorded_at_millis: u64,
        from_generation: u32,
        to_generation: u32,
        reason: Str,
    },
    StatusNote {
        seq: Seq,
        recorded_at_millis: u64,
        generation: u32,
        detail: Str,
    },
}

impl AgentTimelineItem {
    /// The journal sequence number of the event the item was made from: no two items of a timeline share one.
    #[must_use]
    pub const fn seq(&self) -> Seq {
        match self {
            Self::UserTurn { seq, .. }
            | Self::ToolStep { seq, .. }
            | Self::AssistantTurn { seq, .. }
            | Self::CompactionDivider { seq, .. }
            | Self::GenerationHandoff { seq, .. }
            | Self::StatusNote { seq, .. } => *seq,
        }
    }

    /// Wall-clock timestamp in Unix milliseconds from the journal entry that produced this display item, or `0` if
    /// unrecorded.
    #[must_use]
    pub const fn recorded_at_millis(&self) -> u64 {
        match self {
            Self::UserTurn { recorded_at_millis, .. }
            | Self::ToolStep { recorded_at_millis, .. }
            | Self::AssistantTurn { recorded_at_millis, .. }
            | Self::CompactionDivider { recorded_at_millis, .. }
            | Self::GenerationHandoff { recorded_at_millis, .. }
            | Self::StatusNote { recorded_at_millis, .. } => *recorded_at_millis,
        }
    }
}

/// Compact roster summary of one agent answered by [`AgentView`](super::AgentView).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_summary")]
pub struct AgentSummary {
    pub agent_id: AgentId,
    pub role: AgentRole,
    pub scope: AgentScope,
    pub title: Str,
    pub session: SessionId,
    pub generation: u32,
    pub branch: HeadRef,
    pub base_commit: Option<Ref<Commit>>,
    pub phase: AgentPhase,
    pub pinned: bool,
    pub sticky: bool,
    pub roster_state: AgentRosterState,
    pub effective_bucket: AgentRosterState,
    pub config: AgentConfig,
    pub behind_main: bool,
    pub open_patch_count: u32,
    pub last_activity_seq: Seq,
    pub created_at_seq: Seq,
    pub updated_at_seq: Seq,
    pub detail: Str,
    pub system_prompt: Str,
}

/// Full detail snapshot for one agent, including its generation history, linked patches, and append-only timeline.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_detail")]
pub struct AgentDetail {
    pub summary: AgentSummary,
    pub generations: Vec<AgentGeneration>,
    pub patches: Vec<LinkedPatch>,
    pub timeline: Vec<AgentTimelineItem>,
}

/// Roster snapshot answered by [`AgentQuery::Roster`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_roster_snapshot")]
pub struct AgentRosterSnapshot {
    pub agents: Vec<AgentSummary>,
}

/// Latest completed LLM turn recorded in the journal for one agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_last_turn")]
pub enum AgentLastTurn {
    /// No `TurnCompleted` event has been recorded for this agent yet.
    #[default]
    None,
    /// Latest `TurnCompleted` recorded at `seq`.
    Completed { seq: Seq, session: SessionId, stop_reason: TurnStopReason, assistant_text: Str },
}

/// Durable per-agent colony state answered by [`AgentQuery::Colony`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_colony_entry")]
pub struct AgentColonyEntry {
    pub summary: AgentSummary,
    pub paused: bool,
    pub last_turn: AgentLastTurn,
    pub last_prompt_seq: Seq,
    pub last_settle_seq: Seq,
    pub archive_count: u32,
    pub recent_steps: Vec<Str>,
}

/// Latest `AgentStateSaved` checkpoint envelope recorded for one colony actor path.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_saved_state")]
pub struct AgentSavedState {
    pub actor: ActorPath,
    pub state_envelope: Vec<u8>,
}

/// Durable colony snapshot answered by [`AgentQuery::Colony`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_colony_snapshot")]
pub struct AgentColonySnapshot {
    pub agents: Vec<AgentColonyEntry>,
    pub paused: Vec<AgentId>,
    pub saved_states: Vec<AgentSavedState>,
}

/// Query asked of [`AgentView`](super::AgentView).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_query")]
pub enum AgentQuery {
    /// Returns all agents with computed Sticky + LRU(`active_lru_cap`) buckets.
    Roster { active_lru_cap: u32, include_deleted: bool },
    /// Returns full detail and the last `max_timeline` append-only timeline entries for one agent (`0` = all).
    ById { agent_id: AgentId, max_timeline: u32 },
    /// Looks up the owning agent for one session generation.
    BySession(SessionId),
    /// Returns full durable colony state (all agents, pauses, turn markers, and saved actor state envelopes).
    Colony,
}

/// Answer returned by [`AgentView`](super::AgentView).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_answer")]
pub enum AgentAnswer {
    Roster(AgentRosterSnapshot),
    Detail(Option<AgentDetail>),
    Summary(Option<AgentSummary>),
    Colony(AgentColonySnapshot),
}
