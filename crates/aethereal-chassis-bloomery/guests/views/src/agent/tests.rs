//! Unit tests for [`AgentView`](super::AgentView) roster bucketing and append-only timelines.

use super::*;
use aethereal_bloomery_journal::Cause;
use aethereal_bloomery_llm::{AgentProfileName, ContentBlock, Message, Role, TurnStopReason};
use aethereal_data::{Kind, KindId, Plain, to_bytes};
use alloc::vec;

fn make_entry<T: Kind + Plain>(seq: u64, value: &T) -> Entry {
    make_entry_at(seq, 0, value)
}

fn make_entry_at<T: Kind + Plain>(seq: u64, recorded_at_millis: u64, value: &T) -> Entry {
    Entry {
        seq: Seq::new(seq),
        kind_key: T::KEY,
        kind_id: KindId::of::<T>(),
        payload: to_bytes(value).expect("encode test event"),
        citations: Vec::new(),
        cause: Cause::Seed,
        recorded_at_millis,
    }
}

fn default_config() -> AgentConfig {
    AgentConfig {
        profile: AgentProfileName::parse("agy").expect("profile"),
        model: AgentModelChoice::ProviderDefault,
        thought_level: AgentThoughtLevel::ProviderDefault,
    }
}

fn create_agent(view: &mut AgentView, seq: u64, id: u32, role: AgentRole, title: &str) {
    let agent_id = AgentId(id);
    let session = agent_wire_session_id(agent_id.session(1)).expect("session");
    let event = AgentCreated {
        agent_id,
        session,
        generation: 1,
        branch: HeadRef::DeskAgent(agent_id),
        role,
        scope: AgentScope::General,
        title: Str::copy_str(title),
        config: default_config(),
        initial_prompt: None,
        initial_media: Vec::new(),
        system_prompt: Str::empty(),
    };
    assert!(view.fold_entry(&make_entry(seq, &event)));
}

#[test]
fn sticky_and_lru_buckets_preserve_pinned_running_and_open_patch_agents() {
    let mut view = AgentView::default();
    create_agent(&mut view, 1, 0, AgentRole::Main, "Main");
    create_agent(&mut view, 2, 1, AgentRole::Agent, "Oldest Idle");
    create_agent(&mut view, 3, 2, AgentRole::Agent, "Pinned Idle");
    create_agent(&mut view, 4, 3, AgentRole::Agent, "Patch Holder");
    create_agent(&mut view, 5, 4, AgentRole::Agent, "Newest Idle");

    assert!(view.fold_entry(&make_entry(6, &AgentPinned { agent_id: AgentId(2), pinned: true })));
    assert!(view.fold_entry(&make_entry(
        7,
        &AgentPatchLinked {
            agent_id: AgentId(3),
            patch_id: 9,
            title: Str::from_static("Fix layout"),
            branch: HeadRef::DeskAgent(AgentId(3)),
        },
    )));

    let roster = view.roster(1, false);
    let bucket =
        |id: u32| roster.agents.iter().find(|agent| agent.agent_id == AgentId(id)).map(|agent| agent.effective_bucket);
    assert_eq!(bucket(0), Some(AgentRosterState::Active), "Main is always sticky");
    assert_eq!(bucket(2), Some(AgentRosterState::Active), "Pinned agent is sticky");
    assert_eq!(bucket(3), Some(AgentRosterState::Active), "Open patch holder is sticky");
    assert_eq!(bucket(4), Some(AgentRosterState::Active), "Newest idle fits LRU cap of 1");
    assert_eq!(bucket(1), Some(AgentRosterState::Recent), "Older idle spills to Recent");

    assert!(view.fold_entry(&make_entry(8, &AgentPatchClosed { agent_id: AgentId(3), patch_id: 9 })));
    assert!(
        view.fold_entry(&make_entry(
            9,
            &AgentRosterChanged { agent_id: AgentId(4), state: AgentRosterState::Archived },
        ))
    );
    assert!(
        view.fold_entry(&make_entry(
            10,
            &AgentRosterChanged { agent_id: AgentId(1), state: AgentRosterState::Deleted },
        ))
    );

    let roster_after = view.roster(1, false);
    assert!(roster_after.agents.iter().all(|agent| agent.agent_id != AgentId(1)));
    let archived = roster_after.agents.iter().find(|agent| agent.agent_id == AgentId(4)).expect("archived");
    assert_eq!(archived.effective_bucket, AgentRosterState::Archived);
}

#[test]
fn append_only_timeline_preserves_turns_across_compaction_and_generation_handoff() {
    let mut view = AgentView::default();
    create_agent(&mut view, 1, 7, AgentRole::Agent, "Polish Markdown");
    let gen1 = agent_wire_session_id(AgentId(7).session(1)).expect("gen1");
    let gen2 = agent_wire_session_id(AgentId(7).session(2)).expect("gen2");

    assert!(view.fold_entry(&make_entry(
        2,
        &UserPrompted {
            session: gen1.clone(),
            content: Str::from_static("Render tables in Review"),
            attachments: Vec::new(),
        },
    )));
    assert!(view.fold_entry(&make_entry(
        3,
        &TurnCompleted {
            session: gen1.clone(),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("Added table renderer"),
            slots: BTreeMap::new(),
        },
    )));
    assert!(view.fold_entry(&make_entry(
        4,
        &SessionCompacted {
            session: gen1,
            summary_messages: vec![Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text(Str::from_static("Summary: rendered markdown tables"))],
            }],
            through_seq: Seq::new(3),
        },
    )));
    assert!(view.fold_entry(&make_entry(
        5,
        &AgentGenerationOpened {
            agent_id: AgentId(7),
            session: gen2,
            generation: 2,
            branch: HeadRef::DeskAgent(AgentId(7)),
            config: default_config(),
            reason: Str::from_static("Switched provider"),
        },
    )));

    let detail = view.detail(AgentId(7), 0).expect("detail");
    assert_eq!(detail.generations.len(), 2);
    assert_eq!(detail.timeline.len(), 4);
    assert!(matches!(detail.timeline[0], AgentTimelineItem::UserTurn { generation: 1, .. }));
    assert!(matches!(detail.timeline[1], AgentTimelineItem::AssistantTurn { generation: 1, .. }));
    assert!(matches!(detail.timeline[2], AgentTimelineItem::CompactionDivider { .. }));
    assert!(matches!(
        detail.timeline[3],
        AgentTimelineItem::GenerationHandoff { from_generation: 1, to_generation: 2, .. }
    ));
}

#[test]
fn timeline_items_preserve_each_journal_entry_recorded_at_millis() {
    // Catches folding dropping `Entry::recorded_at_millis` so restored chat messages stamp with current wall time.
    let mut view = AgentView::default();
    create_agent(&mut view, 1, 9, AgentRole::Agent, "Timestamp Check");
    let gen1 = agent_wire_session_id(AgentId(9).session(1)).expect("gen1");
    let gen2 = agent_wire_session_id(AgentId(9).session(2)).expect("gen2");

    let user_millis = 1_750_000_010_000;
    let tool_millis = 1_750_000_025_000;
    let reply_millis = 1_750_000_040_000;
    let compact_millis = 1_750_000_055_000;
    let handoff_millis = 1_750_000_070_000;
    let fault_millis = 1_750_000_085_000;

    assert!(view.fold_entry(&make_entry_at(
        2,
        user_millis,
        &UserPrompted {
            session: gen1.clone(),
            content: Str::from_static("Inspect recorded timestamps"),
            attachments: Vec::new(),
        },
    )));
    assert!(view.fold_entry(&make_entry_at(
        3,
        tool_millis,
        &ToolCallSettled {
            session: gen1.clone(),
            tool_use_id: Str::from_static("call_1"),
            tool_name: aethereal_bloomery_llm::ToolName::parse("read_file").expect("tool name"),
            input: aethereal_bloomery_llm::ToolCallInput::Omitted,
            content: Str::from_static("ok"),
            attachments: Vec::new(),
            is_error: false,
            slot_updates: BTreeMap::new(),
        },
    )));
    assert!(view.fold_entry(&make_entry_at(
        4,
        reply_millis,
        &TurnCompleted {
            session: gen1.clone(),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("All recorded timestamps preserved"),
            slots: BTreeMap::new(),
        },
    )));
    assert!(view.fold_entry(&make_entry_at(
        5,
        compact_millis,
        &SessionCompacted {
            session: gen1,
            summary_messages: vec![Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text(Str::from_static("Summary"))],
            }],
            through_seq: Seq::new(4),
        },
    )));
    assert!(view.fold_entry(&make_entry_at(
        6,
        handoff_millis,
        &AgentGenerationOpened {
            agent_id: AgentId(9),
            session: gen2.clone(),
            generation: 2,
            branch: HeadRef::DeskAgent(AgentId(9)),
            config: default_config(),
            reason: Str::from_static("Continued"),
        },
    )));
    assert!(view.fold_entry(&make_entry_at(
        7,
        fault_millis,
        &SessionFaulted { session: gen2, detail: Str::from_static("Upstream timeout") },
    )));

    let detail = view.detail(AgentId(9), 0).expect("detail");
    let recorded: Vec<u64> = detail.timeline.iter().map(AgentTimelineItem::recorded_at_millis).collect();
    assert_eq!(recorded, vec![user_millis, tool_millis, reply_millis, compact_millis, handoff_millis, fault_millis]);
}

#[test]
fn a_prompt_recorded_after_its_agent_was_stopped_leaves_it_stopped() {
    // Catches the prompt of a request stopped at once, which the reactor records behind the stop, showing the agent as
    // running for good: the session has ended, so no turn of it ever completes.
    let mut view = AgentView::default();
    create_agent(&mut view, 1, 1, AgentRole::Agent, "Stopped");
    let session = agent_wire_session_id(AgentId(1).session(1)).expect("session");
    let cancelled = SessionCancelled { session: session.clone(), reason: Str::empty() };
    let prompted = UserPrompted { session, content: Str::from_static("go"), attachments: Vec::new() };

    view.fold_entry(&make_entry(3, &cancelled));
    view.fold_entry(&make_entry(4, &prompted));

    let phase = view.detail(AgentId(1), 0).map(|detail| detail.summary.phase);
    assert_eq!(phase, Some(AgentPhase::Stopped));
}

#[test]
fn colony_query_tracks_pauses_saved_states_and_turn_markers() {
    // Catches AgentView dropping AgentPauseChanged, AgentStateSaved, archive-clears-pause, or turn sequence markers
    // needed by ColonyRuntime without a direct Journal::Listen shadow scan.
    use aethereal_bloomery_agent::{AgentPauseChanged, AgentStateSaved};
    use aethereal_data::ActorPath;

    let mut view = AgentView::default();
    let agent_id = AgentId::new(7);
    let session = agent_wire_session_id(agent_id.session(1)).expect("session");
    let actor = ActorPath::new("bloomery.colony/bloomery.agents.default_agent:7");

    let created = AgentCreated {
        agent_id,
        session: session.clone(),
        generation: 1,
        branch: HeadRef::DeskAgent(agent_id),
        role: AgentRole::Agent,
        scope: AgentScope::General,
        title: Str::from_static("Worker"),
        config: default_config(),
        initial_prompt: Some(Str::from_static("Start")),
        initial_media: Vec::new(),
        system_prompt: Str::empty(),
    };
    assert!(view.fold_entry(&make_entry(1, &created)));
    assert!(view.fold_entry(&make_entry(2, &AgentPauseChanged { agent_id, paused: true })));
    assert!(
        view.fold_entry(&make_entry(3, &AgentStateSaved { actor: actor.clone(), state_envelope: vec![1, 2, 3, 4] }))
    );
    assert!(view.fold_entry(&make_entry(
        4,
        &TurnCompleted {
            session: session.clone(),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("Done"),
            slots: BTreeMap::new(),
        },
    )));

    let snap = view.colony_snapshot();
    assert_eq!(snap.paused, vec![agent_id]);
    assert_eq!(snap.saved_states.len(), 1);
    assert_eq!(snap.saved_states[0].actor, actor);
    assert_eq!(snap.saved_states[0].state_envelope, vec![1, 2, 3, 4]);
    let rec = snap.agents.iter().find(|entry| entry.summary.agent_id == agent_id).expect("agent entry");
    assert!(rec.paused);
    assert_eq!(rec.last_prompt_seq, Seq::new(1));
    assert_eq!(rec.last_settle_seq, Seq::new(4));
    assert_eq!(
        rec.last_turn,
        AgentLastTurn::Completed {
            seq: Seq::new(4),
            session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("Done"),
        }
    );

    assert!(view.fold_entry(&make_entry(5, &AgentRosterChanged { agent_id, state: AgentRosterState::Archived })));
    let after = view.colony_snapshot();
    assert!(after.paused.is_empty(), "archiving an agent clears its persisted pause");
}
