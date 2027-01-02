//! UI-initiated [`StageAgentAction`] translation and patch-to-agent linking backed on demand by `AgentView` (with
//! zero shadow `AgentView` or `Journal::Listen` scan).

use super::{
    PendingAgentLinkOp, PendingJournalEvent, ReviewQueue, ViewCheck, append, ask_view, decode_view_answer, pump_work,
};
use crate::queue::truncate_utf8;
use crate::{StageAgentAction, StageAgentRoster, StageAgentScope, StageThoughtLevel};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_acp::{AcpSessions, HibernateSession, SessionConfig, SetSessionConfig, ThoughtLevel};
use aethereal_bloomery_journal::HeadRef;
use aethereal_bloomery_llm::{AgentProfileName, SessionCancelled, SessionId};
use aethereal_bloomery_reactor::ViewQueried;
use aethereal_bloomery_views::{
    AgentAnswer, AgentConfig, AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentId, AgentModelChoice,
    AgentPatchClosed, AgentPatchLinked, AgentPhase, AgentPinned, AgentPrompted, AgentQuery, AgentRenamed,
    AgentRescoped, AgentRole, AgentRosterChanged, AgentRosterState, AgentScope, AgentSummary, AgentThoughtLevel,
    AgentView, ElementSource, agent_wire_session_id,
};
use aethereal_data::{Str, text};

/// Default ACP profile used when a caller omits `profile`.
const DEFAULT_PROFILE: &str = "agy";

/// Handles one UI-initiated [`StageAgentAction`], appending stateless events immediately and serializing state-reading
/// actions through on-demand `AgentView` queries once `Lane` is idle.
pub fn handle_stage_agent_action(
    queue: &mut ReviewQueue,
    action: StageAgentAction,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    match action {
        StageAgentAction::ConfigureRuntime(mut settings) => {
            settings.active_lru_cap = settings.active_lru_cap.clamp(1, 32);
            queue.host.runtime_settings = settings;
            Ok(())
        }
        StageAgentAction::Rename { agent_id, title } => {
            let trimmed = title.as_str().trim();
            if trimmed.is_empty() {
                return Ok(());
            }
            append::record(
                queue,
                PendingJournalEvent::AgentRenamed(AgentRenamed { agent_id, title: truncate_utf8(trimmed, 72) }),
                turn,
            )
        }
        StageAgentAction::Rescope { agent_id, scope } => append::record(
            queue,
            PendingJournalEvent::AgentRescoped(AgentRescoped { agent_id, scope: from_stage_scope(scope) }),
            turn,
        ),
        StageAgentAction::SetPinned { agent_id, pinned } => {
            append::record(queue, PendingJournalEvent::AgentPinned(AgentPinned { agent_id, pinned }), turn)
        }
        StageAgentAction::SetRoster { agent_id, roster } => append::record(
            queue,
            PendingJournalEvent::AgentRosterChanged(AgentRosterChanged { agent_id, state: from_stage_roster(roster) }),
            turn,
        ),
        other => {
            queue.host.pending_agent_actions.push_back(other);
            pump_next_agent_action(queue, turn)
        }
    }
}

pub fn pump_next_agent_action(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if queue.host.active_agent_action.is_some() || !queue.host.lane.is_idle() {
        return Ok(());
    }
    let Some(action) = queue.host.pending_agent_actions.pop_front() else {
        return Ok(());
    };

    let query = match &action {
        StageAgentAction::Create { .. } => AgentQuery::Roster { active_lru_cap: u32::MAX, include_deleted: true },
        StageAgentAction::SwitchConfig { agent_id, .. }
        | StageAgentAction::Prompt { agent_id, .. }
        | StageAgentAction::OpenGeneration { agent_id, .. }
        | StageAgentAction::Compact { agent_id }
        | StageAgentAction::Hibernate { agent_id }
        | StageAgentAction::Stop { agent_id } => AgentQuery::ById { agent_id: *agent_id, max_timeline: 0 },
        StageAgentAction::Rename { .. }
        | StageAgentAction::Rescope { .. }
        | StageAgentAction::SetPinned { .. }
        | StageAgentAction::SetRoster { .. }
        | StageAgentAction::ConfigureRuntime(_) => return pump_next_agent_action(queue, turn),
    };

    queue.host.active_agent_action = Some(action);
    if !ask_view::<AgentView>(&query, &ViewCheck::AgentAction, turn)? {
        queue.host.active_agent_action = None;
    }
    Ok(())
}

pub fn on_agent_action_view_read(
    queue: &mut ReviewQueue,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let Some(action) = queue.host.active_agent_action.take() else {
        return Ok(());
    };
    let answer = decode_view_answer::<AgentView>(turn, answered).ok();

    match action {
        StageAgentAction::Create {
            title,
            scope,
            profile,
            model,
            thought_level,
            initial_prompt,
            initial_media,
            system_prompt,
        } => {
            let max_existing = match answer {
                Some(AgentAnswer::Roster(roster)) => {
                    roster.agents.iter().map(|agent| agent.agent_id.raw()).max().unwrap_or(0)
                }
                _ => 0,
            };
            let next_raw = queue.host.next_agent_id.max(max_existing.saturating_add(1)).max(1);
            queue.host.next_agent_id = next_raw.saturating_add(1);
            let agent_id = AgentId::new(next_raw);
            if let Ok(session) = agent_wire_session_id(agent_id.session(1)) {
                let trimmed = title.as_str().trim();
                let title_str = if trimmed.is_empty() {
                    text!("Agent {}", agent_id.raw())
                } else {
                    truncate_utf8(trimmed, 72)
                };
                let config = stage_config_to_agent_config(&profile, &model, thought_level);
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
                append::record(queue, PendingJournalEvent::AgentCreated { event: Box::new(event) }, turn)?;
            }
        }
        StageAgentAction::SwitchConfig { agent_id, profile, model, thought_level } => {
            let config = stage_config_to_agent_config(&profile, &model, thought_level);
            let changed = AgentConfigChanged { agent_id, config: config.clone() };
            append::record(queue, PendingJournalEvent::AgentConfigChanged(Box::new(changed)), turn)?;
            if let Some(summary) = detail_summary(answer) {
                if summary.config.profile == config.profile {
                    push_agent_session_config(&summary.session, &config, turn)?;
                } else {
                    let next_generation = summary.generation.saturating_add(1);
                    if let Ok(next_session) = agent_wire_session_id(agent_id.session(next_generation)) {
                        let reason = text!("Switched provider to {}", config.profile);
                        push_agent_session_config(&next_session, &config, turn)?;
                        let opened = AgentGenerationOpened {
                            agent_id,
                            session: next_session,
                            generation: next_generation,
                            branch: summary.branch,
                            config,
                            reason,
                        };
                        append::record(queue, PendingJournalEvent::AgentGenerationOpened(Box::new(opened)), turn)?;
                    }
                }
            }
        }
        StageAgentAction::Prompt { agent_id, content, media, sources } => {
            if !(content.as_str().trim().is_empty() && media.is_empty()) {
                if let Some(summary) = detail_summary(answer) {
                    let was_stopped_in_flight = queue.host.stopping_generations.remove(&(agent_id, summary.generation));
                    if was_stopped_in_flight || matches!(summary.phase, AgentPhase::Stopped | AgentPhase::Faulted) {
                        let next_generation = summary.generation.saturating_add(1);
                        if let Ok(next_session) = agent_wire_session_id(agent_id.session(next_generation)) {
                            let reason = if summary.phase == AgentPhase::Faulted {
                                Str::from_static("Resumed after fault")
                            } else {
                                Str::from_static("Resumed after stop")
                            };
                            push_agent_session_config(&next_session, &summary.config, turn)?;
                            let opened = AgentGenerationOpened {
                                agent_id,
                                session: next_session,
                                generation: next_generation,
                                branch: summary.branch,
                                config: summary.config,
                                reason,
                            };
                            append::record(queue, PendingJournalEvent::AgentGenerationOpened(Box::new(opened)), turn)?;
                        }
                    }
                }
                let element_sources = sources
                    .into_iter()
                    .map(|loc| ElementSource { file: loc.file, line: loc.line, style: loc.style })
                    .collect();
                let prompted = AgentPrompted { agent_id, content, media, sources: element_sources };
                append::record(queue, PendingJournalEvent::AgentPrompted(Box::new(prompted)), turn)?;
            }
        }
        StageAgentAction::OpenGeneration { agent_id, reason } => {
            if let Some(summary) = detail_summary(answer) {
                open_generation(queue, agent_id, summary, reason, turn)?;
            }
        }
        StageAgentAction::Compact { agent_id } => {
            if let Some(summary) = detail_summary(answer) {
                turn.to(path::<AcpSessions>(())).send(&HibernateSession { session: summary.session.clone() })?;
                open_generation(queue, agent_id, summary, Str::from_static("Compacted context"), turn)?;
            }
        }
        StageAgentAction::Hibernate { agent_id } => {
            if let Some(summary) = detail_summary(answer) {
                turn.to(path::<AcpSessions>(())).send(&HibernateSession { session: summary.session.clone() })?;
                if queue.host.runtime_settings.auto_compact_on_hibernate {
                    open_generation(queue, agent_id, summary, Str::from_static("Auto-compacted on hibernate"), turn)?;
                }
            }
        }
        StageAgentAction::Stop { agent_id } => {
            if let Some(summary) = detail_summary(answer) {
                queue.host.stopping_generations.insert((agent_id, summary.generation));
                append::record(
                    queue,
                    PendingJournalEvent::SessionCancelled(SessionCancelled {
                        session: summary.session,
                        reason: Str::from_static("stopped by user"),
                    }),
                    turn,
                )?;
            }
        }
        StageAgentAction::Rename { .. }
        | StageAgentAction::Rescope { .. }
        | StageAgentAction::SetPinned { .. }
        | StageAgentAction::SetRoster { .. }
        | StageAgentAction::ConfigureRuntime(_) => {}
    }

    pump_work(queue, turn)
}

pub fn pump_next_agent_link(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if !queue.host.lane.is_idle() {
        return Ok(());
    }
    let Some(op) = queue.host.pending_agent_links.pop_front() else {
        return Ok(());
    };
    let query = AgentQuery::Roster { active_lru_cap: u32::MAX, include_deleted: true };
    let ctx = match op {
        PendingAgentLinkOp::Link { patch_id, title, branch } => ViewCheck::LinkAgentPatch { patch_id, title, branch },
        PendingAgentLinkOp::Close { patch_id, branch } => ViewCheck::CloseAgentPatch { patch_id, branch },
    };
    let _ = ask_view::<AgentView>(&query, &ctx, turn)?;
    Ok(())
}

pub fn on_link_agent_patch_read(
    queue: &mut ReviewQueue,
    patch_id: u64,
    title: Str,
    branch: HeadRef,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if let Ok(AgentAnswer::Roster(roster)) = decode_view_answer::<AgentView>(turn, answered) {
        if let Some(agent) = roster.agents.iter().find(|agent| agent.branch == branch) {
            let linked = AgentPatchLinked { agent_id: agent.agent_id, patch_id, title, branch };
            append::record(queue, PendingJournalEvent::AgentPatchLinked(linked), turn)?;
        }
    }
    pump_work(queue, turn)
}

pub fn on_close_agent_patch_read(
    queue: &mut ReviewQueue,
    patch_id: u64,
    branch: HeadRef,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if let Ok(AgentAnswer::Roster(roster)) = decode_view_answer::<AgentView>(turn, answered) {
        if let Some(agent) = roster.agents.iter().find(|agent| agent.branch == branch) {
            append::record(
                queue,
                PendingJournalEvent::AgentPatchClosed(AgentPatchClosed { agent_id: agent.agent_id, patch_id }),
                turn,
            )?;
        }
    }
    pump_work(queue, turn)
}

fn open_generation(
    queue: &mut ReviewQueue,
    agent_id: AgentId,
    summary: AgentSummary,
    reason: Str,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let next_generation = summary.generation.saturating_add(1);
    let Ok(session) = agent_wire_session_id(agent_id.session(next_generation)) else {
        return Ok(());
    };
    let event = AgentGenerationOpened {
        agent_id,
        session,
        generation: next_generation,
        branch: summary.branch,
        config: summary.config,
        reason: if reason.is_empty() {
            Str::from_static("Continued session")
        } else {
            reason
        },
    };
    append::record(queue, PendingJournalEvent::AgentGenerationOpened(Box::new(event)), turn)
}

fn detail_summary(answer: Option<AgentAnswer>) -> Option<AgentSummary> {
    match answer {
        Some(AgentAnswer::Detail(Some(detail))) => Some(detail.summary),
        _ => None,
    }
}

fn push_agent_session_config(
    session: &SessionId,
    config: &AgentConfig,
    turn: &mut Turn<'_, ReviewQueue>,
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

const fn from_stage_scope(scope: StageAgentScope) -> AgentScope {
    match scope {
        StageAgentScope::General => AgentScope::General,
        StageAgentScope::Project(project) => AgentScope::Project(project),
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

const fn from_stage_thought_level(level: StageThoughtLevel) -> AgentThoughtLevel {
    match level {
        StageThoughtLevel::ProviderDefault => AgentThoughtLevel::ProviderDefault,
        StageThoughtLevel::Low => AgentThoughtLevel::Low,
        StageThoughtLevel::Medium => AgentThoughtLevel::Medium,
        StageThoughtLevel::High => AgentThoughtLevel::High,
    }
}

const fn agent_thought_to_acp(level: AgentThoughtLevel) -> Option<ThoughtLevel> {
    match level {
        AgentThoughtLevel::ProviderDefault => None,
        AgentThoughtLevel::Low => Some(ThoughtLevel::Low),
        AgentThoughtLevel::Medium => Some(ThoughtLevel::Medium),
        AgentThoughtLevel::High => Some(ThoughtLevel::High),
    }
}
