//! The fixed tools of a session (ADR-0037, Bloomery ADR-0005 §2.4): what each does when the agent calls it, answered
//! from what the session knows of its stage and colony, or forwarded to the actor that serves it and answered when that
//! one does.

use super::colony::PendingColonyCall;
use super::stage_tools::PendingStageCall;
use super::{AcpSession, ColonyMailCalling, ColonySpawnCalling, ProxiedToolCalling};
use crate::mail::{AgentToolsWorker, ColonySendMail, ColonySpawnAgent, ColonyWorker, SessionStage, StageToolsWorker};
use crate::tools::{
    AgentDescribed, AgentList, AgentSummary, CallAgentTool, CallStageTool, DEFAULT_AGENTS, DescribeAgent, ListAgents,
    ListStageTools, MOST_AGENTS, OfferedTool, SendAgentMail, SpawnAgent, StageToolList,
};
use aethereal_actor::{Bytes, Fault, ProtocolRef, Reply, Turn};
use aethereal_bloomery_agent::{AgentLifetime, AgentMail, DefaultAgent, InitialPrompt, Recipient, SpawnAgentSpec};
use aethereal_bloomery_journal::AgentId;
use aethereal_data::{Bound, Budget, Json, Kind, Str, text, to_bytes};
use aethereal_tools::{Call, Called, Caller, Output, ToolAnswer, ToolError, ToolSheet, Tooling, tools};
use core::time::Duration;

/// The most bytes reading one call's input, or one walk between JSON and bytes, may take.
const CODEC_BYTES: usize = 1 << 20;

/// How long a call forwarded to another actor waits for its answer.
pub const FORWARDED_CALL_TIMEOUT: Duration = Duration::from_secs(15);

/// Why a colony's tool is refused in a session no colony agent runs in.
const UNBOUND: Str = Str::from_static("this session is not bound to a colony agent");
/// Why mail and spawns are refused while nothing routes them.
const NO_DISPATCHER: Str = Str::from_static("no active colony dispatcher is registered");

#[tools(async)]
impl AcpSession {
    /// The stage's tools as they stand, but those whose names the session's own hide.
    #[tool(spec, input_bytes = CODEC_BYTES)]
    fn list_stage_tools(&self, _: ListStageTools) -> StageToolList {
        let SessionStage::Project(project) = self.stage_scope else {
            return StageToolList { project_id: None, revision: 0, tools: Vec::new() };
        };
        let tools = self.live_stage_tools().filter_map(OfferedTool::of).collect();

        StageToolList { project_id: Some(project), revision: self.stage_tools.revision, tools }
    }

    /// Converts the input by the sheet of the stage's tool, and forwards the call to the stage.
    #[tool(spec, input_bytes = CODEC_BYTES)]
    fn call_stage_tool(
        &mut self,
        call: CallStageTool,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let CallStageTool { tool, input } = call;
        let SessionStage::Project(project) = self.stage_scope else {
            return Ok(refused(text!("this session is not bound to a stage")));
        };
        let StageToolsWorker::Active(worker) = self.stage_tools.worker else {
            return Ok(refused(text!("stage `{project}` has no active stage tools")));
        };
        let Some(sheet) = self.stage_tools.tools.iter().find(|sheet| sheet.name == tool).cloned() else {
            return Ok(refused(text!("stage `{project}` offers no tool `{tool}`")));
        };
        let input = match offered_input(&sheet, &input, turn) {
            Ok(input) => input,
            Err(why) => return Ok(refused(why)),
        };

        self.forward_stage_call(worker, Call { tool, input, caller }, StageRoute::Bridged(sheet.output), turn)
    }

    #[tool(spec, input_bytes = CODEC_BYTES)]
    fn list_agents(&self, list: ListAgents) -> Result<AgentList, ToolError> {
        let self_agent_id = self.colony_scope.agent().ok_or(UNBOUND)?;
        let ListAgents { parent_id, archetype, include_archived, limit } = list;
        let includes_archived = include_archived.unwrap_or(false);
        let most = usize::try_from(limit.unwrap_or(DEFAULT_AGENTS).min(MOST_AGENTS)).unwrap_or(usize::MAX);

        let mut asked = self.colony_snapshot.agents.iter().filter(|entry| {
            let is_shown = includes_archived || !entry.archived;
            let is_child = parent_id.is_none_or(|parent| entry.parent == Some(parent));
            let is_of_archetype = archetype.as_ref().is_none_or(|archetype| entry.archetype == *archetype);

            is_shown && is_child && is_of_archetype
        });
        let agents = asked.by_ref().take(most).map(AgentSummary::of).collect();
        let omitted = u32::try_from(asked.count()).unwrap_or(u32::MAX);

        Ok(AgentList { self_agent_id, revision: self.colony_snapshot.revision, agents, omitted })
    }

    #[tool(spec, input_bytes = CODEC_BYTES)]
    fn describe_agent(&self, describe: DescribeAgent) -> Result<AgentDescribed, ToolError> {
        let caller = self.colony_scope.agent().ok_or(UNBOUND)?;
        let target = describe.agent_id.unwrap_or(caller);
        let entry = self.colony_snapshot.agent(target).ok_or_else(|| unknown(target))?;
        let tools = entry.live_tools().iter().filter_map(OfferedTool::of).collect();

        Ok(AgentDescribed { agent: AgentSummary::of(entry), tools })
    }

    /// Converts the input by the sheet of the agent's tool, and forwards the call to the agent.
    #[tool(spec, input_bytes = CODEC_BYTES)]
    fn call_agent_tool(
        &mut self,
        call: CallAgentTool,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let CallAgentTool { agent_id, tool, input } = call;
        let Some(caller_agent) = self.colony_scope.agent() else {
            return Ok(refused(UNBOUND));
        };
        let target = agent_id.unwrap_or(caller_agent);
        let Some(entry) = self.colony_snapshot.agent(target) else {
            return Ok(refused(unknown(target)));
        };
        if entry.archived {
            return Ok(refused(text!("colony agent {target} is archived")));
        }
        let AgentToolsWorker::Active(worker) = entry.worker else {
            return Ok(refused(text!("colony agent {target} has no active tool worker")));
        };
        let Some(sheet) = entry.tools.iter().find(|sheet| sheet.name == tool).cloned() else {
            return Ok(refused(text!("colony agent {target} offers no tool `{tool}`")));
        };
        let input = match offered_input(&sheet, &input, turn) {
            Ok(input) => input,
            Err(why) => return Ok(refused(why)),
        };

        let number = self.number();
        let (held, later) = turn.hold();
        let due = turn.now() + FORWARDED_CALL_TIMEOUT;
        let forwarded = Call { tool: tool.clone(), input, caller };
        turn.to(worker).within(due).ask(&forwarded, &ProxiedToolCalling::Colony { number })?;
        self.colony_calls.insert(number, PendingColonyCall::Tool { held, target, tool, output: sheet.output });

        Ok(Reply::Later(later))
    }

    /// Hands the mail to the colony, which routes it.
    #[tool(spec, input_bytes = CODEC_BYTES)]
    fn send_mail(&mut self, mail: SendAgentMail, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let SendAgentMail { to_human, agent_id, body } = mail;
        let Some(sender) = self.colony_scope.agent() else {
            return Ok(refused(UNBOUND));
        };
        let recipient = match (to_human.unwrap_or(false), agent_id) {
            (true, None) => Recipient::Human,
            (false, Some(agent)) => Recipient::Agent(agent),
            (true, Some(_)) => {
                return Ok(refused(text!("`send_mail` cannot set both `to_human: true` and `agent_id`")));
            }
            (false, None) => {
                return Ok(refused(text!("`send_mail` requires either `to_human: true` or a numeric `agent_id`")));
            }
        };
        let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher else {
            return Ok(refused(NO_DISPATCHER));
        };

        let sent_at_millis = turn.now().nanos() / 1_000_000;
        let mail = AgentMail::new(Recipient::Agent(sender), body).at_millis(sent_at_millis);
        let number = self.number();
        let (held, later) = turn.hold();
        let due = turn.now() + FORWARDED_CALL_TIMEOUT;
        let request = ColonySendMail { sender, recipient, mail };
        turn.to(dispatcher).within(due).ask(&request, &ColonyMailCalling { number })?;
        self.colony_calls.insert(number, PendingColonyCall::SendMail { held });

        Ok(Reply::Later(later))
    }

    /// Asks the colony for the agent, under the one that calls.
    #[tool(spec, input_bytes = CODEC_BYTES)]
    fn spawn_agent(&mut self, spawn: SpawnAgent, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let SpawnAgent { label, archetype, lifetime, initial_prompt } = spawn;
        let Some(parent) = self.colony_scope.agent() else {
            return Ok(refused(UNBOUND));
        };
        if label.trim().is_empty() {
            return Ok(refused(text!("`spawn_agent` requires a non-empty `label`")));
        }
        let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher else {
            return Ok(refused(NO_DISPATCHER));
        };

        let archetype = archetype.unwrap_or(DefaultAgent::NAME);
        let lifetime = lifetime.unwrap_or(AgentLifetime::Ephemeral);
        let number = self.number();
        let (held, later) = turn.hold();
        let due = turn.now() + FORWARDED_CALL_TIMEOUT;
        let initial_prompt = initial_prompt.map_or(InitialPrompt::None, InitialPrompt::Text);
        let request = ColonySpawnAgent { parent, spec: SpawnAgentSpec { archetype, label, lifetime, initial_prompt } };
        turn.to(dispatcher).within(due).ask(&request, &ColonySpawnCalling { number })?;
        self.colony_calls.insert(number, PendingColonyCall::SpawnAgent { held });

        Ok(Reply::Later(later))
    }
}

/// How a call reached the stage, which says how the agent reads its answer.
#[derive(Bound)]
pub enum StageRoute {
    /// By the tool's own name: the answer is the tool's own.
    Direct,
    /// Through `call_stage_tool`, for a tool of this output: the answer is a [`ToolAnswer`].
    Bridged(Output),
}

impl AcpSession {
    /// The sheets of the stage's fixed tools.
    pub(super) fn stage_bridge_sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::json_spec::<ListStageTools>(), ToolSheet::json_spec::<CallStageTool>()]
    }

    /// The sheets of the colony's fixed tools.
    pub(super) fn colony_sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json_spec::<ListAgents>(),
            ToolSheet::json_spec::<DescribeAgent>(),
            ToolSheet::json_spec::<CallAgentTool>(),
            ToolSheet::json_spec::<SendAgentMail>(),
            ToolSheet::json_spec::<SpawnAgent>(),
        ]
    }

    /// Forwards `call` to the stage's `worker`, answered as `route` says once the stage answers.
    pub(super) fn forward_stage_call(
        &mut self,
        worker: ProtocolRef<Tooling>,
        call: Call,
        route: StageRoute,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let number = self.number();
        let (held, later) = turn.hold();
        let due = turn.now() + FORWARDED_CALL_TIMEOUT;
        turn.to(worker).within(due).ask(&call, &ProxiedToolCalling::Stage { number })?;
        self.stage_calls.insert(number, PendingStageCall { held, tool: call.tool, route });

        Ok(Reply::Later(later))
    }

    /// The number of the next call it keeps.
    const fn number(&mut self) -> u64 {
        let number = self.next;
        self.next = self.next.saturating_add(1);

        number
    }
}

/// What the agent is answered of a forwarded call of `tool`, whose sheet says it answers with `output`, and which
/// answered `bytes`.
pub fn bridged(tool: &Str, output: &Output, bytes: &Bytes, turn: &mut Turn<'_, AcpSession>) -> Result<Called, Fault> {
    let Some(output) = output.json(turn.read(bytes), &mut Budget::new(CODEC_BYTES)) else {
        return Ok(Called::Refused(text!("tool `{tool}` answered what is not of its output schema")));
    };
    let answer = to_bytes(&ToolAnswer { output })?;

    Ok(Called::output(turn, answer))
}

/// `input` as the bytes a call of `sheet`'s tool takes, put as a blob; or why it is refused.
fn offered_input(sheet: &ToolSheet, input: &Json, turn: &mut Turn<'_, AcpSession>) -> Result<Bytes, Str> {
    let bytes = sheet
        .input
        .bytes_of(input.as_str(), &mut Budget::new(CODEC_BYTES))
        .map_err(|why| text!("the input is not of `{}`'s input schema: {why}", sheet.name))?;

    turn.put(bytes).map_err(|_| text!("the engine had no room to hold the tool's input"))
}

/// The refusal of an agent the colony has not.
fn unknown(agent: AgentId) -> Str {
    text!("unknown colony agent {agent}")
}

/// A call refused at once, because of `why`.
const fn refused(why: Str) -> Reply<Called> {
    Reply::Now(Called::Refused(why))
}
