//! Runtime `Harness` and compiled `wasm32` custom-section tests for [`HumanActor`] and [`BuildMedic`] (Bloomery
//! ADR-0005, ADR-0006).

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_agent::{
    AgentBus, AgentBusConfig, AgentBusEvent, AgentControl, AgentId, AgentMail, AgentSessionId, AgentStatus,
    AgentToolsSnapshot, BindAgentActor, DataLink, DeliverMail, DeliverTurnDone, HeadRef, HumanInbox, InboxEntryId,
    InboxEntryKind, Patch, PatchId, ReadAgentTools, ReadHumanInbox, Recipient, SubscribeColonyBridge, TurnDone,
};
use aethereal_bloomery_agents::{
    AutoTriagePolicy, BuildMedic, BuildMedicConfig, HumanActor, HumanActorConfig, ListInboxIn, ListInboxOut,
    MarkResolvedIn, MarkResolvedOut, ObserveBuildResult, ReadBranchHealthIn, ReadBranchHealthOut, ReadHumanActorInbox,
    RecordCircuitBreaker, RecordCompileError, RecordPatchEntry, ResetBranchFailuresIn, ResetBranchFailuresOut,
    SetAutoTriageIn, SetAutoTriageOut, SetWakeThresholdIn, SetWakeThresholdOut,
};
use aethereal_bloomery_journal::{Batch, Blob, Seq};
use aethereal_data::{Bound, Budget, Kind, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use aethereal_tools::{Call, Called, Caller};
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
#[kind(name = "bloomery.agents.test.tool_call_kind")]
enum AgentToolCall {
    ListInbox(ListInboxIn),
    MarkResolved(MarkResolvedIn),
    SetAutoTriage(SetAutoTriageIn),
    SetWakeThreshold(SetWakeThresholdIn),
    ReadBranchHealth(ReadBranchHealthIn),
    ResetBranchFailures(ResetBranchFailuresIn),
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
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.invoke_tool")]
struct InvokeTool {
    target: AgentId,
    call: AgentToolCall,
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
    Error(Str),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.recorded_events")]
struct RecordedEvents {
    prompts: Vec<Str>,
    statuses: Vec<(AgentStatus, Str)>,
    human_mail_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.read_recorded")]
struct ReadRecorded;

#[derive(Bound)]
#[kind(name = "bloomery.agents.test.pending_tool")]
enum PendingTool {
    Idle,
    Waiting { held: Held<AgentToolResult>, call: AgentToolCall },
}

#[derive(Bound)]
#[kind(name = "bloomery.agents.test.probe")]
struct AgentsProbe {
    prompts: Vec<Str>,
    statuses: Vec<(AgentStatus, Str)>,
    human_mail_count: u32,
    pending_binds: BTreeMap<Str, AgentId>,
    pending_tool: PendingTool,
    humans: Vec<ActorRef<HumanActor>>,
    medics: Vec<ActorRef<BuildMedic>>,
}

#[actor(spawns(HumanActor, BuildMedic), depends(AgentBus))]
impl AgentsProbe {
    fn begin(_: ProbeCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<AgentBus>(())).send(&SubscribeColonyBridge)?;
        Ok(Self {
            prompts: Vec::new(),
            statuses: Vec::new(),
            human_mail_count: 0,
            pending_binds: BTreeMap::new(),
            pending_tool: PendingTool::Idle,
            humans: Vec::new(),
            medics: Vec::new(),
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

    #[request]
    fn invoke_tool(&mut self, msg: InvokeTool, turn: &mut Turn<'_, Self>) -> Result<Reply<AgentToolResult>, Fault> {
        let (held, later) = turn.hold();
        self.pending_tool = PendingTool::Waiting { held, call: msg.call };
        turn.to(path::<AgentBus>(())).ask_bare(&ReadAgentTools { target: msg.target })?;
        Ok(Reply::Later(later))
    }

    #[answer]
    fn on_tools_snapshot(
        &mut self,
        answered: Answered<AgentToolsSnapshot>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let PendingTool::Waiting { held, call } = core::mem::replace(&mut self.pending_tool, PendingTool::Idle) else {
            return Ok(());
        };
        let Answered::Yes(snapshot) = answered else {
            turn.answer(held, &AgentToolResult::Error(Str::from_static("ReadAgentTools failed")))?;
            return Ok(());
        };
        let Some(worker) = snapshot.worker else {
            turn.answer(held, &AgentToolResult::Error(Str::from_static("no offered tool worker")))?;
            return Ok(());
        };
        let Ok(input) = turn.put(call.encode_input()?) else {
            turn.answer(held, &AgentToolResult::Error(Str::from_static("put tool input failed")))?;
            return Ok(());
        };
        let tool = Str::from_static(call.tool_name());
        self.pending_tool = PendingTool::Waiting { held, call };
        turn.to(worker).ask_bare(&Call { tool, input, caller: Caller::Owner })?;
        Ok(())
    }

    #[answer]
    fn on_tool_called(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let PendingTool::Waiting { held, call } = core::mem::replace(&mut self.pending_tool, PendingTool::Idle) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(Called::Output(bytes)) => call.decode_output(turn.read(&bytes)),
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
        })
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

fn invoke(
    harness: &mut Harness<Bench>,
    probe: ActorRef<AgentsProbe>,
    target: AgentId,
    call: AgentToolCall,
) -> Result<AgentToolResult, Unheard> {
    let asked = harness.ask(probe, &InvokeTool { target, call })?;
    harness.settle();
    Ok(unwrap_answer(harness.answer(asked)?, "InvokeTool"))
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
        review_card: None,
        sabi_evidence: Vec::new(),
        preview_wasm: None,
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

#[cfg(feature = "bundled")]
#[test]
fn compiled_wasm_declares_human_and_build_medic_with_tooling() {
    // Catches broken `bloomery.agents` multi-agent custom section emission, missing `HeadMoved` subscription, or
    // missing `Tooling` conformance in `aethereal.declared` on the real compiled `.wasm` binary.
    use aethereal_bloomery_agent::{declared_offers_tooling, read_agent_manifest};
    use aethereal_bloomery_journal::HeadMoved;

    let wasm = aethereal_bloomery_agents::wasm();
    let manifest = read_agent_manifest(wasm).expect("aethereal-bloomery-agents .wasm manifest must validate");
    assert_eq!(manifest.agents.len(), 2);

    let human = manifest.agent(&HumanActor::NAME).expect("HumanActor declared in bloomery.agents");
    assert_eq!(human.label.as_str(), "Human");
    assert!(human.subscriptions.is_empty());

    let medic = manifest.agent(&BuildMedic::NAME).expect("BuildMedic declared in bloomery.agents");
    assert_eq!(medic.label.as_str(), "Build Medic");
    assert_eq!(medic.subscriptions, vec![HeadMoved::KEY]);

    assert!(
        declared_offers_tooling(wasm, &HumanActor::NAME).expect("inspect HumanActor tooling"),
        "HumanActor must offer Tooling in aethereal.declared"
    );
    assert!(
        declared_offers_tooling(wasm, &BuildMedic::NAME).expect("inspect BuildMedic tooling"),
        "BuildMedic must offer Tooling in aethereal.declared"
    );
}
