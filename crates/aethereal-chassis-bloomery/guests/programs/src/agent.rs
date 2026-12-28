//! Multi-agent orchestration tools offered to Main (`spawn_agent`, `list_agents`, `read_agent_transcript`).

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Spawns a non-blocking background agent with the full isolated workbench on its own Merkle branch
/// (`branch/desk-agent-<id>`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.spawn_agent")]
pub struct SpawnAgent {
    /// Short 4-10 word title shown in the sidebar and agent switcher (e.g. `Polish Review screen markdown`).
    #[flag(position)]
    pub title: Str,
    /// Self-contained task instructions for the agent, including target files, X-Ray hints, and acceptance criteria.
    #[flag(position)]
    pub prompt: Str,
    /// Optional project scope (`general`, `void`, or a positive numeric project ID such as `1`). Defaults to `general`.
    #[flag(short = 's')]
    pub scope: Option<Str>,
    /// Optional ACP provider profile name (e.g. `agy`, `claude`, `codex`). Defaults to `agy`.
    #[flag(short = 'p')]
    pub profile: Option<Str>,
    /// Optional explicit model identifier for the chosen provider profile.
    #[flag(short = 'm')]
    pub model: Option<Str>,
    /// Optional reasoning effort (`low`, `medium`, `high`, or `default`).
    #[flag(short = 't')]
    pub thought_level: Option<Str>,
}

/// Immediate handle returned by `spawn_agent` once the agent is queued for background execution.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_spawned")]
pub struct AgentSpawned {
    pub agent_id: u64,
    pub session: Str,
    pub generation: u64,
    pub branch: Str,
    pub scope: Str,
    pub title: Str,
    pub profile: Str,
}

impl ToolSpec for SpawnAgent {
    const NAME: &'static str = "spawn_agent";
    const DOC: &'static str = "Dispatches an isolated non-blocking agent with the full Bloomery workbench on its own \
                               Merkle branch (`branch/desk-agent-<id>`) and returns immediately so Main stays \
                               responsive. Every agent can read/edit code, audit offscreen UiSandboxes, compile via \
                               Sabi, and submit verified patches to `Ready to Review`.";
    type Input = Self;
    type Output = AgentSpawned;
}

/// Lists active, recent, and optionally archived Bloomery agents with their current phase, branch, and recent steps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.list_agents")]
pub struct ListAgents {
    /// Include explicitly archived agents when `true`.
    #[flag(short = 'a')]
    pub include_archived: Option<bool>,
}

/// Snapshot of one tracked agent returned by `list_agents`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_tool_snapshot")]
pub struct AgentToolSnapshot {
    pub agent_id: u64,
    pub role: Str,
    pub scope: Str,
    pub title: Str,
    pub session: Str,
    pub generation: u64,
    pub branch: Str,
    pub phase: Str,
    pub roster_state: Str,
    pub pinned: bool,
    pub open_patch_count: u32,
    pub detail: Str,
    pub stream_preview: Str,
    pub recent_steps: Vec<Str>,
    pub elapsed_seconds: u32,
}

/// Response payload of `list_agents`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_snapshot_list")]
pub struct AgentSnapshotList {
    pub agents: Vec<AgentToolSnapshot>,
}

impl ToolSpec for ListAgents {
    const NAME: &'static str = "list_agents";
    const DOC: &'static str = "Lists Bloomery agents with their role, scope, phase, branch, open patch count, recent \
                               tool steps, and summary preview.";
    type Input = Self;
    type Output = AgentSnapshotList;
}

/// Reads the durable append-only transcript of an agent by numeric `agent_id`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.read_agent_transcript")]
pub struct ReadAgentTranscript {
    /// Numeric identifier of the agent to inspect (returned by `spawn_agent` or `list_agents`).
    #[flag(position)]
    pub agent_id: u64,
    /// Maximum number of most recent timeline items to return (defaults to 40).
    #[flag(short = 'n')]
    pub max_items: Option<u32>,
}

/// One readable entry in an [`AgentTranscript`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_transcript_entry")]
pub struct AgentTranscriptEntry {
    pub seq: u64,
    pub generation: u64,
    pub kind: Str,
    pub text: Str,
}

/// Durable transcript response returned by `read_agent_transcript`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_transcript")]
pub struct AgentTranscript {
    pub agent_id: u64,
    pub title: Str,
    pub branch: Str,
    pub phase: Str,
    pub items: Vec<AgentTranscriptEntry>,
}

impl ToolSpec for ReadAgentTranscript {
    const NAME: &'static str = "read_agent_transcript";
    const DOC: &'static str = "Reads the durable append-only transcript (user turns, tool steps, assistant replies, \
                               compaction dividers, and generation handoffs) for an agent by `agent_id`.";
    type Input = Self;
    type Output = AgentTranscript;
}

/// Program wrapper forwarding `spawn_agent` to host `QueueBridge`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SpawnAgentProgram;

impl Program for SpawnAgentProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.agent.spawn");
    const DOC: &'static str = SpawnAgent::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SpawnAgent;
    type Result = AgentSpawned;

    async fn run(&self, input: &SpawnAgent, env: &mut Env<Self::Mode>) -> Result<AgentSpawned, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `list_agents` to host `QueueBridge`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListAgentsProgram;

impl Program for ListAgentsProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.agent.list");
    const DOC: &'static str = ListAgents::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListAgents;
    type Result = AgentSnapshotList;

    async fn run(&self, input: &ListAgents, env: &mut Env<Self::Mode>) -> Result<AgentSnapshotList, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `read_agent_transcript` to host `QueueBridge`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadAgentTranscriptProgram;

impl Program for ReadAgentTranscriptProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.agent.transcript");
    const DOC: &'static str = ReadAgentTranscript::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadAgentTranscript;
    type Result = AgentTranscript;

    async fn run(&self, input: &ReadAgentTranscript, env: &mut Env<Self::Mode>) -> Result<AgentTranscript, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
