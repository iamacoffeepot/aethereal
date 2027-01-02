//! UI-initiated [`StageAgentAction`] translation, patch-to-agent linking, and [`StageAgentSummary`] projection for
//! [`QueueBridge`]. Engine tools (`spawn_agent`, `list_agents`, `read_agent_transcript`) live on `ColonyRuntime`.

use super::{PendingJournalEvent, QueueBridge, truncate_utf8};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_acp::{
    AcpSessions, BindSessionStage, HibernateSession, SessionConfig, SessionStage, SetSessionConfig, ThoughtLevel,
};
use aethereal_bloomery_journal::HeadRef;
use aethereal_bloomery_llm::{AgentProfileName, MediaRef, SessionId};
use aethereal_bloomery_stage::{
    StageAgentAction, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope, StageAgentSummary,
    StageThoughtLevel,
};
use aethereal_bloomery_views::{
    AgentConfig, AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentId, AgentModelChoice, AgentPatchClosed,
    AgentPatchLinked, AgentPhase, AgentPinned, AgentPrompted, AgentRenamed, AgentRescoped, AgentRole,
    AgentRosterChanged, AgentRosterState, AgentScope, AgentThoughtLevel, ElementSource, agent_wire_session_id,
};
use aethereal_data::{Str, text};

/// Default ACP profile used when a caller omits `profile`.
const DEFAULT_PROFILE: &str = "agy";

/// Handles one UI-initiated [`StageAgentAction`] by queuing its durable journal event on `QueueBridge`.
pub fn handle_stage_agent_action(
    bridge: &mut QueueBridge,
    action: StageAgentAction,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let pending = match action {
        StageAgentAction::Create {
            title,
            scope,
            profile,
            model,
            thought_level,
            initial_prompt,
            initial_media,
            system_prompt,
        } => create_stage_agent_event(
            bridge,
            &title,
            scope,
            &profile,
            &model,
            thought_level,
            initial_prompt,
            initial_media,
            system_prompt,
        ),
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
        StageAgentAction::Prompt { agent_id, content, media, sources } => {
            return handle_prompt_agent(bridge, agent_id, content, media, sources, turn);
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
        bridge.record(event, turn)?;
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
    for recording in bridge.lane.commits() {
        match &recording.event {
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
    media: Vec<MediaRef>,
    sources: Vec<aethereal_ui::SourceLocation>,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    if content.as_str().trim().is_empty() && media.is_empty() {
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
                let opened = AgentGenerationOpened {
                    agent_id: id,
                    session: next_session,
                    generation: next_generation,
                    branch: state.branch,
                    config: state.config,
                    reason,
                };
                bridge.record(PendingJournalEvent::AgentGenerationOpened(Box::new(opened)), turn)?;
            }
        }
    }
    let element_sources =
        sources.into_iter().map(|loc| ElementSource { file: loc.file, line: loc.line, style: loc.style }).collect();
    let prompted = AgentPrompted { agent_id: id, content, media, sources: element_sources };

    bridge.record(PendingJournalEvent::AgentPrompted(Box::new(prompted)), turn)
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
    let changed = AgentConfigChanged { agent_id, config: config.clone() };
    bridge.record(PendingJournalEvent::AgentConfigChanged(Box::new(changed)), turn)?;
    if let Some(state) = existing {
        if state.config.profile == config.profile {
            push_agent_session_config(&state.session, &config, turn)?;
        } else {
            let next_generation = state.generation.saturating_add(1);
            if let Ok(next_session) = agent_wire_session_id(agent_id.session(next_generation)) {
                let reason = text!("Switched provider to {}", config.profile);
                push_agent_session_config(&next_session, &config, turn)?;
                let opened = AgentGenerationOpened {
                    agent_id,
                    session: next_session,
                    generation: next_generation,
                    branch: state.branch,
                    config,
                    reason,
                };
                bridge.record(PendingJournalEvent::AgentGenerationOpened(Box::new(opened)), turn)?;
            }
        }
    }

    Ok(())
}

const fn agent_thought_to_acp(level: AgentThoughtLevel) -> Option<ThoughtLevel> {
    match level {
        AgentThoughtLevel::ProviderDefault => None,
        AgentThoughtLevel::Low => Some(ThoughtLevel::Low),
        AgentThoughtLevel::Medium => Some(ThoughtLevel::Medium),
        AgentThoughtLevel::High => Some(ThoughtLevel::High),
    }
}

#[allow(clippy::too_many_arguments, reason = "forwards flat StageAgentAction::Create fields")]
fn create_stage_agent_event(
    bridge: &mut QueueBridge,
    title: &Str,
    scope: StageAgentScope,
    profile: &Str,
    model: &Str,
    thought_level: StageThoughtLevel,
    initial_prompt: Option<Str>,
    initial_media: Vec<MediaRef>,
    system_prompt: Str,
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
        initial_media,
        system_prompt,
    };
    Some(PendingJournalEvent::AgentCreated { event: Box::new(event) })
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
    let linked = AgentPatchLinked { agent_id, patch_id, title: title.clone(), branch: branch.clone() };

    bridge.record(PendingJournalEvent::AgentPatchLinked(linked), turn)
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

    bridge.record(PendingJournalEvent::AgentPatchClosed(AgentPatchClosed { agent_id, patch_id }), turn)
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
