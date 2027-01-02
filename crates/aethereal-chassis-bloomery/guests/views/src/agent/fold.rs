//! Pure journal event folding and state transitions for [`AgentView`](super::AgentView).

use super::{
    AgentConfigChanged, AgentCreated, AgentGeneration, AgentGenerationOpened, AgentLastTurn, AgentPatchClosed,
    AgentPatchLinked, AgentPhase, AgentPinned, AgentPrompted, AgentRecord, AgentRenamed, AgentRescoped, AgentRole,
    AgentRosterChanged, AgentRosterState, AgentTimelineItem, AgentView, LinkedPatch,
};
use crate::MAIN_SOURCE;
use aethereal_bloomery_agent::{AgentPauseChanged, AgentStateSaved};
use aethereal_bloomery_journal::{DispatchOutcome, Entry, HeadMoved, Seq};
use aethereal_bloomery_llm::{
    ContentBlock, SessionCancelled, SessionCompacted, SessionFaulted, ToolCallSettled, TurnCompleted, UserPrompted,
};
use aethereal_bloomery_tree::Commit;
use aethereal_data::{KindId, SchemaNodes, Str, text};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// Maximum summary preview bytes stored on one timeline tool step.
const MAX_TOOL_SUMMARY_BYTES: usize = 240;

/// Folds one journal entry using typed evolution-aware dispatch backed by `schemas`.
pub fn fold_entry_with_schemas(
    view: &mut AgentView,
    entry: &Entry,
    schemas: &BTreeMap<KindId, SchemaNodes>,
) -> DispatchOutcome<bool> {
    entry
        .dispatch(schemas)
        .on(|ev: AgentCreated| on_created(view, entry, ev))
        .on(|ev: AgentRenamed| on_renamed(view, entry, ev))
        .on(|ev: AgentRescoped| on_rescoped(view, entry, ev))
        .on(|ev: AgentPinned| on_pinned(view, entry, ev))
        .on(|ev: AgentConfigChanged| on_config_changed(view, entry, ev))
        .on(|ev: AgentRosterChanged| on_roster_changed(view, entry, ev))
        .on(|ev: AgentGenerationOpened| on_generation_opened(view, entry, ev))
        .on(|ev: AgentPrompted| on_agent_prompted(view, entry, ev))
        .on(|ev: AgentPatchLinked| on_patch_linked(view, entry, ev))
        .on(|ev: AgentPatchClosed| on_patch_closed(view, entry, ev))
        .on(|ev: UserPrompted| on_user_prompted(view, entry, ev))
        .on(|ev: ToolCallSettled| on_tool_settled(view, entry, ev))
        .on(|ev: TurnCompleted| on_turn_completed(view, entry, ev))
        .on(|ev: SessionCompacted| on_compacted(view, entry, ev))
        .on(|ev: SessionCancelled| on_cancelled(view, entry, ev))
        .on(|ev: SessionFaulted| on_faulted(view, entry, ev))
        .on(|ev: HeadMoved| on_head_moved(view, ev))
        .on(|ev: AgentPauseChanged| on_pause_changed(view, ev))
        .on(|ev: AgentStateSaved| on_state_saved(view, ev))
        .finish()
}

fn touch_activity(record: &mut AgentRecord, entry: &Entry) {
    record.last_activity_seq = record.last_activity_seq.max(entry.seq);
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    if record.roster_state == AgentRosterState::Recent {
        record.roster_state = AgentRosterState::Active;
    }
}

pub fn on_created(view: &mut AgentView, entry: &Entry, created: AgentCreated) -> bool {
    let generation_entry = AgentGeneration {
        generation: created.generation,
        session: created.session.clone(),
        branch: created.branch.clone(),
        profile: created.config.profile.clone(),
    };
    let initial_phase = if created.initial_prompt.is_some() {
        AgentPhase::Running
    } else {
        AgentPhase::Idle
    };
    let detail = if created.initial_prompt.is_some() {
        text!("Starting on {}", created.branch)
    } else {
        text!("Ready on {}", created.branch)
    };
    let record = AgentRecord {
        agent_id: created.agent_id,
        role: created.role,
        scope: created.scope,
        title: created.title,
        session: created.session.clone(),
        generation: created.generation,
        branch: created.branch,
        base_commit: view.main_commit,
        phase: initial_phase,
        pinned: created.role == AgentRole::Main,
        roster_state: AgentRosterState::Active,
        config: created.config,
        last_activity_seq: entry.seq,
        created_at_seq: entry.seq,
        updated_at_seq: entry.seq,
        detail,
        system_prompt: created.system_prompt,
        generations: vec![generation_entry],
        patches: Vec::new(),
        timeline: Vec::new(),
        last_turn: AgentLastTurn::None,
        last_prompt_seq: if created.initial_prompt.is_some() {
            entry.seq
        } else {
            Seq::ZERO
        },
        last_settle_seq: Seq::ZERO,
        archive_count: 0,
    };
    view.by_session.insert(created.session, (created.agent_id, created.generation));
    view.agents.insert(created.agent_id, record);
    true
}

pub fn on_renamed(view: &mut AgentView, entry: &Entry, renamed: AgentRenamed) -> bool {
    let Some(record) = view.agents.get_mut(&renamed.agent_id) else {
        return false;
    };
    record.title = renamed.title;
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_rescoped(view: &mut AgentView, entry: &Entry, rescoped: AgentRescoped) -> bool {
    let Some(record) = view.agents.get_mut(&rescoped.agent_id) else {
        return false;
    };
    record.scope = rescoped.scope;
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_pinned(view: &mut AgentView, entry: &Entry, pinned: AgentPinned) -> bool {
    let Some(record) = view.agents.get_mut(&pinned.agent_id) else {
        return false;
    };
    record.pinned = pinned.pinned;
    if pinned.pinned && record.roster_state == AgentRosterState::Recent {
        record.roster_state = AgentRosterState::Active;
    }
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_config_changed(view: &mut AgentView, entry: &Entry, changed: AgentConfigChanged) -> bool {
    let Some(record) = view.agents.get_mut(&changed.agent_id) else {
        return false;
    };
    record.config = changed.config;
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_roster_changed(view: &mut AgentView, entry: &Entry, changed: AgentRosterChanged) -> bool {
    let is_archived = matches!(changed.state, AgentRosterState::Archived | AgentRosterState::Deleted);
    if is_archived {
        view.paused.remove(&changed.agent_id);
    }
    let Some(record) = view.agents.get_mut(&changed.agent_id) else {
        return false;
    };
    if is_archived {
        record.archive_count = record.archive_count.saturating_add(1);
    }
    record.roster_state = changed.state;
    if changed.state == AgentRosterState::Active {
        record.last_activity_seq = record.last_activity_seq.max(entry.seq);
    }
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_generation_opened(view: &mut AgentView, entry: &Entry, opened: AgentGenerationOpened) -> bool {
    let Some(record) = view.agents.get_mut(&opened.agent_id) else {
        return false;
    };
    let from_generation = record.generation;
    record.generation = opened.generation;
    record.session = opened.session.clone();
    record.branch = opened.branch.clone();
    record.config = opened.config.clone();
    record.phase = AgentPhase::Idle;
    record.detail = opened.reason.clone();
    record.generations.push(AgentGeneration {
        generation: opened.generation,
        session: opened.session.clone(),
        branch: opened.branch,
        profile: opened.config.profile,
    });
    record.timeline.push(AgentTimelineItem::GenerationHandoff {
        seq: entry.seq,
        recorded_at_millis: entry.recorded_at_millis,
        from_generation,
        to_generation: opened.generation,
        reason: opened.reason,
    });
    touch_activity(record, entry);
    view.by_session.insert(opened.session, (opened.agent_id, opened.generation));
    true
}

pub fn on_agent_prompted(view: &mut AgentView, entry: &Entry, prompted: AgentPrompted) -> bool {
    let Some(record) = view.agents.get_mut(&prompted.agent_id) else {
        return false;
    };
    record.last_prompt_seq = record.last_prompt_seq.max(entry.seq);
    touch_activity(record, entry);
    true
}

pub fn on_patch_linked(view: &mut AgentView, entry: &Entry, linked: AgentPatchLinked) -> bool {
    let Some(record) = view.agents.get_mut(&linked.agent_id) else {
        return false;
    };
    if let Some(existing) = record.patches.iter_mut().find(|patch| patch.patch_id == linked.patch_id) {
        existing.open = true;
        existing.title = linked.title;
    } else {
        record.patches.push(LinkedPatch {
            patch_id: linked.patch_id,
            title: linked.title,
            branch: linked.branch,
            open: true,
        });
    }
    touch_activity(record, entry);
    true
}

pub fn on_patch_closed(view: &mut AgentView, entry: &Entry, closed: AgentPatchClosed) -> bool {
    let Some(record) = view.agents.get_mut(&closed.agent_id) else {
        return false;
    };
    if let Some(existing) = record.patches.iter_mut().find(|patch| patch.patch_id == closed.patch_id) {
        existing.open = false;
    }
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_user_prompted(view: &mut AgentView, entry: &Entry, prompted: UserPrompted) -> bool {
    let Some((agent_id, generation)) = view.by_session.get(&prompted.session).copied() else {
        return false;
    };
    let Some(record) = view.agents.get_mut(&agent_id) else {
        return false;
    };
    // A session that has ended takes no prompt, such as one its reactor recorded after the agent was stopped.
    let has_ended = matches!(record.phase, AgentPhase::Stopped | AgentPhase::Faulted);
    let is_taken = !has_ended || record.session != prompted.session;
    if is_taken {
        record.phase = AgentPhase::Running;
        record.detail = Str::from_static("Running turn");
    }
    record.last_prompt_seq = record.last_prompt_seq.max(entry.seq);

    record.timeline.push(AgentTimelineItem::UserTurn {
        seq: entry.seq,
        recorded_at_millis: entry.recorded_at_millis,
        generation,
        content: prompted.content,
        attachment_count: u32::try_from(prompted.attachments.len()).unwrap_or(u32::MAX),
    });
    touch_activity(record, entry);
    true
}

pub fn on_tool_settled(view: &mut AgentView, entry: &Entry, settled: ToolCallSettled) -> bool {
    let Some((agent_id, generation)) = view.by_session.get(&settled.session).copied() else {
        return false;
    };
    let Some(record) = view.agents.get_mut(&agent_id) else {
        return false;
    };
    let summary = truncate_summary(settled.content.as_str(), MAX_TOOL_SUMMARY_BYTES);
    record.detail = text!(
        "{} {}",
        if settled.is_error {
            "Failed"
        } else {
            "Ran"
        },
        settled.tool_name.as_str()
    );
    record.timeline.push(AgentTimelineItem::ToolStep {
        seq: entry.seq,
        recorded_at_millis: entry.recorded_at_millis,
        generation,
        tool_use_id: settled.tool_use_id,
        tool_name: settled.tool_name,
        input: settled.input,
        summary,
        is_error: settled.is_error,
    });
    touch_activity(record, entry);
    true
}

pub fn on_turn_completed(view: &mut AgentView, entry: &Entry, completed: TurnCompleted) -> bool {
    let Some((agent_id, generation)) = view.by_session.get(&completed.session).copied() else {
        return false;
    };
    let Some(record) = view.agents.get_mut(&agent_id) else {
        return false;
    };
    record.phase = AgentPhase::Idle;
    record.detail = truncate_summary(completed.assistant_text.as_str(), 120);
    if record.detail.is_empty() {
        record.detail = Str::from_static("Completed turn");
    }
    record.last_settle_seq = record.last_settle_seq.max(entry.seq);
    record.last_turn = AgentLastTurn::Completed {
        seq: entry.seq,
        session: completed.session,
        stop_reason: completed.stop_reason,
        assistant_text: completed.assistant_text.clone(),
    };
    record.timeline.push(AgentTimelineItem::AssistantTurn {
        seq: entry.seq,
        recorded_at_millis: entry.recorded_at_millis,
        generation,
        text: completed.assistant_text,
        stop_reason: completed.stop_reason,
    });
    touch_activity(record, entry);
    true
}

pub fn on_compacted(view: &mut AgentView, entry: &Entry, compacted: SessionCompacted) -> bool {
    let Some((agent_id, generation)) = view.by_session.get(&compacted.session).copied() else {
        return false;
    };
    let Some(record) = view.agents.get_mut(&agent_id) else {
        return false;
    };
    let summary = compacted
        .summary_messages
        .iter()
        .flat_map(|msg| msg.content.iter())
        .find_map(|block| match block {
            ContentBlock::Text(text) if !text.is_empty() => Some(truncate_summary(text.as_str(), 240)),
            _ => None,
        })
        .unwrap_or_else(|| Str::from_static("Context compacted"));
    record.timeline.push(AgentTimelineItem::CompactionDivider {
        seq: entry.seq,
        recorded_at_millis: entry.recorded_at_millis,
        generation,
        through_seq: compacted.through_seq,
        summary,
    });
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_cancelled(view: &mut AgentView, entry: &Entry, cancelled: SessionCancelled) -> bool {
    let Some((agent_id, generation)) = view.by_session.get(&cancelled.session).copied() else {
        return false;
    };
    let Some(record) = view.agents.get_mut(&agent_id) else {
        return false;
    };
    record.last_settle_seq = record.last_settle_seq.max(entry.seq);
    if record.session == cancelled.session {
        record.phase = AgentPhase::Stopped;
        record.detail = Str::from_static("Stopped");
    }
    record.timeline.push(AgentTimelineItem::StatusNote {
        seq: entry.seq,
        recorded_at_millis: entry.recorded_at_millis,
        generation,
        detail: Str::from_static("Session stopped"),
    });
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_faulted(view: &mut AgentView, entry: &Entry, faulted: SessionFaulted) -> bool {
    let Some((agent_id, generation)) = view.by_session.get(&faulted.session).copied() else {
        return false;
    };
    let Some(record) = view.agents.get_mut(&agent_id) else {
        return false;
    };
    record.last_settle_seq = record.last_settle_seq.max(entry.seq);
    if record.session == faulted.session {
        record.phase = AgentPhase::Faulted;
        record.detail = faulted.detail.clone();
    }
    record.timeline.push(AgentTimelineItem::StatusNote {
        seq: entry.seq,
        recorded_at_millis: entry.recorded_at_millis,
        generation,
        detail: faulted.detail,
    });
    record.updated_at_seq = record.updated_at_seq.max(entry.seq);
    true
}

pub fn on_head_moved(view: &mut AgentView, moved: HeadMoved) -> bool {
    let Some(commit) = moved.to.typed::<Commit>() else {
        return false;
    };
    if moved.symbol == MAIN_SOURCE.symbol() {
        view.main_commit = Some(commit);
        return !view.agents.is_empty();
    }
    view.branch_commits.insert(moved.symbol, commit);
    let mut matched = false;
    for record in view.agents.values_mut() {
        if record.branch.to_symbol().ok().as_ref() == Some(&moved.symbol) {
            if view.main_commit == Some(commit) {
                record.base_commit = Some(commit);
            }
            matched = true;
        }
    }
    matched
}

fn truncate_summary(raw: &str, max_bytes: usize) -> Str {
    let trimmed = raw.trim();
    if trimmed.len() <= max_bytes {
        return Str::copy_str(trimmed);
    }
    let mut end = max_bytes.saturating_sub(1);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    text!("{}…", &trimmed[..end])
}

pub fn on_pause_changed(view: &mut AgentView, changed: AgentPauseChanged) -> bool {
    if changed.paused {
        view.paused.insert(changed.agent_id)
    } else {
        view.paused.remove(&changed.agent_id)
    }
}

pub fn on_state_saved(view: &mut AgentView, saved: AgentStateSaved) -> bool {
    if view.saved_states.get(&saved.actor) == Some(&saved.state_envelope) {
        return false;
    }
    view.saved_states.insert(saved.actor, saved.state_envelope);
    true
}
