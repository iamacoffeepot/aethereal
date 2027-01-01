//! Runtime `Harness` and compiled `wasm32` custom-section tests for [`HumanActor`], [`BuildMedic`], and
//! [`DefaultAgent`] (Bloomery
//! ADR-0005, ADR-0006).

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_agent::{
    AgentBinding, AgentBus, AgentBusConfig, AgentBusEvent, AgentControl, AgentId, AgentIdentity, AgentMail,
    AgentSessionId, AgentStatus, AgentToolsSnapshot, BindAgentActor, CodeSource, DataLink, DeliverIdentity,
    DeliverMail, DeliverTimer, DeliverTurnDone, HeadRef, HumanInbox, InboxEntryId, InboxEntryKind, Patch, PatchId,
    PatchPreviewWasm, PatchReviewCard, ReadAgentTools, ReadHumanInbox, Recipient, SessionScope, SubscribeColonyBridge,
    SupervisionScope, TimerToken, ToolsEndpoint, TurnDone,
};
use aethereal_bloomery_agents::{
    AutoReplyUpdate, AutoTriagePolicy, BuildMedic, BuildMedicConfig, DefaultAgent, DefaultAgentConfig,
    DefaultBuildEvent, HumanActor, HumanActorConfig, ListInboxIn, ListInboxOut, MarkResolvedIn, MarkResolvedOut,
    ObserveBuildResult, ReadBranchHealthIn, ReadBranchHealthOut, ReadHumanActorInbox, ReadSelfStateIn,
    ReadSelfStateOut, RecordCircuitBreaker, RecordCompileError, RecordPatchEntry, ResetBranchFailuresIn,
    ResetBranchFailuresOut, SetAutoTriageIn, SetAutoTriageOut, SetCodeSourceIn, SetCodeSourceOut, SetSelfNoteIn,
    SetSelfNoteOut, SetWakeThresholdIn, SetWakeThresholdOut,
};
use aethereal_bloomery_journal::{Batch, Blob, Seq};
#[cfg(feature = "bundled")]
use aethereal_data::Kind;
use aethereal_data::{Bound, Budget, Plain, Str, fixed, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use aethereal_tools::{Call, Called, Caller, ToolScope};
use core::num::NonZeroUsize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.probe_cfg")]
struct ProbeCfg;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.probe_err")]
struct ProbeErr(Str);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.spawn_human")]
struct SpawnHuman {
    key: u64,
    agent_id: AgentId,
    auto_triage: AutoTriagePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.spawn_medic")]
struct SpawnMedic {
    key: u64,
    agent_id: AgentId,
    wake_threshold: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.spawn_default")]
struct SpawnDefault {
    key: u64,
    agent_id: AgentId,
    note: Str,
    auto_reply_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.tool_call_kind")]
enum AgentToolCall {
    ListInbox(ListInboxIn),
    MarkResolved(MarkResolvedIn),
    SetAutoTriage(SetAutoTriageIn),
    SetWakeThreshold(SetWakeThresholdIn),
    ReadBranchHealth(ReadBranchHealthIn),
    ResetBranchFailures(ResetBranchFailuresIn),
    ReadSelfState(ReadSelfStateIn),
    SetSelfNote(SetSelfNoteIn),
    SetCodeSource(SetCodeSourceIn),
}

impl AgentToolCall {
    const fn tool_name(&self) -> &'static str {
        match self {
            Self::ListInbox(_) => "list_inbox",
            Self::MarkResolved(_) => "mark_resolved",
            Self::SetAutoTriage(_) => "set_auto_triage",
            Self::SetWakeThreshold(_) => "set_wake_threshold",
            Self::ReadBranchHealth(_) => "read_branch_health",
            Self::ResetBranchFailures(_) => "reset_branch_failures",
            Self::ReadSelfState(_) => "read_self_state",
            Self::SetSelfNote(_) => "set_self_note",
            Self::SetCodeSource(_) => "set_code_source",
        }
    }

    fn encode_input(&self) -> Result<Vec<u8>, Fault> {
        let encoded = match self {
            Self::ListInbox(input) => to_bytes(input),
            Self::MarkResolved(input) => to_bytes(input),
            Self::SetAutoTriage(input) => to_bytes(input),
            Self::SetWakeThreshold(input) => to_bytes(input),
            Self::ReadBranchHealth(input) => to_bytes(input),
            Self::ResetBranchFailures(input) => to_bytes(input),
            Self::ReadSelfState(input) => to_bytes(input),
            Self::SetSelfNote(input) => to_bytes(input),
            Self::SetCodeSource(input) => to_bytes(input),
        };
        match encoded {
            Ok(bytes) => Ok(bytes),
            Err(err) => Err(Fault::new(&ProbeErr(text!("encode tool input: {err:?}")))?),
        }
    }

    fn decode_output(&self, bytes: &[u8]) -> AgentToolResult {
        let mut budget = Budget::new(64 * 1024);
        match self {
            Self::ListInbox(_) => from_bytes::<ListInboxOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::ListInbox),
            Self::MarkResolved(_) => from_bytes::<MarkResolvedOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::MarkResolved),
            Self::SetAutoTriage(_) => from_bytes::<SetAutoTriageOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SetAutoTriage),
            Self::SetWakeThreshold(_) => from_bytes::<SetWakeThresholdOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SetWakeThreshold),
            Self::ReadBranchHealth(_) => from_bytes::<ReadBranchHealthOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::ReadBranchHealth),
            Self::ResetBranchFailures(_) => from_bytes::<ResetBranchFailuresOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::ResetBranchFailures),
            Self::ReadSelfState(_) => from_bytes::<ReadSelfStateOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::ReadSelfState),
            Self::SetSelfNote(_) => from_bytes::<SetSelfNoteOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SetSelfNote),
            Self::SetCodeSource(_) => from_bytes::<SetCodeSourceOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SetCodeSource),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.invoke_tool")]
struct InvokeTool {
    target: AgentId,
    call: AgentToolCall,
    caller: Caller,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.read_scopes")]
struct ReadScopes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.test_scopes")]
struct TestScopes {
    own: ToolScope,
    parent: ToolScope,
    peer: ToolScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.tool_result")]
enum AgentToolResult {
    ListInbox(ListInboxOut),
    MarkResolved(MarkResolvedOut),
    SetAutoTriage(SetAutoTriageOut),
    SetWakeThreshold(SetWakeThresholdOut),
    ReadBranchHealth(ReadBranchHealthOut),
    ResetBranchFailures(ResetBranchFailuresOut),
    ReadSelfState(ReadSelfStateOut),
    SetSelfNote(SetSelfNoteOut),
    SetCodeSource(SetCodeSourceOut),
    Refused(Str),
    Error(Str),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.recorded_events")]
struct RecordedEvents {
    prompts: Vec<Str>,
    statuses: Vec<(AgentStatus, Str)>,
    human_mail_count: u32,
    code_sources: Vec<(AgentBinding, CodeSource)>,
    session_tool_names: Vec<Str>,
    colony_tool_names: Vec<Str>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.read_recorded")]
struct ReadRecorded;

#[derive(Bound)]
#[kind(name = "bloomery.agents.test.pending_tool")]
enum PendingTool {
    Idle,
    Waiting { held: Held<AgentToolResult>, call: AgentToolCall, caller: Caller },
}

#[derive(Bound)]
#[kind(name = "bloomery.agents.test.probe")]
struct AgentsProbe {
    prompts: Vec<Str>,
    statuses: Vec<(AgentStatus, Str)>,
    human_mail_count: u32,
    code_sources: Vec<(AgentBinding, CodeSource)>,
    session_tool_names: Vec<Str>,
    colony_tool_names: Vec<Str>,
    scopes: TestScopes,
    pending_binds: BTreeMap<Str, AgentId>,
    pending_tool: PendingTool,
    humans: Vec<ActorRef<HumanActor>>,
    medics: Vec<ActorRef<BuildMedic>>,
    defaults: Vec<ActorRef<DefaultAgent>>,
}

#[actor(spawns(HumanActor, BuildMedic, DefaultAgent), depends(AgentBus))]
impl AgentsProbe {
    fn begin(_: ProbeCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<AgentBus>(())).send(&SubscribeColonyBridge)?;
        Ok(Self {
            prompts: Vec::new(),
            statuses: Vec::new(),
            human_mail_count: 0,
            code_sources: Vec::new(),
            session_tool_names: Vec::new(),
            colony_tool_names: Vec::new(),
            scopes: TestScopes {
                own: ToolScope::beginning(turn, fixed!("own")),
                parent: ToolScope::beginning(turn, fixed!("parent")),
                peer: ToolScope::beginning(turn, fixed!("peer")),
            },
            pending_binds: BTreeMap::new(),
            pending_tool: PendingTool::Idle,
            humans: Vec::new(),
            medics: Vec::new(),
            defaults: Vec::new(),
        })
    }

    #[tell]
    fn on_bus_event(&mut self, event: AgentBusEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            AgentBusEvent::Registered { actor, label, .. } => {
                if let Some(agent_id) = self.pending_binds.remove(&label) {
                    turn.to(path::<AgentBus>(())).send(&BindAgentActor { actor, agent_id })?;
                }
            }
            AgentBusEvent::PromptRequested { request, .. } => {
                self.prompts.push(request.text);
            }
            AgentBusEvent::StatusReported { status, detail, .. } => {
                self.statuses.push((status, detail));
            }
            AgentBusEvent::MailSent { recipient: Recipient::Human, .. } => {
                self.human_mail_count = self.human_mail_count.saturating_add(1);
            }
            AgentBusEvent::ToolsChanged { session_tools, colony_tools, .. } => {
                self.session_tool_names = session_tools.into_iter().map(|t| t.name).collect();
                self.colony_tool_names = colony_tools.into_iter().map(|t| t.name).collect();
            }
            AgentBusEvent::CodeSourceChanged { agent_id, source, .. } => {
                self.code_sources.push((agent_id, source));
            }
            _ => {}
        }
        Ok(())
    }

    #[tell]
    fn spawn_human(&mut self, msg: SpawnHuman, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pending_binds.insert(Str::from_static("Human"), msg.agent_id);
        let Ok(actor) = turn.spawn::<HumanActor>(&msg.key, HumanActorConfig { auto_triage: msg.auto_triage }) else {
            return Err(Fault::new(&ProbeErr(Str::from_static("spawn HumanActor failed")))?);
        };
        self.humans.push(actor);
        Ok(())
    }

    #[tell]
    fn spawn_medic(&mut self, msg: SpawnMedic, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pending_binds.insert(Str::from_static("Build Medic"), msg.agent_id);
        let cfg = BuildMedicConfig { wake_threshold: msg.wake_threshold };
        let Ok(actor) = turn.spawn::<BuildMedic>(&msg.key, cfg) else {
            return Err(Fault::new(&ProbeErr(Str::from_static("spawn BuildMedic failed")))?);
        };
        self.medics.push(actor);
        Ok(())
    }

    #[tell]
    fn spawn_default(&mut self, msg: SpawnDefault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pending_binds.insert(Str::from_static("DefaultAgent"), msg.agent_id);
        let cfg = DefaultAgentConfig { note: msg.note, auto_reply_enabled: msg.auto_reply_enabled };
        let Ok(actor) = turn.spawn::<DefaultAgent>(&msg.key, cfg) else {
            return Err(Fault::new(&ProbeErr(Str::from_static("spawn DefaultAgent failed")))?);
        };
        self.defaults.push(actor);
        Ok(())
    }

    #[request]
    fn invoke_tool(&mut self, msg: InvokeTool, turn: &mut Turn<'_, Self>) -> Result<Reply<AgentToolResult>, Fault> {
        let (held, later) = turn.hold();
        self.pending_tool = PendingTool::Waiting { held, call: msg.call, caller: msg.caller };
        turn.to(path::<AgentBus>(())).ask_bare(&ReadAgentTools { target: msg.target })?;
        Ok(Reply::Later(later))
    }

    #[answer]
    fn on_tools_snapshot(
        &mut self,
        answered: Answered<AgentToolsSnapshot>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let PendingTool::Waiting { held, call, caller } = core::mem::replace(&mut self.pending_tool, PendingTool::Idle)
        else {
            return Ok(());
        };
        let Answered::Yes(snapshot) = answered else {
            turn.answer(held, &AgentToolResult::Error(Str::from_static("ReadAgentTools failed")))?;
            return Ok(());
        };
        let ToolsEndpoint::Offered(worker) = snapshot.worker else {
            turn.answer(held, &AgentToolResult::Error(Str::from_static("no offered tool worker")))?;
            return Ok(());
        };
        let Ok(input) = turn.put(call.encode_input()?) else {
            turn.answer(held, &AgentToolResult::Error(Str::from_static("put tool input failed")))?;
            return Ok(());
        };
        let tool = Str::from_static(call.tool_name());
        self.pending_tool = PendingTool::Waiting { held, call, caller };
        turn.to(worker).ask_bare(&Call { tool, input, caller })?;
        Ok(())
    }

    #[answer]
    fn on_tool_called(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let PendingTool::Waiting { held, call, .. } = core::mem::replace(&mut self.pending_tool, PendingTool::Idle)
        else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(Called::Output(bytes)) => call.decode_output(turn.read(&bytes)),
            Answered::Yes(Called::Refused(reason)) => AgentToolResult::Refused(reason),
            Answered::Yes(other) => AgentToolResult::Error(text!("tool call failed: {other:?}")),
            Answered::No(_) => AgentToolResult::Error(Str::from_static("tool call dropped")),
        };
        turn.answer(held, &reply)?;
        Ok(())
    }

    #[request]
    fn read_recorded(&mut self, _: ReadRecorded) -> Result<RecordedEvents, Fault> {
        Ok(RecordedEvents {
            prompts: self.prompts.clone(),
            statuses: self.statuses.clone(),
            human_mail_count: self.human_mail_count,
            code_sources: self.code_sources.clone(),
            session_tool_names: self.session_tool_names.clone(),
            colony_tool_names: self.colony_tool_names.clone(),
        })
    }

    #[request]
    fn read_scopes(&mut self, _: ReadScopes) -> Result<TestScopes, Fault> {
        Ok(self.scopes)
    }
}

fn build_harness() -> Result<Harness<Bench>, Unheard> {
    let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
        .with_cycle::<()>()
        .add_root::<AgentBus>(&(), AgentBusConfig)?
        .add_root::<AgentsProbe>(&(), ProbeCfg)?
        .ready();
    let mut harness = Harness::<Bench>::bare(engine)?;
    harness.settle();
    Ok(harness)
}

fn unwrap_answer<T>(answered: Answered<T>, context: &str) -> T {
    match answered {
        Answered::Yes(value) => value,
        Answered::No(reason) => panic!("{context} did not answer: {reason:?}"),
    }
}

fn invoke_as(
    harness: &mut Harness<Bench>,
    probe: ActorRef<AgentsProbe>,
    target: AgentId,
    call: AgentToolCall,
    caller: Caller,
) -> Result<AgentToolResult, Unheard> {
    let asked = harness.ask(probe, &InvokeTool { target, call, caller })?;
    harness.settle();
    Ok(unwrap_answer(harness.answer(asked)?, "InvokeTool"))
}

fn invoke(
    harness: &mut Harness<Bench>,
    probe: ActorRef<AgentsProbe>,
    target: AgentId,
    call: AgentToolCall,
) -> Result<AgentToolResult, Unheard> {
    invoke_as(harness, probe, target, call, Caller::Owner)
}

#[test]
fn human_actor_ingests_typed_entries_and_serves_inbox_tools() -> Result<(), Unheard> {
    // Catches broken inbox classification, auto-triage policy handling, or tool wiring on HumanActor.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();
    let human_id = AgentId::new(1);

    harness.tell(probe, &SpawnHuman { key: 1, agent_id: human_id, auto_triage: AutoTriagePolicy::Manual })?;
    harness.settle();

    let human_actor = *harness.state(probe)?.humans.last().expect("HumanActor spawned");

    let mut batch = Batch::new();
    let diff_blob = batch.stage(&Blob(b"--- a/lib.rs\n+++ b/lib.rs\n".to_vec())).expect("stage diff");
    let patch = Patch {
        patch_id: PatchId::new(10),
        author: AgentId::new(4),
        source_branch: HeadRef::DeskAgent(AgentId::new(4)),
        target_branch: HeadRef::EngineMain,
        summary: Str::from_static("Tighten frame pacing"),
        diff_blob,
        build_ids: vec![Seq::new(12)],
        review_card: PatchReviewCard::Absent,
        sabi_evidence: Vec::new(),
        preview_wasm: PatchPreviewWasm::Absent,
    };
    let patch_ref = batch.stage(&patch).expect("stage patch");

    // Deliver a plain AgentMail (settle through AgentBus first), then typed Patch, CompileError, and CircuitBreaker records.
    harness.tell(
        bus,
        &DeliverMail {
            target: human_id,
            mail: AgentMail::new(Recipient::Agent(AgentId::new(2)), Str::from_static("Need design decision"))
                .at_millis(1000),
        },
    )?;
    harness.settle();
    harness.tell(
        human_actor,
        &RecordPatchEntry {
            sender: AgentId::new(4),
            patch_ref,
            diff_blob,
            title: Str::from_static("Tighten frame pacing"),
            summary: Str::from_static("Avoids double submit on idle frames."),
            occurred_at_millis: 2000,
        },
    )?;
    harness.tell(
        human_actor,
        &RecordCompileError {
            sender: AgentId::new(5),
            branch: HeadRef::DeskAgent(AgentId::new(5)),
            file_path: Str::from_static("src/medic.rs"),
            diagnostic: Str::from_static("expected u32, found Str"),
            occurred_at_millis: 3000,
        },
    )?;
    harness.tell(
        human_actor,
        &RecordCircuitBreaker {
            sender: AgentId::new(6),
            reason: Str::from_static("Reached 12 autonomous peer turns without human input"),
            autonomous_turns: 12,
            occurred_at_millis: 4000,
        },
    )?;
    harness.settle();

    let call = AgentToolCall::ListInbox(ListInboxIn { include_resolved: false });
    let listed = match invoke(&mut harness, probe, human_id, call)? {
        AgentToolResult::ListInbox(out) => out,
        other => panic!("expected ListInbox result, got {other:?}"),
    };
    assert_eq!(listed.pending_count, 4);
    assert_eq!(listed.unread_count, 4);
    assert_eq!(
        listed.entries.iter().map(|entry| entry.kind).collect::<Vec<_>>(),
        vec![
            InboxEntryKind::Message,
            InboxEntryKind::Patch,
            InboxEntryKind::CompileError,
            InboxEntryKind::CircuitBreaker,
        ]
    );

    // Resolve the first entry via mark_resolved tool and verify pending_count drops cleanly.
    let call = AgentToolCall::MarkResolved(MarkResolvedIn { entry_id: InboxEntryId::new(1) });
    let resolved = match invoke(&mut harness, probe, human_id, call)? {
        AgentToolResult::MarkResolved(out) => out,
        other => panic!("expected MarkResolved result, got {other:?}"),
    };
    assert!(resolved.resolved);
    assert_eq!(resolved.pending_count, 3);

    // Enable AutoResolvePlainMessages via set_auto_triage tool: plain mail auto-resolves, patches stay pending!
    let call = AgentToolCall::SetAutoTriage(SetAutoTriageIn { policy: AutoTriagePolicy::AutoResolvePlainMessages });
    let updated = match invoke(&mut harness, probe, human_id, call)? {
        AgentToolResult::SetAutoTriage(out) => out,
        other => panic!("expected SetAutoTriage result, got {other:?}"),
    };
    assert_eq!(updated.previous, AutoTriagePolicy::Manual);
    assert_eq!(updated.current, AutoTriagePolicy::AutoResolvePlainMessages);

    harness.tell(
        bus,
        &DeliverMail {
            target: human_id,
            mail: AgentMail::new(Recipient::Agent(AgentId::new(3)), Str::from_static("FYI cache warmed"))
                .at_millis(5000),
        },
    )?;
    harness.tell(
        bus,
        &DeliverMail {
            target: human_id,
            mail: AgentMail::new(Recipient::Agent(AgentId::new(4)), Str::from_static("Second patch ready"))
                .with_attachment(DataLink::for_patch(patch_ref, diff_blob, Str::from_static("Follow-up patch")))
                .at_millis(6000),
        },
    )?;
    harness.settle();

    let inbox_ask = harness.ask(human_actor, &ReadHumanActorInbox)?;
    harness.settle();
    let inbox: HumanInbox = unwrap_answer(harness.answer(inbox_ask)?, "ReadHumanActorInbox");
    assert_eq!(inbox.entries.len(), 6);
    assert!(inbox.entry(InboxEntryId::new(5)).is_some_and(|entry| entry.resolved), "plain note auto-resolved");
    assert!(
        inbox.entry(InboxEntryId::new(6)).is_some_and(|entry| !entry.resolved && entry.kind == InboxEntryKind::Patch),
        "patch entry must remain human-gated and unresolved"
    );

    Ok(())
}

#[test]
fn build_medic_stays_zero_token_until_threshold_and_tunes_via_tool() -> Result<(), Unheard> {
    // Catches BuildMedic waking its LLM cortex prematurely on a transient failure, failing to reset on green builds,
    // or ignoring set_wake_threshold tool updates.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();
    let medic_id = AgentId::new(2);

    harness.tell(probe, &SpawnMedic { key: 2, agent_id: medic_id, wake_threshold: 2 })?;
    harness.settle();

    let medic_actor = *harness.state(probe)?.medics.last().expect("BuildMedic spawned");

    // First transient failure on engine/main must stay strictly at 0 LLM tokens.
    harness.tell(
        medic_actor,
        &ObserveBuildResult {
            branch: HeadRef::EngineMain,
            build_seq: Seq::new(10),
            succeeded: false,
            diagnostic: Str::from_static("transient linker timeout"),
        },
    )?;
    harness.settle();

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert!(recorded.prompts.is_empty(), "single transient failure must stay at 0 LLM tokens");
    assert!(
        recorded.statuses.iter().any(|(status, _)| *status == AgentStatus::Reflex),
        "transient failure must report Reflex status"
    );

    // Green build resets the consecutive streak so a subsequent single failure stays at 0 tokens too.
    harness.tell(
        medic_actor,
        &ObserveBuildResult {
            branch: HeadRef::EngineMain,
            build_seq: Seq::new(11),
            succeeded: true,
            diagnostic: Str::empty(),
        },
    )?;
    harness.tell(
        medic_actor,
        &ObserveBuildResult {
            branch: HeadRef::EngineMain,
            build_seq: Seq::new(12),
            succeeded: false,
            diagnostic: Str::from_static("missing trait bound"),
        },
    )?;
    harness.settle();

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert!(recorded.prompts.is_empty(), "failure #1 after green reset must remain at 0 LLM tokens");

    // Second consecutive failure hits wake_threshold=2 and wakes the LLM cortex.
    harness.tell(
        medic_actor,
        &ObserveBuildResult {
            branch: HeadRef::EngineMain,
            build_seq: Seq::new(13),
            succeeded: false,
            diagnostic: Str::from_static("missing trait bound persists"),
        },
    )?;
    harness.settle();

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert_eq!(recorded.prompts.len(), 1, "reaching wake_threshold must wake the LLM cortex once");
    assert!(recorded.prompts[0].as_str().contains("2 consecutive builds"));

    // Tune wake_threshold to 3 via set_wake_threshold tool and verify per-branch tracking on a second branch.
    let call = AgentToolCall::SetWakeThreshold(SetWakeThresholdIn { wake_threshold: 3 });
    let tuned = match invoke(&mut harness, probe, medic_id, call)? {
        AgentToolResult::SetWakeThreshold(out) => out,
        other => panic!("expected SetWakeThreshold result, got {other:?}"),
    };
    assert_eq!(tuned.previous, 2);
    assert_eq!(tuned.current, 3);

    let agent_branch = HeadRef::DeskAgent(AgentId::new(7));
    for seq in [20_u64, 21] {
        harness.tell(
            medic_actor,
            &ObserveBuildResult {
                branch: agent_branch.clone(),
                build_seq: Seq::new(seq),
                succeeded: false,
                diagnostic: Str::from_static("type mismatch"),
            },
        )?;
    }
    harness.settle();

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert_eq!(recorded.prompts.len(), 1, "two failures under threshold=3 must stay at 0 LLM tokens");

    // Third consecutive failure on agent_branch wakes the cortex.
    harness.tell(
        medic_actor,
        &ObserveBuildResult {
            branch: agent_branch.clone(),
            build_seq: Seq::new(22),
            succeeded: false,
            diagnostic: Str::from_static("type mismatch still failing"),
        },
    )?;
    harness.settle();

    let call = AgentToolCall::ReadBranchHealth(ReadBranchHealthIn { branch: agent_branch.clone() });
    let health = match invoke(&mut harness, probe, medic_id, call)? {
        AgentToolResult::ReadBranchHealth(out) => out,
        other => panic!("expected ReadBranchHealth result, got {other:?}"),
    };
    assert_eq!(health.wake_threshold, 3);
    assert_eq!(health.consecutive_failures, 3);
    assert_eq!(health.total_failures, 3);
    assert_eq!(health.woken_count, 1);

    let call = AgentToolCall::ResetBranchFailures(ResetBranchFailuresIn { branch: agent_branch });
    let reset = match invoke(&mut harness, probe, medic_id, call)? {
        AgentToolResult::ResetBranchFailures(out) => out,
        other => panic!("expected ResetBranchFailures result, got {other:?}"),
    };
    assert_eq!(reset.previous_consecutive, 3);

    // Completed cortex diagnosis forwards a concise report to Recipient::Human on AgentBus.
    harness.tell(
        bus,
        &DeliverTurnDone {
            target: medic_id,
            done: TurnDone {
                session: AgentSessionId::new(medic_id, 1),
                succeeded: true,
                summary: Str::from_static("Identified missing Plain derive on BranchState"),
                attachments: Vec::new(),
            },
        },
    )?;
    harness.settle();

    let inbox_ask = harness.ask(bus, &ReadHumanInbox)?;
    harness.settle();
    let bus_inbox: HumanInbox = unwrap_answer(harness.answer(inbox_ask)?, "ReadHumanInbox");
    assert_eq!(bus_inbox.entries.len(), 1);
    assert_eq!(bus_inbox.entries[0].body.as_str(), "Identified missing Plain derive on BranchState");

    // Pause control stops further wakes cleanly.
    harness.tell(medic_actor, &AgentControl::Pause)?;
    harness.settle();

    Ok(())
}

#[test]
fn default_agent_runs_zero_token_reflexes_and_serves_self_tools() -> Result<(), Unheard> {
    // Catches broken DefaultAgent 0-token ping/timer/build reflexes, broken mail-to-cortex forwarding, or broken
    // `read_self_state` / `set_self_note` `#[tool]` dispatch on the editable starter actor.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();
    let agent_id = AgentId::new(30);

    harness.tell(
        probe,
        &SpawnDefault { key: 30, agent_id, note: Str::from_static("initial note"), auto_reply_enabled: true },
    )?;
    harness.settle();

    let default_actor = harness.state(probe)?.defaults[0];

    // 1. `"ping"` mail with `auto_reply_enabled = true` triggers the 0-token reflex without waking the LLM cortex.
    harness.tell(
        bus,
        &DeliverMail { target: agent_id, mail: AgentMail::new(Recipient::Human, Str::from_static("ping")) },
    )?;
    harness.settle();

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert!(recorded.prompts.is_empty(), "ping reflex must stay at 0 LLM tokens");
    assert_eq!(recorded.human_mail_count, 1, "ping reflex must reply pong to sender");

    // 2. Non-ping mail forwards straight to the LLM cortex.
    harness.tell(
        bus,
        &DeliverMail {
            target: agent_id,
            mail: AgentMail::new(Recipient::Human, Str::from_static("review stage layout")),
        },
    )?;
    harness.settle();

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert_eq!(recorded.prompts, vec![Str::from_static("review stage layout")]);

    // 3. Timer, build event, and turn_done update durable counters at 0 tokens.
    harness.tell(bus, &DeliverTimer { target: agent_id, token: TimerToken::new(7) })?;
    harness.tell(
        default_actor,
        &DefaultBuildEvent {
            branch: HeadRef::DeskAgent(agent_id),
            build_seq: Seq::new(42),
            succeeded: true,
            summary: Str::from_static("compiled cleanly"),
        },
    )?;
    harness.tell(
        bus,
        &DeliverTurnDone {
            target: agent_id,
            done: TurnDone {
                session: AgentSessionId::new(agent_id, 1),
                succeeded: true,
                summary: Str::from_static("Completed review"),
                attachments: Vec::new(),
            },
        },
    )?;
    harness.settle();

    // 4. `read_self_state` and `set_self_note` tools operate cleanly at 0 LLM tokens.
    let state = match invoke(&mut harness, probe, agent_id, AgentToolCall::ReadSelfState(ReadSelfStateIn {}))? {
        AgentToolResult::ReadSelfState(out) => out,
        other => panic!("expected ReadSelfState result, got {other:?}"),
    };
    assert_eq!(state.turn_count, 1);
    assert_eq!(state.timer_count, 1);
    assert_eq!(state.reflex_count, 3);
    assert_eq!(state.last_note.as_str(), "initial note");
    assert!(state.auto_reply_enabled);
    assert!(!state.paused);

    let updated = match invoke(
        &mut harness,
        probe,
        agent_id,
        AgentToolCall::SetSelfNote(SetSelfNoteIn {
            note: Str::from_static("specialized reflex"),
            auto_reply: AutoReplyUpdate::Disabled,
        }),
    )? {
        AgentToolResult::SetSelfNote(out) => out,
        other => panic!("expected SetSelfNote result, got {other:?}"),
    };
    assert_eq!(updated.previous_note.as_str(), "initial note");
    assert_eq!(updated.current_note.as_str(), "specialized reflex");
    assert!(!updated.auto_reply_enabled);

    // 5. With `auto_reply_enabled = false`, `"ping"` now forwards to the LLM cortex.
    harness.tell(
        bus,
        &DeliverMail { target: agent_id, mail: AgentMail::new(Recipient::Human, Str::from_static("ping")) },
    )?;
    harness.settle();
    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert_eq!(recorded.prompts.len(), 2);

    // 5b. Verify `DefaultAgent` offers its tools strictly as `session_tools` (empty `colony_tools`) and enforces
    // unforgeable `Caller` authorization (`Owner`, `own_scope`, `parent_scope` allowed; unrelated `peer_scope` and
    // `Caller::Session` refused).
    let rec_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec: RecordedEvents = unwrap_answer(harness.answer(rec_ask)?, "ReadRecorded");
    assert!(rec.colony_tool_names.is_empty(), "DefaultAgent must keep self tools session-local");
    assert!(rec.session_tool_names.iter().any(|name| name.as_str() == "set_code_source"));

    let scopes_ask = harness.ask(probe, &ReadScopes)?;
    harness.settle();
    let scopes: TestScopes = unwrap_answer(harness.answer(scopes_ask)?, "ReadScopes");
    harness.tell(
        bus,
        &DeliverIdentity {
            target: agent_id,
            identity: AgentIdentity {
                agent_id,
                own_scope: SessionScope::Active(scopes.own),
                supervision: SupervisionScope::Child { parent_scope: SessionScope::Active(scopes.parent) },
            },
        },
    )?;
    harness.settle();

    let branch_a = HeadRef::DeskAgent(agent_id);
    let branch_b = HeadRef::Branch(Str::from_static("custom-reflex"));

    // Unrelated peer ToolScope and Caller::Session are REFUSED without emitting CodeSourceChanged.
    let peer_res = invoke_as(
        &mut harness,
        probe,
        agent_id,
        AgentToolCall::SetCodeSource(SetCodeSourceIn { source: CodeSource::Branch(branch_a.clone()) }),
        Caller::Scoped { scope: scopes.peer },
    )?;
    assert!(matches!(peer_res, AgentToolResult::Refused(_)), "unrelated peer must be refused: {peer_res:?}");

    let session_res = invoke_as(
        &mut harness,
        probe,
        agent_id,
        AgentToolCall::SetCodeSource(SetCodeSourceIn { source: CodeSource::Branch(branch_a.clone()) }),
        Caller::Session { session: 99 },
    )?;
    assert!(matches!(session_res, AgentToolResult::Refused(_)), "raw session caller must be refused: {session_res:?}");

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert!(recorded.code_sources.is_empty(), "refused callers must not emit CodeSourceChanged");

    // Own scope, parent scope, and Owner are all allowed and emit AgentBusEvent::CodeSourceChanged.
    let own_res = invoke_as(
        &mut harness,
        probe,
        agent_id,
        AgentToolCall::SetCodeSource(SetCodeSourceIn { source: CodeSource::Branch(branch_a.clone()) }),
        Caller::Scoped { scope: scopes.own },
    )?;
    assert_eq!(
        own_res,
        AgentToolResult::SetCodeSource(SetCodeSourceOut { source: CodeSource::Branch(branch_a.clone()) })
    );

    let parent_res = invoke_as(
        &mut harness,
        probe,
        agent_id,
        AgentToolCall::SetCodeSource(SetCodeSourceIn { source: CodeSource::Branch(branch_b.clone()) }),
        Caller::Scoped { scope: scopes.parent },
    )?;
    assert_eq!(
        parent_res,
        AgentToolResult::SetCodeSource(SetCodeSourceOut { source: CodeSource::Branch(branch_b.clone()) })
    );

    let owner_res = invoke_as(
        &mut harness,
        probe,
        agent_id,
        AgentToolCall::SetCodeSource(SetCodeSourceIn { source: CodeSource::Inherit }),
        Caller::Owner,
    )?;
    assert_eq!(owner_res, AgentToolResult::SetCodeSource(SetCodeSourceOut { source: CodeSource::Inherit }));

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert_eq!(
        recorded.code_sources,
        vec![
            (AgentBinding::Bound(agent_id), CodeSource::Branch(branch_a)),
            (AgentBinding::Bound(agent_id), CodeSource::Branch(branch_b)),
            (AgentBinding::Bound(agent_id), CodeSource::Inherit),
        ]
    );

    // 6. Pause and Archive controls behave cleanly.
    harness.tell(default_actor, &AgentControl::Pause)?;
    harness.settle();
    let paused_state = match invoke(&mut harness, probe, agent_id, AgentToolCall::ReadSelfState(ReadSelfStateIn {}))? {
        AgentToolResult::ReadSelfState(out) => out,
        other => panic!("expected ReadSelfState result, got {other:?}"),
    };
    assert!(paused_state.paused);

    harness.tell(default_actor, &AgentControl::Archive)?;
    harness.settle();
    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn compiled_wasm_declares_starter_agents_with_tooling() {
    // Catches broken `bloomery.agents` multi-agent custom section emission, missing `HeadMoved` subscription, or
    // missing `Tooling` conformance in `aethereal.declared` on the real compiled `.wasm` binary.
    use aethereal_bloomery_agent::{declared_offers_tooling, read_agent_manifest};
    use aethereal_bloomery_journal::HeadMoved;

    let wasm = aethereal_bloomery_agents::wasm();
    let manifest = read_agent_manifest(wasm).expect("aethereal-bloomery-agents .wasm manifest must validate");
    assert_eq!(manifest.agents.len(), 3);

    let human = manifest.agent(&HumanActor::NAME).expect("HumanActor declared in bloomery.agents");
    assert_eq!(human.label.as_str(), "Human");
    assert!(human.subscriptions.is_empty());

    let medic = manifest.agent(&BuildMedic::NAME).expect("BuildMedic declared in bloomery.agents");
    assert_eq!(medic.label.as_str(), "Build Medic");
    assert_eq!(medic.subscriptions, vec![HeadMoved::KEY]);

    let default_agent = manifest.agent(&DefaultAgent::NAME).expect("DefaultAgent declared in bloomery.agents");
    assert_eq!(default_agent.label.as_str(), "DefaultAgent");
    assert!(default_agent.subscriptions.is_empty());

    for (name, label) in
        [(&HumanActor::NAME, "HumanActor"), (&BuildMedic::NAME, "BuildMedic"), (&DefaultAgent::NAME, "DefaultAgent")]
    {
        assert!(
            declared_offers_tooling(wasm, name).expect("inspect starter agent tooling"),
            "{label} must offer Tooling in aethereal.declared"
        );
    }
}
