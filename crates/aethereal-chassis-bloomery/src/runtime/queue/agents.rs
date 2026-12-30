//! Multi-agent orchestration handlers and projection for [`QueueBridge`].
//!
//! Serves `spawn_agent`, `list_agents`, and `read_agent_transcript` tools for Main, translates UI-initiated
//! [`StageAgentAction`] commands into durable journal events, links Ready-to-Review patches to their owning agent,
//! and projects [`AgentView`](aethereal_bloomery_views::AgentView) state onto [`StageAgentSummary`] for `StageBus`.

use super::{INPUT_BYTES, PendingJournalEvent, QueueBridge, WorkerOrigin, WorkerRecord, truncate_utf8};
use aethereal_actor::{Fault, Reply, Turn, path};
use aethereal_bloomery_acp::{
    AcpSessions, BindSessionStage, HibernateSession, SessionConfig, SessionStage, SetSessionConfig, ThoughtLevel,
};
use aethereal_bloomery_journal::{HeadRef, StageId};
use aethereal_bloomery_llm::{AgentProfileName, SessionId};
use aethereal_bloomery_programs::{
    AgentSnapshotList, AgentSpawned, AgentToolSnapshot, AgentTranscript, AgentTranscriptEntry, ListAgents,
    ReadAgentTranscript, SpawnAgent,
};
use aethereal_bloomery_stage::{
    StageAgentAction, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope, StageAgentSummary,
    StageThoughtLevel, WorkerJob, WorkerPhase,
};
use aethereal_bloomery_views::{
    AgentConfig, AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentId, AgentModelChoice, AgentPatchClosed,
    AgentPatchLinked, AgentPhase, AgentPinned, AgentPrompted, AgentRenamed, AgentRescoped, AgentRole,
    AgentRosterChanged, AgentRosterState, AgentScope, AgentThoughtLevel, AgentTimelineItem, ElementSource,
    agent_wire_session_id,
};
use aethereal_data::{Budget, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called};

/// Default ACP profile used when a caller omits `profile`.
const DEFAULT_PROFILE: &str = "agy";

/// How many timeline entries `read_agent_transcript` answers when no `limit` is given.
const DEFAULT_TRANSCRIPT_LIMIT: u32 = 40;

/// Handles Main's `spawn_agent` tool call: validates config, creates a branch-backed agent, and queues [`AgentCreated`].
pub fn handle_spawn_agent(
    bridge: &mut QueueBridge,
    call: &Call,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SpawnAgent>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => return Ok(Reply::Now(Called::Refused(text!("the input of `spawn_agent`: {fault}")))),
    };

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
    let agent_id = bridge.alloc_agent_id();
    let worker_id = u64::from(agent_id.raw());
    let session = match agent_wire_session_id(agent_id.session(1)) {
        Ok(session) => session,
        Err(error) => return Ok(Reply::Now(Called::Refused(text!("invalid agent session id: {error:?}")))),
    };
    let branch = HeadRef::DeskAgent(agent_id);
    let title_str = truncate_utf8(title, 72);
    let stage = match scope {
        AgentScope::General => StageId::Void,
        AgentScope::Project(project) => StageId::Project(project),
    };

    let started_at_millis = turn.wall_time().secs().saturating_mul(1000);
    bridge.workers.push(WorkerRecord {
        id: worker_id,
        origin: WorkerOrigin::Agent { agent_id, session: session.clone(), branch: branch.clone() },
        started_at_millis,
        job: WorkerJob {
            id: worker_id,
            stage,
            intent: title_str.clone(),
            phase: WorkerPhase::Editing,
            detail: text!("Starting on {branch}"),
            recent_steps: vec![text!("Dispatched agent ({branch})")],
            stream_preview: Str::from_static("Opening isolated ACP session"),
            elapsed_seconds: 0,
        },
    });
    bridge.sync_stage_bus(turn)?;

    bind_session_stage(bridge, &session, agent_scope_to_session_stage(scope), turn)?;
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
    bridge.pending_events.push_back(PendingJournalEvent::AgentCreated {
        event: Box::new(event),
        held: Some(held),
        output: Some(Box::new(output)),
    });
    bridge.pump_journal_append(turn)?;
    Ok(Reply::Later(later))
}

/// Handles Main's `list_agents` tool call using the folded [`AgentView`] plus live worker step previews.
pub fn handle_list_agents(
    bridge: &QueueBridge,
    call: &Call,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<ListAgents>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => return Ok(Reply::Now(Called::Refused(text!("the input of `list_agents`: {fault}")))),
    };
    let include_archived = request.include_archived.unwrap_or(false);
    let roster = bridge.agent_view.roster(bridge.active_lru_cap(), false);
    let agents = roster
        .agents
        .into_iter()
        .filter(|summary| include_archived || summary.effective_bucket != AgentRosterState::Archived)
        .map(|summary| {
            let live = bridge.workers.iter().find(|worker| worker.origin.has_session(&summary.session));
            let (recent_steps, stream_preview, elapsed_seconds) = live.map_or_else(
                || (Vec::new(), summary.detail.clone(), 0),
                |worker| {
                    (worker.job.recent_steps.clone(), worker.job.stream_preview.clone(), worker.job.elapsed_seconds)
                },
            );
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
                detail: summary.detail,
                stream_preview,
                recent_steps,
                elapsed_seconds,
            }
        })
        .collect();
    let bytes = to_bytes(&AgentSnapshotList { agents })?;
    Ok(Reply::Now(Called::output(turn, bytes)))
}

/// Handles Main's `read_agent_transcript` tool call from [`AgentView`]'s append-only timeline.
pub fn handle_read_agent_transcript(
    bridge: &QueueBridge,
    call: &Call,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<ReadAgentTranscript>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("the input of `read_agent_transcript`: {fault}"))));
        }
    };
    let Some(agent_id) = u32::try_from(request.agent_id).ok().map(AgentId::new) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown agent_id `{}`", request.agent_id))));
    };
    let Some(detail) = bridge.agent_view.detail(agent_id, 0) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown agent_id `{}`", request.agent_id))));
    };
    let limit = request.limit.unwrap_or(DEFAULT_TRANSCRIPT_LIMIT);
    let (newest, omitted) = newest_before(detail.timeline, request.before, limit);
    let transcript = AgentTranscript {
        agent_id: u64::from(detail.summary.agent_id.raw()),
        title: detail.summary.title,
        branch: detail.summary.branch.to_ref_name(),
        phase: Str::from_static(detail.summary.phase.as_str()),
        items: newest.into_iter().map(format_timeline_entry).collect(),
        omitted,
    };
    let bytes = to_bytes(&transcript)?;
    Ok(Reply::Now(Called::output(turn, bytes)))
}

/// Handles one UI-initiated [`StageAgentAction`] by queuing its durable journal event on `QueueBridge`.
pub fn handle_stage_agent_action(
    bridge: &mut QueueBridge,
    action: StageAgentAction,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let pending = match action {
        StageAgentAction::Create { title, scope, profile, model, thought_level, initial_prompt } => {
            create_stage_agent_event(bridge, &title, scope, &profile, &model, thought_level, initial_prompt)
        }
        StageAgentAction::Rename { agent_id, title } => {
            let trimmed = title.as_str().trim();
            (!trimmed.is_empty()).then(|| {
                PendingJournalEvent::AgentRenamed(AgentRenamed { agent_id, title: truncate_utf8(trimmed, 72) })
            })
        }
        StageAgentAction::Rescope { agent_id, scope } => {
            Some(PendingJournalEvent::AgentRescoped(AgentRescoped { agent_id, scope: from_stage_scope(scope) }))
        }
        StageAgentAction::SetPinned { agent_id, pinned } => {
            Some(PendingJournalEvent::AgentPinned(AgentPinned { agent_id, pinned }))
        }
        StageAgentAction::SetRoster { agent_id, roster } => {
            Some(PendingJournalEvent::AgentRosterChanged(AgentRosterChanged {
                agent_id,
                state: from_stage_roster(roster),
            }))
        }
        StageAgentAction::SwitchConfig { agent_id, profile, model, thought_level } => {
            return handle_switch_config(bridge, agent_id, &profile, &model, thought_level, turn);
        }
        StageAgentAction::Prompt { agent_id, content, sources } => {
            return handle_prompt_agent(bridge, agent_id, content, sources, turn);
        }
        StageAgentAction::OpenGeneration { agent_id, reason } => open_stage_generation_event(bridge, agent_id, reason),
        StageAgentAction::Compact { agent_id } => {
            if let Some(detail) = bridge.agent_view.detail(agent_id, 0) {
                turn.to(path::<AcpSessions>(())).send(&HibernateSession { session: detail.summary.session })?;
            }
            open_stage_generation_event(bridge, agent_id, Str::from_static("Compacted context"))
        }
        StageAgentAction::Hibernate { agent_id } => {
            if let Some(detail) = bridge.agent_view.detail(agent_id, 0) {
                turn.to(path::<AcpSessions>(())).send(&HibernateSession { session: detail.summary.session })?;
            }
            if bridge.runtime_settings.auto_compact_on_hibernate {
                open_stage_generation_event(bridge, agent_id, Str::from_static("Auto-compacted on hibernate"))
            } else {
                None
            }
        }
        StageAgentAction::Stop { agent_id } => {
            if let Some(state) = effective_agent_state(bridge, agent_id) {
                let session = state.session;
                bridge.workers.retain(|worker| !worker.origin.has_session(&session));
                bridge.sync_stage_bus(turn)?;
                Some(PendingJournalEvent::SessionCancelled(aethereal_bloomery_llm::SessionCancelled {
                    session,
                    reason: Str::from_static("stopped by user"),
                }))
            } else {
                None
            }
        }
        StageAgentAction::ConfigureRuntime(mut settings) => {
            settings.active_lru_cap = settings.active_lru_cap.clamp(1, 32);
            bridge.runtime_settings = settings;
            bridge.sync_stage_bus(turn)?;
            None
        }
    };
    if let Some(event) = pending {
        bind_pending_event_stage(bridge, &event, turn)?;
        bridge.pending_events.push_back(event);
        bridge.pump_journal_append(turn)?;
    }
    Ok(())
}

struct EffectiveAgentState {
    generation: u32,
    session: SessionId,
    phase: AgentPhase,
    branch: HeadRef,
    config: AgentConfig,
}

fn effective_agent_state(bridge: &QueueBridge, agent_id: AgentId) -> Option<EffectiveAgentState> {
    let summary = bridge.agent_view.detail(agent_id, 0)?.summary;
    let mut state = EffectiveAgentState {
        generation: summary.generation,
        session: summary.session,
        phase: summary.phase,
        branch: summary.branch,
        config: summary.config,
    };
    for pending in &bridge.pending_events {
        match pending {
            PendingJournalEvent::AgentGenerationOpened(opened) if opened.agent_id == agent_id => {
                state.generation = opened.generation;
                state.session = opened.session.clone();
                state.branch = opened.branch.clone();
                state.config = opened.config.clone();
                state.phase = AgentPhase::Idle;
            }
            PendingJournalEvent::SessionCancelled(cancelled) if cancelled.session == state.session => {
                state.phase = AgentPhase::Stopped;
            }
            PendingJournalEvent::AgentConfigChanged(changed) if changed.agent_id == agent_id => {
                state.config = changed.config.clone();
            }
            PendingJournalEvent::AgentPrompted(prompted) if prompted.agent_id == agent_id => {
                state.phase = AgentPhase::Running;
            }
            _ => {}
        }
    }
    Some(state)
}

fn push_agent_session_config(
    session: &SessionId,
    config: &AgentConfig,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    if let AgentModelChoice::Explicit(model_id) = &config.model {
        turn.to(path::<AcpSessions>(()))
            .send(&SetSessionConfig { session: session.clone(), config: SessionConfig::Model(model_id.clone()) })?;
    }
    if let Some(level) = agent_thought_to_acp(config.thought_level) {
        turn.to(path::<AcpSessions>(()))
            .send(&SetSessionConfig { session: session.clone(), config: SessionConfig::ThoughtLevel(level) })?;
    }
    Ok(())
}

fn handle_prompt_agent(
    bridge: &mut QueueBridge,
    id: AgentId,
    content: Str,
    sources: Vec<aethereal_ui::SourceLocation>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    if content.as_str().trim().is_empty() {
        return Ok(());
    }
    if let Some(state) = effective_agent_state(bridge, id) {
        if matches!(state.phase, AgentPhase::Stopped | AgentPhase::Faulted) {
            let next_generation = state.generation.saturating_add(1);
            if let Ok(next_session) = agent_wire_session_id(id.session(next_generation)) {
                let reason = if state.phase == AgentPhase::Faulted {
                    Str::from_static("Resumed after fault")
                } else {
                    Str::from_static("Resumed after stop")
                };
                push_agent_session_config(&next_session, &state.config, turn)?;
                bridge.pending_events.push_back(PendingJournalEvent::AgentGenerationOpened(Box::new(
                    AgentGenerationOpened {
                        agent_id: id,
                        session: next_session,
                        generation: next_generation,
                        branch: state.branch,
                        config: state.config,
                        reason,
                    },
                )));
            }
        }
    }
    let element_sources =
        sources.into_iter().map(|loc| ElementSource { file: loc.file, line: loc.line, style: loc.style }).collect();
    bridge.pending_events.push_back(PendingJournalEvent::AgentPrompted(Box::new(AgentPrompted {
        agent_id: id,
        content,
        media: Vec::new(),
        sources: element_sources,
    })));
    bridge.pump_journal_append(turn)
}

fn handle_switch_config(
    bridge: &mut QueueBridge,
    agent_id: AgentId,
    profile: &Str,
    model: &Str,
    thought_level: StageThoughtLevel,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let config = stage_config_to_agent_config(profile, model, thought_level);
    let existing = effective_agent_state(bridge, agent_id);
    bridge.pending_events.push_back(PendingJournalEvent::AgentConfigChanged(Box::new(AgentConfigChanged {
        agent_id,
        config: config.clone(),
    })));
    if let Some(state) = existing {
        if state.config.profile == config.profile {
            push_agent_session_config(&state.session, &config, turn)?;
        } else {
            let next_generation = state.generation.saturating_add(1);
            if let Ok(next_session) = agent_wire_session_id(agent_id.session(next_generation)) {
                let reason = text!("Switched provider to {}", config.profile);
                push_agent_session_config(&next_session, &config, turn)?;
                bridge.pending_events.push_back(PendingJournalEvent::AgentGenerationOpened(Box::new(
                    AgentGenerationOpened {
                        agent_id,
                        session: next_session,
                        generation: next_generation,
                        branch: state.branch,
                        config,
                        reason,
                    },
                )));
            }
        }
    }
    bridge.pump_journal_append(turn)
}

const fn agent_thought_to_acp(level: AgentThoughtLevel) -> Option<ThoughtLevel> {
    match level {
        AgentThoughtLevel::ProviderDefault => None,
        AgentThoughtLevel::Low => Some(ThoughtLevel::Low),
        AgentThoughtLevel::Medium => Some(ThoughtLevel::Medium),
        AgentThoughtLevel::High => Some(ThoughtLevel::High),
    }
}

fn create_stage_agent_event(
    bridge: &mut QueueBridge,
    title: &Str,
    scope: StageAgentScope,
    profile: &Str,
    model: &Str,
    thought_level: StageThoughtLevel,
    initial_prompt: Option<Str>,
) -> Option<PendingJournalEvent> {
    let trimmed_title = title.as_str().trim();
    let agent_id = bridge.alloc_agent_id();
    let session = agent_wire_session_id(agent_id.session(1)).ok()?;
    let title_str = if trimmed_title.is_empty() {
        text!("Agent {}", agent_id.raw())
    } else {
        truncate_utf8(trimmed_title, 72)
    };
    let config = stage_config_to_agent_config(profile, model, thought_level);
    let event = AgentCreated {
        agent_id,
        session,
        generation: 1,
        branch: HeadRef::DeskAgent(agent_id),
        role: AgentRole::Agent,
        scope: from_stage_scope(scope),
        title: title_str,
        config,
        initial_prompt: initial_prompt.filter(|p| !p.as_str().trim().is_empty()),
    };
    Some(PendingJournalEvent::AgentCreated { event: Box::new(event), held: None, output: None })
}

fn open_stage_generation_event(bridge: &QueueBridge, agent_id: AgentId, reason: Str) -> Option<PendingJournalEvent> {
    let state = effective_agent_state(bridge, agent_id)?;
    let next_generation = state.generation.saturating_add(1);
    let session = agent_wire_session_id(agent_id.session(next_generation)).ok()?;
    let event = AgentGenerationOpened {
        agent_id,
        session,
        generation: next_generation,
        branch: state.branch,
        config: state.config,
        reason: if reason.is_empty() {
            Str::from_static("Continued session")
        } else {
            reason
        },
    };
    Some(PendingJournalEvent::AgentGenerationOpened(Box::new(event)))
}

/// Projects [`AgentView`] plus live worker step/preview overlays onto [`StageAgentSummary`] for `StageBus`.
pub fn project_stage_agents(bridge: &QueueBridge) -> Vec<StageAgentSummary> {
    let roster = bridge.agent_view.roster(bridge.active_lru_cap(), false);
    roster
        .agents
        .into_iter()
        .map(|summary| {
            let live = bridge.workers.iter().find(|worker| worker.origin.has_session(&summary.session));
            let (recent_steps, stream_preview, elapsed_seconds) = live.map_or_else(
                || (Vec::new(), summary.detail.clone(), 0),
                |worker| {
                    (worker.job.recent_steps.clone(), worker.job.stream_preview.clone(), worker.job.elapsed_seconds)
                },
            );
            StageAgentSummary {
                id: summary.agent_id,
                role: to_stage_role(summary.role),
                scope: to_stage_scope(summary.scope),
                title: summary.title,
                session: summary.agent_id.session(summary.generation),
                branch: summary.branch,
                phase: to_stage_phase(summary.phase),
                roster: to_stage_roster(summary.effective_bucket),
                pinned: summary.pinned,
                sticky: summary.sticky,
                behind_main: summary.behind_main,
                open_patch_count: summary.open_patch_count,
                profile: Str::copy_str(summary.config.profile.as_str()),
                model: summary.config.model.as_str().map_or_else(Str::empty, Str::copy_str),
                thought_level: to_stage_thought_level(summary.config.thought_level),
                detail: summary.detail,
                recent_steps,
                stream_preview,
                elapsed_seconds,
            }
        })
        .collect()
}

/// Links a newly queued Ready-to-Review patch to the agent that owns `branch`, if any.
pub fn link_patch_to_agent(
    bridge: &mut QueueBridge,
    patch_id: u64,
    title: &Str,
    branch: &HeadRef,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(agent_id) = bridge.agent_view.agent_by_branch(branch) else {
        return Ok(());
    };
    bridge.pending_events.push_back(PendingJournalEvent::AgentPatchLinked(AgentPatchLinked {
        agent_id,
        patch_id,
        title: title.clone(),
        branch: branch.clone(),
    }));
    bridge.pump_journal_append(turn)
}

/// Marks a merged or discarded patch closed on the agent that owns `branch`, if any.
pub fn close_agent_patch(
    bridge: &mut QueueBridge,
    patch_id: u64,
    branch: &HeadRef,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(agent_id) = bridge.agent_view.agent_by_branch(branch) else {
        return Ok(());
    };
    bridge.pending_events.push_back(PendingJournalEvent::AgentPatchClosed(AgentPatchClosed { agent_id, patch_id }));
    bridge.pump_journal_append(turn)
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

fn stage_config_to_agent_config(profile: &Str, model: &Str, thought_level: StageThoughtLevel) -> AgentConfig {
    let profile_str = profile.as_str().trim();
    let resolved_profile = AgentProfileName::parse(if profile_str.is_empty() {
        DEFAULT_PROFILE
    } else {
        profile_str
    })
    .unwrap_or_else(|_| AgentProfileName::parse(DEFAULT_PROFILE).expect("default profile is valid"));
    let resolved_model = AgentModelChoice::parse(Some(model.as_str())).unwrap_or(AgentModelChoice::ProviderDefault);
    AgentConfig {
        profile: resolved_profile,
        model: resolved_model,
        thought_level: from_stage_thought_level(thought_level),
    }
}

/// The newest `limit` items of `timeline` recorded before the sequence number `before`, or of all of it when none is
/// given, and how many older ones that leaves out.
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
        AgentTimelineItem::GenerationHandoff { seq, from_generation, to_generation, reason } => AgentTranscriptEntry {
            seq: seq.value(),
            generation: u64::from(to_generation),
            kind: Str::from_static("handoff"),
            text: text!("gen {from_generation} -> gen {to_generation}: {reason}"),
        },
        AgentTimelineItem::StatusNote { seq, generation, detail } => AgentTranscriptEntry {
            seq: seq.value(),
            generation: u64::from(generation),
            kind: Str::from_static("status"),
            text: detail,
        },
    }
}

const fn to_stage_role(role: AgentRole) -> StageAgentRole {
    match role {
        AgentRole::Main => StageAgentRole::Main,
        AgentRole::Agent => StageAgentRole::Agent,
    }
}

const fn to_stage_scope(scope: AgentScope) -> StageAgentScope {
    match scope {
        AgentScope::General => StageAgentScope::General,
        AgentScope::Project(project) => StageAgentScope::Project(project),
    }
}

fn from_stage_scope(scope: StageAgentScope) -> AgentScope {
    match scope {
        StageAgentScope::General => AgentScope::General,
        StageAgentScope::Project(project) => AgentScope::Project(project),
    }
}

const fn to_stage_phase(phase: AgentPhase) -> StageAgentPhase {
    match phase {
        AgentPhase::Idle => StageAgentPhase::Idle,
        AgentPhase::Running => StageAgentPhase::Running,
        AgentPhase::Stopped => StageAgentPhase::Stopped,
        AgentPhase::Faulted => StageAgentPhase::Faulted,
    }
}

const fn to_stage_roster(state: AgentRosterState) -> StageAgentRoster {
    match state {
        AgentRosterState::Active => StageAgentRoster::Active,
        AgentRosterState::Recent => StageAgentRoster::Recent,
        AgentRosterState::Archived => StageAgentRoster::Archived,
        AgentRosterState::Deleted => StageAgentRoster::Deleted,
    }
}

const fn from_stage_roster(state: StageAgentRoster) -> AgentRosterState {
    match state {
        StageAgentRoster::Active => AgentRosterState::Active,
        StageAgentRoster::Recent => AgentRosterState::Recent,
        StageAgentRoster::Archived => AgentRosterState::Archived,
        StageAgentRoster::Deleted => AgentRosterState::Deleted,
    }
}

const fn to_stage_thought_level(level: AgentThoughtLevel) -> StageThoughtLevel {
    match level {
        AgentThoughtLevel::ProviderDefault => StageThoughtLevel::ProviderDefault,
        AgentThoughtLevel::Low => StageThoughtLevel::Low,
        AgentThoughtLevel::Medium => StageThoughtLevel::Medium,
        AgentThoughtLevel::High => StageThoughtLevel::High,
    }
}

const fn from_stage_thought_level(level: StageThoughtLevel) -> AgentThoughtLevel {
    match level {
        StageThoughtLevel::ProviderDefault => AgentThoughtLevel::ProviderDefault,
        StageThoughtLevel::Low => AgentThoughtLevel::Low,
        StageThoughtLevel::Medium => AgentThoughtLevel::Medium,
        StageThoughtLevel::High => AgentThoughtLevel::High,
    }
}

/// Synchronizes every tracked agent session's stage scope binding into [`AcpSessions`] so project-scoped chats see
/// only their own stage's live tools.
pub fn sync_agent_stage_bindings(bridge: &mut QueueBridge, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    let roster = bridge.agent_view.roster(u32::MAX, true);
    for summary in roster.agents {
        let desired = agent_scope_to_session_stage(summary.scope);
        bind_session_stage(bridge, &summary.session, desired, turn)?;
    }
    Ok(())
}

/// Sends [`BindSessionStage`] to [`AcpSessions`] whenever `session`'s bound [`SessionStage`] changes.
pub fn bind_session_stage(
    bridge: &mut QueueBridge,
    session: &SessionId,
    stage: SessionStage,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    if bridge.bound_session_stages.get(session) == Some(&stage) {
        return Ok(());
    }
    bridge.bound_session_stages.insert(session.clone(), stage);
    turn.to(path::<AcpSessions>(())).send(&BindSessionStage { session: session.clone(), stage })?;
    Ok(())
}

fn bind_pending_event_stage(
    bridge: &mut QueueBridge,
    event: &PendingJournalEvent,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    match event {
        PendingJournalEvent::AgentCreated { event, .. } => {
            let stage = agent_scope_to_session_stage(event.scope);
            bind_session_stage(bridge, &event.session, stage, turn)
        }
        PendingJournalEvent::AgentRescoped(rescoped) => {
            if let Some(state) = effective_agent_state(bridge, rescoped.agent_id) {
                let stage = agent_scope_to_session_stage(rescoped.scope);
                bind_session_stage(bridge, &state.session, stage, turn)?;
            }
            Ok(())
        }
        PendingJournalEvent::AgentGenerationOpened(opened) => {
            if let Some(detail) = bridge.agent_view.detail(opened.agent_id, 0) {
                let stage = agent_scope_to_session_stage(detail.summary.scope);
                bind_session_stage(bridge, &opened.session, stage, turn)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

const fn agent_scope_to_session_stage(scope: AgentScope) -> SessionStage {
    match scope {
        AgentScope::Project(project) => SessionStage::Project(project),
        AgentScope::General => SessionStage::Unscoped,
    }
}
