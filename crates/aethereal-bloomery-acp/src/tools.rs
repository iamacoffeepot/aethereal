//! The fixed tools a session's agent is offered beside its programs, as the agent calls them and reads them back
//! (ADR-0037, Bloomery ADR-0005 §2.4): a stage's two, in a session bound to a project, which list and call whatever the
//! stage offers as it runs, and the colony's three discovery/invocation tools (`list_agents`, `describe_agent`,
//! `call_agent_tool`), in a session bound to a colony agent.

use crate::mail::{AgentToolsWorker, ColonyAgentEntry, ColonySupervisor, ParentActorPath};
use aethereal_bloomery_agent::{AgentLifetime, AgentStatus, CodeSource, format_relative_path};
use aethereal_bloomery_journal::ProjectId;
use aethereal_data::{ActorPath, Budget, Json, KindName, Plain, Str, text};
use aethereal_tools::{ToolAnswered, ToolSheet, ToolSpec};

/// The most bytes writing one offered tool's JSON Schema may take.
const SCHEMA_BYTES: usize = 1 << 20;

/// How many agents `list_agents` lists when its `limit` is left out.
pub const DEFAULT_AGENTS: u32 = 50;
/// The most agents `list_agents` lists.
pub const MOST_AGENTS: u32 = 200;

/// The stage's tools, in the order they are offered.
pub const FIXED_STAGE_TOOL_NAMES: &[&str] = &[ListStageTools::NAME, CallStageTool::NAME];
/// The colony's fixed discovery and invocation tools, in the order they are offered.
pub const FIXED_COLONY_TOOL_NAMES: &[&str] = &[ListAgents::NAME, DescribeAgent::NAME, CallAgentTool::NAME];

/// Formats `path` relative to `supervisor`, falling back to the raw `ActorPath` text when `supervisor` is unset.
#[must_use]
pub fn format_colony_path(supervisor: &ColonySupervisor, path: &ActorPath) -> Str {
    supervisor.path().map_or_else(|| text!("{path}"), |sup| format_relative_path(sup, path))
}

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
    doc = "Lists live agents in the colony with their colony-relative logical `path` (e.g. `human`, `default_agent:1`, \
           `default_agent:1/build_medic:2`), `parent_path`, `crate_name`, `source_file`, `code_source`, status, and \
           tool counts. `parent_path` keeps an agent's direct children, `archetype` the agents of that qualified \
           KindName, and `include_archived` adds the archived ones. At most `limit` are listed (50 when left out, and \
           never more than 200), and `omitted` counts the rest.",
)]
pub struct ListAgents {
    pub parent_path: Option<Str>,
    pub archetype: Option<KindName>,
    pub include_archived: Option<bool>,
    pub limit: Option<u32>,
}

/// The colony's agents, as `list_agents` answers them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.agent_list")]
pub struct AgentList {
    /// Colony-relative logical path of the agent that asked.
    pub self_path: Str,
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
    /// Colony-relative logical path (for example `human`, `default_agent:1`, `default_agent:1/build_medic:2`).
    pub path: Str,
    /// Colony-relative logical path of the direct supervising parent, or empty string for root agents.
    pub parent_path: Str,
    pub archetype: KindName,
    pub label: Str,
    /// Cargo crate name declared in the live `bloomery.agents` manifest.
    pub crate_name: Str,
    /// Repo-relative Rust source file declared in the live `bloomery.agents` manifest.
    pub source_file: Str,
    /// Active code source governing this agent's live WASM bundle.
    pub code_source: CodeSource,
    pub lifetime: AgentLifetime,
    pub status: AgentStatus,
    pub archived: bool,
    /// How many colony-shared tools it offers now.
    pub tool_count: u32,
}

impl AgentSummary {
    /// Builds an [`AgentSummary`] from `entry` relative to `supervisor`.
    #[must_use]
    pub fn of(entry: &ColonyAgentEntry, supervisor: &ColonySupervisor) -> Self {
        let path = format_colony_path(supervisor, &entry.path);
        let parent_path = match &entry.parent_path {
            ParentActorPath::Root => Str::from_static(""),
            ParentActorPath::Parent(parent) => format_colony_path(supervisor, parent),
        };
        Self {
            path,
            parent_path,
            archetype: entry.archetype.clone(),
            label: entry.label.clone(),
            crate_name: entry.crate_name.clone(),
            source_file: entry.source_file.clone(),
            code_source: entry.code_source.clone(),
            lifetime: entry.lifetime,
            status: entry.status,
            archived: entry.archived,
            tool_count: u32::try_from(entry.live_tools().len()).unwrap_or(u32::MAX),
        }
    }
}

impl ColonyAgentEntry {
    /// The colony-shared tools it offers now: none once it is archived, or while no worker serves them.
    pub fn live_tools(&self) -> &[ToolSheet] {
        let is_served = matches!(self.worker, AgentToolsWorker::Active(_));
        if self.archived || !is_served {
            return &[];
        }

        &self.tools
    }
}

/// Asks for one agent and the tools it offers.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.acp.describe_agent")]
#[tool(
    output = AgentDescribed,
    doc = "Inspects one colony agent by colony-relative logical `path` (e.g. `human`, `default_agent:1`), or this \
           agent when `path` is left out, returning its `crate_name`, `source_file`, `code_source`, status, and the \
           colony-shared tools it offers now, each with its input as JSON Schema.",
)]
pub struct DescribeAgent {
    pub path: Option<Str>,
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
    doc = "Invokes a live colony-shared tool offered by a colony agent at colony-relative logical `path` (e.g. \
           `human`, `default_agent:1`), or this agent when `path` is left out. `tool` is its name, and `input` a JSON \
           object of its input schema, `{}` for one of no fields. Answers its output, or the image it answers.",
)]
pub struct CallAgentTool {
    pub path: Option<Str>,
    pub tool: Str,
    pub input: Json,
}

#[cfg(test)]
mod tests {
    use super::{CallAgentTool, CallStageTool, FIXED_COLONY_TOOL_NAMES};
    use aethereal_bloomery_agent::RESERVED_AGENT_TOOL_NAMES;
    use aethereal_data::{Budget, Json, Plain, from_bytes, text};
    use aethereal_tools::{ToolSheet, ToolSpec};

    /// The input of the tool `T` an agent writes as the JSON `arguments`, read as `Mcp` hands it on.
    fn read<T: ToolSpec<Input = T> + Plain>(arguments: &str) -> T {
        let budget = || Budget::new(1 << 20);
        let sheet = ToolSheet::json_spec::<T>();
        let bytes = sheet.input.bytes_of(arguments, &mut budget()).expect("valid JSON");

        from_bytes::<T>(&bytes, &mut budget()).expect("wire bytes decode")
    }

    #[test]
    fn fixed_colony_tool_names_match_reserved_agent_tool_names() {
        // Catches drift between the host MCP fixed colony toolset and the `aethereal-bloomery-agent` reserved set.
        assert_eq!(FIXED_COLONY_TOOL_NAMES, RESERVED_AGENT_TOOL_NAMES);
        assert_eq!(FIXED_COLONY_TOOL_NAMES, &["list_agents", "describe_agent", "call_agent_tool"]);
    }

    #[test]
    fn call_agent_tool_keeps_its_arbitrary_input_json_whole() {
        // Catches a schema or codec mismatch on the `Json` field: an agent's tool input has any shape, and must
        // arrive verbatim as `Json` bytes when `path` is given or left out.
        let of_an_agent = r#"{"path":"default_agent:2","tool":"reset","input":{"budget":10}}"#;
        let input = Json::parse(r#"{"budget":10}"#, &mut Budget::new(1 << 20)).expect("valid JSON");

        assert_eq!(
            read::<CallAgentTool>(of_an_agent),
            CallAgentTool { path: Some(text!("default_agent:2")), tool: text!("reset"), input }
        );

        let of_self = r#"{"tool":"ping","input":{}}"#;
        let empty = Json::empty_object();

        assert_eq!(read::<CallAgentTool>(of_self), CallAgentTool { path: None, tool: text!("ping"), input: empty });
    }

    #[test]
    fn call_stage_tool_keeps_its_arbitrary_input_json_whole() {
        // Catches the same round-trip on the stage's side: nested JSON objects and arrays survive `Mcp`'s decode.
        let call = r#"{"tool":"open","input":{"files":["a.rs","b.rs"],"line":4}}"#;
        let input =
            Json::parse(r#"{"files":["a.rs","b.rs"],"line":4}"#, &mut Budget::new(1 << 20)).expect("valid JSON");

        assert_eq!(read::<CallStageTool>(call), CallStageTool { tool: text!("open"), input });
    }
}
