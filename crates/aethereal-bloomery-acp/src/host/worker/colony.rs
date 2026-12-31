//! Fixed LLM colony tool bridge for one [`AcpSession`] worker (Bloomery ADR-0005 §2.4).
//!
//! Exposes the five fixed colony tools (`list_agents`, `describe_agent`, `call_agent_tool`, `send_mail`, and
//! `spawn_agent`) to colony-bound ACP sessions without bloating their `Mcp` schemas when agents spawn, update, or
//! hot-reload. Proxies `call_agent_tool` directly to each live agent actor's `Tooling` endpoint and routes
//! `send_mail` / `spawn_agent` through the host colony runtime's [`ColonyDispatcher`](crate::ColonyDispatcher).

use super::{AcpSession, ColonyMailCalling, ColonySpawnCalling, Link, Offering, ProxiedToolCalling, Turning};
use crate::mail::{
    AgentToolsWorker, ApplyColonySnapshot, ApplySessionColony, CALL_AGENT_TOOL_NAME, ColonyAgentEntry,
    ColonyAgentSpawned, ColonyMailSent, ColonySendMail, ColonySpawnAgent, ColonyWorker, DESCRIBE_AGENT_TOOL_NAME,
    FIXED_COLONY_TOOL_NAMES, LIST_AGENTS_TOOL_NAME, SEND_MAIL_TOOL_NAME, SPAWN_AGENT_TOOL_NAME,
};
use aethereal_actor::{Answered, Bytes, Fault, Held, Level, ProtocolRef, Reply, Turn, path};
use aethereal_bloomery_agent::{AgentLifetime, AgentMail, AgentStatus, DefaultAgent, Recipient, SpawnAgentSpec};
use aethereal_bloomery_journal::AgentId;
use aethereal_data::{
    Bound, Budget, Json, JsonValue, JsonView, Kind, KindName, Plain, Str, read_json, text, to_json, write_json_string,
};
use aethereal_mcp::Mcp;
use aethereal_tools::{Call, Called, Caller, OfferScoped, Offered, Output, ToolSheet, Tooling, WithdrawScoped};
use core::mem;
use core::str;
use core::time::Duration;

/// Maximum bytes budgeted when encoding or decoding JSON for one colony tool call or schema listing.
const COLONY_CODEC_BUDGET_BYTES: usize = 1 << 20;

/// Maximum time an [`AcpSession`] waits for a colony agent tool or dispatcher call to answer.
const COLONY_CALL_TIMEOUT_MILLIS: u64 = 15_000;

/// Whether the five fixed colony tools are currently offered in `Mcp` for this session's scope.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_tools_state")]
pub enum ColonyToolsState {
    #[default]
    Unoffered,
    Offered,
}

/// Synchronization state machine for offering or withdrawing the fixed colony tools on `Mcp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_sync_state")]
pub enum ColonySyncState {
    #[default]
    Idle,
    /// A colony binding update arrived while initial `OfferScoped` was in flight and must sync once it settles.
    Dirty,
    /// A colony `OfferScoped` is currently in flight with no newer updates queued.
    InFlight,
    /// A colony `OfferScoped` is currently in flight and another binding update arrived that must sync right after.
    InFlightDirty,
}

/// One in-flight colony tool call proxied from `Mcp` to a live agent actor or the host [`ColonyDispatcher`](crate::ColonyDispatcher).
#[derive(Bound)]
#[kind(name = "bloomery.acp.pending_colony_call")]
pub enum PendingColonyCall {
    /// Proxied `call_agent_tool` awaiting `Called` from the target agent's `Tooling` worker.
    Tool { held: Held<Called>, target: AgentId, tool: Str, output: Output },
    /// Proxied `send_mail` awaiting [`ColonyMailSent`] from [`ColonyDispatcher`](crate::ColonyDispatcher).
    SendMail { held: Held<Called> },
    /// Proxied `spawn_agent` awaiting [`ColonyAgentSpawned`] from [`ColonyDispatcher`](crate::ColonyDispatcher).
    SpawnAgent { held: Held<Called> },
}

impl PendingColonyCall {
    /// Extracts the held `Mcp` reply handle so the call can be refused cleanly on shutdown or rebind.
    pub fn into_held(self) -> Held<Called> {
        match self {
            Self::Tool { held, .. } | Self::SendMail { held } | Self::SpawnAgent { held } => held,
        }
    }
}

impl AcpSession {
    /// Collects the five fixed colony [`ToolSheet`]s to include in the initial `Mcp` offer when colony-bound.
    pub fn initial_colony_tool_sheets(&self) -> (Vec<ToolSheet>, bool) {
        if !self.colony_scope.is_bound() {
            return (Vec::new(), false);
        }

        (fixed_colony_tool_sheets(), true)
    }

    /// Updates this session's bound colony agent identity and snapshot, syncing the fixed colony tools to `Mcp`.
    pub fn apply_session_colony(&mut self, apply: ApplySessionColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let changed = self.colony_scope != apply.colony;
        if changed {
            self.fail_colony_calls(&text!("the session switched to a different colony agent"), turn)?;
        }

        self.colony_scope = apply.colony;
        if self.colony_scope.is_bound() {
            self.colony_snapshot = apply.snapshot;
        } else {
            self.colony_snapshot = crate::mail::ColonySnapshot::default();
        }

        self.sync_colony_tools_to_mcp(turn)
    }

    /// Updates this worker's in-memory colony snapshot without churning `Mcp` tool schemas.
    pub fn apply_colony_snapshot(&mut self, apply: ApplyColonySnapshot) -> Result<(), Fault> {
        if !self.colony_scope.is_bound() {
            return Ok(());
        }
        if apply.snapshot.revision < self.colony_snapshot.revision {
            return Ok(());
        }

        self.colony_snapshot = apply.snapshot;
        Ok(())
    }

    /// Synchronizes the five fixed colony tools with `Mcp` when colony binding changes mid-session.
    pub fn sync_colony_tools_to_mcp(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.tools_offered {
            if matches!(self.link, Link::Offering { .. }) {
                self.colony_sync = ColonySyncState::Dirty;
            }
            return Ok(());
        }
        if matches!(self.colony_sync, ColonySyncState::InFlight | ColonySyncState::InFlightDirty) {
            self.colony_sync = ColonySyncState::InFlightDirty;
            return Ok(());
        }
        self.colony_sync = ColonySyncState::Idle;

        let want_colony = self.colony_scope.is_bound();
        let has_colony = self.colony_tools == ColonyToolsState::Offered;
        let worker = turn.me().protocol::<Tooling>();
        if has_colony && !want_colony {
            for name in FIXED_COLONY_TOOL_NAMES {
                let withdraw = WithdrawScoped { scope: self.scope, tool: Str::from_static(name), worker };
                turn.to(path::<Mcp>(())).send(&withdraw)?;
            }
            self.colony_tools = ColonyToolsState::Unoffered;
            return Ok(());
        }

        if !has_colony && want_colony {
            self.colony_sync = ColonySyncState::InFlight;
            let offer = OfferScoped { scope: self.scope, tools: fixed_colony_tool_sheets(), worker };
            turn.to(path::<Mcp>(())).ask(&offer, &Offering::ColonySync)?;
        }

        Ok(())
    }

    /// Completes an in-flight colony tool offer with `Mcp` and reruns once if another binding update arrived in flight.
    pub fn take_colony_sync_offered(
        &mut self,
        answered: &Answered<Offered>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let rerun = self.colony_sync == ColonySyncState::InFlightDirty;
        self.colony_sync = ColonySyncState::Idle;

        match answered {
            Answered::Yes(Offered::Yes) => {
                self.colony_tools = ColonyToolsState::Offered;
            }
            Answered::Yes(refused) => {
                turn.log(
                    Level::Warn,
                    format_args!("Mcp refused fixed colony tools for session {}: {refused:?}", self.opened.session),
                );
            }
            Answered::No(unanswered) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Mcp did not answer fixed colony tools for session {}: {unanswered:?}",
                        self.opened.session
                    ),
                );
            }
        }

        if rerun {
            return self.sync_colony_tools_to_mcp(turn);
        }

        Ok(())
    }

    /// Dispatches any of the five fixed colony tools, returning `Ok(None)` for non-colony tools.
    pub fn try_take_colony_call(
        &mut self,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Option<Reply<Called>>, Fault> {
        let tool = call.tool.as_str();
        if !FIXED_COLONY_TOOL_NAMES.contains(&tool) {
            return Ok(None);
        }
        if self.turning == Turning::Ending {
            return Ok(Some(Reply::Now(Called::Refused(text!("the session is ending")))));
        }

        let Some(caller_agent) = self.colony_scope.agent() else {
            return Ok(Some(Reply::Now(Called::Refused(Str::from_static(
                "this session is not bound to a colony agent",
            )))));
        };

        let reply = match tool {
            LIST_AGENTS_TOOL_NAME => self.handle_list_agents(caller_agent, call, turn),
            DESCRIBE_AGENT_TOOL_NAME => self.handle_describe_agent(caller_agent, call, turn),
            CALL_AGENT_TOOL_NAME => self.handle_call_agent_tool(caller_agent, call, turn)?,
            SEND_MAIL_TOOL_NAME => self.handle_send_mail(caller_agent, call, turn)?,
            SPAWN_AGENT_TOOL_NAME => self.handle_spawn_agent(caller_agent, call, turn)?,
            _ => return Ok(None),
        };

        Ok(Some(reply))
    }

    /// Answers an in-flight `call_agent_tool` once the target agent's `Tooling` actor replies or times out.
    pub fn take_colony_tool_answered(
        &mut self,
        number: u64,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingColonyCall::Tool { held, target, tool, output }) = self.colony_calls.remove(&number) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::No(unanswered) => {
                Called::Refused(text!("agent {target} tool `{tool}` did not answer: {unanswered:?}"))
            }
            Answered::Yes(Called::Refused(reason)) => Called::Refused(reason),
            Answered::Yes(Called::Image { png, text }) => Called::Image { png, text },
            Answered::Yes(Called::Output(bytes)) => bridge_colony_output(target, &tool, &output, &bytes, turn),
        };

        turn.answer(held, &reply)?;
        self.finish(turn)
    }

    /// Answers an in-flight `send_mail` once [`ColonyDispatcher`](crate::ColonyDispatcher) replies or times out.
    pub fn take_colony_mail_answered(
        &mut self,
        number: u64,
        answered: Answered<ColonyMailSent>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingColonyCall::SendMail { held }) = self.colony_calls.remove(&number) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::No(unanswered) => Called::Refused(text!("colony mail delivery did not answer: {unanswered:?}")),
            Answered::Yes(ColonyMailSent::Refused { reason }) => Called::Refused(reason),
            Answered::Yes(ColonyMailSent::Delivered) => Called::output(turn, br#"{"delivered":true}"#.to_vec()),
        };

        turn.answer(held, &reply)?;
        self.finish(turn)
    }

    /// Answers an in-flight `spawn_agent` once [`ColonyDispatcher`](crate::ColonyDispatcher) replies or times out.
    pub fn take_colony_spawn_answered(
        &mut self,
        number: u64,
        answered: Answered<ColonyAgentSpawned>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingColonyCall::SpawnAgent { held }) = self.colony_calls.remove(&number) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::No(unanswered) => Called::Refused(text!("colony spawn did not answer: {unanswered:?}")),
            Answered::Yes(ColonyAgentSpawned::Refused { reason }) => Called::Refused(reason),
            Answered::Yes(ColonyAgentSpawned::Spawned { agent_id, depth, lifetime }) => {
                let lifetime_label = lifetime_wire_label(lifetime);
                let json =
                    format!(r#"{{"agent_id":{},"depth":{depth},"lifetime":"{lifetime_label}"}}"#, agent_id.raw());
                Called::output(turn, json.into_bytes())
            }
        };

        turn.answer(held, &reply)?;
        self.finish(turn)
    }

    /// Refuses every in-flight colony call with `reason`.
    pub fn fail_colony_calls(&mut self, reason: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for (_, pending) in mem::take(&mut self.colony_calls) {
            turn.answer(pending.into_held(), &Called::Refused(reason.clone()))?;
        }

        Ok(())
    }

    fn handle_list_agents(&self, caller: AgentId, call: &Call, turn: &mut Turn<'_, Self>) -> Reply<Called> {
        let tree = match parse_json_object(turn.read(&call.input), LIST_AGENTS_TOOL_NAME) {
            Ok(tree) => tree,
            Err(reason) => return Reply::Now(Called::Refused(reason)),
        };
        let root = JsonView::root(&tree);

        let parent_filter = match optional_agent_id(&root, "parent_id", LIST_AGENTS_TOOL_NAME) {
            Ok(parent) => parent,
            Err(reason) => return Reply::Now(Called::Refused(reason)),
        };

        let archetype_filter = match root.field("archetype") {
            None => None,
            Some(field) if matches!(field.value(), JsonValue::Null) => None,
            Some(field) => match field.text() {
                Some(name) if !name.is_empty() => Some(name),
                _ => {
                    return Reply::Now(Called::Refused(Str::from_static(
                        "`list_agents` field `archetype` must be a non-empty string",
                    )));
                }
            },
        };

        let include_archived = match root.field("include_archived") {
            None => false,
            Some(field) if matches!(field.value(), JsonValue::Null) => false,
            Some(field) => match field.boolean() {
                Some(flag) => flag,
                None => {
                    return Reply::Now(Called::Refused(Str::from_static(
                        "`list_agents` field `include_archived` must be a boolean",
                    )));
                }
            },
        };

        let mut out = String::new();
        out.push_str(r#"{"self_agent_id":"#);
        out.push_str(&caller.raw().to_string());
        out.push_str(r#","revision":"#);
        out.push_str(&self.colony_snapshot.revision.to_string());
        out.push_str(r#","agents":["#);

        let mut first = true;
        for entry in &self.colony_snapshot.agents {
            if entry.archived && !include_archived {
                continue;
            }
            if let Some(parent) = parent_filter {
                if entry.parent != Some(parent) {
                    continue;
                }
            }
            if let Some(archetype) = archetype_filter {
                if entry.archetype.as_str() != archetype {
                    continue;
                }
            }

            if !first {
                out.push(',');
            }
            first = false;
            write_agent_summary_json(entry, &mut out);
        }

        out.push_str("]}");
        Reply::Now(Called::output(turn, out.into_bytes()))
    }

    fn handle_describe_agent(&self, caller: AgentId, call: &Call, turn: &mut Turn<'_, Self>) -> Reply<Called> {
        let tree = match parse_json_object(turn.read(&call.input), DESCRIBE_AGENT_TOOL_NAME) {
            Ok(tree) => tree,
            Err(reason) => return Reply::Now(Called::Refused(reason)),
        };
        let root = JsonView::root(&tree);

        let requested = match optional_agent_id(&root, "agent_id", DESCRIBE_AGENT_TOOL_NAME) {
            Ok(id) => id,
            Err(reason) => return Reply::Now(Called::Refused(reason)),
        };
        let target = requested.unwrap_or(caller);

        let Some(entry) = self.colony_snapshot.agents.iter().find(|item| item.agent_id == target) else {
            return Reply::Now(Called::Refused(text!("unknown colony agent {target}")));
        };

        let mut out = String::new();
        out.push('{');
        write_agent_fields_json(entry, &mut out);
        out.push_str(r#","tools":["#);

        let active = matches!(entry.worker, AgentToolsWorker::Active(_)) && !entry.archived;
        if active {
            let mut first = true;
            for sheet in &entry.tools {
                let mut budget = Budget::new(COLONY_CODEC_BUDGET_BYTES);
                let Ok(schema) = sheet.input.json_schema(&mut budget) else {
                    continue;
                };
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str(r#"{"name":"#);
                write_json_string(sheet.name.as_str(), &mut out);
                out.push_str(r#","description":"#);
                write_json_string(sheet.description.as_str(), &mut out);
                out.push_str(r#","input_schema":"#);
                out.push_str(schema.as_str());
                out.push('}');
            }
        }

        out.push_str("]}");
        Reply::Now(Called::output(turn, out.into_bytes()))
    }

    fn handle_call_agent_tool(
        &mut self,
        caller: AgentId,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let tree = match parse_json_object(turn.read(&call.input), CALL_AGENT_TOOL_NAME) {
            Ok(tree) => tree,
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };
        let root = JsonView::root(&tree);

        let requested = match optional_agent_id(&root, "agent_id", CALL_AGENT_TOOL_NAME) {
            Ok(id) => id,
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };
        let target = requested.unwrap_or(caller);

        let Some(tool_name) = root.field("tool").and_then(|field| field.text()) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "`call_agent_tool` requires a string `tool` field",
            ))));
        };
        if tool_name.is_empty() {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "`call_agent_tool` requires a non-empty `tool` name",
            ))));
        }

        let Some(entry) = self.colony_snapshot.agents.iter().find(|item| item.agent_id == target).cloned() else {
            return Ok(Reply::Now(Called::Refused(text!("unknown colony agent {target}"))));
        };
        if entry.archived {
            return Ok(Reply::Now(Called::Refused(text!("colony agent {target} is archived"))));
        }

        let AgentToolsWorker::Active(worker) = entry.worker else {
            return Ok(Reply::Now(Called::Refused(text!("colony agent {target} has no active tool worker"))));
        };

        let Some(sheet) = entry.tools.iter().find(|item| item.name.as_str() == tool_name).cloned() else {
            return Ok(Reply::Now(Called::Refused(text!("colony agent {target} offers no tool `{tool_name}`"))));
        };

        let encoded = match root.field("input") {
            None => sheet.input.bytes_of("{}", &mut Budget::new(COLONY_CODEC_BUDGET_BYTES)),
            Some(value) if matches!(value.value(), JsonValue::Null) => {
                sheet.input.bytes_of("{}", &mut Budget::new(COLONY_CODEC_BUDGET_BYTES))
            }
            Some(value) => sheet.input.bytes_of_value(&tree, value.value()),
        };

        let encoded_bytes = match encoded {
            Ok(bytes) => bytes,
            Err(error) => {
                return Ok(Reply::Now(Called::Refused(text!(
                    "arguments do not match agent {target} tool `{tool_name}`: {error}"
                ))));
            }
        };

        let Ok(input_blob) = turn.put(encoded_bytes) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "the engine had no room to hold the colony tool arguments",
            ))));
        };

        self.forward_colony_tool_call(worker, target, sheet.name, input_blob, call.caller, sheet.output, turn)
    }

    fn handle_send_mail(
        &mut self,
        caller: AgentId,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let tree = match parse_json_object(turn.read(&call.input), SEND_MAIL_TOOL_NAME) {
            Ok(tree) => tree,
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };
        let root = JsonView::root(&tree);

        let Some(body) = root.field("body").and_then(|field| field.text()) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("`send_mail` requires a string `body` field"))));
        };

        let to_human = match root.field("to_human") {
            None => false,
            Some(field) if matches!(field.value(), JsonValue::Null) => false,
            Some(field) => match field.boolean() {
                Some(flag) => flag,
                None => {
                    return Ok(Reply::Now(Called::Refused(Str::from_static(
                        "`send_mail` field `to_human` must be a boolean",
                    ))));
                }
            },
        };

        let target_agent = match optional_agent_id(&root, "agent_id", SEND_MAIL_TOOL_NAME) {
            Ok(id) => id,
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };

        let recipient = match (to_human, target_agent) {
            (true, None) => Recipient::Human,
            (false, Some(id)) => Recipient::Agent(id),
            (true, Some(_)) => {
                return Ok(Reply::Now(Called::Refused(Str::from_static(
                    "`send_mail` cannot set both `to_human: true` and `agent_id`",
                ))));
            }
            (false, None) => {
                return Ok(Reply::Now(Called::Refused(Str::from_static(
                    "`send_mail` requires either `to_human: true` or a numeric `agent_id`",
                ))));
            }
        };

        let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("no active colony dispatcher is registered"))));
        };

        let sent_at_millis = turn.now().nanos() / 1_000_000;
        let mail = AgentMail::new(Recipient::Agent(caller), Str::copy_str(body)).at_millis(sent_at_millis);
        let request = ColonySendMail { sender: caller, recipient, mail };
        let number = self.next;
        self.next = self.next.saturating_add(1);
        let (held, later) = turn.hold();
        let due = turn.now() + Duration::from_millis(COLONY_CALL_TIMEOUT_MILLIS);
        turn.to(dispatcher).within(due).ask(&request, &ColonyMailCalling { number })?;
        self.colony_calls.insert(number, PendingColonyCall::SendMail { held });

        Ok(Reply::Later(later))
    }

    fn handle_spawn_agent(
        &mut self,
        caller: AgentId,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let tree = match parse_json_object(turn.read(&call.input), SPAWN_AGENT_TOOL_NAME) {
            Ok(tree) => tree,
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };
        let root = JsonView::root(&tree);

        let Some(label) = root.field("label").and_then(|field| field.text()) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("`spawn_agent` requires a string `label` field"))));
        };
        if label.trim().is_empty() {
            return Ok(Reply::Now(Called::Refused(Str::from_static("`spawn_agent` requires a non-empty `label`"))));
        }

        let archetype = match root.field("archetype") {
            None => DefaultAgent::NAME,
            Some(field) if matches!(field.value(), JsonValue::Null) => DefaultAgent::NAME,
            Some(field) => match field.text().and_then(KindName::parse) {
                Some(kind) => kind,
                None => {
                    return Ok(Reply::Now(Called::Refused(Str::from_static(
                        "`spawn_agent` field `archetype` must be a valid qualified KindName",
                    ))));
                }
            },
        };

        let lifetime = match root.field("lifetime") {
            None => AgentLifetime::Ephemeral,
            Some(field) if matches!(field.value(), JsonValue::Null) => AgentLifetime::Ephemeral,
            Some(field) => match field.text() {
                Some("ephemeral") => AgentLifetime::Ephemeral,
                Some("persistent") => AgentLifetime::Persistent,
                _ => {
                    return Ok(Reply::Now(Called::Refused(Str::from_static(
                        "`spawn_agent` field `lifetime` must be `\"ephemeral\"` or `\"persistent\"`",
                    ))));
                }
            },
        };

        let initial_prompt = match root.field("initial_prompt") {
            None => None,
            Some(field) if matches!(field.value(), JsonValue::Null) => None,
            Some(field) => match field.text() {
                Some(prompt) => Some(Str::copy_str(prompt)),
                None => {
                    return Ok(Reply::Now(Called::Refused(Str::from_static(
                        "`spawn_agent` field `initial_prompt` must be a string",
                    ))));
                }
            },
        };

        let ColonyWorker::Active(dispatcher) = self.colony_snapshot.dispatcher else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("no active colony dispatcher is registered"))));
        };

        let spec = SpawnAgentSpec { archetype, label: Str::copy_str(label), lifetime, initial_prompt };
        let request = ColonySpawnAgent { parent: caller, spec };
        let number = self.next;
        self.next = self.next.saturating_add(1);
        let (held, later) = turn.hold();
        let due = turn.now() + Duration::from_millis(COLONY_CALL_TIMEOUT_MILLIS);
        turn.to(dispatcher).within(due).ask(&request, &ColonySpawnCalling { number })?;
        self.colony_calls.insert(number, PendingColonyCall::SpawnAgent { held });

        Ok(Reply::Later(later))
    }

    #[allow(clippy::too_many_arguments, reason = "internal forwarding helper bundling one colony tool call envelope")]
    fn forward_colony_tool_call(
        &mut self,
        worker: ProtocolRef<Tooling>,
        target: AgentId,
        tool: Str,
        input: Bytes,
        caller: Caller,
        output: Output,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let number = self.next;
        self.next = self.next.saturating_add(1);
        let (held, later) = turn.hold();
        let due = turn.now() + Duration::from_millis(COLONY_CALL_TIMEOUT_MILLIS);
        let forwarded = Call { tool: tool.clone(), input, caller };
        turn.to(worker).within(due).ask(&forwarded, &ProxiedToolCalling::Colony { number })?;
        self.colony_calls.insert(number, PendingColonyCall::Tool { held, target, tool, output });

        Ok(Reply::Later(later))
    }
}

/// Builds the five fixed colony [`ToolSheet`]s offered to colony-bound ACP sessions.
pub fn fixed_colony_tool_sheets() -> Vec<ToolSheet> {
    vec![list_agents_sheet(), describe_agent_sheet(), call_agent_tool_sheet(), send_mail_sheet(), spawn_agent_sheet()]
}

fn list_agents_sheet() -> ToolSheet {
    let schema = parse_static_json(
        r#"{"type":"object","properties":{"parent_id":{"type":"integer","minimum":0,"description":"Filter to direct children of this numeric AgentId."},"archetype":{"type":"string","description":"Filter to agents matching this qualified archetype KindName."},"include_archived":{"type":"boolean","description":"Include archived agents when true (defaults to false)."}},"additionalProperties":false}"#,
    );
    ToolSheet::raw_json(
        Str::from_static(LIST_AGENTS_TOOL_NAME),
        Str::from_static(
            "Lists live agents in the colony with their typed AgentId, hierarchy, status, and tool counts.",
        ),
        schema,
        Output::Json,
    )
}

fn describe_agent_sheet() -> ToolSheet {
    let schema = parse_static_json(
        r#"{"type":"object","properties":{"agent_id":{"type":"integer","minimum":0,"description":"Numeric AgentId to inspect (defaults to this agent when omitted)."}},"additionalProperties":false}"#,
    );
    ToolSheet::raw_json(
        Str::from_static(DESCRIBE_AGENT_TOOL_NAME),
        Str::from_static("Inspects one colony agent by numeric AgentId and returns its live offered ToolSheets."),
        schema,
        Output::Json,
    )
}

fn call_agent_tool_sheet() -> ToolSheet {
    let schema = parse_static_json(
        r#"{"type":"object","properties":{"agent_id":{"type":"integer","minimum":0,"description":"Numeric AgentId owning the tool (defaults to this agent when omitted)."},"tool":{"type":"string","description":"Name of the offered agent tool to invoke."},"input":{"type":"object","description":"JSON object arguments for the agent tool."}},"required":["tool"],"additionalProperties":false}"#,
    );
    ToolSheet::raw_json(
        Str::from_static(CALL_AGENT_TOOL_NAME),
        Str::from_static("Invokes a live Tooling tool offered by a target colony agent (including self)."),
        schema,
        Output::JsonOrImage,
    )
}

fn send_mail_sheet() -> ToolSheet {
    let schema = parse_static_json(
        r#"{"type":"object","properties":{"to_human":{"type":"boolean","description":"Set true to address Recipient::Human instead of an agent."},"agent_id":{"type":"integer","minimum":0,"description":"Numeric AgentId of the target agent (required unless to_human is true)."},"body":{"type":"string","description":"Concise prose message body to deliver."}},"required":["body"],"additionalProperties":false}"#,
    );
    ToolSheet::raw_json(
        Str::from_static(SEND_MAIL_TOOL_NAME),
        Str::from_static("Sends asynchronous colony mail to a target AgentId or to Recipient::Human."),
        schema,
        Output::Json,
    )
}

fn spawn_agent_sheet() -> ToolSheet {
    let schema = parse_static_json(
        r#"{"type":"object","properties":{"label":{"type":"string","description":"Human-readable display label for the new child agent."},"archetype":{"type":"string","description":"Qualified actor KindName of the #[agent] archetype (defaults to DefaultAgent)."},"lifetime":{"type":"string","enum":["ephemeral","persistent"],"description":"Child lifetime policy (defaults to ephemeral)."},"initial_prompt":{"type":"string","description":"Optional initial prompt delivered to the child once started."}},"required":["label"],"additionalProperties":false}"#,
    );
    ToolSheet::raw_json(
        Str::from_static(SPAWN_AGENT_TOOL_NAME),
        Str::from_static(
            "Spawns an Ephemeral or Persistent child agent under the calling agent, bounded by max_depth.",
        ),
        schema,
        Output::Json,
    )
}

fn parse_static_json(raw: &'static str) -> Json {
    Json::parse(raw, &mut Budget::for_json(raw)).expect("static colony tool JSON schema is valid")
}

fn parse_json_object<'a>(bytes: &'a [u8], tool_name: &str) -> Result<aethereal_data::JsonTree<'a>, Str> {
    let Ok(raw) = str::from_utf8(bytes) else {
        return Err(text!("`{tool_name}` input must be UTF-8 JSON"));
    };
    let trimmed = raw.trim();
    let input = if trimmed.is_empty() {
        "{}"
    } else {
        trimmed
    };
    let Ok(tree) = read_json(input, &mut Budget::for_json(input)) else {
        return Err(text!("`{tool_name}` input must be valid JSON"));
    };
    if JsonView::root(&tree).members().is_none() {
        return Err(text!("`{tool_name}` input must be a JSON object"));
    }

    Ok(tree)
}

fn optional_agent_id(root: &JsonView<'_, '_>, field: &str, tool_name: &str) -> Result<Option<AgentId>, Str> {
    let Some(value) = root.field(field) else {
        return Ok(None);
    };
    if matches!(value.value(), JsonValue::Null) {
        return Ok(None);
    }

    let Some(raw) = value.i64() else {
        return Err(text!("`{tool_name}` field `{field}` must be a non-negative integer AgentId"));
    };
    let Ok(id) = u32::try_from(raw) else {
        return Err(text!("`{tool_name}` field `{field}` is outside the valid AgentId range"));
    };

    Ok(Some(AgentId::new(id)))
}

fn write_agent_summary_json(entry: &ColonyAgentEntry, out: &mut String) {
    out.push('{');
    write_agent_fields_json(entry, out);
    let active_tools = if matches!(entry.worker, AgentToolsWorker::Active(_)) && !entry.archived {
        entry.tools.len()
    } else {
        0
    };
    out.push_str(r#","tool_count":"#);
    out.push_str(&active_tools.to_string());
    out.push('}');
}

fn write_agent_fields_json(entry: &ColonyAgentEntry, out: &mut String) {
    out.push_str(r#""agent_id":"#);
    out.push_str(&entry.agent_id.raw().to_string());
    out.push_str(r#","parent_id":"#);
    match entry.parent {
        Some(parent) => out.push_str(&parent.raw().to_string()),
        None => out.push_str("null"),
    }
    out.push_str(r#","depth":"#);
    out.push_str(&entry.depth.to_string());
    out.push_str(r#","archetype":"#);
    write_json_string(entry.archetype.as_str(), out);
    out.push_str(r#","label":"#);
    write_json_string(entry.label.as_str(), out);
    out.push_str(r#","lifetime":"#);
    write_json_string(lifetime_wire_label(entry.lifetime), out);
    out.push_str(r#","status":"#);
    write_json_string(status_wire_label(entry.status), out);
    out.push_str(r#","archived":"#);
    out.push_str(if entry.archived {
        "true"
    } else {
        "false"
    });
}

const fn lifetime_wire_label(lifetime: AgentLifetime) -> &'static str {
    match lifetime {
        AgentLifetime::Persistent => "persistent",
        AgentLifetime::Ephemeral => "ephemeral",
    }
}

const fn status_wire_label(status: AgentStatus) -> &'static str {
    match status {
        AgentStatus::Resting => "resting",
        AgentStatus::Reflex => "reflex",
        AgentStatus::Thinking => "thinking",
        AgentStatus::NeedsYou => "needs_you",
        AgentStatus::Done => "done",
        AgentStatus::Paused => "paused",
        AgentStatus::Error => "error",
    }
}

fn bridge_colony_output(
    target: AgentId,
    tool: &Str,
    output: &Output,
    bytes: &Bytes,
    turn: &mut Turn<'_, AcpSession>,
) -> Called {
    match output {
        Output::Value(schema) | Output::ValueOrImage(schema) => {
            let raw = turn.read(bytes);
            match to_json(schema, raw, &mut Budget::new(COLONY_CODEC_BUDGET_BYTES)) {
                Ok(json) => Called::output(turn, json.into_bytes()),
                Err(error) => {
                    Called::Refused(text!("agent {target} tool `{tool}` output failed to encode as JSON: {error}"))
                }
            }
        }
        Output::Json | Output::JsonOrImage => Called::Output(bytes.clone()),
        Output::Image => Called::Refused(text!("agent {target} tool `{tool}` returned bytes instead of an image")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_agent::RESERVED_AGENT_TOOL_NAMES;

    #[test]
    fn fixed_colony_tool_sheets_match_reserved_names_and_valid_json_object_schemas() {
        // Catches schema drift or invalid JSON Schema objects in the fixed LLM colony toolset that would cause `Mcp`
        // to refuse `OfferScoped` with `Offered::NotAnObject` or `Offered::BadName` when opening a colony session.
        let sheets = fixed_colony_tool_sheets();
        let names: Vec<&str> = sheets.iter().map(|sheet| sheet.name.as_str()).collect();
        assert_eq!(names.as_slice(), RESERVED_AGENT_TOOL_NAMES);
        assert_eq!(names.as_slice(), FIXED_COLONY_TOOL_NAMES);

        for sheet in &sheets {
            let mut budget = Budget::new(COLONY_CODEC_BUDGET_BYTES);
            let schema = sheet.input.json_schema(&mut budget).expect("valid JSON schema");
            let tree = read_json(schema.as_str(), &mut Budget::for_json(schema.as_str())).expect("parse JSON schema");
            assert_eq!(JsonView::root(&tree).field("type").and_then(|v| v.text()), Some("object"));
        }
    }
}
