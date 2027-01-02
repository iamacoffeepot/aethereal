//! Agent orchestration engine tools (`spawn_agent`, `list_agents`, `read_agent_transcript`) and dynamic stage-tool
//! forwarding (`StageToolsChanged` -> `AcpSessions::UpdateStageTools`, `BindSessionStage`) owned by [`ColonyRuntime`].

use super::{AppendingAgentState, ColonyRuntime};
use crate::runtime::asked::Asked;
use aethereal_actor::{Answered, Fault, Held, Level, Reply, Turn, path};
use aethereal_bloomery_acp::{AcpSessions, BindSessionStage, SessionStage, StageToolsWorker, UpdateStageTools};
use aethereal_bloomery_journal::{AgentId, Appended, Batch, Cause, HeadRef, Journal, Landed};
use aethereal_bloomery_llm::{AgentProfileName, SessionId};
use aethereal_bloomery_programs::{
    AgentSnapshotList, AgentSpawned, AgentToolSnapshot, AgentTranscript, AgentTranscriptEntry, ListAgents,
    ReadAgentTranscript, SpawnAgent,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View as _, ViewQueried, to_bare};
use aethereal_bloomery_stage::{StageToolWorker, StageToolsChanged};
use aethereal_bloomery_views::{
    AgentAnswer, AgentColonySnapshot, AgentConfig, AgentCreated, AgentDetail, AgentModelChoice, AgentQuery, AgentRole,
    AgentRosterState, AgentScope, AgentThoughtLevel, AgentTimelineItem, AgentView, agent_wire_session_id,
};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use aethereal_tools::Called;

/// Maximum input payload bytes accepted for `ColonyRuntime`'s agent orchestration tools.
pub const COLONY_TOOL_INPUT_BYTES: usize = 1 << 20;

/// Default ACP profile used when a `spawn_agent` caller omits `profile`.
const DEFAULT_PROFILE: &str = "agy";

/// How many timeline entries `read_agent_transcript` answers when no `limit` is given.
const DEFAULT_TRANSCRIPT_LIMIT: u32 = 40;

/// Ask context for offering `ColonyRuntime`'s tools to `Tools`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.offering_tools")]
pub struct OfferingColonyTools;

/// Ask context for `Reactors::QueryView` calls backing `list_agents` and `read_agent_transcript`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.agent_tool_query")]
pub struct AgentToolQuery {
    pub call: u64,
}

/// Held `spawn_agent` call awaiting durable `AgentCreated` commit in `Journal`.
#[derive(Bound)]
#[kind(name = "bloomery.colony.pending_agent_spawn")]
pub struct PendingAgentSpawn {
    pub held: Held<Called>,
    pub output: Box<AgentSpawned>,
}

/// Held `list_agents` or `read_agent_transcript` call awaiting an authoritative `AgentView` answer.
#[derive(Bound)]
#[kind(name = "bloomery.colony.pending_agent_tool_call")]
pub enum PendingAgentToolCall {
    ListAgents { held: Held<Called>, include_archived: bool },
    ReadTranscript { held: Held<Called>, request: ReadAgentTranscript },
}

impl ColonyRuntime {
    /// Forwards one `StageToolsChanged` broadcast from `StageBus` directly into `AcpSessions`.
    pub fn forward_stage_tools_changed(
        &mut self,
        changed: StageToolsChanged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let worker = match changed.worker {
            StageToolWorker::Absent => StageToolsWorker::Absent,
            StageToolWorker::Active(endpoint) => StageToolsWorker::Active(endpoint),
        };
        let update =
            UpdateStageTools { project: changed.project, revision: changed.revision, tools: changed.tools, worker };
        turn.to(path::<AcpSessions>(())).send(&update)?;
        Ok(())
    }

    /// Sends [`BindSessionStage`] to [`AcpSessions`] whenever `session`'s bound [`SessionStage`] changes.
    pub fn bind_session_stage(
        &mut self,
        session: &SessionId,
        stage: SessionStage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.bound_session_stages.get(session) == Some(&stage) {
            return Ok(());
        }
        self.bound_session_stages.insert(session.clone(), stage);
        turn.to(path::<AcpSessions>(())).send(&BindSessionStage { session: session.clone(), stage })?;
        Ok(())
    }

    /// Allocates the next unused [`AgentId`] strictly above every agent known to the roster and `AgentView`.
    fn alloc_spawn_agent_id(&mut self) -> AgentId {
        let mut next = self.next_spawned_agent_id.max(1);
        for id in self.seen_agents.keys() {
            next = next.max(id.next().raw());
        }
        for record in self.roster.iter() {
            next = next.max(record.agent_id.next().raw());
        }
        let allocated = AgentId::new(next);
        self.next_spawned_agent_id = allocated.next().raw();
        allocated
    }

    fn alloc_agent_tool_call(&mut self) -> u64 {
        let call = self.next_agent_tool_call;
        self.next_agent_tool_call = self.next_agent_tool_call.wrapping_add(1);
        call
    }

    /// Handles `spawn_agent`: validates configuration, binds session stage scope, and commits [`AgentCreated`].
    pub fn handle_spawn_agent(
        &mut self,
        request: &SpawnAgent,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let title = request.title.as_str().trim();
        let prompt = request.prompt.as_str().trim();
        if title.is_empty() || prompt.is_empty() {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "`spawn_agent` requires non-empty `title` and `prompt`",
            ))));
        }

        let config = match parse_agent_config(
            request.profile.as_deref(),
            request.model.as_deref(),
            request.thought_level.as_deref(),
        ) {
            Ok(config) => config,
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        };

        let scope = request.scope.unwrap_or(AgentScope::General);
        let agent_id = self.alloc_spawn_agent_id();
        let worker_id = u64::from(agent_id.raw());
        let session = match agent_wire_session_id(agent_id.session(1)) {
            Ok(session) => session,
            Err(error) => return Ok(Reply::Now(Called::Refused(text!("invalid agent session id: {error:?}")))),
        };
        let branch = HeadRef::DeskAgent(agent_id);
        let title_str = truncate_utf8(title, 72);

        self.bind_session_stage(&session, agent_scope_to_session_stage(scope), turn)?;

        let event = AgentCreated {
            agent_id,
            session: session.clone(),
            generation: 1,
            branch: branch.clone(),
            role: AgentRole::Agent,
            scope,
            title: title_str.clone(),
            config: config.clone(),
            initial_prompt: Some(Str::copy_str(prompt)),
            initial_media: Vec::new(),
            system_prompt: Str::empty(),
        };
        let mut batch = Batch::new();
        if let Err(error) = batch.event(&event, Cause::Seed) {
            return Ok(Reply::Now(Called::Refused(text!("failed to stage AgentCreated: {error}"))));
        }
        let batch_bytes = match to_bytes(&batch) {
            Ok(bytes) => bytes,
            Err(error) => return Ok(Reply::Now(Called::Refused(text!("failed to encode AgentCreated: {error}")))),
        };
        let Ok(batch_blob) = turn.put(batch_bytes) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("the engine had no room to hold AgentCreated"))));
        };

        let output = AgentSpawned {
            agent_id: worker_id,
            session: Str::copy_str(session.as_str()),
            generation: 1,
            branch: branch.to_ref_name(),
            scope,
            title: title_str,
            profile: Str::copy_str(config.profile.as_str()),
        };
        let (held, later) = turn.hold();
        self.spawn_lane.push(batch_blob, PendingAgentSpawn { held, output: Box::new(output) });
        self.pump_spawn_lane(turn)?;

        Ok(Reply::Later(later))
    }

    /// Handles `list_agents` by querying `AgentView` for a caught-up durable colony snapshot.
    pub fn handle_list_agents(
        &mut self,
        request: &ListAgents,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let Ok(query) = turn.put(to_bare(&AgentQuery::Colony)?) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("the engine had no room for the query"))));
        };
        let call = self.alloc_agent_tool_call();
        let (held, later) = turn.hold();
        self.pending_agent_tool_calls.insert(
            call,
            PendingAgentToolCall::ListAgents { held, include_archived: request.include_archived.unwrap_or(false) },
        );
        turn.to(path::<Reactors>(())).ask(&QueryView { view: AgentView::NAME, query }, &AgentToolQuery { call })?;

        Ok(Reply::Later(later))
    }

    /// Handles `read_agent_transcript` by querying `AgentView` for the agent's append-only timeline.
    pub fn handle_read_agent_transcript(
        &mut self,
        request: ReadAgentTranscript,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let Some(agent_id) = u32::try_from(request.agent_id).ok().map(AgentId::new) else {
            return Ok(Reply::Now(Called::Refused(text!("unknown agent_id `{}`", request.agent_id))));
        };
        let Ok(query) = turn.put(to_bare(&AgentQuery::ById { agent_id, max_timeline: 0 })?) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("the engine had no room for the query"))));
        };
        let call = self.alloc_agent_tool_call();
        let (held, later) = turn.hold();
        self.pending_agent_tool_calls.insert(call, PendingAgentToolCall::ReadTranscript { held, request });
        turn.to(path::<Reactors>(())).ask(&QueryView { view: AgentView::NAME, query }, &AgentToolQuery { call })?;

        Ok(Reply::Later(later))
    }

    /// Finishes one `AgentView` query answering `list_agents` or `read_agent_transcript`.
    pub fn handle_agent_tool_view_queried(
        &mut self,
        call: u64,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.pending_agent_tool_calls.remove(&call) else {
            return Ok(());
        };
        let answer = turn.view_answer::<AgentView>(answered);
        match pending {
            PendingAgentToolCall::ListAgents { held, include_archived } => {
                let called = match answer {
                    Ok(AgentAnswer::Colony(snapshot)) => {
                        let listed = project_agent_snapshot_list(snapshot, include_archived);
                        Called::output(turn, to_bytes(&listed)?)
                    }
                    Ok(_) => Called::Refused(Str::from_static("AgentView returned unexpected answer for list_agents")),
                    Err(why) => Called::Refused(why),
                };
                turn.answer(held, &called)?;
            }
            PendingAgentToolCall::ReadTranscript { held, request } => {
                let called = match answer {
                    Ok(AgentAnswer::Detail(Some(detail))) => {
                        let transcript = project_agent_transcript(detail, &request);
                        Called::output(turn, to_bytes(&transcript)?)
                    }
                    Ok(AgentAnswer::Detail(None)) => Called::Refused(text!("unknown agent_id `{}`", request.agent_id)),
                    Ok(_) => Called::Refused(Str::from_static("AgentView returned unexpected answer for transcript")),
                    Err(why) => Called::Refused(why),
                };
                turn.answer(held, &called)?;
            }
        }

        Ok(())
    }

    /// Processes a `Journal::Append` reply for `spawn_agent`, retrying on head conflict until committed.
    pub fn handle_agent_spawn_appended(
        &mut self,
        answered: Answered<Appended>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(unanswered) => {
                turn.log(Level::Error, format_args!("journal did not answer spawn_agent append: {unanswered:?}"));
                Appended::Failed
            }
        };
        match self.spawn_lane.landed(appended) {
            Landed::Committed { commit: PendingAgentSpawn { held, output }, .. } => {
                let called = Called::output(turn, to_bytes(output.as_ref())?);
                turn.answer(held, &called)?;
            }
            Landed::Refused { commit: PendingAgentSpawn { held, .. }, appended } => {
                turn.answer(held, &Called::Refused(text!("the journal refused AgentCreated: {appended:?}")))?;
            }
            Landed::Retried | Landed::Unasked => {}
        }

        self.pump_spawn_lane(turn)
    }

    fn pump_spawn_lane(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.spawn_lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &AppendingAgentState::AgentSpawn)?;
        Ok(())
    }
}

pub const fn agent_scope_to_session_stage(scope: AgentScope) -> SessionStage {
    match scope {
        AgentScope::Project(project) => SessionStage::Project(project),
        AgentScope::General => SessionStage::Unscoped,
    }
}

fn project_agent_snapshot_list(snapshot: AgentColonySnapshot, include_archived: bool) -> AgentSnapshotList {
    let agents = snapshot
        .agents
        .into_iter()
        .filter(|entry| {
            entry.summary.roster_state != AgentRosterState::Deleted
                && (include_archived || entry.summary.effective_bucket != AgentRosterState::Archived)
        })
        .map(|entry| {
            let summary = entry.summary;
            AgentToolSnapshot {
                agent_id: u64::from(summary.agent_id.raw()),
                role: Str::from_static(summary.role.as_str()),
                scope: summary.scope,
                title: summary.title,
                session: Str::copy_str(summary.session.as_str()),
                generation: u64::from(summary.generation),
                branch: summary.branch.to_ref_name(),
                phase: Str::from_static(summary.phase.as_str()),
                roster_state: Str::from_static(summary.effective_bucket.as_str()),
                pinned: summary.pinned,
                open_patch_count: summary.open_patch_count,
                stream_preview: summary.detail.clone(),
                detail: summary.detail,
                recent_steps: entry.recent_steps,
                elapsed_seconds: 0,
            }
        })
        .collect();
    AgentSnapshotList { agents }
}

fn project_agent_transcript(detail: AgentDetail, request: &ReadAgentTranscript) -> AgentTranscript {
    let limit = request.limit.unwrap_or(DEFAULT_TRANSCRIPT_LIMIT);
    let (newest, omitted) = newest_before(detail.timeline, request.before, limit);
    AgentTranscript {
        agent_id: u64::from(detail.summary.agent_id.raw()),
        title: detail.summary.title,
        branch: detail.summary.branch.to_ref_name(),
        phase: Str::from_static(detail.summary.phase.as_str()),
        items: newest.into_iter().map(format_timeline_entry).collect(),
        omitted,
    }
}

fn parse_agent_config(
    profile_raw: Option<&str>,
    model_raw: Option<&str>,
    thought_raw: Option<&str>,
) -> Result<AgentConfig, Str> {
    let profile_str = profile_raw.map(str::trim).filter(|value| !value.is_empty()).unwrap_or(DEFAULT_PROFILE);
    let profile = AgentProfileName::parse(profile_str)
        .map_err(|error| text!("invalid ACP profile `{profile_str}`: {error:?}"))?;
    let model = AgentModelChoice::parse(model_raw).map_err(|error| text!("invalid model id: {error:?}"))?;
    let thought_level = match thought_raw.map(str::trim).filter(|raw| !raw.is_empty()) {
        None => AgentThoughtLevel::ProviderDefault,
        Some(raw) if raw.eq_ignore_ascii_case("default") => AgentThoughtLevel::ProviderDefault,
        Some(raw) if raw.eq_ignore_ascii_case("low") => AgentThoughtLevel::Low,
        Some(raw) if raw.eq_ignore_ascii_case("medium") || raw.eq_ignore_ascii_case("med") => AgentThoughtLevel::Medium,
        Some(raw) if raw.eq_ignore_ascii_case("high") => AgentThoughtLevel::High,
        Some(raw) => {
            return Err(text!("unknown thought_level `{raw}` (expected `low`, `medium`, `high`, or `default`)"));
        }
    };
    Ok(AgentConfig { profile, model, thought_level })
}

fn truncate_utf8(raw: &str, max_bytes: usize) -> Str {
    if raw.len() <= max_bytes {
        return Str::copy_str(raw);
    }
    let mut cut = max_bytes.saturating_sub(3);
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    text!("{}...", &raw[..cut])
}

fn newest_before(
    mut timeline: Vec<AgentTimelineItem>,
    before: Option<u64>,
    limit: u32,
) -> (Vec<AgentTimelineItem>, u32) {
    if let Some(before) = before {
        timeline.truncate(timeline.partition_point(|item| item.seq().value() < before));
    }
    let omitted = timeline.len().saturating_sub(usize::try_from(limit).unwrap_or(usize::MAX));
    let newest = timeline.split_off(omitted);

    (newest, u32::try_from(omitted).unwrap_or(u32::MAX))
}

fn format_timeline_entry(item: AgentTimelineItem) -> AgentTranscriptEntry {
    match item {
        AgentTimelineItem::UserTurn { seq, generation, content, .. } => AgentTranscriptEntry {
            seq: seq.value(),
            generation: u64::from(generation),
            kind: Str::from_static("user"),
            text: content,
        },
        AgentTimelineItem::ToolStep { seq, generation, tool_name, summary, is_error, .. } => {
            let status = if is_error {
                "error"
            } else {
                "ok"
            };
            let line = if summary.is_empty() {
                text!("{} ({status})", tool_name.as_str())
            } else {
                text!("{} ({status}): {summary}", tool_name.as_str())
            };
            AgentTranscriptEntry {
                seq: seq.value(),
                generation: u64::from(generation),
                kind: Str::from_static("tool"),
                text: line,
            }
        }
        AgentTimelineItem::AssistantTurn { seq, generation, text: reply, .. } => AgentTranscriptEntry {
            seq: seq.value(),
            generation: u64::from(generation),
            kind: Str::from_static("assistant"),
            text: reply,
        },
        AgentTimelineItem::CompactionDivider { seq, generation, summary, .. } => AgentTranscriptEntry {
            seq: seq.value(),
            generation: u64::from(generation),
            kind: Str::from_static("compaction"),
            text: summary,
        },
        AgentTimelineItem::GenerationHandoff { seq, from_generation, to_generation, reason, .. } => {
            AgentTranscriptEntry {
                seq: seq.value(),
                generation: u64::from(to_generation),
                kind: Str::from_static("handoff"),
                text: text!("gen {from_generation} -> gen {to_generation}: {reason}"),
            }
        }
        AgentTimelineItem::StatusNote { seq, generation, detail, .. } => AgentTranscriptEntry {
            seq: seq.value(),
            generation: u64::from(generation),
            kind: Str::from_static("status"),
            text: detail,
        },
    }
}
