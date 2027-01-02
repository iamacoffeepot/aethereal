//! Runtime `Harness` and real compiled `wasm32` integration tests for [`HumanActor`], [`BuildMedic`], and
//! [`DefaultAgent`] (Bloomery ADR-0005, ADR-0006).

#![cfg(not(target_arch = "wasm32"))]

use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_agent::{
    AgentBus, AgentBusConfig, AgentBusEvent, AgentControl, AgentEvent, AgentId, AgentIdentity, AgentMail,
    AgentSessionId, AgentStateRestore, AgentStatus, AgentToolsSnapshot, BroadcastEvent, CodeSource, CompactionPolicy,
    DataLink, DataLinkPatch, DeliverIdentity, DeliverMail, DeliverPatchVerified, DeliverStateRestore, DeliverTimer,
    DeliverTurnDone, HeadRef, HumanInbox, InboxEntryId, InboxEntryKind, MergeStatus, Patch, PatchId, PatchPreviewWasm,
    PatchProposal, PatchReviewCard, PatchTestSummary, PatchVerificationOutcome, PatchVerified, ReadAgentTools,
    SessionScope, SubscribeColonyBridge, SupervisionScope, TimerToken, ToolsEndpoint, TurnDone, is_human_actor_path,
};
use aethereal_bloomery_agents::{
    AutoReplyUpdate, AutoTriagePolicy, BuildMedic, BuildMedicConfig, ChildSpawnConfig, DefaultAgent,
    DefaultAgentConfig, DefaultBuildEvent, HumanActor, HumanActorConfig, ListInboxIn, ListInboxOut, MarkResolvedIn,
    MarkResolvedOut, ObserveBuildResult, PatchPolicy, PatchReviewer, PolicyOverride, ReadBranchHealthIn,
    ReadBranchHealthOut, ReadEventStatsIn, ReadEventStatsOut, ReadHumanActorInbox, ReadSelfStateIn, ReadSelfStateOut,
    RecordCircuitBreaker, RecordCompileError, RecordPatchEntry, ResetBranchFailuresIn, ResetBranchFailuresOut,
    SendMailIn, SendMailOut, SendPatchIn, SendPatchOut, SetAutoTriageIn, SetAutoTriageOut, SetCodeSourceIn,
    SetCodeSourceOut, SetSelfNoteIn, SetSelfNoteOut, SetWakeThresholdIn, SetWakeThresholdOut, SpawnChildIn,
    SpawnChildOut, TerminateChildIn, TerminateChildOut,
};
use aethereal_bloomery_build::{BuildCompleted, BuildFailed};
use aethereal_bloomery_journal::{Batch, Blob, HeadMoved, Seq};
use aethereal_data::{ActorPath, Bound, Budget, Kind, Plain, Str, fixed, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use aethereal_tools::{Call, Called, Caller, ToolScope};
use core::num::NonZeroUsize;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.probe_cfg")]
struct ProbeCfg;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.probe_err")]
struct ProbeErr(Str);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.spawn_human")]
struct SpawnHuman {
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
    ReadEventStats(ReadEventStatsIn),
    ReadSelfState(ReadSelfStateIn),
    SetSelfNote(SetSelfNoteIn),
    SetCodeSource(SetCodeSourceIn),
    SendMail(SendMailIn),
    SendPatch(Box<SendPatchIn>),
    SpawnChild(SpawnChildIn),
    TerminateChild(TerminateChildIn),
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
            Self::ReadEventStats(_) => "read_event_stats",
            Self::ReadSelfState(_) => "read_self_state",
            Self::SetSelfNote(_) => "set_self_note",
            Self::SetCodeSource(_) => "set_code_source",
            Self::SendMail(_) => "send_mail",
            Self::SendPatch(_) => "send_patch",
            Self::SpawnChild(_) => "spawn_child",
            Self::TerminateChild(_) => "terminate_child",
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
            Self::ReadEventStats(input) => to_bytes(input),
            Self::ReadSelfState(input) => to_bytes(input),
            Self::SetSelfNote(input) => to_bytes(input),
            Self::SetCodeSource(input) => to_bytes(input),
            Self::SendMail(input) => to_bytes(input),
            Self::SendPatch(input) => to_bytes(input.as_ref()),
            Self::SpawnChild(input) => to_bytes(input),
            Self::TerminateChild(input) => to_bytes(input),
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
            Self::ReadEventStats(_) => from_bytes::<ReadEventStatsOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::ReadEventStats),
            Self::ReadSelfState(_) => from_bytes::<ReadSelfStateOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::ReadSelfState),
            Self::SetSelfNote(_) => from_bytes::<SetSelfNoteOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SetSelfNote),
            Self::SetCodeSource(_) => from_bytes::<SetCodeSourceOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SetCodeSource),
            Self::SendMail(_) => from_bytes::<SendMailOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SendMail),
            Self::SendPatch(_) => from_bytes::<SendPatchOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SendPatch),
            Self::SpawnChild(_) => from_bytes::<SpawnChildOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::SpawnChild),
            Self::TerminateChild(_) => from_bytes::<TerminateChildOut>(bytes, &mut budget)
                .map_or_else(|err| AgentToolResult::Error(text!("{err:?}")), AgentToolResult::TerminateChild),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.invoke_tool_by_path")]
struct InvokeToolByPath {
    target: ActorPath,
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
    ReadEventStats(ReadEventStatsOut),
    ReadSelfState(ReadSelfStateOut),
    SetSelfNote(SetSelfNoteOut),
    SetCodeSource(SetCodeSourceOut),
    SendMail(SendMailOut),
    SendPatch(SendPatchOut),
    SpawnChild(SpawnChildOut),
    TerminateChild(TerminateChildOut),
    Refused(Str),
    Error(Str),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.recorded_events")]
struct RecordedEvents {
    registered_paths: Vec<ActorPath>,
    unregistered_paths: Vec<ActorPath>,
    prompts: Vec<Str>,
    statuses: Vec<(AgentStatus, Str)>,
    human_mail_count: u32,
    path_mails: Vec<(ActorPath, Str)>,
    code_sources: Vec<(ActorPath, CodeSource)>,
    session_tool_names: Vec<Str>,
    colony_tool_names: Vec<Str>,
    verify_requests: Vec<(ActorPath, u64, ActorPath, HeadRef)>,
    compact_actors: Vec<ActorPath>,
    hibernate_actors: Vec<ActorPath>,
    scheduled_timers: Vec<(ActorPath, u64, TimerToken)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.test.read_recorded")]
struct ReadRecorded;

#[derive(Bound)]
#[kind(name = "bloomery.agents.test.pending_tool")]
enum PendingTool {
    Idle,
    Waiting { held: Held<AgentToolResult>, call: Box<AgentToolCall>, caller: Caller },
}

#[derive(Bound)]
#[kind(name = "bloomery.agents.test.probe")]
struct AgentsProbe {
    registered_paths: Vec<ActorPath>,
    unregistered_paths: Vec<ActorPath>,
    prompts: Vec<Str>,
    statuses: Vec<(AgentStatus, Str)>,
    human_mail_count: u32,
    path_mails: Vec<(ActorPath, Str)>,
    code_sources: Vec<(ActorPath, CodeSource)>,
    session_tool_names: Vec<Str>,
    colony_tool_names: Vec<Str>,
    verify_requests: Vec<(ActorPath, u64, ActorPath, HeadRef)>,
    compact_actors: Vec<ActorPath>,
    hibernate_actors: Vec<ActorPath>,
    scheduled_timers: Vec<(ActorPath, u64, TimerToken)>,
    saved_states: Vec<(ActorPath, aethereal_actor::Bytes)>,
    scopes: TestScopes,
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
            registered_paths: Vec::new(),
            unregistered_paths: Vec::new(),
            prompts: Vec::new(),
            statuses: Vec::new(),
            human_mail_count: 0,
            path_mails: Vec::new(),
            code_sources: Vec::new(),
            session_tool_names: Vec::new(),
            colony_tool_names: Vec::new(),
            verify_requests: Vec::new(),
            compact_actors: Vec::new(),
            hibernate_actors: Vec::new(),
            scheduled_timers: Vec::new(),
            saved_states: Vec::new(),
            scopes: TestScopes {
                own: ToolScope::beginning(turn, fixed!("own")),
                parent: ToolScope::beginning(turn, fixed!("parent")),
                peer: ToolScope::beginning(turn, fixed!("peer")),
            },
            pending_tool: PendingTool::Idle,
            humans: Vec::new(),
            medics: Vec::new(),
            defaults: Vec::new(),
        })
    }

    #[tell]
    fn on_bus_event(&mut self, event: AgentBusEvent) -> Result<(), Fault> {
        match event {
            AgentBusEvent::Registered { concrete, .. } => {
                self.registered_paths.push(concrete);
            }
            AgentBusEvent::Unregistered { concrete, .. } => {
                self.unregistered_paths.push(concrete);
            }
            AgentBusEvent::PromptRequested { request, .. } => {
                self.prompts.push(request.text);
            }
            AgentBusEvent::StatusReported { status, detail, .. } => {
                self.statuses.push((status, detail));
            }
            AgentBusEvent::MailSent { to, mail, .. } => {
                if is_human_actor_path(&to) {
                    self.human_mail_count = self.human_mail_count.saturating_add(1);
                }
                self.path_mails.push((to, mail.body));
            }
            AgentBusEvent::ToolsChanged { actor, session_tools, colony_tools, .. } => {
                if !is_human_actor_path(&actor) {
                    self.session_tool_names = session_tools.into_iter().map(|t| t.name).collect();
                    self.colony_tool_names = colony_tools.into_iter().map(|t| t.name).collect();
                }
            }
            AgentBusEvent::CodeSourceChanged { actor, source } => {
                self.code_sources.push((actor, source));
            }
            AgentBusEvent::VerifyPatchRequested { actor, request_id, sender, proposal } => {
                self.verify_requests.push((actor, request_id, sender, proposal.branch));
            }
            AgentBusEvent::CompactRequested { actor } => {
                self.compact_actors.push(actor);
            }
            AgentBusEvent::HibernateRequested { actor } => {
                self.hibernate_actors.push(actor);
            }
            AgentBusEvent::TimerScheduled { actor, delay_millis, token } => {
                self.scheduled_timers.push((actor, delay_millis, token));
            }
            AgentBusEvent::StateSaved { actor, state_envelope } => {
                self.saved_states.push((actor, state_envelope));
            }
            _ => {}
        }
        Ok(())
    }

    #[tell]
    fn spawn_human(&mut self, msg: SpawnHuman, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let cfg = HumanActorConfig { auto_triage: msg.auto_triage, patch_policy: PatchPolicy::BounceFailuresToSender };
        let spawned = turn.spawn::<HumanActor>(&(), cfg);
        let Ok(actor) = spawned else {
            return Err(Fault::new(&ProbeErr(Str::from_static("spawn HumanActor failed")))?);
        };
        self.humans.push(actor);
        Ok(())
    }

    #[tell]
    fn spawn_medic(&mut self, msg: SpawnMedic, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let cfg = BuildMedicConfig { wake_threshold: msg.wake_threshold };
        let Ok(actor) = turn.spawn::<BuildMedic>(&msg.key, cfg) else {
            return Err(Fault::new(&ProbeErr(Str::from_static("spawn BuildMedic failed")))?);
        };
        self.medics.push(actor);
        Ok(())
    }

    #[tell]
    fn spawn_default(&mut self, msg: SpawnDefault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let cfg = DefaultAgentConfig {
            note: msg.note,
            auto_reply_enabled: msg.auto_reply_enabled,
            policy: PolicyOverride::InheritFromHost,
        };
        let Ok(actor) = turn.spawn::<DefaultAgent>(&msg.key, cfg) else {
            return Err(Fault::new(&ProbeErr(Str::from_static("spawn DefaultAgent failed")))?);
        };
        self.defaults.push(actor);
        Ok(())
    }

    #[request]
    fn invoke_tool_by_path(
        &mut self,
        msg: InvokeToolByPath,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<AgentToolResult>, Fault> {
        let (held, later) = turn.hold();
        self.pending_tool = PendingTool::Waiting { held, call: Box::new(msg.call), caller: msg.caller };
        turn.to(path::<AgentBus>(())).ask_bare(&ReadAgentTools { target: msg.target })?;
        Ok(Reply::Later(later))
    }

    #[answer]
    fn on_tools_snapshot(
        &mut self,
        answered: Answered<AgentToolsSnapshot>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let pending = core::mem::replace(&mut self.pending_tool, PendingTool::Idle);
        let PendingTool::Waiting { held, call, caller } = pending else {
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
        let pending = core::mem::replace(&mut self.pending_tool, PendingTool::Idle);
        let PendingTool::Waiting { held, call, .. } = pending else {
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
            registered_paths: self.registered_paths.clone(),
            unregistered_paths: self.unregistered_paths.clone(),
            prompts: self.prompts.clone(),
            statuses: self.statuses.clone(),
            human_mail_count: self.human_mail_count,
            path_mails: self.path_mails.clone(),
            code_sources: self.code_sources.clone(),
            session_tool_names: self.session_tool_names.clone(),
            colony_tool_names: self.colony_tool_names.clone(),
            verify_requests: self.verify_requests.clone(),
            compact_actors: self.compact_actors.clone(),
            hibernate_actors: self.hibernate_actors.clone(),
            scheduled_timers: self.scheduled_timers.clone(),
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
    target: ActorPath,
    call: AgentToolCall,
    caller: Caller,
) -> Result<AgentToolResult, Unheard> {
    let asked = harness.ask(probe, &InvokeToolByPath { target, call, caller })?;
    harness.settle();
    Ok(unwrap_answer(harness.answer(asked)?, "InvokeToolByPath"))
}

fn invoke(
    harness: &mut Harness<Bench>,
    probe: ActorRef<AgentsProbe>,
    target: ActorPath,
    call: AgentToolCall,
) -> Result<AgentToolResult, Unheard> {
    invoke_as(harness, probe, target, call, Caller::Owner)
}

fn probe_logical(kind: aethereal_data::KindName, key: Option<u64>) -> ActorPath {
    use aethereal_data::PathSegment;
    let root = ActorPath::from_root(&PathSegment::new(AgentsProbe::NAME, &()));
    let seg = match key {
        Some(k) => PathSegment::new(kind, &k),
        None => PathSegment::new(kind, &()),
    };
    root.child(&seg).expect("logical path")
}

#[test]
fn human_actor_ingests_typed_entries_and_serves_inbox_tools() -> Result<(), Unheard> {
    // Catches broken inbox classification, auto-triage policy handling, or tool wiring on singleton replaceable
    // HumanActor.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();
    let human_id = AgentId::new(1);
    let human_path = probe_logical(HumanActor::NAME, None);
    let peer_2 = probe_logical(DefaultAgent::NAME, Some(2));
    let peer_3 = probe_logical(DefaultAgent::NAME, Some(3));
    let peer_4 = probe_logical(DefaultAgent::NAME, Some(4));
    let peer_5 = probe_logical(DefaultAgent::NAME, Some(5));
    let peer_6 = probe_logical(DefaultAgent::NAME, Some(6));

    harness.tell(probe, &SpawnHuman { agent_id: human_id, auto_triage: AutoTriagePolicy::Manual })?;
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
            to: human_path.clone(),
            mail: AgentMail::new(peer_2, Str::from_static("Need design decision")).at_millis(1000),
        },
    )?;
    harness.settle();
    harness.tell(
        human_actor,
        &RecordPatchEntry {
            sender: peer_4.clone(),
            patch_ref: aethereal_bloomery_agent::DataLinkPatch::Patch(patch_ref),
            diff_blob,
            title: Str::from_static("Tighten frame pacing"),
            summary: Str::from_static("Avoids double submit on idle frames."),
            occurred_at_millis: 2000,
        },
    )?;
    harness.tell(
        human_actor,
        &RecordCompileError {
            sender: peer_5,
            branch: HeadRef::DeskAgent(AgentId::new(5)),
            file_path: Str::from_static("src/medic.rs"),
            diagnostic: Str::from_static("expected u32, found Str"),
            occurred_at_millis: 3000,
        },
    )?;
    harness.tell(
        human_actor,
        &RecordCircuitBreaker {
            sender: peer_6,
            reason: Str::from_static("Reached 12 autonomous peer turns without human input"),
            autonomous_turns: 12,
            occurred_at_millis: 4000,
        },
    )?;
    harness.settle();

    let call = AgentToolCall::ListInbox(ListInboxIn { include_resolved: false });
    let listed = match invoke(&mut harness, probe, human_path.clone(), call)? {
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
    let resolved = match invoke(&mut harness, probe, human_path.clone(), call)? {
        AgentToolResult::MarkResolved(out) => out,
        other => panic!("expected MarkResolved result, got {other:?}"),
    };
    assert!(resolved.resolved);
    assert_eq!(resolved.pending_count, 3);

    // Enable AutoResolvePlainMessages via set_auto_triage tool: plain mail auto-resolves, patches stay pending!
    let call = AgentToolCall::SetAutoTriage(SetAutoTriageIn { policy: AutoTriagePolicy::AutoResolvePlainMessages });
    let updated = match invoke(&mut harness, probe, human_path.clone(), call)? {
        AgentToolResult::SetAutoTriage(out) => out,
        other => panic!("expected SetAutoTriage result, got {other:?}"),
    };
    assert_eq!(updated.previous, AutoTriagePolicy::Manual);
    assert_eq!(updated.current, AutoTriagePolicy::AutoResolvePlainMessages);

    harness.tell(
        bus,
        &DeliverMail {
            to: human_path.clone(),
            mail: AgentMail::new(peer_3, Str::from_static("FYI cache warmed")).at_millis(5000),
        },
    )?;
    harness.tell(
        bus,
        &DeliverMail {
            to: human_path,
            mail: AgentMail::new(peer_4, Str::from_static("Second patch ready"))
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
fn build_medic_stays_zero_token_until_threshold_and_handles_agent_events() -> Result<(), Unheard> {
    // Catches BuildMedic waking its LLM cortex prematurely on a transient failure or subscribed `HeadMoved`
    // `AgentEvent`, failing to reset on green builds, or ignoring `set_wake_threshold` tool updates.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();
    let medic_id = AgentId::new(2);
    let medic_path = probe_logical(BuildMedic::NAME, Some(2));

    harness.tell(probe, &SpawnHuman { agent_id: AgentId::new(1), auto_triage: AutoTriagePolicy::Manual })?;
    harness.tell(probe, &SpawnMedic { key: 2, agent_id: medic_id, wake_threshold: 2 })?;
    harness.settle();

    let human_actor = *harness.state(probe)?.humans.last().expect("HumanActor spawned");
    let medic_actor = *harness.state(probe)?.medics.last().expect("BuildMedic spawned");

    // Subscribed `HeadMoved` `AgentEvent` delivered via `BroadcastEvent` runs at 0 LLM tokens.
    let mut batch = Batch::new();
    let event_blob = batch.stage(&Blob(b"head-moved".to_vec())).expect("stage event payload");
    harness.tell(bus, &BroadcastEvent { event: AgentEvent::for_kind::<HeadMoved>(Seq::new(9), event_blob) })?;
    harness.settle();

    let stats =
        match invoke(&mut harness, probe, medic_path.clone(), AgentToolCall::ReadEventStats(ReadEventStatsIn {}))? {
            AgentToolResult::ReadEventStats(out) => out,
            other => panic!("expected ReadEventStats result, got {other:?}"),
        };
    assert_eq!(stats.events_seen, 1);
    assert_eq!(stats.last_event_seq, Seq::new(9));

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert!(recorded.prompts.is_empty(), "HeadMoved AgentEvent must stay at 0 LLM tokens");
    assert!(
        recorded.statuses.iter().any(|(status, detail)| {
            *status == AgentStatus::Reflex && detail.as_str().contains("observed HeadMoved seq 9")
        }),
        "BuildMedic must report Reflex status on HeadMoved AgentEvent"
    );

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
    let tuned = match invoke(&mut harness, probe, medic_path.clone(), call)? {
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
    let health = match invoke(&mut harness, probe, medic_path.clone(), call)? {
        AgentToolResult::ReadBranchHealth(out) => out,
        other => panic!("expected ReadBranchHealth result, got {other:?}"),
    };
    assert_eq!(health.wake_threshold, 3);
    assert_eq!(health.consecutive_failures, 3);
    assert_eq!(health.total_failures, 3);
    assert_eq!(health.woken_count, 1);

    let call = AgentToolCall::ResetBranchFailures(ResetBranchFailuresIn { branch: agent_branch });
    let reset = match invoke(&mut harness, probe, medic_path.clone(), call)? {
        AgentToolResult::ResetBranchFailures(out) => out,
        other => panic!("expected ResetBranchFailures result, got {other:?}"),
    };
    assert_eq!(reset.previous_consecutive, 3);

    // Completed cortex diagnosis forwards a concise report directly to live HumanActor via logical ActorPath.
    harness.tell(
        bus,
        &DeliverTurnDone {
            target: medic_path,
            done: TurnDone::completed(
                AgentSessionId::new(medic_id, 1),
                Str::from_static("Identified missing Plain derive on BranchState"),
            ),
        },
    )?;
    harness.settle();

    let inbox_ask = harness.ask(human_actor, &ReadHumanActorInbox)?;
    harness.settle();
    let human_inbox: HumanInbox = unwrap_answer(harness.answer(inbox_ask)?, "ReadHumanActorInbox");
    assert_eq!(human_inbox.entries.len(), 1);
    assert_eq!(human_inbox.entries[0].body.as_str(), "Identified missing Plain derive on BranchState");

    // Pause control stops further wakes cleanly.
    harness.tell(medic_actor, &AgentControl::Pause)?;
    harness.settle();

    Ok(())
}

#[test]
fn default_agent_runs_zero_token_reflexes_and_serves_self_tools() -> Result<(), Unheard> {
    // Catches broken DefaultAgent 0-token ping/timer/build reflexes, broken mail-to-cortex forwarding, or broken
    // session-local `Caller`-guarded `#[tool]` dispatch on the editable starter actor.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();
    let agent_id = AgentId::new(30);
    let default_path = probe_logical(DefaultAgent::NAME, Some(30));
    let human_path = probe_logical(HumanActor::NAME, None);

    harness.tell(probe, &SpawnHuman { agent_id: AgentId::new(1), auto_triage: AutoTriagePolicy::Manual })?;
    harness.tell(
        probe,
        &SpawnDefault { key: 30, agent_id, note: Str::from_static("initial note"), auto_reply_enabled: true },
    )?;
    harness.settle();

    let default_actor = harness.state(probe)?.defaults[0];

    // 1. `"ping"` mail with `auto_reply_enabled = true` triggers the 0-token reflex without waking the LLM cortex.
    harness.tell(
        bus,
        &DeliverMail { to: default_path.clone(), mail: AgentMail::new(human_path.clone(), Str::from_static("ping")) },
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
            to: default_path.clone(),
            mail: AgentMail::new(human_path.clone(), Str::from_static("review stage layout")),
        },
    )?;
    harness.settle();

    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert_eq!(recorded.prompts, vec![Str::from_static("review stage layout")]);

    // 3. Timer, build event, and turn_done update durable counters at 0 tokens.
    harness.tell(bus, &DeliverTimer { target: default_path.clone(), token: TimerToken::new(7) })?;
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
            target: default_path.clone(),
            done: TurnDone::completed(AgentSessionId::new(agent_id, 1), Str::from_static("Completed review")),
        },
    )?;
    harness.settle();

    // 4. `read_self_state` and `set_self_note` tools operate cleanly at 0 LLM tokens.
    let state =
        match invoke(&mut harness, probe, default_path.clone(), AgentToolCall::ReadSelfState(ReadSelfStateIn {}))? {
            AgentToolResult::ReadSelfState(out) => out,
            other => panic!("expected ReadSelfState result, got {other:?}"),
        };
    assert_eq!(state.turn_count, 1);
    assert_eq!(state.timer_count, 1);
    assert_eq!(state.reflex_count, 3);
    assert_eq!(state.event_count, 0);
    assert_eq!(state.last_note.as_str(), "initial note");
    assert!(state.auto_reply_enabled);
    assert!(!state.paused);

    let updated = match invoke(
        &mut harness,
        probe,
        default_path.clone(),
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
        &DeliverMail { to: default_path.clone(), mail: AgentMail::new(human_path.clone(), Str::from_static("ping")) },
    )?;
    harness.settle();
    let asked = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(asked)?, "ReadRecorded");
    assert_eq!(recorded.prompts.len(), 2);

    // 5b. Verify `DefaultAgent` offers all self tools strictly as `session_tools` (empty `colony_tools`) and enforces
    // unforgeable `Caller` authorization (`Owner`, `own_scope`, `parent_scope` allowed; unrelated `peer_scope` and
    // `Caller::Session` refused).
    let rec_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec: RecordedEvents = unwrap_answer(harness.answer(rec_ask)?, "ReadRecorded");
    assert!(rec.colony_tool_names.is_empty(), "DefaultAgent must keep self tools session-local");
    for tool_name in ["set_code_source", "send_mail", "spawn_child", "terminate_child"] {
        assert!(
            rec.session_tool_names.iter().any(|name| name.as_str() == tool_name),
            "DefaultAgent must offer session-local `{tool_name}`: {:?}",
            rec.session_tool_names
        );
    }

    let scopes_ask = harness.ask(probe, &ReadScopes)?;
    harness.settle();
    let scopes: TestScopes = unwrap_answer(harness.answer(scopes_ask)?, "ReadScopes");
    harness.tell(
        bus,
        &DeliverIdentity {
            target: default_path.clone(),
            identity: AgentIdentity {
                path: default_path.clone(),
                own_scope: SessionScope::Active(scopes.own),
                supervision: SupervisionScope::Child { parent_scope: SessionScope::Active(scopes.parent) },
                policy: CompactionPolicy::default(),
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
        default_path.clone(),
        AgentToolCall::SetCodeSource(SetCodeSourceIn { source: CodeSource::Branch(branch_a.clone()) }),
        Caller::Scoped { scope: scopes.peer },
    )?;
    assert!(matches!(peer_res, AgentToolResult::Refused(_)), "unrelated peer must be refused: {peer_res:?}");

    let session_res = invoke_as(
        &mut harness,
        probe,
        default_path.clone(),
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
        default_path.clone(),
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
        default_path.clone(),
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
        default_path.clone(),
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
            (default_path.clone(), CodeSource::Branch(branch_a)),
            (default_path.clone(), CodeSource::Branch(branch_b)),
            (default_path.clone(), CodeSource::Inherit),
        ]
    );

    // 6. Pause and Archive controls behave cleanly.
    harness.tell(default_actor, &AgentControl::Pause)?;
    harness.settle();
    let paused_state =
        match invoke(&mut harness, probe, default_path.clone(), AgentToolCall::ReadSelfState(ReadSelfStateIn {}))? {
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
fn compiled_wasm_declares_starter_agents_with_metadata_replaceable_and_spawns() {
    // Catches broken `bloomery.agents` multi-agent custom section emission, missing `crate_name`/`source_file`,
    // missing `HeadMoved` subscription, or missing `replaceable` / `spawns(AgentActor)` / `Tooling` conformance in
    // `aethereal.declared` on the real compiled `.wasm` binary (Bloomery ADR-0005, ADR-0076).
    use aethereal_bloomery_agent::{
        declared_is_replaceable, declared_offers_tooling, declared_spawns_agent_actor, read_agent_manifest,
    };

    let wasm = aethereal_bloomery_agents::wasm();
    let manifest = read_agent_manifest(wasm).expect("aethereal-bloomery-agents .wasm manifest must validate");
    assert_eq!(manifest.agents.len(), 3);

    let human = manifest.agent(&HumanActor::NAME).expect("HumanActor declared in bloomery.agents");
    assert_eq!(human.label.as_str(), "Human");
    assert!(human.subscriptions.is_empty());
    assert_eq!(human.crate_name.as_str(), "aethereal-bloomery-agents");
    assert_eq!(human.source_file.as_str(), aethereal_bloomery_agents::HUMAN_ACTOR_SOURCE_PATH);

    let medic = manifest.agent(&BuildMedic::NAME).expect("BuildMedic declared in bloomery.agents");
    assert_eq!(medic.label.as_str(), "Build Medic");
    assert_eq!(medic.subscriptions, vec![HeadMoved::KEY, BuildCompleted::KEY, BuildFailed::KEY]);
    assert_eq!(medic.crate_name.as_str(), "aethereal-bloomery-agents");
    assert_eq!(medic.source_file.as_str(), aethereal_bloomery_agents::BUILD_MEDIC_SOURCE_PATH);

    let default_agent = manifest.agent(&DefaultAgent::NAME).expect("DefaultAgent declared in bloomery.agents");
    assert_eq!(default_agent.label.as_str(), "DefaultAgent");
    assert!(default_agent.subscriptions.is_empty());
    assert_eq!(default_agent.crate_name.as_str(), "aethereal-bloomery-agents");
    assert_eq!(default_agent.source_file.as_str(), aethereal_bloomery_agents::DEFAULT_AGENT_SOURCE_PATH);

    for (name, label) in
        [(&HumanActor::NAME, "HumanActor"), (&BuildMedic::NAME, "BuildMedic"), (&DefaultAgent::NAME, "DefaultAgent")]
    {
        assert!(
            declared_offers_tooling(wasm, name).expect("inspect starter agent tooling"),
            "{label} must offer Tooling in aethereal.declared"
        );
        assert!(
            declared_is_replaceable(wasm, name).expect("inspect starter agent replaceable"),
            "{label} must declare replaceable in aethereal.declared (ADR-0076)"
        );
        assert!(
            declared_spawns_agent_actor(wasm, name).expect("inspect starter agent spawns(AgentActor)"),
            "{label} must declare spawns(AgentActor) in aethereal.declared"
        );
    }
}

#[cfg(feature = "bundled")]
mod wasm_runtime {
    use super::*;
    use aethereal_actor::{Bytes, Given, Handle, Publisher};
    use aethereal_bloomery_agent::AgentActor;
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_data::PathSegment;
    use std::sync::Arc;

    #[derive(Bound)]
    #[kind(name = "bloomery.agents.test.publish_bundle")]
    struct PublishBundle {
        publisher: Given<Publisher>,
        bundle: Bytes,
    }

    #[derive(Bound)]
    #[kind(name = "bloomery.agents.test.bundle_publisher")]
    struct BundlePublisher {
        _publisher: Handle<Publisher>,
        published_ok: bool,
    }

    #[actor]
    impl BundlePublisher {
        fn begin(config: PublishBundle, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let held = turn.take(config.publisher)?;
            let published_ok = turn.publish(&held, &[config.bundle]).is_ok();
            Ok(Self { _publisher: held, published_ok })
        }
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agents.test.wasm_supervisor_cfg")]
    struct WasmSupervisorCfg;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agents.test.spawn_wasm_root_agents")]
    struct SpawnWasmRootAgents {
        default_key: u64,
        default_agent_id: AgentId,
        human_agent_id: AgentId,
    }

    #[derive(Bound)]
    #[kind(name = "bloomery.agents.test.wasm_supervisor")]
    struct WasmSupervisor {
        registered_paths: Vec<ActorPath>,
        unregistered_paths: Vec<ActorPath>,
        prompts: Vec<Str>,
        statuses: Vec<(AgentStatus, Str)>,
        path_mails: Vec<(ActorPath, Str)>,
        scopes: TestScopes,
        pending_tool: PendingTool,
    }

    #[actor(spawns(AgentActor), depends(AgentBus))]
    impl WasmSupervisor {
        fn begin(_: WasmSupervisorCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<AgentBus>(())).send(&SubscribeColonyBridge)?;
            Ok(Self {
                registered_paths: Vec::new(),
                unregistered_paths: Vec::new(),
                prompts: Vec::new(),
                statuses: Vec::new(),
                path_mails: Vec::new(),
                scopes: TestScopes {
                    own: ToolScope::beginning(turn, fixed!("wasm_own")),
                    parent: ToolScope::beginning(turn, fixed!("wasm_parent")),
                    peer: ToolScope::beginning(turn, fixed!("wasm_peer")),
                },
                pending_tool: PendingTool::Idle,
            })
        }

        #[tell]
        fn on_bus_event(&mut self, event: AgentBusEvent) -> Result<(), Fault> {
            match event {
                AgentBusEvent::Registered { concrete, .. } => {
                    self.registered_paths.push(concrete);
                }
                AgentBusEvent::Unregistered { concrete, .. } => {
                    self.unregistered_paths.push(concrete);
                }
                AgentBusEvent::PromptRequested { request, .. } => {
                    self.prompts.push(request.text);
                }
                AgentBusEvent::StatusReported { status, detail, .. } => {
                    self.statuses.push((status, detail));
                }
                AgentBusEvent::MailSent { to, mail, .. } => {
                    self.path_mails.push((to, mail.body));
                }
                _ => {}
            }
            Ok(())
        }

        #[tell]
        fn spawn_roots(&mut self, msg: SpawnWasmRootAgents, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let human = turn.spawn_named::<AgentActor>(&HumanActor::NAME, &(), &HumanActorConfig::default());
            let Ok(_human) = human else {
                return Err(Fault::new(&ProbeErr(Str::from_static("spawn_named WASM HumanActor failed")))?);
            };
            let default =
                turn.spawn_named::<AgentActor>(&DefaultAgent::NAME, &msg.default_key, &DefaultAgentConfig::default());
            let Ok(_default) = default else {
                return Err(Fault::new(&ProbeErr(Str::from_static("spawn_named WASM DefaultAgent failed")))?);
            };
            Ok(())
        }

        #[request]
        fn invoke_by_path(
            &mut self,
            msg: InvokeToolByPath,
            turn: &mut Turn<'_, Self>,
        ) -> Result<Reply<AgentToolResult>, Fault> {
            let (held, later) = turn.hold();
            self.pending_tool = PendingTool::Waiting { held, call: Box::new(msg.call), caller: msg.caller };
            turn.to(path::<AgentBus>(())).ask_bare(&ReadAgentTools { target: msg.target })?;
            Ok(Reply::Later(later))
        }

        #[answer]
        fn on_tools_snapshot(
            &mut self,
            answered: Answered<AgentToolsSnapshot>,
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            let pending = core::mem::replace(&mut self.pending_tool, PendingTool::Idle);
            let PendingTool::Waiting { held, call, caller } = pending else {
                return Ok(());
            };
            let Answered::Yes(snapshot) = answered else {
                turn.answer(held, &AgentToolResult::Error(Str::from_static("ReadAgentTools failed")))?;
                return Ok(());
            };
            let ToolsEndpoint::Offered(worker) = snapshot.worker else {
                turn.answer(held, &AgentToolResult::Error(Str::from_static("no offered tool worker at path")))?;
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
            let pending = core::mem::replace(&mut self.pending_tool, PendingTool::Idle);
            let PendingTool::Waiting { held, call, .. } = pending else {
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
                registered_paths: self.registered_paths.clone(),
                unregistered_paths: self.unregistered_paths.clone(),
                prompts: self.prompts.clone(),
                statuses: self.statuses.clone(),
                human_mail_count: 0,
                path_mails: self.path_mails.clone(),
                code_sources: Vec::new(),
                session_tool_names: Vec::new(),
                colony_tool_names: Vec::new(),
                verify_requests: Vec::new(),
                compact_actors: Vec::new(),
                hibernate_actors: Vec::new(),
                scheduled_timers: Vec::new(),
            })
        }

        #[request]
        fn read_scopes(&mut self, _: ReadScopes) -> Result<TestScopes, Fault> {
            Ok(self.scopes)
        }
    }

    fn invoke_wasm(
        harness: &mut Harness<Bench>,
        supervisor: ActorRef<WasmSupervisor>,
        target: ActorPath,
        call: AgentToolCall,
        caller: Caller,
    ) -> Result<AgentToolResult, Unheard> {
        let asked = harness.ask(supervisor, &InvokeToolByPath { target, call, caller })?;
        harness.settle();
        Ok(unwrap_answer(harness.answer(asked)?, "InvokeToolByPath"))
    }

    #[test]
    fn compiled_wasm_default_agent_spawns_routes_events_terminates_and_respawns_child() -> Result<(), Unheard> {
        // Catches broken real-WASM `turn.spawn_named::<AgentActor>` beneath a compiled WASM `DefaultAgent`,
        // broken multi-hop logical `ActorPath` mail routing on `AgentBus`, broken `AgentEvent` delivery to
        // `BuildMedic::on_event` at 0 LLM tokens, broken `Caller` guards on `send_mail`/`spawn_child`/`terminate_child`,
        // or broken WASM `turn.terminate_child` + generation-1 respawn at the same logical child slot.
        let mut engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 24, 0)
            .with_cycle::<()>()
            .with_guests(Arc::new(Runtime::default()))
            .add_root::<AgentBus>(&(), AgentBusConfig)?
            .add_root::<WasmSupervisor>(&(), WasmSupervisorCfg)?
            .ready();

        let Ok(bundle) = engine.put_code(aethereal_bloomery_agents::wasm().to_vec()) else {
            panic!("compiled aethereal-bloomery-agents wasm bundle must load cleanly");
        };
        let Ok(publisher) = engine.publisher() else {
            panic!("engine hands out its publisher once");
        };
        let _ = engine.add_root::<BundlePublisher>(&(), PublishBundle { publisher, bundle })?;

        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();

        let pub_actor = harness.root::<BundlePublisher>();
        assert!(harness.state(pub_actor)?.published_ok, "starter agents bundle must publish cleanly");

        let bus = harness.root::<AgentBus>();
        let supervisor = harness.root::<WasmSupervisor>();
        let human_id = AgentId::new(1);
        let default_id = AgentId::new(2);

        // 1. Spawn compiled WASM singleton `HumanActor` and keyed `DefaultAgent:1` beneath `WasmSupervisor`.
        harness.tell(
            supervisor,
            &SpawnWasmRootAgents { default_key: 1, default_agent_id: default_id, human_agent_id: human_id },
        )?;
        harness.settle();

        let sup_root = ActorPath::from_root(&PathSegment::new(WasmSupervisor::NAME, &()));
        let human_logical = sup_root.child(&PathSegment::new(HumanActor::NAME, &())).expect("human logical path");
        let default_logical =
            sup_root.child(&PathSegment::new(DefaultAgent::NAME, &1_u64)).expect("default logical path");
        let child_logical =
            default_logical.child(&PathSegment::new(BuildMedic::NAME, &2_u64)).expect("child logical path");

        // Deliver authoritative AgentIdentity to WASM DefaultAgent and verify Caller guard blocks peer/session callers.
        let scopes_ask = harness.ask(supervisor, &ReadScopes)?;
        harness.settle();
        let scopes: TestScopes = unwrap_answer(harness.answer(scopes_ask)?, "ReadScopes");
        harness.tell(
            bus,
            &DeliverIdentity {
                target: default_logical.clone(),
                identity: AgentIdentity {
                    path: default_logical.clone(),
                    own_scope: SessionScope::Active(scopes.own),
                    supervision: SupervisionScope::Child { parent_scope: SessionScope::Active(scopes.parent) },
                    policy: CompactionPolicy::default(),
                },
            },
        )?;
        harness.settle();

        let peer_spawn = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical.clone(),
            AgentToolCall::SpawnChild(SpawnChildIn {
                archetype: BuildMedic::NAME,
                key: 2,
                config: ChildSpawnConfig::Default,
            }),
            Caller::Scoped { scope: scopes.peer },
        )?;
        assert!(matches!(peer_spawn, AgentToolResult::Refused(_)), "peer must be refused spawn_child: {peer_spawn:?}");

        let peer_mail = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical.clone(),
            AgentToolCall::SendMail(SendMailIn {
                to: human_logical.clone(),
                body: Str::from_static("unauthorized"),
                attachments: Vec::new(),
            }),
            Caller::Session { session: 7 },
        )?;
        assert!(matches!(peer_mail, AgentToolResult::Refused(_)), "session must be refused send_mail: {peer_mail:?}");

        // 2. Compiled WASM DefaultAgent spawns a real compiled WASM child BuildMedic directly beneath itself via
        // `turn.spawn_named::<AgentActor>` at logical key 2!
        let spawned_gen0 = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical.clone(),
            AgentToolCall::SpawnChild(SpawnChildIn {
                archetype: BuildMedic::NAME,
                key: 2,
                config: ChildSpawnConfig::BuildMedic(BuildMedicConfig { wake_threshold: 3 }),
            }),
            Caller::Scoped { scope: scopes.own },
        )?;
        let AgentToolResult::SpawnChild(spawn_out0) = spawned_gen0 else {
            panic!("WASM DefaultAgent must spawn child BuildMedic gen 0, got: {spawned_gen0:?}");
        };
        assert_eq!(spawn_out0.archetype, BuildMedic::NAME);
        assert_eq!(spawn_out0.key, 2);

        // Verify child BuildMedic registered at concrete hierarchical path `.../default_agent:1.0/build_medic:2.0`.
        let rec_ask = harness.ask(supervisor, &ReadRecorded)?;
        harness.settle();
        let rec: RecordedEvents = unwrap_answer(harness.answer(rec_ask)?, "ReadRecorded");
        let expected_gen0_concrete =
            format!("{}/{}:1.0/{}:2.0", WasmSupervisor::NAME, DefaultAgent::NAME, BuildMedic::NAME);
        assert!(
            rec.registered_paths.iter().any(|p| p.as_str() == expected_gen0_concrete),
            "expected child BuildMedic gen 0 at `{expected_gen0_concrete}`, registered: {:?}",
            rec.registered_paths
        );

        // 3. WASM DefaultAgent sends mail across the multi-hop logical ActorPath `.../default_agent:1/build_medic:2`
        // AND to singleton logical `.../human`!
        let mail_child = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical.clone(),
            AgentToolCall::SendMail(SendMailIn {
                to: child_logical.clone(),
                body: Str::from_static("check shader build"),
                attachments: Vec::new(),
            }),
            Caller::Scoped { scope: scopes.own },
        )?;
        assert_eq!(mail_child, AgentToolResult::SendMail(SendMailOut { to: child_logical.clone() }));

        let mail_human = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical.clone(),
            AgentToolCall::SendMail(SendMailIn {
                to: human_logical.clone(),
                body: Str::from_static("escalation from wasm default agent"),
                attachments: Vec::new(),
            }),
            Caller::Scoped { scope: scopes.own },
        )?;
        assert_eq!(mail_human, AgentToolResult::SendMail(SendMailOut { to: human_logical.clone() }));

        // Verify child BuildMedic received the multi-hop logical mail and HumanActor recorded the inbox entry.
        let child_stats_after_mail = invoke_wasm(
            &mut harness,
            supervisor,
            child_logical.clone(),
            AgentToolCall::ReadEventStats(ReadEventStatsIn {}),
            Caller::Owner,
        )?;
        let AgentToolResult::ReadEventStats(stats0) = child_stats_after_mail else {
            panic!("expected ReadEventStats on child BuildMedic, got: {child_stats_after_mail:?}");
        };
        assert_eq!(stats0.mail_seen, 1, "multi-hop logical mail must reach compiled WASM child BuildMedic");

        let human_inbox = invoke_wasm(
            &mut harness,
            supervisor,
            human_logical.clone(),
            AgentToolCall::ListInbox(ListInboxIn { include_resolved: false }),
            Caller::Owner,
        )?;
        let AgentToolResult::ListInbox(inbox_out) = human_inbox else {
            panic!("expected ListInbox on WASM HumanActor, got: {human_inbox:?}");
        };
        assert_eq!(inbox_out.pending_count, 1);
        assert_eq!(inbox_out.entries[0].body.as_str(), "escalation from wasm default agent");

        // 4. Broadcast a subscribed `HeadMoved` `AgentEvent` -> delivered to compiled WASM `BuildMedic::on_event` at
        // 0 LLM tokens!
        let rec_before_event_ask = harness.ask(supervisor, &ReadRecorded)?;
        harness.settle();
        let prompts_before_event = unwrap_answer(harness.answer(rec_before_event_ask)?, "ReadRecorded").prompts.len();

        let mut batch = Batch::new();
        let event_blob = batch.stage(&Blob(b"commit-77".to_vec())).expect("stage event payload");
        harness.tell(bus, &BroadcastEvent { event: AgentEvent::for_kind::<HeadMoved>(Seq::new(77), event_blob) })?;
        harness.settle();

        let child_stats_after_event = invoke_wasm(
            &mut harness,
            supervisor,
            child_logical.clone(),
            AgentToolCall::ReadEventStats(ReadEventStatsIn {}),
            Caller::Owner,
        )?;
        let AgentToolResult::ReadEventStats(stats_ev) = child_stats_after_event else {
            panic!("expected ReadEventStats after event, got: {child_stats_after_event:?}");
        };
        assert_eq!(stats_ev.events_seen, 1, "BuildMedic::on_event must process subscribed HeadMoved");
        assert_eq!(stats_ev.last_event_seq, Seq::new(77));

        let rec_after_event_ask = harness.ask(supervisor, &ReadRecorded)?;
        harness.settle();
        let rec_after_event = unwrap_answer(harness.answer(rec_after_event_ask)?, "ReadRecorded");
        assert_eq!(
            rec_after_event.prompts.len(),
            prompts_before_event,
            "HeadMoved AgentEvent must stay strictly at 0 LLM tokens"
        );
        assert!(
            rec_after_event.statuses.iter().any(|(status, detail)| {
                *status == AgentStatus::Reflex && detail.as_str().contains("observed HeadMoved seq 77")
            }),
            "compiled WASM BuildMedic::on_event must emit Reflex status"
        );

        // 5. Compiled WASM DefaultAgent terminates child BuildMedic via `turn.terminate_child`, then immediately
        // respawns generation 1 at the EXACT SAME logical child key `2`!
        let terminated = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical.clone(),
            AgentToolCall::TerminateChild(TerminateChildIn { archetype: BuildMedic::NAME, key: 2 }),
            Caller::Scoped { scope: scopes.parent },
        )?;
        assert_eq!(terminated, AgentToolResult::TerminateChild(TerminateChildOut { terminated: true }));

        let spawned_gen1 = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical.clone(),
            AgentToolCall::SpawnChild(SpawnChildIn {
                archetype: BuildMedic::NAME,
                key: 2,
                config: ChildSpawnConfig::Default,
            }),
            Caller::Scoped { scope: scopes.own },
        )?;
        assert!(
            matches!(spawned_gen1, AgentToolResult::SpawnChild(_)),
            "WASM DefaultAgent must respawn BuildMedic generation 1 at the exact same logical key: {spawned_gen1:?}"
        );

        let rec_gen1_ask = harness.ask(supervisor, &ReadRecorded)?;
        harness.settle();
        let rec_gen1 = unwrap_answer(harness.answer(rec_gen1_ask)?, "ReadRecorded");
        let expected_gen1_concrete =
            format!("{}/{}:1.0/{}:2.1", WasmSupervisor::NAME, DefaultAgent::NAME, BuildMedic::NAME);
        assert!(
            rec_gen1.unregistered_paths.iter().any(|p| p.as_str() == expected_gen0_concrete),
            "gen 0 child must unregister on terminate_child: {:?}",
            rec_gen1.unregistered_paths
        );
        assert!(
            rec_gen1.registered_paths.iter().any(|p| p.as_str() == expected_gen1_concrete),
            "gen 1 child must register at `{expected_gen1_concrete}`: {:?}",
            rec_gen1.registered_paths
        );

        // Route multi-hop logical mail to the exact same logical path `.../default_agent:1/build_medic:2` -> reaches
        // fresh generation 1 (`mail_seen == 1`, `events_seen == 0`)!
        let mail_gen1 = invoke_wasm(
            &mut harness,
            supervisor,
            default_logical,
            AgentToolCall::SendMail(SendMailIn {
                to: child_logical.clone(),
                body: Str::from_static("hello generation 1"),
                attachments: Vec::new(),
            }),
            Caller::Owner,
        )?;
        assert_eq!(mail_gen1, AgentToolResult::SendMail(SendMailOut { to: child_logical.clone() }));

        let stats_gen1 = invoke_wasm(
            &mut harness,
            supervisor,
            child_logical,
            AgentToolCall::ReadEventStats(ReadEventStatsIn {}),
            Caller::Owner,
        )?;
        let AgentToolResult::ReadEventStats(stats1) = stats_gen1 else {
            panic!("expected ReadEventStats on gen 1 child, got: {stats_gen1:?}");
        };
        assert_eq!(stats1.mail_seen, 1, "multi-hop logical mail must route to fresh gen 1 child");
        assert_eq!(stats1.events_seen, 0, "fresh gen 1 child starts with clean durable event state");

        Ok(())
    }
}

#[test]
fn default_agent_send_patch_and_human_actor_receiver_verification_and_bounce() -> Result<(), Unheard> {
    // Catches broken `send_patch` tool routing, missing `VerifyPatchRequested` dispatch from `HumanActor::on_mail`,
    // broken bounce-to-sender on `CompileFailed` at 0 LLM tokens, or broken enriched `HumanInbox` recording on
    // `PatchVerificationOutcome::Verified`.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();

    harness.tell(probe, &SpawnHuman { agent_id: AgentId::new(100), auto_triage: AutoTriagePolicy::Manual })?;
    harness.tell(
        probe,
        &SpawnDefault { agent_id: AgentId::new(9), key: 9, note: Str::empty(), auto_reply_enabled: false },
    )?;
    harness.settle();

    let human_actor = harness.state(probe)?.humans[0];
    let human_path = probe_logical(HumanActor::NAME, None);
    let default_path = probe_logical(DefaultAgent::NAME, Some(9));

    let scopes_ask = harness.ask(probe, &ReadScopes)?;
    harness.settle();
    let scopes: TestScopes = unwrap_answer(harness.answer(scopes_ask)?, "ReadScopes");
    harness.tell(
        bus,
        &DeliverIdentity {
            target: default_path.clone(),
            identity: AgentIdentity {
                path: default_path.clone(),
                own_scope: SessionScope::Active(scopes.own),
                supervision: SupervisionScope::Root,
                policy: CompactionPolicy::default(),
            },
        },
    )?;
    harness.settle();

    let branch = HeadRef::DeskAgent(AgentId::new(9));
    let proposal = PatchProposal::new(branch.clone(), Str::from_static("Tune camera spring"));

    // Peer caller must be refused by `send_patch`.
    let refused = invoke_as(
        &mut harness,
        probe,
        default_path.clone(),
        AgentToolCall::SendPatch(Box::new(SendPatchIn {
            reviewer: PatchReviewer::DefaultSupervisor,
            proposal: proposal.clone(),
        })),
        Caller::Scoped { scope: scopes.peer },
    )?;
    assert!(matches!(refused, AgentToolResult::Refused(_)), "peer caller must be refused: {refused:?}");

    // Own session calls `send_patch` -> routes to `.../human` -> `HumanActor::on_mail` requests host verification!
    let sent = invoke_as(
        &mut harness,
        probe,
        default_path.clone(),
        AgentToolCall::SendPatch(Box::new(SendPatchIn { reviewer: PatchReviewer::DefaultSupervisor, proposal })),
        Caller::Scoped { scope: scopes.own },
    )?;
    let AgentToolResult::SendPatch(sent_out) = sent else {
        panic!("expected SendPatch output, got {sent:?}");
    };
    assert_eq!(sent_out.reviewer, human_path);
    assert_eq!(sent_out.branch, branch);

    let rec_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded: RecordedEvents = unwrap_answer(harness.answer(rec_ask)?, "ReadRecorded");
    assert_eq!(recorded.verify_requests.len(), 1);
    let (req_actor, req_id, req_sender, req_branch) = recorded.verify_requests[0].clone();
    assert_eq!(req_actor, human_path);
    assert_eq!(req_sender, default_path);
    assert_eq!(req_branch, branch);

    // 1. Failing verification bounces diagnostic straight back to sender at 0 tokens and keeps HumanInbox empty!
    harness.tell(
        bus,
        &DeliverPatchVerified {
            target: human_path.clone(),
            verified: PatchVerified {
                request_id: req_id,
                sender: default_path.clone(),
                outcome: PatchVerificationOutcome::CompileFailed {
                    branch: branch.clone(),
                    crate_target: Str::from_static("aethereal-bloomery-agents"),
                    diagnostic: Str::from_static("error[E0425]: cannot find value `x`"),
                    occurred_at_millis: 10_000,
                },
            },
        },
    )?;
    harness.settle();

    let inbox_ask = harness.ask(human_actor, &ReadHumanActorInbox)?;
    harness.settle();
    let inbox_after_fail: HumanInbox = unwrap_answer(harness.answer(inbox_ask)?, "ReadHumanActorInbox");
    assert!(
        inbox_after_fail.entries.is_empty(),
        "BounceFailuresToSender must not pollute HumanInbox on CompileFailed: {inbox_after_fail:?}"
    );

    let rec_ask2 = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let recorded2: RecordedEvents = unwrap_answer(harness.answer(rec_ask2)?, "ReadRecorded");
    assert!(
        recorded2.prompts.iter().any(|p| p.as_str().contains("error[E0425]: cannot find value `x`")),
        "bounced compile diagnostic must reach DefaultAgent cortex: {:?}",
        recorded2.prompts
    );

    // 2. Passing verification lands enriched Patch in HumanInbox with DataLink::for_patch!
    let mut batch = Batch::new();
    let diff_blob = batch
        .stage(&Blob(
            b"--- a/lib.rs
+++ b/lib.rs
+let x = 1;
"
            .to_vec(),
        ))
        .expect("stage diff");
    let patch = Patch {
        patch_id: PatchId::new(11),
        author: AgentId::new(9),
        source_branch: branch,
        target_branch: HeadRef::EngineMain,
        summary: Str::from_static("Tune camera spring"),
        diff_blob,
        build_ids: vec![Seq::new(77)],
        review_card: PatchReviewCard::Absent,
        sabi_evidence: Vec::new(),
        preview_wasm: PatchPreviewWasm::Absent,
    };
    let patch_ref = batch.stage(&patch).expect("stage patch");
    harness.tell(
        bus,
        &DeliverPatchVerified {
            target: human_path,
            verified: PatchVerified {
                request_id: req_id.saturating_add(1),
                sender: default_path,
                outcome: PatchVerificationOutcome::Verified {
                    patch_ref: DataLinkPatch::Patch(patch_ref),
                    patch: Box::new(patch),
                    diff_text: Str::from_static(
                        "--- a/lib.rs
+++ b/lib.rs
+let x = 1;
",
                    ),
                    verification_summary: Str::from_static("1 file changed (+1/-0), 3 tests passed"),
                    open_hotspots: 0,
                    discharged_count: 0,
                    merge_status: MergeStatus::Clean,
                    test_summary: PatchTestSummary::Passed { passed: 3, ignored: 0 },
                    verified_at_millis: 12_000,
                },
            },
        },
    )?;
    harness.settle();

    let inbox_ask2 = harness.ask(human_actor, &ReadHumanActorInbox)?;
    harness.settle();
    let inbox_after_pass: HumanInbox = unwrap_answer(harness.answer(inbox_ask2)?, "ReadHumanActorInbox");
    assert_eq!(inbox_after_pass.entries.len(), 1);
    assert_eq!(inbox_after_pass.entries[0].kind, InboxEntryKind::Patch);
    assert_eq!(inbox_after_pass.entries[0].title.as_str(), "Tune camera spring");
    assert_eq!(inbox_after_pass.entries[0].attachments.len(), 1);
    assert_eq!(inbox_after_pass.entries[0].attachments[0].patch, DataLinkPatch::Patch(patch_ref));
    Ok(())
}

#[test]
fn human_actor_bounces_failing_wasm_tests_by_patch_policy_at_zero_tokens() -> Result<(), Unheard> {
    // Catches `PatchVerificationOutcome::TestsFailed` leaking into `HumanInbox` under `BounceFailuresToSender`,
    // dropping test diagnostics from the bounced mail, or failing to respect `BounceAndRecord` and `RecordOnly`.
    use aethereal_bloomery_agents::SetHumanPatchPolicy;

    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();

    harness.tell(probe, &SpawnHuman { agent_id: AgentId::new(100), auto_triage: AutoTriagePolicy::Manual })?;
    harness.tell(
        probe,
        &SpawnDefault { agent_id: AgentId::new(12), key: 12, note: Str::empty(), auto_reply_enabled: false },
    )?;
    harness.settle();

    let human_actor = harness.state(probe)?.humans[0];
    let human_path = probe_logical(HumanActor::NAME, None);
    let default_path = probe_logical(DefaultAgent::NAME, Some(12));
    let branch = HeadRef::DeskAgent(AgentId::new(12));

    // 1. Default `BounceFailuresToSender` bounces test failure straight to sender without adding an Inbox entry.
    harness.tell(
        bus,
        &DeliverPatchVerified {
            target: human_path.clone(),
            verified: PatchVerified {
                request_id: 1,
                sender: default_path.clone(),
                outcome: PatchVerificationOutcome::TestsFailed {
                    branch: branch.clone(),
                    crate_dir: Str::from_static("crates/shared-ui"),
                    passed: 2,
                    failed: 1,
                    diagnostic: Str::from_static("layout::wraps (src/lib.rs:42): expected 10, got 9"),
                    occurred_at_millis: 20_000,
                },
            },
        },
    )?;
    harness.settle();

    let inbox_ask = harness.ask(human_actor, &ReadHumanActorInbox)?;
    harness.settle();
    let inbox1: HumanInbox = unwrap_answer(harness.answer(inbox_ask)?, "ReadHumanActorInbox");
    assert!(inbox1.entries.is_empty(), "BounceFailuresToSender must keep HumanInbox clean: {inbox1:?}");

    let rec_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec1: RecordedEvents = unwrap_answer(harness.answer(rec_ask)?, "ReadRecorded");
    assert_eq!(rec1.prompts.len(), 1);
    assert!(
        rec1.prompts[0].as_str().contains("layout::wraps (src/lib.rs:42): expected 10, got 9"),
        "expected failing test diagnostic in bounced mail: {:?}",
        rec1.prompts
    );

    // 2. `BounceAndRecord` bounces to sender AND records an Inbox entry.
    harness.tell(human_actor, &SetHumanPatchPolicy { policy: PatchPolicy::BounceAndRecord })?;
    harness.settle();
    harness.tell(
        bus,
        &DeliverPatchVerified {
            target: human_path.clone(),
            verified: PatchVerified {
                request_id: 2,
                sender: default_path.clone(),
                outcome: PatchVerificationOutcome::TestsFailed {
                    branch: branch.clone(),
                    crate_dir: Str::from_static("crates/shared-ui"),
                    passed: 0,
                    failed: 0,
                    diagnostic: Str::from_static("error[E0308]: mismatched types in #[cfg(test)]"),
                    occurred_at_millis: 21_000,
                },
            },
        },
    )?;
    harness.settle();

    let inbox_ask2 = harness.ask(human_actor, &ReadHumanActorInbox)?;
    harness.settle();
    let inbox2: HumanInbox = unwrap_answer(harness.answer(inbox_ask2)?, "ReadHumanActorInbox");
    assert_eq!(inbox2.entries.len(), 1);
    assert_eq!(inbox2.entries[0].kind, InboxEntryKind::CompileError);
    assert!(inbox2.entries[0].title.as_str().contains("test build failed"));

    let rec_ask2 = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec2: RecordedEvents = unwrap_answer(harness.answer(rec_ask2)?, "ReadRecorded");
    assert_eq!(rec2.prompts.len(), 2, "BounceAndRecord must also bounce to sender");

    // 3. `RecordOnly` records into Inbox without sending any mail to the author.
    harness.tell(human_actor, &SetHumanPatchPolicy { policy: PatchPolicy::RecordOnly })?;
    harness.settle();
    harness.tell(
        bus,
        &DeliverPatchVerified {
            target: human_path,
            verified: PatchVerified {
                request_id: 3,
                sender: default_path,
                outcome: PatchVerificationOutcome::TestsFailed {
                    branch,
                    crate_dir: Str::from_static("crates/shared-ui"),
                    passed: 1,
                    failed: 2,
                    diagnostic: Str::from_static("two assertions failed"),
                    occurred_at_millis: 22_000,
                },
            },
        },
    )?;
    harness.settle();

    let inbox_ask3 = harness.ask(human_actor, &ReadHumanActorInbox)?;
    harness.settle();
    let inbox3: HumanInbox = unwrap_answer(harness.answer(inbox_ask3)?, "ReadHumanActorInbox");
    assert_eq!(inbox3.entries.len(), 2);
    assert!(inbox3.entries[1].title.as_str().contains("2 failed"));

    let rec_ask3 = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec3: RecordedEvents = unwrap_answer(harness.answer(rec_ask3)?, "ReadRecorded");
    assert_eq!(rec3.prompts.len(), 2, "RecordOnly must not mail the sender");

    Ok(())
}

#[test]
fn default_agent_owns_compaction_and_idle_hibernation_triggers() -> Result<(), Unheard> {
    // Catches broken actor-owned compaction threshold checks in `DefaultAgent::on_turn_done`, broken idle-timer
    // scheduling/hibernation in `on_timer`, or premature hibernation from stale timers after new activity arrives.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();

    harness.tell(
        probe,
        &SpawnDefault { agent_id: AgentId::new(12), key: 12, note: Str::empty(), auto_reply_enabled: false },
    )?;
    harness.settle();

    let default_path = probe_logical(DefaultAgent::NAME, Some(12));
    let scopes_ask = harness.ask(probe, &ReadScopes)?;
    harness.settle();
    let scopes: TestScopes = unwrap_answer(harness.answer(scopes_ask)?, "ReadScopes");
    let custom_policy =
        CompactionPolicy { compact_after_tokens: 50_000, idle_hibernate_seconds: 120, compact_before_hibernate: false };
    harness.tell(
        bus,
        &DeliverIdentity {
            target: default_path.clone(),
            identity: AgentIdentity {
                path: default_path.clone(),
                own_scope: SessionScope::Active(scopes.own),
                supervision: SupervisionScope::Root,
                policy: custom_policy,
            },
        },
    )?;
    harness.settle();

    // Turn below threshold: no compaction, but idle timer is armed for 120_000ms.
    let session = AgentSessionId::new(AgentId::new(12), 1);
    harness.tell(
        bus,
        &DeliverTurnDone {
            target: default_path.clone(),
            done: TurnDone::completed(session, Str::from_static("Turn 1")).with_tokens(20_000, 200_000),
        },
    )?;
    harness.settle();

    let rec1_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec1: RecordedEvents = unwrap_answer(harness.answer(rec1_ask)?, "ReadRecorded");
    assert!(rec1.compact_actors.is_empty(), "must not compact below threshold");
    assert_eq!(rec1.scheduled_timers.len(), 1);
    let (timer_actor, delay_millis, stale_token) = rec1.scheduled_timers[0].clone();
    assert_eq!(timer_actor, default_path);
    assert_eq!(delay_millis, 120_000);

    // New mail disarms the older idle timer so firing `stale_token` must NOT hibernate.
    harness.tell(
        bus,
        &DeliverMail {
            to: default_path.clone(),
            mail: AgentMail::new(probe_logical(HumanActor::NAME, None), Str::from_static("keep going")),
        },
    )?;
    harness.tell(bus, &DeliverTimer { target: default_path.clone(), token: stale_token })?;
    harness.settle();

    let rec2_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec2: RecordedEvents = unwrap_answer(harness.answer(rec2_ask)?, "ReadRecorded");
    assert!(rec2.hibernate_actors.is_empty(), "stale idle timer must not hibernate after new mail");

    // Turn crossing threshold triggers `CompactRequested` ONCE AND arms a fresh idle timer.
    harness.tell(
        bus,
        &DeliverTurnDone {
            target: default_path.clone(),
            done: TurnDone::completed(session, Str::from_static("Turn 2")).with_tokens(65_000, 200_000),
        },
    )?;
    harness.settle();

    // A second turn while compaction is still pending must NOT spam another `CompactRequested`.
    harness.tell(
        bus,
        &DeliverTurnDone {
            target: default_path.clone(),
            done: TurnDone::completed(session, Str::from_static("Turn 2b")).with_tokens(70_000, 200_000),
        },
    )?;
    harness.settle();

    let rec3_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec3: RecordedEvents = unwrap_answer(harness.answer(rec3_ask)?, "ReadRecorded");
    assert_eq!(rec3.compact_actors, vec![default_path.clone()], "must not spam CompactRequested while pending");
    assert_eq!(rec3.scheduled_timers.len(), 3);
    let active_token = rec3.scheduled_timers[2].2;

    // Firing the active idle timer triggers `HibernateRequested`.
    harness.tell(bus, &DeliverTimer { target: default_path.clone(), token: active_token })?;
    harness.settle();

    let rec4_ask = harness.ask(probe, &ReadRecorded)?;
    harness.settle();
    let rec4: RecordedEvents = unwrap_answer(harness.answer(rec4_ask)?, "ReadRecorded");
    assert_eq!(rec4.hibernate_actors, vec![default_path.clone()]);

    // Requesting compaction alone must NOT increment `compaction_count` until compaction completes.
    let before_compact =
        invoke(&mut harness, probe, default_path.clone(), AgentToolCall::ReadSelfState(ReadSelfStateIn {}))?;
    let AgentToolResult::ReadSelfState(before_compact) = before_compact else {
        panic!("expected ReadSelfState output");
    };
    assert_eq!(before_compact.compaction_count, 0);
    assert_eq!(before_compact.hibernation_count, 1);
    assert_eq!(before_compact.policy, custom_policy);

    // Once the host confirms compaction completed via `AgentCompacted`, `compaction_count` increments cleanly.
    let compacted_event =
        AgentEvent::from_value(Seq::new(9), &aethereal_bloomery_agent::AgentCompacted { session }).expect("event");
    harness
        .tell(bus, &aethereal_bloomery_agent::DeliverEvent { target: default_path.clone(), event: compacted_event })?;
    harness.settle();

    let state = invoke(&mut harness, probe, default_path, AgentToolCall::ReadSelfState(ReadSelfStateIn {}))?;
    let AgentToolResult::ReadSelfState(state) = state else {
        panic!("expected ReadSelfState output");
    };
    assert_eq!(state.compaction_count, 1);
    assert_eq!(state.hibernation_count, 1);
    assert_eq!(state.policy, custom_policy);
    Ok(())
}

#[test]
fn default_agent_relative_send_mail_ping_and_state_restore_roundtrip() -> Result<(), Unheard> {
    // Catches silent drops when DefaultAgent sends mail using colony-relative paths (`"default_agent:1"`, `"human"`),
    // missing `mail_count` / `reflex_count` accounting on `"ping"` -> `"pong"`, or broken `SaveAgentState` /
    // `DeliverStateRestore` round-tripping across fresh instances.
    let mut harness = build_harness()?;
    let bus = harness.root::<AgentBus>();
    let probe = harness.root::<AgentsProbe>();

    harness.tell(probe, &SpawnHuman { agent_id: AgentId::new(100), auto_triage: AutoTriagePolicy::Manual })?;
    harness.tell(
        probe,
        &SpawnDefault { agent_id: AgentId::new(1), key: 1, note: Str::empty(), auto_reply_enabled: false },
    )?;
    harness.settle();

    let default_path = probe_logical(DefaultAgent::NAME, Some(1));
    let human_path = probe_logical(HumanActor::NAME, None);

    let note_out = invoke(
        &mut harness,
        probe,
        default_path.clone(),
        AgentToolCall::SetSelfNote(SetSelfNoteIn {
            note: Str::from_static("remember across reboot"),
            auto_reply: AutoReplyUpdate::Enabled,
        }),
    )?;
    assert!(matches!(note_out, AgentToolResult::SetSelfNote(_)));

    // Send `"ping"` to self using concise colony-relative path `"default_agent:1"` and mail `"human"` relatively!
    let ping_self = invoke(
        &mut harness,
        probe,
        default_path.clone(),
        AgentToolCall::SendMail(SendMailIn {
            to: ActorPath::new("default_agent:1"),
            body: Str::from_static("ping"),
            attachments: Vec::new(),
        }),
    )?;
    assert!(matches!(ping_self, AgentToolResult::SendMail(_)));

    let mail_human = invoke(
        &mut harness,
        probe,
        default_path.clone(),
        AgentToolCall::SendMail(SendMailIn {
            to: ActorPath::new("human"),
            body: Str::from_static("relative human hello"),
            attachments: Vec::new(),
        }),
    )?;
    assert!(matches!(mail_human, AgentToolResult::SendMail(_)));

    let state = invoke(&mut harness, probe, default_path.clone(), AgentToolCall::ReadSelfState(ReadSelfStateIn {}))?;
    let AgentToolResult::ReadSelfState(state) = state else {
        panic!("expected ReadSelfState output");
    };
    assert_eq!(state.last_note.as_str(), "remember across reboot");
    assert!(state.auto_reply_enabled);
    assert_eq!(state.mail_count, 2, "must receive both ping and non-looping pong reply");
    assert_eq!(state.reflex_count, 4, "set_self_note + 2 send_mail + ping reflex");

    let inbox =
        invoke(&mut harness, probe, human_path, AgentToolCall::ListInbox(ListInboxIn { include_resolved: true }))?;
    let AgentToolResult::ListInbox(inbox) = inbox else {
        panic!("expected ListInbox output");
    };
    assert_eq!(inbox.entries.len(), 1);
    assert_eq!(inbox.entries[0].body.as_str(), "relative human hello");

    // Verify latest saved state checkpoint restores cleanly into a brand-new DefaultAgent instance.
    let saved_envelope = harness
        .state(probe)?
        .saved_states
        .iter()
        .rev()
        .find(|(actor, _)| *actor == default_path)
        .map(|(_, bytes)| bytes.clone())
        .expect("DefaultAgent must emit SaveAgentState checkpoint");

    harness.tell(
        probe,
        &SpawnDefault { agent_id: AgentId::new(2), key: 2, note: Str::empty(), auto_reply_enabled: false },
    )?;
    harness.settle();
    let fresh_path = probe_logical(DefaultAgent::NAME, Some(2));
    harness.tell(
        bus,
        &DeliverStateRestore {
            target: ActorPath::new("default_agent:2"),
            restore: AgentStateRestore { state_envelope: saved_envelope },
        },
    )?;
    harness.settle();

    let restored = invoke(&mut harness, probe, fresh_path, AgentToolCall::ReadSelfState(ReadSelfStateIn {}))?;
    let AgentToolResult::ReadSelfState(restored) = restored else {
        panic!("expected ReadSelfState output on restored agent");
    };
    assert_eq!(restored.last_note, state.last_note);
    assert_eq!(restored.auto_reply_enabled, state.auto_reply_enabled);
    assert_eq!(restored.mail_count, state.mail_count);
    assert_eq!(restored.reflex_count, state.reflex_count);
    Ok(())
}
