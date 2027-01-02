//! End-to-end deterministic integration tests for dynamic, hot-reloadable, chat-scoped stage tools across
//! `StageBus` -> `ColonyRuntime` -> `AcpSessions` -> `AcpSession` -> `Mcp` -> live stage actors.

use super::bus::{ColonyRuntime, ColonyRuntimeConfig};
use super::tests::{ReplayedColonyReactors, ensure_colony_views_deployed};
use crate::host::{NativeAcpSessions, NativeDriver, NativeJournal};
use aethereal_acp::{Acp, AcpSettings};
use aethereal_actor::{
    Actor, ActorRef, Answered, Beginning, Declared, Fault, Held, Reply, Root, Table as _, Turn, actor, path_as,
};
use aethereal_bloomery_acp::{
    AcpSessions, AcpSessionsSettings, AcpStack, CallStageTool, FIXED_COLONY_TOOL_NAMES, FIXED_STAGE_TOOL_NAMES,
    ListStageTools, StageToolList, defaults as acp_stack_defaults,
};
use aethereal_bloomery_agent::{AgentBus, Colony};
use aethereal_bloomery_journal::{Append, Appended, Batch, Cause, GetHead, HeadIs, Journal, JournalSettings, Seq};
use aethereal_bloomery_llm::{AcpDriver, AgentProfileName, SessionDriver, SessionId, SessionOpened};
use aethereal_bloomery_reactor::ReactorSettings;
use aethereal_bloomery_stage::{BindStageActor, OfferStageTools, StageBus, StageGuest, StageToolsOffered};
use aethereal_bloomery_views::{
    AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRescoped, AgentRole, AgentScope, AgentThoughtLevel,
};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{
    ActorPath, Bound, Budget, Json, JsonView, Kind, PathSegment, Plain, Str, from_bytes, read_json, text, to_bytes,
};
use aethereal_files::Files;
use aethereal_library::Library;
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Host as _};
use aethereal_tcp::Tcp;
use aethereal_tools::{
    Call, Called, Caller, ToolAnswer, ToolError, ToolOutput as _, ToolSheet, ToolSpec, Tools, tools,
};
use core::mem;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.stage_tools_test.insert_note")]
#[tool(name = "piano_insert_note", output = NoteInserted, doc = "Insert a MIDI note into the live piano score.")]
struct InsertNote {
    pitch: u8,
    beat: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_tools_test.note_inserted")]
struct NoteInserted {
    count: u32,
    pitch: u8,
    beat: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.stage_tools_test.transpose_input")]
#[tool(name = "piano_transpose", output = TransposeOutput, doc = "Transpose the live piano score by semitones.")]
struct TransposeInput {
    semitones: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_tools_test.transpose_output")]
struct TransposeOutput {
    version: u32,
    shifted_by: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_tools_test.stage_config")]
struct LiveStageConfig {
    version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_tools_test.close_stage")]
struct CloseStage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_tools_test.offer_tools_now")]
struct OfferToolsNow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_tools_test.offering_tools")]
struct OfferingTools;

#[derive(Bound)]
#[kind(name = "bloomery.stage_tools_test.pending_offer")]
enum PendingOffer {
    Idle,
    Waiting(Held<StageToolsOffered>),
}

#[derive(Bound)]
#[kind(name = "bloomery.stage_tools_test.live_stage")]
struct LivePianoStage {
    version: u32,
    notes: Vec<(u8, u32)>,
    total_transpose: i32,
    pending_offer: PendingOffer,
}

impl LivePianoStage {
    /// What the stage's build `version` offers: each build has a tool of its own.
    fn sheets(version: u32) -> Vec<ToolSheet> {
        if version == 1 {
            vec![ToolSheet::json_spec::<InsertNote>()]
        } else {
            vec![ToolSheet::json_spec::<TransposeInput>()]
        }
    }
}

#[tools]
#[actor(key = u64, depends(StageBus as StageGuest))]
impl LivePianoStage {
    #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
    fn begin(config: LiveStageConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { version: config.version, notes: Vec::new(), total_transpose: 0, pending_offer: PendingOffer::Idle })
    }

    #[tool(spec)]
    fn insert_note(&mut self, input: InsertNote) -> Result<NoteInserted, ToolError> {
        let InsertNote { pitch, beat } = input;
        if pitch > 127 {
            return Err(ToolError::refused(text!("MIDI pitch must be <= 127")));
        }
        self.notes.push((pitch, beat));

        Ok(NoteInserted { count: u32::try_from(self.notes.len()).unwrap_or(u32::MAX), pitch, beat })
    }

    #[tool(spec)]
    fn transpose(&mut self, input: TransposeInput) -> TransposeOutput {
        self.total_transpose = self.total_transpose.saturating_add(input.semitones);

        TransposeOutput { version: self.version, shifted_by: self.total_transpose }
    }

    #[request]
    fn offer_tools_now(
        &mut self,
        _: OfferToolsNow,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<StageToolsOffered>, Fault> {
        let (held, later) = turn.hold();
        self.pending_offer = PendingOffer::Waiting(held);
        let offer = OfferStageTools { tools: Self::sheets(self.version), worker: turn.me().protocol() };
        turn.to(path_as::<StageBus, StageGuest>(())).ask(&offer, &OfferingTools)?;
        Ok(Reply::Later(later))
    }

    #[answer]
    fn on_tools_offered(
        &mut self,
        (answered, OfferingTools): (Answered<StageToolsOffered>, OfferingTools),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let PendingOffer::Waiting(held) = mem::replace(&mut self.pending_offer, PendingOffer::Idle) {
            let reply = match answered {
                Answered::Yes(reply) => reply,
                Answered::No(why) => StageToolsOffered::Refused(text!("unanswered: {why:?}")),
            };
            turn.answer(held, &reply)?;
        }
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell returns Result")]
    fn close_stage(&mut self, _: CloseStage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        Ok(())
    }
}

fn keyed_root<T: Actor<Key = u64> + Root>(harness: &mut Harness<Headless>, key: u64) -> ActorRef<T> {
    let actor_path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let Some(seated) = harness.host().engine().table().found(&actor_path, Declared::of::<T>().key()) else {
        panic!("missing keyed root {} ({key})", T::NAME);
    };
    ActorRef::found(seated)
}

fn current_journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(HeadIs { head }) => Ok(head),
        other @ Answered::No(_) => Err(Unheard::Program(format!("GetHead failed: {other:?}"))),
    }
}

fn build_stage_tools_harness(label: &str) -> Result<(Harness<Headless>, Scratch, Seq), Unheard> {
    let dir = Scratch::new(label);
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by::<ReplayedColonyReactors>(ReactorSettings::default())
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults())
            .root::<StageBus>()
            .root::<AgentBus>()
            .root::<Colony>(),
    )?;
    ensure_colony_views_deployed(&mut harness)?;
    harness.add_root::<ColonyRuntime>(&(), ColonyRuntimeConfig::default())?;
    harness.add_root::<LivePianoStage>(&1, LiveStageConfig { version: 1 })?;
    harness.add_root::<LivePianoStage>(&2, LiveStageConfig { version: 2 })?;
    harness.settle();
    let bus = harness.root::<StageBus>();
    let project_one = aethereal_bloomery_journal::ProjectId::new(1);
    harness.tell(
        bus,
        &BindStageActor {
            actor: ActorPath::from_root(&PathSegment::new(LivePianoStage::NAME, &1_u64)),
            stage: project_one,
        },
    )?;
    harness.tell(
        bus,
        &BindStageActor {
            actor: ActorPath::from_root(&PathSegment::new(LivePianoStage::NAME, &2_u64)),
            stage: project_one,
        },
    )?;
    harness.settle();
    let head = current_journal_head(&mut harness)?;
    Ok((harness, dir, head))
}

fn append_events(harness: &mut Harness<Headless>, expect_head: Seq, batch: &Batch) -> Result<Seq, Unheard> {
    let bytes = to_bytes(batch).map_err(|why| Unheard::Program(format!("encode batch: {why}")))?;
    let blob = harness.put(bytes)?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Append { expect_head, batch: blob })?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(Appended::Committed { head, .. }) => Ok(head),
        other => Err(Unheard::Program(format!("append failed: {other:?}"))),
    }
}

fn open_scoped_agent_session(
    harness: &mut Harness<Headless>,
    head: Seq,
    agent_id: u32,
    session_name: &str,
    scope: AgentScope,
) -> Result<(Seq, SessionId), Unheard> {
    let session = SessionId::parse(session_name).expect("valid session id");
    let profile = AgentProfileName::parse("mock-agent").expect("valid profile name");
    let mut batch = Batch::new();
    batch
        .event(
            &AgentCreated {
                agent_id: AgentId(agent_id),
                session: session.clone(),
                generation: 1,
                branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(agent_id)),
                role: AgentRole::Agent,
                scope,
                title: text!("Test Agent {agent_id}"),
                config: AgentConfig {
                    profile: profile.clone(),
                    model: AgentModelChoice::ProviderDefault,
                    thought_level: AgentThoughtLevel::ProviderDefault,
                },
                initial_prompt: None,
                initial_media: Vec::new(),
                system_prompt: Str::empty(),
            },
            Cause::Seed,
        )
        .expect("stage AgentCreated");
    let head = append_events(harness, head, &batch)?;

    // Allow AgentView + ColonyRuntime to fold AgentCreated and send BindSessionStage before SessionOpened lands.
    harness.settle();

    let mut open_batch = Batch::new();
    open_batch
        .event(
            &SessionOpened {
                session: session.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile,
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::from_static("test system prompt"),
                tools: Vec::new(),
                slots: BTreeMap::new(),
                max_tool_result_bytes: 65_536,
            },
            Cause::Seed,
        )
        .expect("stage SessionOpened");
    let head = append_events(harness, head, &open_batch)?;
    Ok((head, session))
}

fn wait_until_mcp_has_tool(
    harness: &mut Harness<Headless>,
    session: &SessionId,
    expected_tool: &str,
    should_exist: bool,
) {
    let sessions = harness.root::<AcpSessions>();
    let mcp = harness.root::<Mcp>();
    let mut ok = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Some(scope) = harness.state(sessions).ok().and_then(|s| s.session_scope(session)) else {
            return false;
        };
        let has_tool = harness
            .state(mcp)
            .ok()
            .is_some_and(|m| m.scoped_tools(scope).iter().any(|sheet| sheet.name.as_str() == expected_tool));
        ok = has_tool == should_exist;
        ok
    });
    assert!(ok, "timed out waiting for session {session} Mcp tool `{expected_tool}` present={should_exist}");
}

fn scoped_tool_names(harness: &mut Harness<Headless>, session: &SessionId) -> Result<Vec<Str>, Unheard> {
    let sessions = harness.root::<AcpSessions>();
    let mcp = harness.root::<Mcp>();
    let Some(scope) = harness.state(sessions)?.session_scope(session) else {
        return Ok(Vec::new());
    };
    Ok(harness.state(mcp)?.scoped_tools(scope).into_iter().map(|sheet| sheet.name).collect())
}

fn call_session_tool(
    harness: &mut Harness<Headless>,
    session: &SessionId,
    tool: &str,
    input_bytes: Vec<u8>,
) -> Result<Called, Unheard> {
    let sessions = harness.root::<AcpSessions>();
    let scope = harness.state(sessions)?.session_scope(session).expect("session scope minted");
    let worker = harness.state(sessions)?.session_worker(session).expect("session worker alive");
    let blob = harness.put(input_bytes)?;
    let asked =
        harness.ask(worker, &Call { tool: Str::copy_str(tool), input: blob, caller: Caller::Scoped { scope } })?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(called) => Ok(called),
        other @ Answered::No(_) => Err(Unheard::Program(format!("tool `{tool}` did not answer: {other:?}"))),
    }
}

/// Calls the session's fixed tool `T` with `input`, as its agent does.
fn call_fixed_tool<T: ToolSpec<Input = T> + Plain>(
    harness: &mut Harness<Headless>,
    session: &SessionId,
    input: &T,
) -> Result<Called, Unheard> {
    call_session_tool(harness, session, <T as ToolSpec>::NAME, to_bytes(input)?)
}

/// The output `called` answered, a value of the kind `O`.
fn output_of<O: Plain>(harness: &mut Harness<Headless>, called: &Called) -> O {
    let Called::Output(bytes) = called else {
        panic!("expected Called::Output, got {called:?}");
    };

    O::from_value_bytes(harness.read(bytes).expect("output blob present")).expect("output of its sheet's schema")
}

/// The JSON `text` states.
fn json(text: &str) -> Json {
    Json::parse(text, &mut Budget::for_json(text)).expect("the text is JSON")
}

/// The names of the tools `listed`, in order.
fn names_of(listed: &StageToolList) -> Vec<&str> {
    listed.tools.iter().map(|tool| tool.name.as_str()).collect()
}

#[test]
fn stage_tools_are_strictly_scoped_per_chat_and_callable_directly_and_via_bridge() -> Result<(), Unheard> {
    // Catches stage tools leaking across stages or into Void chats, broken `StageBus -> QueueBridge -> AcpSessions ->
    // Mcp` synchronization, or broken direct / `call_stage_tool` dispatch to live stage actors.
    let (mut harness, _dir, head) = build_stage_tools_harness("isolation")?;
    let stage1_actor = keyed_root::<LivePianoStage>(&mut harness, 1);

    // 1. stage-1 offers piano_insert_note on StageBus.
    let offered = harness.ask(stage1_actor, &OfferToolsNow)?;
    harness.settle();
    assert_eq!(harness.answer(offered)?, Answered::Yes(StageToolsOffered::Accepted { revision: 1 }));

    // 2. Open three chat sessions: stage-1, stage-2, and void.
    let (head, stage1_session) = open_scoped_agent_session(
        &mut harness,
        head,
        1,
        "agent-1-g1",
        AgentScope::Project(aethereal_bloomery_journal::ProjectId::new(1)),
    )?;
    let (head, stage2_session) = open_scoped_agent_session(
        &mut harness,
        head,
        2,
        "agent-2-g1",
        AgentScope::Project(aethereal_bloomery_journal::ProjectId::new(2)),
    )?;
    let (_head, void_session) = open_scoped_agent_session(&mut harness, head, 3, "agent-3-g1", AgentScope::General)?;

    wait_until_mcp_has_tool(&mut harness, &stage1_session, "piano_insert_note", true);
    wait_until_mcp_has_tool(&mut harness, &stage2_session, <ListStageTools as ToolSpec>::NAME, true);

    // stage-1 sees bridge tools + piano_insert_note in Mcp.
    let s1_names = scoped_tool_names(&mut harness, &stage1_session)?;
    assert!(s1_names.contains(&Str::from_static("piano_insert_note")));
    assert!(FIXED_STAGE_TOOL_NAMES.iter().all(|name| s1_names.contains(&Str::from_static(name))), "{s1_names:?}");

    // stage-2 sees ONLY bridge tools (NOT piano_insert_note).
    let s2_names = scoped_tool_names(&mut harness, &stage2_session)?;
    assert!(!s2_names.contains(&Str::from_static("piano_insert_note")));
    assert!(FIXED_STAGE_TOOL_NAMES.iter().all(|name| s2_names.contains(&Str::from_static(name))), "{s2_names:?}");

    // void sees ZERO stage tools in Mcp (only fixed colony tools from ColonyRuntime).
    let void_stage_tools: Vec<_> = scoped_tool_names(&mut harness, &void_session)?
        .into_iter()
        .filter(|name| !FIXED_COLONY_TOOL_NAMES.contains(&name.as_str()))
        .collect();
    assert!(void_stage_tools.is_empty(), "void session must not expose stage tools: {void_stage_tools:?}");

    // stage-1 calls list_stage_tools -> sees piano_insert_note at revision 1.
    let listed = call_fixed_tool(&mut harness, &stage1_session, &ListStageTools {})?;
    let listed: StageToolList = output_of(&mut harness, &listed);
    assert_eq!((listed.project_id, listed.revision), (Some(aethereal_bloomery_journal::ProjectId::new(1)), 1));
    assert_eq!(names_of(&listed), ["piano_insert_note"]);

    // stage-1 calls piano_insert_note DIRECTLY (typed bare bytes as Mcp forwards them).
    let direct_bytes = to_bytes(&InsertNote { pitch: 60, beat: 1 }).expect("encode InsertNote");
    let direct_reply = call_session_tool(&mut harness, &stage1_session, "piano_insert_note", direct_bytes)?;
    let Called::Output(reply_blob) = direct_reply else {
        panic!("expected Called::Output, got {direct_reply:?}")
    };
    let decoded: NoteInserted =
        from_bytes(harness.read(&reply_blob).expect("reply blob present"), &mut Budget::new(1 << 16))
            .expect("decode NoteInserted");
    assert_eq!(decoded, NoteInserted { count: 1, pitch: 60, beat: 1 });

    // stage-1 calls piano_insert_note VIA call_stage_tool bridge (JSON in -> JSON out).
    let insert = |input| CallStageTool { tool: text!("piano_insert_note"), input: json(input) };
    let bridge_reply = call_fixed_tool(&mut harness, &stage1_session, &insert(r#"{"pitch":64,"beat":2}"#))?;
    let ToolAnswer { output } = output_of(&mut harness, &bridge_reply);
    let bridge_tree = read_json(output.as_str(), &mut Budget::new(1 << 16)).expect("valid bridge JSON");
    assert_eq!(JsonView::root(&bridge_tree).field("count").and_then(|v| v.i64()), Some(2));
    assert_eq!(JsonView::root(&bridge_tree).field("pitch").and_then(|v| v.i64()), Some(64));
    assert_eq!(harness.state(stage1_actor)?.notes, vec![(60, 1), (64, 2)]);

    // A tool's own refusal propagates through call_stage_tool as Called::Refused without faulting the stage.
    let invalid_pitch = call_fixed_tool(&mut harness, &stage1_session, &insert(r#"{"pitch":200,"beat":3}"#))?;
    assert!(matches!(invalid_pitch, Called::Refused(_)), "out-of-range pitch must be refused: {invalid_pitch:?}");

    // stage-2 calls list_stage_tools -> empty tools for stage-2; call_stage_tool refuses piano_insert_note.
    let s2_listed = call_fixed_tool(&mut harness, &stage2_session, &ListStageTools {})?;
    let s2_listed: StageToolList = output_of(&mut harness, &s2_listed);
    assert!(s2_listed.tools.is_empty(), "stage-2 must not list stage-1 tools: {s2_listed:?}");

    let s2_refused = call_fixed_tool(&mut harness, &stage2_session, &insert(r#"{"pitch":60,"beat":1}"#))?;
    assert!(matches!(s2_refused, Called::Refused(_)), "stage-2 must be refused: {s2_refused:?}");

    // void session attempting call_stage_tool directly is cleanly refused.
    let void_refused = call_fixed_tool(&mut harness, &void_session, &insert(r#"{"pitch":60,"beat":1}"#))?;
    assert!(matches!(void_refused, Called::Refused(_)), "void session must be refused: {void_refused:?}");
    Ok(())
}

#[test]
fn stage_tools_hot_reload_and_withdraw_mid_session_without_chat_restart() -> Result<(), Unheard> {
    // Catches mid-session hot-reload failing to withdraw old tools and offer new tools on an already-open session, or
    // ending a stage actor leaving stale tools registered in Mcp or callable through call_stage_tool.
    let (mut harness, _dir, head) = build_stage_tools_harness("hot_reload_and_withdraw")?;
    let sessions = harness.root::<AcpSessions>();
    let stage_v1 = keyed_root::<LivePianoStage>(&mut harness, 1);
    let stage_v2 = keyed_root::<LivePianoStage>(&mut harness, 2);

    // 1. Register v1 (`piano_insert_note`) and open stage-1 chat session.
    let offered = harness.ask(stage_v1, &OfferToolsNow)?;
    harness.settle();
    assert_eq!(harness.answer(offered)?, Answered::Yes(StageToolsOffered::Accepted { revision: 1 }));

    let (head, stage1_session) = open_scoped_agent_session(
        &mut harness,
        head,
        1,
        "agent-1-g1",
        AgentScope::Project(aethereal_bloomery_journal::ProjectId::new(1)),
    )?;
    wait_until_mcp_has_tool(&mut harness, &stage1_session, "piano_insert_note", true);
    let initial_worker_actor = harness.state(sessions)?.session_worker(&stage1_session).expect("worker alive");

    // 2. Hot-reload stage-1 mid-session onto stage_v2 with a brand-new tool (`piano_transpose`), zero chat restart!
    let offered_v2 = harness.ask(stage_v2, &OfferToolsNow)?;
    harness.settle();
    assert_eq!(harness.answer(offered_v2)?, Answered::Yes(StageToolsOffered::Accepted { revision: 2 }));

    wait_until_mcp_has_tool(&mut harness, &stage1_session, "piano_transpose", true);
    let same_worker_actor = harness.state(sessions)?.session_worker(&stage1_session).expect("same worker alive");
    assert_eq!(initial_worker_actor, same_worker_actor, "hot-reload must not restart the chat session worker");

    let names = scoped_tool_names(&mut harness, &stage1_session)?;
    assert!(names.contains(&Str::from_static("piano_transpose")));
    assert!(!names.contains(&Str::from_static("piano_insert_note")));

    let listed = call_fixed_tool(&mut harness, &stage1_session, &ListStageTools {})?;
    let listed: StageToolList = output_of(&mut harness, &listed);
    assert_eq!(names_of(&listed), ["piano_transpose"]);

    // Calling new tool directly AND via call_stage_tool hits stage_v2.
    let direct_bytes = to_bytes(&TransposeInput { semitones: 5 }).expect("encode TransposeInput");
    let direct_reply = call_session_tool(&mut harness, &stage1_session, "piano_transpose", direct_bytes)?;
    let Called::Output(blob) = direct_reply else {
        panic!("expected Called::Output, got {direct_reply:?}")
    };
    let decoded: TransposeOutput =
        from_bytes(harness.read(&blob).expect("reply blob present"), &mut Budget::new(1 << 16))
            .expect("decode TransposeOutput");
    assert_eq!(decoded, TransposeOutput { version: 2, shifted_by: 5 });

    let insert = |input| CallStageTool { tool: text!("piano_insert_note"), input: json(input) };
    let transpose = |input| CallStageTool { tool: text!("piano_transpose"), input: json(input) };
    let bridge_reply = call_fixed_tool(&mut harness, &stage1_session, &transpose(r#"{"semitones":2}"#))?;
    let ToolAnswer { output } = output_of(&mut harness, &bridge_reply);
    let bridge_tree = read_json(output.as_str(), &mut Budget::new(1 << 16)).expect("valid bridge JSON");
    assert_eq!(JsonView::root(&bridge_tree).field("version").and_then(|v| v.i64()), Some(2));
    assert_eq!(JsonView::root(&bridge_tree).field("shifted_by").and_then(|v| v.i64()), Some(7));

    // Old tool is cleanly refused via call_stage_tool.
    let old_refused = call_fixed_tool(&mut harness, &stage1_session, &insert(r#"{"pitch":60,"beat":1}"#))?;
    assert!(matches!(old_refused, Called::Refused(_)), "old tool must be refused: {old_refused:?}");

    // 3. Ending active stage_v2 worker (unpin/crash) withdraws piano_transpose immediately from Mcp & bridge.
    harness.tell(stage_v2, &CloseStage)?;
    wait_until_mcp_has_tool(&mut harness, &stage1_session, "piano_transpose", false);

    let listed_after_end = call_fixed_tool(&mut harness, &stage1_session, &ListStageTools {})?;
    let listed_after_end: StageToolList = output_of(&mut harness, &listed_after_end);
    assert!(listed_after_end.tools.is_empty(), "ended stage must leave zero tools: {listed_after_end:?}");

    let ended_refused = call_fixed_tool(&mut harness, &stage1_session, &transpose(r#"{"semitones":1}"#))?;
    assert!(matches!(ended_refused, Called::Refused(_)), "ended stage tool must be refused: {ended_refused:?}");

    // 4. Re-register on stage_v1 and verify AgentRescoped to General immediately revokes stage tools from Mcp.
    let reoffered = harness.ask(stage_v1, &OfferToolsNow)?;
    harness.settle();
    assert_eq!(harness.answer(reoffered)?, Answered::Yes(StageToolsOffered::Accepted { revision: 4 }));
    wait_until_mcp_has_tool(&mut harness, &stage1_session, "piano_insert_note", true);

    let mut rescope_batch = Batch::new();
    rescope_batch
        .event(&AgentRescoped { agent_id: AgentId(1), scope: AgentScope::General }, Cause::Seed)
        .expect("stage AgentRescoped");
    let _ = append_events(&mut harness, head, &rescope_batch)?;
    wait_until_mcp_has_tool(&mut harness, &stage1_session, "piano_insert_note", false);
    let remaining_stage_tools: Vec<_> = scoped_tool_names(&mut harness, &stage1_session)?
        .into_iter()
        .filter(|name| !FIXED_COLONY_TOOL_NAMES.contains(&name.as_str()))
        .collect();
    assert!(
        remaining_stage_tools.is_empty(),
        "rescoped session must expose zero stage tools: {remaining_stage_tools:?}"
    );
    Ok(())
}
