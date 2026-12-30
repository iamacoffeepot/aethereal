//! Multi-agent orchestration tools offered to Main (`spawn_agent`, `list_agents`, `read_agent_transcript`).

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_views::AgentScope;
use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Spawns a non-blocking background agent with the full isolated workbench on its own Merkle branch
/// (`branch/desk-agent-<id>`).
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.spawn_agent")]
#[tool(
    output = AgentSpawned,
    doc = "Dispatches an isolated non-blocking agent with the full Bloomery workbench on its own Merkle branch \
           (`branch/desk-agent-<id>`) and returns immediately so Main stays responsive. Every agent can read/edit \
           code, audit offscreen UiSandboxes, compile via Sabi, and submit verified patches to `Ready to Review`.",
)]
pub struct SpawnAgent {
    /// Short 4-10 word title shown in the sidebar and agent switcher (e.g. `Polish Review screen markdown`).
    pub title: Str,
    /// Self-contained task instructions for the agent, including target files, X-Ray hints, and acceptance criteria.
    pub prompt: Str,
    /// Optional project scope (`AgentScope::General` or `AgentScope::Project(ProjectId)`). Defaults to `AgentScope::General`.
    pub scope: Option<AgentScope>,
    /// Optional ACP provider profile name (e.g. `agy`, `claude`, `codex`). Defaults to `agy`.
    pub profile: Option<Str>,
    /// Optional explicit model identifier for the chosen provider profile.
    pub model: Option<Str>,
    /// Optional reasoning effort (`low`, `medium`, `high`, or `default`).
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
    pub scope: AgentScope,
    pub title: Str,
    pub profile: Str,
}

/// Lists active, recent, and optionally archived Bloomery agents with their current phase, branch, and recent steps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.list_agents")]
#[tool(
    output = AgentSnapshotList,
    doc = "Lists Bloomery agents with their role, scope, phase, branch, open patch count, recent tool steps, and \
           summary preview.",
)]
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
    pub scope: AgentScope,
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

/// Reads the durable append-only transcript of an agent by numeric `agent_id`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.read_agent_transcript")]
#[tool(
    output = AgentTranscript,
    doc = "Reads the durable append-only transcript (user turns, tool steps, assistant replies, compaction dividers, \
           and generation handoffs) for an agent by `agent_id`: its newest `limit` entries (40 by default), oldest \
           first. `omitted` is how many older entries are left out: while it is not 0, call again with `before` set \
           to the first entry's `seq` to read further back. A tool step shows the start of its result, ending in `…` \
           when cut."
)]
pub struct ReadAgentTranscript {
    /// Numeric identifier of the agent to inspect (returned by `spawn_agent` or `list_agents`).
    #[flag(position)]
    pub agent_id: u64,
    /// The most entries answered, the newest ones (defaults to 40).
    #[flag(short = 'n')]
    pub limit: Option<u32>,
    /// Reads only entries older than this sequence number: the first `seq` of the answer before, to go on from it.
    pub before: Option<u64>,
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
    /// How many entries older than the first of `items` were left out: ask again with its `seq` as `before`.
    pub omitted: u32,
    /// The entries read, oldest first. They are told last, so an answer a client cuts short still holds `omitted`.
    pub items: Vec<AgentTranscriptEntry>,
}

/// Which multi-agent orchestration operation `manage_agents` performs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.action")]
pub enum AgentAction {
    /// Spawn a non-blocking isolated background agent on its own Merkle feature branch.
    Spawn {
        /// Short 4-10 word title shown in the sidebar and agent switcher.
        title: Str,
        /// Self-contained task instructions for the agent.
        prompt: Str,
        /// Optional project scope (`AgentScope::General` or `AgentScope::Project(ProjectId)`).
        scope: Option<AgentScope>,
        /// Optional ACP provider profile name (e.g. `agy`, `claude`, `codex`).
        profile: Option<Str>,
        /// Optional explicit model identifier for the chosen provider profile.
        model: Option<Str>,
        /// Optional reasoning effort (`low`, `medium`, `high`, or `default`).
        thought_level: Option<Str>,
    },
    /// List active, recent, and optionally archived Bloomery agents with phase, branch, and recent steps.
    List {
        /// Include explicitly archived agents when `true`.
        include_archived: Option<bool>,
    },
    /// Read the durable append-only transcript of an agent by numeric `agent_id`.
    ReadTranscript {
        /// Numeric identifier of the agent to inspect.
        agent_id: u64,
        /// The most entries answered, the newest ones (defaults to 40).
        limit: Option<u32>,
        /// Reads only entries older than this sequence number: the first `seq` of the answer before, to go on from it.
        before: Option<u64>,
    },
}

/// Input of `manage_agents`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.manage_input")]
pub struct ManageAgentsInput {
    /// Agent orchestration operation (`Spawn`, `List`, or `ReadTranscript`).
    pub action: AgentAction,
}

/// Output of `manage_agents`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.manage_output")]
pub enum AgentOutput {
    /// Result of `AgentAction::Spawn`.
    Spawned(AgentSpawned),
    /// Result of `AgentAction::List`.
    Listed(AgentSnapshotList),
    /// Result of `AgentAction::ReadTranscript`.
    Transcript(AgentTranscript),
}

/// Consolidated multi-agent orchestration program (`manage_agents`) offered to `Main` sessions.
#[derive(Debug, Clone, Copy, Default)]
pub struct ManageAgentsProgram;

impl Program for ManageAgentsProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.agent.manage_agents");
    const DOC: &'static str = "Manage isolated background Bloomery agents via `action`: `Spawn { title, prompt, scope, \
                               profile, model, thought_level }` (non-blocking, returns immediately on its own Merkle \
                               branch), `List { include_archived }`, or `ReadTranscript { agent_id, limit, before }` \
                               (the newest `limit` entries, 40 by default: while the answer's `omitted` is not 0, \
                               older ones are left out, read with `before` set to its first entry's `seq`).";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ManageAgentsInput;
    type Result = AgentOutput;

    async fn run(&self, input: &ManageAgentsInput, env: &mut Env<Self::Mode>) -> Result<AgentOutput, FaultError> {
        let output = match &input.action {
            AgentAction::Spawn { title, prompt, scope, profile, model, thought_level } => {
                let req = SpawnAgent {
                    title: title.clone(),
                    prompt: prompt.clone(),
                    scope: *scope,
                    profile: profile.clone(),
                    model: model.clone(),
                    thought_level: thought_level.clone(),
                };
                AgentOutput::Spawned(env.call_typed(&req).await?)
            }
            AgentAction::List { include_archived } => {
                let req = ListAgents { include_archived: *include_archived };
                AgentOutput::Listed(env.call_typed(&req).await?)
            }
            AgentAction::ReadTranscript { agent_id, limit, before } => {
                let req = ReadAgentTranscript { agent_id: *agent_id, limit: *limit, before: *before };
                AgentOutput::Transcript(env.call_typed(&req).await?)
            }
        };

        Ok(output)
    }
}
