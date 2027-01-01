//! Unit tests for [`AgentView`](super::AgentView) roster bucketing and append-only timelines.

use super::*;
use aethereal_bloomery_journal::Cause;
use aethereal_bloomery_llm::{AgentProfileName, ContentBlock, Message, Role, TurnStopReason};
use aethereal_data::{Kind, KindId, Plain, to_bytes};
use alloc::vec;

fn make_entry<T: Kind + Plain>(seq: u64, value: &T) -> Entry {
    Entry {
        seq: Seq::new(seq),
        kind_key: T::KEY,
        kind_id: KindId::of::<T>(),
        payload: to_bytes(value).expect("encode test event"),
        citations: Vec::new(),
        cause: Cause::Seed,
        recorded_at_millis: 0,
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
