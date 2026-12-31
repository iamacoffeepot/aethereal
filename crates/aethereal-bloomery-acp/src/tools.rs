//! The fixed tools a session's agent is offered beside its programs, as the agent calls them and reads them back
//! (ADR-0037, Bloomery ADR-0005 §2.4): a stage's two, in a session bound to a project, which list and call whatever the
//! stage offers as it runs, and the colony's five, in a session bound to a colony agent.

use crate::mail::{AgentToolsWorker, ColonyAgentEntry};
use aethereal_bloomery_agent::{AgentLifetime, AgentStatus};
use aethereal_bloomery_journal::{AgentId, ProjectId};
use aethereal_data::{Budget, Json, KindName, Plain, Str};
use aethereal_tools::{Done, ToolAnswered, ToolSheet, ToolSpec};

/// The most bytes writing one offered tool's JSON Schema may take.
const SCHEMA_BYTES: usize = 1 << 20;

/// How many agents `list_agents` lists when its `limit` is left out.
pub const DEFAULT_AGENTS: u32 = 50;
/// The most agents `list_agents` lists.
pub const MOST_AGENTS: u32 = 200;

/// The stage's tools, in the order they are offered.
pub const FIXED_STAGE_TOOL_NAMES: &[&str] = &[ListStageTools::NAME, CallStageTool::NAME];
/// The colony's tools, in the order they are offered.
pub const FIXED_COLONY_TOOL_NAMES: &[&str] =
    &[ListAgents::NAME, DescribeAgent::NAME, CallAgentTool::NAME, SendAgentMail::NAME, SpawnAgent::NAME];

/// Asks for the tools the session's stage offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.list_stage_tools")]
#[tool(
    output = StageToolList,
    doc = "Lists live tools currently offered by the active stage bound to this chat session, each with its input as \
           JSON Schema.",
)]
pub struct ListStageTools {}

/// What the session's stage offers, as `list_stage_tools` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.stage_tool_list")]
pub struct StageToolList {
    /// The project whose stage it is: none for a session bound to no stage.
    pub project_id: Option<ProjectId>,
    /// Which offer of the stage's this is, counting each reload.
    pub revision: u64,
    /// The tools, in the order the stage offers them: none when no stage runs.
    pub tools: Vec<OfferedTool>,
}

/// Calls the tool `tool` of the session's stage.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.call_stage_tool")]
#[tool(
    output = ToolAnswered,
    doc = "Invokes a live tool currently offered by this chat session's bound stage. `tool` is its name, and `input` a \
           JSON object of its input schema, `{}` for one of no fields. Answers its output, or the image it answers.",
)]
pub struct CallStageTool {
    pub tool: Str,
    pub input: Json,
}

/// A tool a stage or an agent offers, as an agent reads it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.offered_tool")]
pub struct OfferedTool {
    pub name: Str,
    pub description: Str,
    /// The JSON Schema of its input.
    pub input_schema: Json,
}

impl OfferedTool {
    /// The tool of `sheet`: none when its input has no JSON Schema, being too deep or too large.
    pub fn of(sheet: &ToolSheet) -> Option<Self> {
        let input_schema = sheet.input.json_schema(&mut Budget::new(SCHEMA_BYTES)).ok()?;

        Some(Self { name: sheet.name.clone(), description: sheet.description.clone(), input_schema })
    }
}

// What `list_agents` says of its `limit` names both as numbers.
const _: () = assert!(DEFAULT_AGENTS == 50 && MOST_AGENTS == 200);

/// Asks for the colony's agents.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.list_agents")]
#[tool(
    output = AgentList,
    doc = "Lists live agents in the colony with their numeric AgentId, hierarchy, status, and tool counts, in the order \
           of their ids. `parent_id` keeps an agent's direct children, `archetype` the agents of that qualified \
           KindName, and `include_archived` adds the archived ones. At most `limit` are listed (50 when left out, and \
           never more than 200), and `omitted` counts the rest.",
)]
pub struct ListAgents {
    pub parent_id: Option<AgentId>,
    pub archetype: Option<KindName>,
    pub include_archived: Option<bool>,
    pub limit: Option<u32>,
}

/// The colony's agents, as `list_agents` answers them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.agent_list")]
pub struct AgentList {
    /// The agent that asked.
    pub self_agent_id: AgentId,
    /// Which state of the colony this is.
    pub revision: u64,
    pub agents: Vec<AgentSummary>,
    /// How many more there are of those asked for.
    pub omitted: u32,
}

/// One agent of the colony, as an agent reads it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.agent_summary")]
pub struct AgentSummary {
    pub agent_id: AgentId,
    /// The agent that spawned it: none for a root agent.
    pub parent_id: Option<AgentId>,
    /// How far beneath a root agent it is.
    pub depth: u16,
    pub archetype: KindName,
    pub label: Str,
    pub lifetime: AgentLifetime,
    pub status: AgentStatus,
    pub archived: bool,
    /// How many tools it offers now.
    pub tool_count: u32,
}

impl AgentSummary {
    /// The agent `entry` is of.
    pub fn of(entry: &ColonyAgentEntry) -> Self {
        Self {
            agent_id: entry.agent_id,
            parent_id: entry.parent,
            depth: entry.depth,
            archetype: entry.archetype.clone(),
            label: entry.label.clone(),
            lifetime: entry.lifetime,
            status: entry.status,
            archived: entry.archived,
            tool_count: u32::try_from(entry.live_tools().len()).unwrap_or(u32::MAX),
        }
    }
}

impl ColonyAgentEntry {
    /// The tools it offers now: none once it is archived, or while no worker serves them.
    pub fn live_tools(&self) -> &[ToolSheet] {
        let is_served = matches!(self.worker, AgentToolsWorker::Active(_));
        if self.archived || !is_served {
            return &[];
        }

        &self.tools
    }
}

/// Asks for one agent and the tools it offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.describe_agent")]
#[tool(
    output = AgentDescribed,
    doc = "Inspects one colony agent by numeric AgentId, this agent when `agent_id` is left out, and returns the tools \
           it offers now, each with its input as JSON Schema.",
)]
pub struct DescribeAgent {
    pub agent_id: Option<AgentId>,
}

/// An agent and the tools it offers, as `describe_agent` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.agent_described")]
pub struct AgentDescribed {
    pub agent: AgentSummary,
    pub tools: Vec<OfferedTool>,
}

/// Calls the tool `tool` of an agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.call_agent_tool")]
#[tool(
    output = ToolAnswered,
    doc = "Invokes a live tool offered by a colony agent, this agent when `agent_id` is left out. `tool` is its name, \
           and `input` a JSON object of its input schema, `{}` for one of no fields. Answers its output, or the image \
           it answers.",
)]
pub struct CallAgentTool {
    pub agent_id: Option<AgentId>,
    pub tool: Str,
    pub input: Json,
}

/// Mails `body` to an agent, or to the human.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.send_agent_mail")]
#[tool(
    name = "send_mail",
    output = Done,
    doc = "Sends asynchronous colony mail, the concise prose `body`, to the agent of the numeric `agent_id`, or to the \
           human with `to_human` true. One of the two is required, and not both.",
)]
pub struct SendAgentMail {
    pub to_human: Option<bool>,
    pub agent_id: Option<AgentId>,
    pub body: Str,
}

/// Spawns an agent under the one that asks.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.spawn_agent")]
#[tool(
    output = SpawnedAgent,
    doc = "Spawns a child agent under the calling agent, bounded by max_depth. `label` is its display label; \
           `archetype` the qualified KindName of its `#[agent]` actor, DefaultAgent when left out; `lifetime` is \
           `Ephemeral` unless it is `Persistent`; and `initial_prompt` is delivered to it once it has started.",
)]
pub struct SpawnAgent {
    pub label: Str,
    pub archetype: Option<KindName>,
    pub lifetime: Option<AgentLifetime>,
    pub initial_prompt: Option<Str>,
}

/// The agent spawned, as `spawn_agent` answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.spawned_agent")]
pub struct SpawnedAgent {
    pub agent_id: AgentId,
    pub depth: u16,
    pub lifetime: AgentLifetime,
}

#[cfg(test)]
mod tests {
    use super::{CallAgentTool, CallStageTool, FIXED_COLONY_TOOL_NAMES};
    use aethereal_bloomery_agent::RESERVED_AGENT_TOOL_NAMES;
    use aethereal_bloomery_journal::AgentId;
    use aethereal_data::{Budget, Json, Plain, from_bytes, text};
    use aethereal_tools::{ToolSheet, ToolSpec};

    /// The input of the tool `T` an agent writes as the JSON `arguments`, read as `Mcp` hands it on.
    fn read<T: ToolSpec<Input = T> + Plain>(arguments: &str) -> T {
        let budget = &mut Budget::new(1 << 16);
        let bytes = ToolSheet::json_spec::<T>().input.bytes_of(arguments, budget).expect("arguments of its schema");

        from_bytes(&bytes, budget).expect("bytes of its kind")
    }

    #[test]
    fn the_colony_s_tools_are_the_names_no_agent_may_offer() {
        // Catches a tool added or renamed here and left free for an agent to offer, whose own would then be hidden
        // behind the colony's.
        assert_eq!(FIXED_COLONY_TOOL_NAMES, RESERVED_AGENT_TOOL_NAMES);
    }

    #[test]
    fn a_call_s_input_is_written_as_the_other_tool_s_own_object() {
        // Catches `input` made optional, which JSON writes in an array of one (ADR-0007), so an agent that writes the
        // object the tool takes is refused.
        let arguments = r#"{"tool":"reset","input":{"budget":10}}"#;
        let input = Json::parse(r#"{"budget":10}"#, &mut Budget::new(1 << 10)).expect("the text is JSON");
        let of_an_agent = r#"{"agent_id":2,"tool":"reset","input":{"budget":10}}"#;

        assert_eq!(read::<CallStageTool>(arguments), CallStageTool { tool: text!("reset"), input: input.clone() });
        assert_eq!(
            read::<CallAgentTool>(of_an_agent),
            CallAgentTool { agent_id: Some(AgentId::new(2)), tool: text!("reset"), input }
        );
    }
}
