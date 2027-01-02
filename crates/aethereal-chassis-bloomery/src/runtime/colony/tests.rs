//! Unit and end-to-end integration tests for the Colony Host Runtime (`Colony`) and fixed LLM colony tool bridge
//! on `AcpSessions` / `Mcp` (Bloomery ADR-0005 §2.2–2.7, ADR-0006).

use super::bus::{
    ActiveActorTarget, BindAgentActorPath, BindAgentSession, CodeBuildResult, Colony, ColonyConfig, CortexRequest,
    LiveHumanActor, RecordCodeBuild, RecordCodeBuildResult,
};
use super::code::{
    CodeError, DiagnosticAttachment, PromotionTarget, PromotionTargetRequest, ResolvedCodeSource,
    complete_code_promotion, effective_code_source, nearest_code_ancestor, open_code_branch, plan_code_promotion,
    record_compile_failure, record_good_wasm,
};
use super::policy::{CircuitBreaker, CircuitBreakerDecision, CompactionPolicy, CompactionTable};
use super::roster::{
    AgentRecord, AgentRoster, ArchiveState, EffortSelection, EffortUpdate, EphemeralArchivePolicy, EphemeralTimerState,
    KnownGoodWasm, ModelSelection, ModelUpdate, ProviderConstraint, RootAgentSpec, RosterError, SelectedAgent,
};
use crate::host::{NativeAcpSessions, NativeDriver, NativeJournal};
use aethereal_acp::{Acp, AcpSettings};
use aethereal_actor::section as declared;
use aethereal_actor::{
    ActorRef, Answered, Anywhere, Beginning, Bytes, Declared, Fault, Portability, Table, Turn, Upgrades, actor, path,
};
use aethereal_bloomery_acp::{
    AcpSessions, AcpSessionsSettings, AcpStack, AgentDescribed, AgentList, CallAgentTool, DescribeAgent,
    FIXED_COLONY_TOOL_NAMES, ListAgents, ThoughtLevel, defaults as acp_stack_defaults,
};
use aethereal_bloomery_agent::agent::{
    begin as agent_begin, offer_tools, prompt as agent_prompt, report_status, schedule_after, send_mail,
};
use aethereal_bloomery_agent::manifest::section as agent_section;
use aethereal_bloomery_agent::{
    ACTIVE_AGENTS, AGENT_SECTION_NAME, AgentBus, AgentBusConfig, AgentBusEvent, AgentControl, AgentLifetime, AgentMail,
    AgentSet, AgentStatus, AutoTriagePolicy, CodeSource, DefaultAgent, InboxEntryId, InboxEntryKind, SpawnAgentSpec,
    TimerToken, ToolsEndpoint, agent, colony_agent_path, colony_human_path, logical_actor_path,
};
use aethereal_bloomery_agent::{
    ColonyAction, ColonyArchetypeChoice, ColonyArchivePolicy, ColonyCompactThreshold, ColonyControl,
    ColonyIdleHibernate, ColonySnapshot, ColonyToolResult, ReadColonySnapshot, SubscribeColony,
};
use aethereal_bloomery_journal::{
    AgentId, Append, Appended, Batch, Blob, Cause, HeadMoved, HeadRef, Journal, JournalSettings, Seq,
};
use aethereal_bloomery_llm::{AcpDriver, AgentProfileName, ModelId, SessionDriver, SessionId, SessionOpened};
use aethereal_bloomery_reactor::harness::ReplayedViews;
use aethereal_bloomery_reactor::section::view::{self as view_section, DeclaredView};
use aethereal_bloomery_reactor::{
    InspectReactors, QueryView, ReactorBundleCode, ReactorCompiler, ReactorExecutor, ReactorSet, ReactorSettings,
    Reactors, VIEW_SECTION_NAME, View as _, ViewBundleCode, ViewCompiler, ViewExecutor, ViewQueried, ViewRef, to_bare,
};
use aethereal_bloomery_stage::StageId;
use aethereal_bloomery_views::{ACTIVE_REACTORS, AgentView, BranchView, BuildView, GenesisQuery, GenesisView};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{
    ActorPath, Bound, Budget, FixedStr, Json, JsonView, Kind, KindName, PathSegment, Plain, Str, read_json, text,
    to_bytes,
};
use aethereal_files::Files;
use aethereal_library::Library;
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host as _};
use aethereal_tcp::Tcp;
use aethereal_tools::{Call, Called, Caller, ToolAnswer, ToolOutput as _, ToolSpec, tools};
use std::collections::BTreeMap;

fn profile(name: &'static str) -> AgentProfileName {
    AgentProfileName::parse(name).expect("valid test provider profile")
}

fn model(name: &'static str) -> ModelId {
    ModelId::parse(name).expect("valid test model id")
}

/// Resets the probe agent's error budget and returns previous and current values.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agent_bridge.test.reset_budget_in")]
#[tool(name = "reset_budget", output = ResetBudgetOut)]
struct ResetBudgetIn {
    /// New error budget ceiling.
    budget: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.reset_budget_out")]
struct ResetBudgetOut {
    previous: u32,
    current: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.probe_relay")]
enum ProbeRelay {
    Inactive,
    ForwardTo(ActorPath),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.probe_cfg")]
struct ProbeAgentCfg {
    budget: u32,
    relay: ProbeRelay,
    human_path: ActorPath,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.set_probe_relay")]
struct SetProbeRelay {
    relay: ProbeRelay,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.spawn_nested_probe")]
struct SpawnNestedProbe {
    key: u64,
    cfg: ProbeAgentCfg,
}

#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent_bridge.test.spawned_nested_probe")]
struct SpawnedNestedProbe {
    actor: ActorRef<ProbeAgent>,
    path: ActorPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.read_probe")]
struct ReadProbeState;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.probe_snapshot")]
struct ProbeSnapshot {
    budget: u32,
    mail_bodies: Vec<Str>,
    timers: Vec<TimerToken>,
    controls: Vec<AgentControl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.trigger_self_ops")]
struct TriggerSelfOps;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.mark_done")]
struct MarkDone;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.probe_agent")]
struct ProbeAgent {
    budget: u32,
    relay: ProbeRelay,
    human_path: ActorPath,
    paused: bool,
    mail_bodies: Vec<Str>,
    timers: Vec<TimerToken>,
    controls: Vec<AgentControl>,
}

#[agent(label = "Probe Agent", prompt = "Inspect colony invariants.", bundle = false)]
#[tools]
#[actor(parent = Anywhere, key = u64, spawns(ProbeAgent))]
impl ProbeAgent {
    fn begin(cfg: ProbeAgentCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent_begin(turn)?;
        offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self {
            budget: cfg.budget,
            relay: cfg.relay,
            human_path: cfg.human_path,
            paused: false,
            mail_bodies: Vec::new(),
            timers: Vec::new(),
            controls: Vec::new(),
        })
    }

    /// Updates this probe agent's budget and returns previous and current values.
    #[agent(shared)]
    #[tool(spec)]
    fn reset_budget(&mut self, input: ResetBudgetIn) -> ResetBudgetOut {
        let previous = self.budget;
        self.budget = input.budget;
        ResetBudgetOut { previous, current: self.budget }
    }

    #[agent]
    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.mail_bodies.push(mail.body.clone());
        if self.paused {
            return Ok(());
        }
        if let ProbeRelay::ForwardTo(peer) = &self.relay {
            if mail.body.as_str() == "ping" {
                let next = AgentMail::new(turn.path().clone(), Str::from_static("ping"));
                send_mail(turn, peer.clone(), next)?;
            }
        }
        Ok(())
    }

    #[agent]
    fn on_timer(&mut self, token: TimerToken, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.timers.push(token);
        Ok(())
    }

    #[agent]
    fn on_control(&mut self, control: AgentControl, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.controls.push(control);
        match control {
            AgentControl::Pause | AgentControl::Archive => self.paused = true,
            AgentControl::Resume | AgentControl::Wake => self.paused = false,
            AgentControl::StopTurn => {}
        }
        Ok(())
    }

    #[tell]
    fn set_relay(&mut self, msg: SetProbeRelay) -> Result<(), Fault> {
        self.relay = msg.relay;
        Ok(())
    }

    #[request]
    fn spawn_nested(&mut self, msg: SpawnNestedProbe, turn: &mut Turn<'_, Self>) -> Result<SpawnedNestedProbe, Fault> {
        let actor = turn
            .spawn::<ProbeAgent>(&msg.key, msg.cfg)
            .map_err(|_| Fault::new(&RosterError::EmptyLabel).unwrap_or_else(|e| e.into()))?;
        let segment = PathSegment::new(ProbeAgent::NAME, &msg.key);
        let child_path = logical_actor_path(&turn.path().child(&segment).unwrap_or_else(|_| turn.path().clone()));
        Ok(SpawnedNestedProbe { actor, path: child_path })
    }

    #[tell]
    fn trigger_self_ops(&mut self, _: TriggerSelfOps, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        agent_prompt(turn, Str::from_static("Review deferred note"))?;
        let self_path = turn.path().clone();
        let self_mail = AgentMail::new(self_path.clone(), Str::from_static("self-note"));
        send_mail(turn, self_path.clone(), self_mail)?;
        schedule_after(turn, 10, TimerToken::new(77))?;
        let human_mail = AgentMail::new(self_path, Str::from_static("Needs operator review"));
        send_mail(turn, self.human_path.clone(), human_mail)?;
        Ok(())
    }

    #[tell]
    fn mark_done(&mut self, _: MarkDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        report_status(turn, AgentStatus::Done, Str::from_static("completed"))
    }

    #[request]
    fn read_probe(&mut self, _: ReadProbeState) -> Result<ProbeSnapshot, Fault> {
        Ok(ProbeSnapshot {
            budget: self.budget,
            mail_bodies: self.mail_bodies.clone(),
            timers: self.timers.clone(),
            controls: self.controls.clone(),
        })
    }
}

aethereal_bloomery_agent::impl_agent_handlers!(ProbeAgent);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.spawner_cfg")]
struct TestAgentSpawnerCfg;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.spawn_probe")]
struct SpawnProbe {
    key: u64,
    cfg: ProbeAgentCfg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.spawn_local_v1")]
struct SpawnLocalV1 {
    key: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.spawn_local_v2")]
struct SpawnLocalV2 {
    key: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.spawner")]
struct TestAgentSpawner;

#[actor(spawns(ProbeAgent, LocalV1Agent, LocalV2Agent))]
impl TestAgentSpawner {
    fn begin(_: TestAgentSpawnerCfg) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn spawn_probe(&mut self, msg: SpawnProbe, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = turn.spawn::<ProbeAgent>(&msg.key, msg.cfg);
        Ok(())
    }

    #[tell]
    fn spawn_local_v1(&mut self, msg: SpawnLocalV1, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = turn.spawn::<LocalV1Agent>(&msg.key, LocalV1Cfg);
        Ok(())
    }

    #[tell]
    fn spawn_local_v2(&mut self, msg: SpawnLocalV2, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = turn.spawn::<LocalV2Agent>(&msg.key, LocalV2Cfg);
        Ok(())
    }
}

fn ensure_spawner(harness: &mut Harness<Headless>) -> Result<ActorRef<TestAgentSpawner>, Unheard> {
    let spawner_path = ActorPath::from_root(&PathSegment::new(TestAgentSpawner::NAME, &()));
    if Table::resolve(harness.host().engine().table(), &spawner_path).is_none() {
        harness.add_root::<TestAgentSpawner>(&(), TestAgentSpawnerCfg)?;
        harness.settle();
    }
    Ok(harness.root::<TestAgentSpawner>())
}

fn spawn_test_probe(
    harness: &mut Harness<Headless>,
    key: u64,
    cfg: ProbeAgentCfg,
) -> Result<(ActorRef<ProbeAgent>, ActorPath), Unheard> {
    let spawner = ensure_spawner(harness)?;
    harness.tell(spawner, &SpawnProbe { key, cfg })?;
    harness.settle();
    let logical = ActorPath::from_root(&PathSegment::new(TestAgentSpawner::NAME, &()))
        .child(&PathSegment::new(ProbeAgent::NAME, &key))
        .expect("probe logical path");
    let seated = Table::resolve(harness.host().engine().table(), &logical)
        .expect("spawned ProbeAgent resolves via logical binding");
    let concrete = Table::path_of(harness.host().engine().table(), seated.id).expect("concrete path of ProbeAgent");
    Ok((ActorRef::found(seated), concrete))
}

fn spawn_test_local_v1(harness: &mut Harness<Headless>, key: u64) -> Result<ActorPath, Unheard> {
    let spawner = ensure_spawner(harness)?;
    harness.tell(spawner, &SpawnLocalV1 { key })?;
    harness.settle();
    let logical = ActorPath::from_root(&PathSegment::new(TestAgentSpawner::NAME, &()))
        .child(&PathSegment::new(LocalV1Agent::NAME, &key))
        .expect("v1 logical path");
    let seated = Table::resolve(harness.host().engine().table(), &logical)
        .expect("spawned LocalV1Agent resolves via logical binding");
    Ok(Table::path_of(harness.host().engine().table(), seated.id).expect("concrete path of LocalV1Agent"))
}

fn spawn_test_local_v2(harness: &mut Harness<Headless>, key: u64) -> Result<ActorPath, Unheard> {
    let spawner = ensure_spawner(harness)?;
    harness.tell(spawner, &SpawnLocalV2 { key })?;
    harness.settle();
    let logical = ActorPath::from_root(&PathSegment::new(TestAgentSpawner::NAME, &()))
        .child(&PathSegment::new(LocalV2Agent::NAME, &key))
        .expect("v2 logical path");
    let seated = Table::resolve(harness.host().engine().table(), &logical)
        .expect("spawned LocalV2Agent resolves via logical binding");
    Ok(Table::path_of(harness.host().engine().table(), seated.id).expect("concrete path of LocalV2Agent"))
}

fn minimal_wasm_with_sections(sections: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    for &(name, payload) in sections {
        let mut body = Vec::new();
        push_leb_u32(&mut body, u32::try_from(name.len()).expect("section name fits u32"));
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(payload);
        out.push(0);
        push_leb_u32(&mut out, u32::try_from(body.len()).expect("section body fits u32"));
        out.extend_from_slice(&body);
    }
    out
}

fn push_leb_u32(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let mut byte = u8::try_from(value & 0x7f).expect("7-bit chunk");
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn synthetic_agent_wasm_bytes() -> Vec<u8> {
    const AGENTS: &[&agent_section::DeclaredAgent] = &[&agent_section::DeclaredAgent::of::<ProbeAgent>()];
    const AGENT_LEN: usize = agent_section::len(AGENTS);
    const AGENT_BYTES: [u8; AGENT_LEN] = agent_section::bytes::<AGENT_LEN>(AGENTS);

    const DECL: &[&Declared] = &[Declared::of::<ProbeAgent>()];
    const ROOM: usize = declared::room(DECL);
    const DECL_LEN: usize = declared::len::<ROOM>(DECL);
    const DECL_BYTES: [u8; DECL_LEN] = declared::bytes::<DECL_LEN, ROOM>(DECL);

    minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (AGENT_SECTION_NAME, &AGENT_BYTES)])
}

const COLONY_VIEWS: &[&DeclaredView] = &[
    &DeclaredView::of::<GenesisView>(),
    &DeclaredView::of::<BranchView>(),
    &DeclaredView::of::<BuildView>(),
    &DeclaredView::of::<AgentView>(),
];

fn colony_views_bundle_wasm() -> Vec<u8> {
    const ROOM: usize = view_section::room(COLONY_VIEWS);
    const LEN: usize = view_section::len::<ROOM>(COLONY_VIEWS);
    const BYTES: [u8; LEN] = view_section::bytes::<LEN, ROOM>(COLONY_VIEWS);
    minimal_wasm_with_sections(&[(VIEW_SECTION_NAME, &BYTES)])
}

struct ReplayedColonyViews;

impl ViewExecutor for ReplayedColonyViews {
    fn compile(&self, _: aethereal_data::Digest, _: &[u8]) -> Result<ViewBundleCode, Str> {
        Ok(ViewBundleCode::new(ReplayedViews(COLONY_VIEWS)))
    }
}

impl ReactorExecutor for ReplayedColonyViews {
    fn compile(&self, _: aethereal_data::Digest, _: &[u8]) -> Result<ReactorBundleCode, Str> {
        Err(Str::from_static("no reactors in colony test view bundle"))
    }
}

pub struct ReplayedColonyReactors;

impl<H: aethereal_substrate::Host> aethereal_substrate::Boot<H> for ReplayedColonyReactors {
    type Root = Reactors;
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut aethereal_substrate::Bootstrapping<'_, H, Reactors>,
    ) -> Result<(), aethereal_substrate::Unbuilt> {
        let config = settings.config().map_err(|unfit| aethereal_substrate::Unbuilt::Failed(Box::new(unfit)))?;
        let views = cx.hand(ViewCompiler::new(std::sync::Arc::new(ReplayedColonyViews)));
        let reactors = cx.hand(ReactorCompiler::new(std::sync::Arc::new(ReplayedColonyViews)));
        cx.begin(&(), config.with_compilers(views, reactors))?;
        Ok(())
    }
}

pub fn ensure_colony_views_deployed(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    let reactors = harness.root::<Reactors>();
    let mut deployed = false;
    waiting::until(core::time::Duration::from_millis(50), || {
        harness.settle();
        let Ok(query) = harness.put(to_bare(&GenesisQuery::Current).expect("encode GenesisQuery")) else {
            return false;
        };
        let Ok(asked) = harness.ask(reactors, &QueryView { view: GenesisView::NAME, query }) else {
            return false;
        };
        harness.settle();
        if matches!(harness.answer(asked), Ok(Answered::Yes(ViewQueried::Answer { .. }))) {
            deployed = true;
            return true;
        }
        false
    });
    if deployed {
        return Ok(());
    }

    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(colony_views_bundle_wasm())).expect("stage colony view bundle");
    let mut set = ReactorSet::default();
    for name in [
        GenesisView::NAME,
        BranchView::NAME,
        BuildView::NAME,
        AgentView::NAME,
        aethereal_bloomery_views::ReviewView::NAME,
    ] {
        set.views.insert(name, ViewRef { bundle, name });
    }
    let set_ref = batch.stage(&set).expect("stage ReactorSet");
    batch.event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    let head = current_journal_head(harness)?;
    let _ = append_events_raw(harness, head, &batch)?;

    let mut ready = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(query) = harness.put(to_bare(&GenesisQuery::Current).expect("encode GenesisQuery")) else {
            return false;
        };
        let Ok(asked) = harness.ask(reactors, &QueryView { view: GenesisView::NAME, query }) else {
            return false;
        };
        harness.settle();
        if matches!(harness.answer(asked), Ok(Answered::Yes(ViewQueried::Answer { .. }))) {
            ready = true;
            return true;
        }
        false
    });
    assert!(ready, "colony views did not deploy in Reactors");
    Ok(())
}

fn mount_colony_roots(harness: &mut Harness<Headless>, settings: ColonyConfig) -> Result<(), Unheard> {
    ensure_colony_views_deployed(harness)?;
    harness.add_root::<aethereal_bloomery_stage::StageBus>(&(), aethereal_bloomery_stage::StageBusConfig)?;
    harness.add_root::<aethereal_bloomery_stage::ReviewQueue>(&(), aethereal_bloomery_stage::ReviewQueueConfig)?;
    harness.add_root::<AgentBus>(&(), AgentBusConfig)?;
    harness.add_root::<Colony>(&(), settings)?;
    Ok(())
}

fn build_colony_harness(label: &str, settings: ColonyConfig) -> Result<(Harness<Headless>, Scratch), Unheard> {
    let dir = Scratch::new(label);
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    mount_colony_roots(&mut harness, settings)?;
    harness.settle();
    Ok((harness, dir))
}

fn current_journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &aethereal_bloomery_journal::GetHead)?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(aethereal_bloomery_journal::HeadIs { head }) => Ok(head),
        Answered::No(why) => Err(Unheard::Program(format!("GetHead failed: {why:?}"))),
    }
}

fn append_events_raw(harness: &mut Harness<Headless>, mut expect_head: Seq, batch: &Batch) -> Result<Seq, Unheard> {
    let bytes = to_bytes(batch).map_err(|why| Unheard::Program(format!("encode batch: {why}")))?;
    let blob = harness.put(bytes)?;
    let journal = harness.root::<Journal>();
    for _ in 0..8 {
        let asked = harness.ask(journal, &Append { expect_head, batch: blob.clone() })?;
        harness.settle();
        match harness.answer(asked)? {
            Answered::Yes(Appended::Committed { head, .. }) => return Ok(head),
            Answered::Yes(Appended::HeadMoved { actual }) => {
                expect_head = actual;
            }
            other => return Err(Unheard::Program(format!("append failed: {other:?}"))),
        }
    }
    Err(Unheard::Program(format!("append failed after retries (last expect_head={expect_head:?})")))
}

fn wait_until_views_reached(harness: &mut Harness<Headless>, target: Seq) {
    let reactors = harness.root::<Reactors>();
    let mut caught_up = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(asked) = harness.ask(reactors, &InspectReactors) else {
            return false;
        };
        harness.settle();
        let Ok(Answered::Yes(inspected)) = harness.answer(asked) else {
            return false;
        };
        if !inspected.views.is_empty() && inspected.views.iter().all(|v| v.reached_seq >= target) {
            caught_up = true;
            return true;
        }
        false
    });
    assert!(caught_up, "colony views did not fold through seq {}", target.value());
    harness.settle();
}

fn append_events(harness: &mut Harness<Headless>, expect_head: Seq, batch: &Batch) -> Result<Seq, Unheard> {
    let head = append_events_raw(harness, expect_head, batch)?;
    wait_until_views_reached(harness, head);
    Ok(head)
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

#[test]
fn nearest_ancestor_code_branch_inheritance_and_monotonic_promotion_prevent_grandchild_regression() {
    // Catches broken nearest-ancestor `codeBranch` walks, ephemeral agents opening local code branches, or a child
    // skipping over a code-owning parent straight to `engine/main` (which would regress grandchildren onto the parent's
    // stale branch).
    let mut roster = AgentRoster::default();
    let claude = profile("claude");

    let root =
        roster.spawn_root(RootAgentSpec::persistent_default(Str::from_static("Root"), claude)).expect("spawn root");
    assert_eq!(effective_code_source(&roster, root), Ok(ResolvedCodeSource::EngineMain));
    assert_eq!(nearest_code_ancestor(&roster, root), Ok(PromotionTarget::HumanInboxEngineMain));

    let parent = roster
        .spawn_child(root, SpawnAgentSpec::persistent(DefaultAgent::NAME, Str::from_static("Parent")))
        .expect("spawn parent");
    let parent_branch = HeadRef::Branch(Str::from_static("agent-parent-code"));
    open_code_branch(&mut roster, parent, parent_branch.clone()).expect("persistent parent opens codeBranch");

    let child = roster
        .spawn_child(parent, SpawnAgentSpec::persistent(DefaultAgent::NAME, Str::from_static("Child")))
        .expect("spawn child");
    let ephemeral_sibling = roster
        .spawn_child(parent, SpawnAgentSpec::ephemeral(DefaultAgent::NAME, Str::from_static("Ephemeral")))
        .expect("spawn ephemeral sibling");

    // Ephemeral agents inherit nearest persistent ancestor's codeBranch and cannot open their own.
    assert_eq!(
        effective_code_source(&roster, ephemeral_sibling),
        Ok(ResolvedCodeSource::Branch { owner: parent, branch: parent_branch.clone() })
    );
    assert_eq!(
        open_code_branch(&mut roster, ephemeral_sibling, HeadRef::Branch(Str::from_static("illegal"))),
        Err(CodeError::EphemeralCannotOwnCodeBranch(ephemeral_sibling))
    );

    // Child opens its own codeBranch; Grandchild inherits Child's codeBranch.
    let child_branch = HeadRef::Branch(Str::from_static("agent-child-code"));
    open_code_branch(&mut roster, child, child_branch.clone()).expect("child opens codeBranch");
    let grandchild = roster
        .spawn_child(child, SpawnAgentSpec::persistent(DefaultAgent::NAME, Str::from_static("Grandchild")))
        .expect("spawn grandchild");

    assert_eq!(
        effective_code_source(&roster, grandchild),
        Ok(ResolvedCodeSource::Branch { owner: child, branch: child_branch.clone() })
    );
    assert_eq!(
        nearest_code_ancestor(&roster, child),
        Ok(PromotionTarget::AncestorBranch { owner: parent, branch: parent_branch.clone() })
    );

    // Skipping Parent straight to engine/main MUST be refused!
    assert_eq!(
        plan_code_promotion(&roster, child, &PromotionTargetRequest::Explicit(HeadRef::EngineMain)),
        Err(CodeError::PromotionSkippedAncestor {
            agent: child,
            requested_target: HeadRef::EngineMain,
            required_target: PromotionTarget::AncestorBranch { owner: parent, branch: parent_branch.clone() },
        })
    );

    // Promoting Child monotonically into Parent clears Child's override; Child & Grandchild now inherit Parent's branch.
    let plan = plan_code_promotion(&roster, child, &PromotionTargetRequest::Explicit(parent_branch.clone()))
        .expect("monotonic child promotion");
    assert_eq!(plan.target, PromotionTarget::AncestorBranch { owner: parent, branch: parent_branch.clone() });
    assert_eq!(complete_code_promotion(&mut roster, child), Ok(child_branch));
    assert_eq!(
        effective_code_source(&roster, child),
        Ok(ResolvedCodeSource::Branch { owner: parent, branch: parent_branch.clone() })
    );
    assert_eq!(
        effective_code_source(&roster, grandchild),
        Ok(ResolvedCodeSource::Branch { owner: parent, branch: parent_branch.clone() })
    );

    // Now Parent has no code-owning ancestor, so Parent promotes to HumanInbox -> engine/main.
    let parent_plan = plan_code_promotion(&roster, parent, &PromotionTargetRequest::Explicit(HeadRef::EngineMain))
        .expect("parent promotes to main");
    assert_eq!(parent_plan.target, PromotionTarget::HumanInboxEngineMain);
    assert_eq!(complete_code_promotion(&mut roster, parent), Ok(parent_branch));
    assert_eq!(effective_code_source(&roster, parent), Ok(ResolvedCodeSource::EngineMain));
    assert_eq!(effective_code_source(&roster, child), Ok(ResolvedCodeSource::EngineMain));
    assert_eq!(effective_code_source(&roster, grandchild), Ok(ResolvedCodeSource::EngineMain));
}

#[test]
fn ephemeral_timer_resets_and_holds_on_select_and_keep_cancels_auto_archive() {
    // Catches an ephemeral `Done` agent archiving while the user is actively viewing it, failing to restart a full
    // countdown after deselection, or continuing to auto-archive after `Keep` promotes it to `Persistent`.
    let mut roster = AgentRoster::new(4, EphemeralArchivePolicy::AfterSeconds(60));
    let root = roster
        .spawn_root(RootAgentSpec::persistent_default(Str::from_static("Root"), profile("gemini")))
        .expect("spawn root");
    let worker_a = roster
        .spawn_child(root, SpawnAgentSpec::ephemeral(DefaultAgent::NAME, Str::from_static("Worker A")))
        .expect("spawn worker A");
    let worker_b = roster
        .spawn_child(root, SpawnAgentSpec::ephemeral(DefaultAgent::NAME, Str::from_static("Worker B")))
        .expect("spawn worker B");

    let deadline_a =
        roster.report_status(worker_a, AgentStatus::Done, Str::empty(), 1_000).expect("mark worker A done");
    assert_eq!(deadline_a, Some(61_000));
    assert_eq!(
        roster.get(worker_a).expect("worker A").ephemeral_timer,
        EphemeralTimerState::Counting { deadline_millis: 61_000 }
    );

    let deadline_b =
        roster.report_status(worker_b, AgentStatus::Done, Str::empty(), 1_000).expect("mark worker B done");
    assert_eq!(deadline_b, Some(61_000));

    // Selecting worker A holds its timer indefinitely while viewed.
    assert_eq!(roster.select_agent(SelectedAgent::Selected(worker_a), 50_000), None);
    assert_eq!(roster.get(worker_a).expect("worker A").ephemeral_timer, EphemeralTimerState::HeldBySelection);

    // Keep promotes worker B to Persistent and permanently disables auto-archive.
    roster.keep_agent(worker_b).expect("keep worker B");
    assert_eq!(roster.get(worker_b).expect("worker B").lifetime, AgentLifetime::Persistent);
    assert_eq!(roster.get(worker_b).expect("worker B").ephemeral_timer, EphemeralTimerState::Inactive);

    // Sweeping far past the original 61_000ms deadline archives NEITHER worker A (held) nor worker B (kept).
    assert!(roster.sweep_ephemeral_archives(120_000).is_empty());

    // Deselecting worker A at t=120_000ms restarts a full fresh 60s countdown (180_000ms).
    assert_eq!(roster.select_agent(SelectedAgent::None, 120_000), Some((worker_a, 180_000)));
    assert!(roster.sweep_ephemeral_archives(179_999).is_empty());

    // At t=180_000ms worker A auto-archives, while worker B stays persistent and live.
    assert_eq!(roster.sweep_ephemeral_archives(180_000), vec![worker_a]);
    assert_eq!(roster.get(worker_a).expect("worker A").archive_state, ArchiveState::ArchivedDirectly);
    assert_eq!(roster.get(worker_b).expect("worker B").archive_state, ArchiveState::Active);
    assert_eq!(roster.parent_id_of(root), None);
    assert_eq!(roster.parent_id_of(worker_a), Some(root));

    // Restoring worker A unarchives it cleanly as Persistent.
    assert_eq!(roster.restore_agent(worker_a, false), Ok(vec![worker_a]));
    let restored = roster.get(worker_a).expect("restored worker A");
    assert_eq!(restored.archive_state, ArchiveState::Active);
    assert_eq!(restored.lifetime, AgentLifetime::Persistent);
    assert_eq!(restored.status, AgentStatus::Resting);
}

#[test]
fn a_held_pause_outlasts_the_reports_that_crossed_it_and_ends_with_resume_wake_or_archive() {
    // Catches an agent's report of a turn it finished before its pause reached it replacing `Paused` for good, and a
    // guard against that which refuses the agent's own reports once the pause is lifted, leaving it `Paused` for good.
    let mut roster = AgentRoster::new(4, EphemeralArchivePolicy::AfterSeconds(60));
    let worker = roster
        .spawn_root(RootAgentSpec::persistent_default(Str::from_static("Worker"), profile("claude")))
        .expect("spawn worker");
    let report = |roster: &mut AgentRoster, status: AgentStatus| {
        let deadline = roster.report_status(worker, status, Str::from_static("reported"), 1_000).expect("known agent");
        assert_eq!(deadline, None);
        roster.get(worker).expect("worker").status
    };

    // The pause stands against everything the agent had still to say, and the operator's reason with it.
    roster.pause_subtree(worker, Str::from_static("operator pause")).expect("pause");
    for late in [AgentStatus::Resting, AgentStatus::Error, AgentStatus::Reflex, AgentStatus::NeedsYou] {
        assert_eq!(report(&mut roster, late), AgentStatus::Paused, "late {late:?}");
    }
    assert_eq!(roster.get(worker).expect("worker").status_detail, Str::from_static("operator pause"));
    assert_eq!(report(&mut roster, AgentStatus::Paused), AgentStatus::Paused);

    // Resumed before the agent's answer to the pause arrives: its `Paused` is late too, and its `Resting` settles it.
    assert_eq!(roster.resume_subtree(worker), Ok(vec![worker]));
    assert_eq!(roster.get(worker).expect("worker").status, AgentStatus::Resting);
    report(&mut roster, AgentStatus::Paused);
    assert_eq!(report(&mut roster, AgentStatus::Resting), AgentStatus::Resting);

    // Waking a paused agent lifts its pause as resuming does.
    roster.pause_subtree(worker, Str::empty()).expect("pause again");
    assert_eq!(roster.wake_agent(worker), Ok(vec![worker]));
    assert_eq!(report(&mut roster, AgentStatus::Reflex), AgentStatus::Reflex);

    // Archiving a paused agent ends its pause, so it is not held when it is restored.
    roster.pause_subtree(worker, Str::empty()).expect("pause a third time");
    roster.archive_subtree(worker).expect("archive");
    assert_eq!(roster.get(worker).expect("worker").status, AgentStatus::Done);
    roster.restore_agent(worker, false).expect("restore");
    assert_eq!(report(&mut roster, AgentStatus::NeedsYou), AgentStatus::NeedsYou);
}

#[test]
fn max_depth_and_locked_provider_invariants_are_enforced_strictly() {
    // Catches runaway recursive spawning past `max_depth` or mutating an agent's locked provider after creation.
    let mut roster = AgentRoster::new(2, EphemeralArchivePolicy::Manual);
    let claude = profile("claude");
    let gemini = profile("gemini");

    let d0 = roster
        .spawn_root(RootAgentSpec::persistent_default(Str::from_static("Depth 0"), claude.clone()))
        .expect("depth 0");
    let d1 = roster
        .spawn_child(d0, SpawnAgentSpec::persistent(DefaultAgent::NAME, Str::from_static("Depth 1")))
        .expect("depth 1");
    let d2 = roster
        .spawn_child(d1, SpawnAgentSpec::ephemeral(DefaultAgent::NAME, Str::from_static("Depth 2")))
        .expect("depth 2");

    assert_eq!(
        roster.spawn_child(d2, SpawnAgentSpec::ephemeral(DefaultAgent::NAME, Str::from_static("Depth 3"))),
        Err(RosterError::MaxDepthExceeded { parent: d2, parent_depth: 2, max_depth: 2 })
    );

    // Model and effort mutate cleanly within the locked provider; switching providers is rejected.
    roster
        .update_model_and_effort(
            d1,
            &ProviderConstraint::Expect(claude.clone()),
            ModelUpdate::Set(model("claude-sonnet-4-6")),
            EffortUpdate::Set(ThoughtLevel::High),
        )
        .expect("update model and effort within locked provider");
    assert_eq!(roster.get(d1).expect("d1").model, ModelSelection::Explicit(model("claude-sonnet-4-6")));
    assert_eq!(roster.get(d1).expect("d1").effort, EffortSelection::Explicit(ThoughtLevel::High));
    assert_eq!(
        roster.update_model_and_effort(
            d1,
            &ProviderConstraint::Expect(gemini.clone()),
            ModelUpdate::Set(model("gemini-2.5-pro")),
            EffortUpdate::Keep,
        ),
        Err(RosterError::ProviderLocked { agent: d1, locked: claude, requested: gemini })
    );
}

#[test]
fn default_compaction_table_registers_agy_and_claude_provider_defaults() {
    // Catches `CompactionTable::default()` omitting sensible built-in compaction and prompt-cache idle TTL policies
    // for the `agy` and `claude` profiles registered by Bloomery Studio.
    use super::policy::{
        AGY_COMPACT_AFTER_TOKENS, AGY_IDLE_HIBERNATE_SECONDS, CLAUDE_COMPACT_AFTER_TOKENS,
        CLAUDE_IDLE_HIBERNATE_SECONDS,
    };

    let table = CompactionTable::default();
    let agy = profile("agy");
    let claude = profile("claude");
    let unknown = profile("custom-provider");

    let agy_policy = table.policy_for(&agy, &ModelSelection::ProviderDefault);
    assert_eq!(agy_policy.compact_after_tokens, AGY_COMPACT_AFTER_TOKENS);
    assert_eq!(agy_policy.idle_hibernate_seconds, AGY_IDLE_HIBERNATE_SECONDS);

    let claude_policy = table.policy_for(&claude, &ModelSelection::ProviderDefault);
    assert_eq!(CLAUDE_COMPACT_AFTER_TOKENS, 400_000);
    assert_eq!(claude_policy.compact_after_tokens, CLAUDE_COMPACT_AFTER_TOKENS);
    assert_eq!(claude_policy.idle_hibernate_seconds, CLAUDE_IDLE_HIBERNATE_SECONDS);
    assert!(
        !table.policy_for(&claude, &ModelSelection::ProviderDefault).should_compact(CLAUDE_COMPACT_AFTER_TOKENS - 1)
    );
    assert!(table.policy_for(&claude, &ModelSelection::ProviderDefault).should_compact(CLAUDE_COMPACT_AFTER_TOKENS));

    let fallback = table.policy_for(&unknown, &ModelSelection::ProviderDefault);
    assert_eq!(fallback, CompactionPolicy::default());
}

#[test]
fn compaction_table_resolves_model_override_before_provider_and_global_defaults() {
    // Catches per-model compaction thresholds or prompt-cache idle TTLs being shadowed by provider or global defaults.
    let claude = profile("claude");
    let gemini = profile("gemini");
    let sonnet = model("claude-sonnet-4-6");
    let haiku = model("claude-haiku-4-5");

    let mut table = CompactionTable::with_default(CompactionPolicy {
        compact_after_tokens: 100_000,
        idle_hibernate_seconds: 300,
        compact_before_hibernate: false,
    });
    table.set_provider_default(
        claude.clone(),
        CompactionPolicy { compact_after_tokens: 150_000, idle_hibernate_seconds: 240, compact_before_hibernate: true },
    );
    table.set_override(
        claude.clone(),
        sonnet.clone(),
        CompactionPolicy { compact_after_tokens: 180_000, idle_hibernate_seconds: 600, compact_before_hibernate: true },
    );

    let explicit_sonnet = ModelSelection::Explicit(sonnet);
    let explicit_haiku = ModelSelection::Explicit(haiku);
    let resolved_sonnet = table.policy_for(&claude, &explicit_sonnet);
    assert_eq!(resolved_sonnet.compact_after_tokens, 180_000);
    assert_eq!(resolved_sonnet.idle_hibernate_seconds, 600);
    assert!(!table.policy_for(&claude, &explicit_sonnet).should_compact(179_999));
    assert!(table.policy_for(&claude, &explicit_sonnet).should_compact(180_000));

    let resolved_haiku = table.policy_for(&claude, &explicit_haiku);
    assert_eq!(resolved_haiku.compact_after_tokens, 150_000);
    assert_eq!(resolved_haiku.idle_hibernate_seconds, 240);

    let resolved_gemini = table.policy_for(&gemini, &ModelSelection::ProviderDefault);
    assert_eq!(resolved_gemini.compact_after_tokens, 100_000);
    assert_eq!(resolved_gemini.idle_hibernate_seconds, 300);
}

#[test]
fn compile_failure_retains_last_known_good_wasm_isolates_siblings_and_posts_inbox_error() {
    // Catches a failed self-edit wiping the previous working `.wasm`, mutating sibling status, or failing to emit a
    // typed `CompileError` entry into `HumanInbox`.
    let mut roster = AgentRoster::default();
    let parent = roster
        .spawn_root(RootAgentSpec::persistent_default(Str::from_static("Parent"), profile("claude")))
        .expect("spawn parent");
    let worker = roster
        .spawn_child(parent, SpawnAgentSpec::persistent(DefaultAgent::NAME, Str::from_static("Medic")))
        .expect("spawn worker");
    let sibling = roster
        .spawn_child(parent, SpawnAgentSpec::persistent(DefaultAgent::NAME, Str::from_static("Sibling")))
        .expect("spawn sibling");

    let mut batch = Batch::new();
    let good_wasm = batch.stage(&Blob(b"good-wasm".to_vec())).expect("stage good wasm");
    record_good_wasm(&mut roster, worker, good_wasm).expect("record good wasm");

    let branch = HeadRef::Branch(Str::from_static("medic-code"));
    open_code_branch(&mut roster, worker, branch.clone()).expect("open code branch");

    let report = record_compile_failure(
        &mut roster,
        worker,
        &branch,
        Str::from_static("error[E0425]: cannot find value `missing`"),
        42_000,
        InboxEntryId::new(9),
        DiagnosticAttachment::None,
    )
    .expect("record compile failure");

    assert_eq!(report.retained_wasm, KnownGoodWasm::Verified(good_wasm));
    assert_eq!(roster.get(worker).expect("worker").last_known_good_wasm, KnownGoodWasm::Verified(good_wasm));
    assert_eq!(roster.get(worker).expect("worker").status, AgentStatus::Error);
    assert_eq!(roster.get(parent).expect("parent").status, AgentStatus::Resting);
    assert_eq!(roster.get(sibling).expect("sibling").status, AgentStatus::Resting);
    assert_eq!(report.inbox_entry.kind, InboxEntryKind::CompileError);
    assert_eq!(report.inbox_entry.sender, roster.get(worker).expect("worker").actor_path);
    assert!(report.inbox_entry.body.as_str().contains("E0425"));
}

#[test]
fn circuit_breaker_unit_trips_at_cap_and_resets_on_human_input() {
    // Catches autonomous hop counting off-by-one errors or a stale tripped flag after human intervention.
    let mut breaker = CircuitBreaker::new(3);
    let a = AgentId::new(1);
    let b = AgentId::new(2);

    assert_eq!(breaker.record_autonomous_hop(a, b), CircuitBreakerDecision::Allow { hops: 1, remaining: 2 });
    assert_eq!(breaker.record_autonomous_hop(b, a), CircuitBreakerDecision::Allow { hops: 2, remaining: 1 });
    assert_eq!(
        breaker.record_autonomous_hop(a, b),
        CircuitBreakerDecision::Tripped { hops: 3, max_hops: 3, participants: vec![a, b] }
    );
    assert!(breaker.is_tripped());

    breaker.record_human_input();
    assert!(!breaker.is_tripped());
    assert_eq!(breaker.consecutive_hops(), 0);
    assert_eq!(breaker.record_autonomous_hop(a, b), CircuitBreakerDecision::Allow { hops: 1, remaining: 2 });
}

#[test]
fn bridge_enforces_subtree_cascades_circuit_breaker_self_messaging_and_rollback() -> Result<(), Unheard> {
    // Catches broken host runtime coordination across `AgentBus` + `Colony` + live `HumanActor`: Pause/StopTurn/
    // Archive subtree cascades derived purely from `ActorPath`, autonomous turn circuit-breaker pausing and posting to
    // live `HumanActor`, non-blocking self-messaging (`PromptSelf`, async self `SendMail`, `ScheduleSelf`), and
    // last-known-good rollback via `RecordCodeBuild`.
    let settings = ColonyConfig {
        max_depth: 4,
        ephemeral_policy: EphemeralArchivePolicy::AfterSeconds(10),
        max_autonomous_hops: 3,
        compaction: CompactionTable::default(),
    };
    let (mut harness, _dir) = build_wasm_colony_harness_with_settings("colony_cascades", settings)?;
    let bridge = harness.root::<Colony>();

    // Publish real compiled `aethereal-bloomery-agents` `.wasm` so live `HumanActor` boots automatically!
    let _head = publish_starter_agents_active(&mut harness, Seq::ZERO)?;
    wait_until_human_live(&mut harness, bridge);
    let human_path = colony_human_path(&supervisor_of(&mut harness)?);

    let root_id = create_default_agent(&mut harness, "Root", "claude")?;

    let child_id = spawn_child(&mut harness, root_id, SpawnAgentSpec::persistent(ProbeAgent::NAME, text!("Child")))?;
    let grandchild = SpawnAgentSpec::ephemeral(ProbeAgent::NAME, text!("Grandchild"));
    let grandchild_id = spawn_child(&mut harness, child_id, grandchild)?;

    // Spawn genuinely nested ProbeAgent hierarchy (root -> child -> grandchild) in Aethereal's real actor tree!
    let (root_ref, root_path) = spawn_test_probe(
        &mut harness,
        0,
        ProbeAgentCfg { budget: 1, relay: ProbeRelay::Inactive, human_path: human_path.clone() },
    )?;
    let child_ask = harness.ask(
        root_ref,
        &SpawnNestedProbe {
            key: 1,
            cfg: ProbeAgentCfg { budget: 5, relay: ProbeRelay::Inactive, human_path: human_path.clone() },
        },
    )?;
    harness.settle();
    let Answered::Yes(SpawnedNestedProbe { actor: child_ref, path: child_path }) = harness.answer(child_ask)? else {
        panic!("nested child probe failed");
    };
    let grandchild_ask = harness.ask(
        child_ref,
        &SpawnNestedProbe {
            key: 2,
            cfg: ProbeAgentCfg {
                budget: 8,
                relay: ProbeRelay::ForwardTo(child_path.clone()),
                human_path: human_path.clone(),
            },
        },
    )?;
    harness.settle();
    let answer = harness.answer(grandchild_ask)?;
    let Answered::Yes(SpawnedNestedProbe { actor: grandchild_ref, path: grandchild_path }) = answer else {
        panic!("nested grandchild probe failed");
    };
    harness.tell(child_ref, &SetProbeRelay { relay: ProbeRelay::ForwardTo(grandchild_path.clone()) })?;
    harness.tell(bridge, &BindAgentActorPath { agent_id: root_id, actor: root_path })?;
    harness.tell(bridge, &BindAgentActorPath { agent_id: child_id, actor: child_path.clone() })?;
    harness.tell(bridge, &BindAgentActorPath { agent_id: grandchild_id, actor: grandchild_path })?;
    harness.settle();

    // 1. Test non-blocking self-messaging (`PromptSelf`, async self `SendMail`, `ScheduleSelf`, mail to live `HumanActor`).
    harness.tell(child_ref, &TriggerSelfOps)?;
    harness.settle();

    let mut timer_delivered = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(asked) = harness.ask(child_ref, &ReadProbeState) else {
            return false;
        };
        harness.settle();
        if let Ok(Answered::Yes(snap)) = harness.answer(asked) {
            if snap.timers == vec![TimerToken::new(77)] {
                timer_delivered = true;
                return true;
            }
        }
        false
    });
    assert!(timer_delivered, "non-blocking ScheduleSelf timer did not deliver AgentTimer");

    let probe_q = harness.ask(child_ref, &ReadProbeState)?;
    harness.settle();
    let Answered::Yes(probe_state) = harness.answer(probe_q)? else {
        panic!("probe did not reply");
    };
    assert!(probe_state.mail_bodies.iter().any(|b| b.as_str() == "self-note"));

    assert!(
        harness
            .state(bridge)?
            .cortex_requests()
            .iter()
            .any(|req| matches!(req, CortexRequest::Prompt { agent_id, .. } if *agent_id == child_id))
    );
    let live_inbox = read_colony_inbox(&mut harness)?;
    assert!(
        live_inbox.entries.iter().any(|e| e.body.as_str() == "Needs operator review" && e.sender == child_path),
        "mail addressed to HumanActor logical path must land in live HumanActor (expected sender {child_path:?}): {live_inbox:?}"
    );

    // 2. StopTurn and Pause on root cascade cleanly to child + grandchild via ActorPath hierarchy!
    let family = [root_id, child_id, grandchild_id];
    control_agent(&mut harness, root_id, AgentControl::StopTurn)?;
    control_agent(&mut harness, root_id, AgentControl::Pause)?;
    let roster = harness.state(bridge)?.roster();
    assert!(family.iter().all(|&id| roster.get(id).is_some_and(AgentRecord::is_held)), "{roster:?}");

    let g_state_q = harness.ask(grandchild_ref, &ReadProbeState)?;
    harness.settle();
    let Answered::Yes(g_state) = harness.answer(g_state_q)? else {
        panic!("grandchild probe did not reply");
    };
    assert_eq!(g_state.controls, vec![AgentControl::StopTurn, AgentControl::Pause]);

    // Resume subtree before triggering autonomous ping-pong circuit breaker.
    control_agent(&mut harness, root_id, AgentControl::Resume)?;

    // 3. Human sends "ping" to child -> child <-> grandchild bounce autonomously until cap (3) trips circuit breaker!
    harness.tell(bridge, &ColonyAction::SendHumanMail { target: child_id, body: text!("ping") })?;
    harness.settle();

    let cb_inbox = read_colony_inbox(&mut harness)?;
    assert!(cb_inbox.entries.iter().any(|e| e.kind == InboxEntryKind::CircuitBreaker));
    let roster = harness.state(bridge)?.roster();
    for id in [child_id, grandchild_id] {
        assert_eq!(roster.get(id).map(|record| record.status), Some(AgentStatus::Paused));
    }

    // 4. Last-known-good rollback + CompileError entry delivered straight to live HumanActor.
    let mut batch = Batch::new();
    let good_wasm = batch.stage(&Blob(b"good-v1".to_vec())).expect("stage good wasm");
    let _ = harness.ask(
        bridge,
        &RecordCodeBuild { agent_id: child_id, outcome: CodeBuildResult::Succeeded { wasm: good_wasm } },
    )?;
    let branch = HeadRef::Branch(Str::from_static("child-code"));
    harness.tell(bridge, &ColonyAction::OpenCodeBranch { agent_id: child_id, branch: branch.clone() })?;
    harness.settle();
    let owned = ResolvedCodeSource::Branch { owner: child_id, branch };
    assert_eq!(effective_code_source(harness.state(bridge)?.roster(), child_id), Ok(owned));

    let fail_res = harness.ask(
        bridge,
        &RecordCodeBuild {
            agent_id: child_id,
            outcome: CodeBuildResult::Failed {
                source_branch: HeadRef::Branch(Str::from_static("child-code")),
                diagnostic: Str::from_static("syntax error in on_mail"),
                attachment: DiagnosticAttachment::None,
            },
        },
    )?;
    harness.settle();
    let Answered::Yes(RecordCodeBuildResult::RolledBack { report }) = harness.answer(fail_res)? else {
        panic!("expected RolledBack");
    };
    assert_eq!(report.retained_wasm, KnownGoodWasm::Verified(good_wasm));

    let child = harness.state(bridge)?.roster().get(child_id).expect("child record");
    assert_eq!(child.last_known_good_wasm, KnownGoodWasm::Verified(good_wasm));

    let inbox = read_colony_inbox(&mut harness)?;
    assert!(inbox.entries.iter().any(|e| e.kind == InboxEntryKind::CompileError));

    // 5. Promote child codeBranch to engine/main -> emits Patch directly in live HumanActor!
    let diff_blob = batch.stage(&Blob(b"--- a\n+++ b\n".to_vec())).expect("stage diff");
    harness.tell(
        bridge,
        &ColonyAction::PromoteCodeBranch {
            agent_id: child_id,
            summary: Str::from_static("Promote child reflex"),
            diff_text: Str::from_static("--- a\n+++ b\n"),
            diff_blob,
            build_ids: Vec::new(),
        },
    )?;
    harness.settle();
    let inbox_after_promote = read_colony_inbox(&mut harness)?;
    assert!(inbox_after_promote.entries.iter().any(|e| e.kind == InboxEntryKind::Patch));

    // 6. Archive persistent root cascades to child + grandchild; RestoreAgent restores whole subtree cleanly!
    control_agent(&mut harness, root_id, AgentControl::Archive)?;
    let roster = harness.state(bridge)?.roster();
    assert!(family.iter().all(|&id| roster.get(id).is_some_and(AgentRecord::is_archived)), "{roster:?}");

    harness.tell(bridge, &ColonyAction::RestoreAgent { agent_id: root_id, restore_subtree: true })?;
    harness.settle();
    let roster = harness.state(bridge)?.roster();
    assert!(family.iter().all(|&id| roster.get(id).is_some_and(AgentRecord::is_active)), "{roster:?}");
    Ok(())
}

#[test]
fn active_agents_loader_validates_manifest_and_publishes_via_library_and_mcp_colony_tools_dispatch_end_to_end()
-> Result<(), Unheard> {
    // Catches broken `ACTIVE_AGENTS` (`agents/active`) manifest validation / `Library::PublishBytes` publishing, or
    // broken fixed LLM colony tool dispatch (`list_agents`, `describe_agent`, `call_agent_tool`) addressed by logical
    // `ActorPath` across `Colony` -> `AcpSessions` -> `AcpSession` -> `Mcp` -> live `#[agent]` + `#[tools]`.
    assert_eq!(FIXED_COLONY_TOOL_NAMES, &["list_agents", "describe_agent", "call_agent_tool"]);
    let settings = ColonyConfig { max_depth: 1, ..ColonyConfig::default() };
    let (mut harness, _dir) = build_colony_harness("colony_mcp_tools", settings)?;
    let bridge = harness.root::<Colony>();

    let root_id = create_default_agent(&mut harness, "Watchdog", "claude")?;

    let human_path = colony_human_path(&supervisor_of(&mut harness)?);
    let (_probe_ref, probe_path) =
        spawn_test_probe(&mut harness, 10, ProbeAgentCfg { budget: 3, relay: ProbeRelay::Inactive, human_path })?;

    let session_id = SessionId::parse("colony-session-1").expect("session id");
    harness.tell(bridge, &BindAgentActorPath { agent_id: root_id, actor: probe_path })?;
    harness.tell(bridge, &BindAgentSession { agent_id: root_id, session: session_id.clone() })?;
    harness.settle();

    // 1. Append an `AgentSet` with a valid synthetic `.wasm` module + corrupt sibling to `ACTIVE_AGENTS`.
    let wasm_bytes = synthetic_agent_wasm_bytes();
    let mut batch = Batch::new();
    let wasm_ref = batch.stage(&Blob(wasm_bytes)).expect("stage synthetic agent wasm");
    let mut bundles = BTreeMap::new();
    let bad_wasm_ref = batch.stage(&Blob(b"not-a-valid-wasm".to_vec())).expect("stage corrupt bundle");
    let bad_key = FixedStr::<64>::try_from_str("aaa_corrupt_bundle").expect("bad bundle key");
    bundles.insert(bad_key, bad_wasm_ref);
    let key = FixedStr::<64>::try_from_str("probe_bundle").expect("bundle key");
    bundles.insert(key, wasm_ref);
    let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS HeadMoved");
    batch
        .event(
            &SessionOpened {
                session: session_id.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile("claude"),
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::from_static("colony system prompt"),
                tools: Vec::new(),
                slots: BTreeMap::new(),
                max_tool_result_bytes: 65_536,
            },
            Cause::Seed,
        )
        .expect("stage SessionOpened");
    let _head = append_events(&mut harness, Seq::ZERO, &batch)?;

    // Strictly the 3 fixed colony tools are offered in `Mcp`; retired host shortcuts `send_mail`/`spawn_agent` are NOT.
    for tool_name in FIXED_COLONY_TOOL_NAMES {
        wait_until_mcp_has_tool(&mut harness, &session_id, tool_name, true);
    }
    wait_until_mcp_has_tool(&mut harness, &session_id, "send_mail", false);
    wait_until_mcp_has_tool(&mut harness, &session_id, "spawn_agent", false);

    // Verify ACTIVE_AGENTS bundle validated cleanly via `read_agent_manifest`.
    let mut deployed_ok = false;
    waiting::until(BUDGET, || {
        harness.settle();
        deployed_ok = harness.state(bridge).is_ok_and(|bridge| {
            matches!(bridge.deployed_agents(), [agent] if agent.manifest.actor_kind == ProbeAgent::NAME && agent.offers_tooling)
        });
        deployed_ok
    });
    assert!(deployed_ok, "ACTIVE_AGENTS bundle did not validate and load on Colony");

    // 2. Call `list_agents` through the session's scoped `Tooling` endpoint: whole, then cut short by its limit.
    let everyone = ListAgents { parent_path: None, archetype: None, include_archived: None, limit: None };
    let listed = call_fixed_tool(&mut harness, &session_id, &everyone)?;
    let listed: AgentList = output_of(&mut harness, &listed);
    assert_eq!(listed.omitted, 0);
    assert!(listed.agents.iter().any(|agent| agent.path == listed.self_path), "{listed:?}");
    let none = call_fixed_tool(&mut harness, &session_id, &ListAgents { limit: Some(0), ..everyone })?;
    let none: AgentList = output_of(&mut harness, &none);
    assert_eq!((none.agents.len(), none.omitted as usize), (0, listed.agents.len()));

    // 3. Call `describe_agent` and verify `reset_budget` tool sheet appears.
    let described = call_fixed_tool(&mut harness, &session_id, &DescribeAgent { path: None })?;
    let described: AgentDescribed = output_of(&mut harness, &described);
    assert_eq!(described.agent.path, listed.self_path);
    assert!(described.tools.iter().any(|tool| tool.name == "reset_budget"), "{described:?}");

    // 4. Call `call_agent_tool` -> dispatches live `reset_budget` directly on ProbeAgent!
    let reset = CallAgentTool { path: None, tool: text!("reset_budget"), input: json(r#"{"budget":10}"#) };
    let called = call_fixed_tool(&mut harness, &session_id, &reset)?;
    let ToolAnswer { output } = output_of(&mut harness, &called);
    let called_tree = read_json(output.as_str(), &mut Budget::for_json(output.as_str())).expect("valid JSON");
    assert_eq!(JsonView::root(&called_tree).field("previous").and_then(|v| v.i64()), Some(3));
    assert_eq!(JsonView::root(&called_tree).field("current").and_then(|v| v.i64()), Some(10));

    // 5. Unbinding the session from the colony revokes all 3 fixed colony tools from `Mcp` immediately.
    let sessions = harness.root::<AcpSessions>();
    harness.tell(
        sessions,
        &aethereal_bloomery_acp::BindSessionColony {
            session: session_id.clone(),
            colony: aethereal_bloomery_acp::SessionColony::Unbound,
        },
    )?;
    for tool_name in FIXED_COLONY_TOOL_NAMES {
        wait_until_mcp_has_tool(&mut harness, &session_id, tool_name, false);
    }

    Ok(())
}

#[test]
fn colony_actions_drive_colony_runtime_and_direct_zero_token_tools() -> Result<(), Unheard> {
    #[derive(Debug, Clone, Copy, Bound)]
    #[kind(name = "bloomery.agent_bridge.test.directive_sink_cfg")]
    struct ColonySinkCfg {
        colony: aethereal_actor::ProtocolRef<ColonyControl>,
    }

    #[derive(Debug, Default, Plain)]
    #[kind(name = "bloomery.agent_bridge.test.directive_sink")]
    struct ColonySink {
        snapshots: Vec<ColonySnapshot>,
        tool_results: Vec<ColonyToolResult>,
    }

    #[actor(parent = Anywhere)]
    impl ColonySink {
        fn begin(cfg: ColonySinkCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(cfg.colony).send(&SubscribeColony)?;
            Ok(Self::default())
        }

        #[tell]
        fn on_snapshot(&mut self, snapshot: ColonySnapshot, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.snapshots.push(snapshot);
            Ok(())
        }

        #[tell]
        fn on_tool_result(&mut self, result: ColonyToolResult, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.tool_results.push(result);
            Ok(())
        }
    }

    let (mut harness, _dir) = build_colony_harness("colony_actions", ColonyConfig::default())?;
    let colony = harness.root::<Colony>();
    let bridge = colony;
    harness.add_root::<ColonySink>(&(), ColonySinkCfg { colony: colony.protocol::<ColonyControl>() })?;
    let sink = harness.root::<ColonySink>();
    harness.settle();

    // Create a root agent via Colony and bind our live ProbeAgent actor so `/` direct 0-token tool calls work.
    let agent_id = create_agent(&mut harness, "Probe", "claude", ProbeAgent::NAME, AgentLifetime::Ephemeral)?;

    let raw_id = u64::from(agent_id.raw());
    let (_, probe_path) = spawn_test_probe(
        &mut harness,
        raw_id,
        ProbeAgentCfg {
            budget: 3,
            relay: ProbeRelay::Inactive,
            human_path: colony_human_path(&super::roster::DEFAULT_SUPERVISOR_PATH),
        },
    )?;
    harness.tell(bridge, &BindAgentActorPath { agent_id, actor: probe_path })?;
    harness.settle();

    // 1. KeepAgent, OpenCodeBranch, ResetCodeBranch, UpdateSettings directly via Colony.
    harness.tell(colony, &ColonyAction::KeepAgent { agent_id })?;
    harness.tell(
        colony,
        &ColonyAction::OpenCodeBranch {
            agent_id,
            branch: HeadRef::Project(aethereal_bloomery_journal::ProjectId::new(1)),
        },
    )?;
    harness.tell(
        colony,
        &ColonyAction::UpdateSettings {
            max_spawn_depth: 6,
            max_autonomous_hops: 14,
            ephemeral_auto_archive: ColonyArchivePolicy::AfterSeconds(900),
            compact_after_tokens: ColonyCompactThreshold::Tokens(40_000),
            idle_hibernate: ColonyIdleHibernate::Seconds(600),
        },
    )?;
    harness.settle();

    let snap_ask = harness.ask(colony, &ReadColonySnapshot)?;
    harness.settle();
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("ReadColonySnapshot after ColonyAction");
    };
    assert_eq!(snap.max_spawn_depth, 6);
    assert_eq!(snap.max_autonomous_hops, 14);
    assert_eq!(snap.ephemeral_auto_archive, ColonyArchivePolicy::AfterSeconds(900));
    let row = snap.agents.iter().find(|a| a.agent_id == agent_id).expect("agent synced to Colony");
    assert_eq!(row.lifetime, AgentLifetime::Persistent, "KeepAgent promoted Ephemeral -> Persistent");
    assert!(row.code_override.local_branch().is_some(), "OpenCodeBranch assigned own code branch");

    harness.tell(colony, &ColonyAction::ResetCodeBranch { agent_id })?;
    harness
        .tell(colony, &ColonyAction::ControlAgent { agent_id, control: AgentControl::Archive, reason: Str::empty() })?;
    harness.settle();
    harness.tell(colony, &ColonyAction::RestoreAgent { agent_id, restore_subtree: false })?;
    harness.settle();

    // 2. Direct `/` 0-token tool invocation through Colony -> Colony -> ProbeAgent -> ColonyToolResult.
    harness.tell(
        colony,
        &ColonyAction::InvokeAgentTool {
            agent_id,
            tool_name: Str::from_static("reset_budget"),
            arguments_json: Str::from_static(r#"{"budget":9}"#),
        },
    )?;
    harness.settle();

    let tool_result =
        harness.state(sink)?.tool_results.last().expect("direct 0-token tool invocation must emit ColonyToolResult");
    assert!(tool_result.succeeded, "tool call succeeded: {:?}", tool_result.output);
    assert_eq!(tool_result.tool_name.as_str(), "reset_budget");
    assert!(tool_result.output.as_str().contains(r#""current":9"#));

    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.direct_caller_cfg")]
struct DirectCallerCfg;

#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent_bridge.test.direct_call_req")]
struct DirectCallReq {
    target: ActorPath,
    tool: Str,
    input: Bytes,
    caller: Caller,
}

#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.test.direct_call_pending")]
enum DirectCallPending {
    Idle,
    Waiting { held: aethereal_actor::Held<Called>, tool: Str, input: Bytes, caller: Caller },
}

#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.test.direct_caller")]
struct DirectWorkerCaller {
    pending: DirectCallPending,
}

#[actor(parent = Anywhere, depends(AgentBus))]
impl DirectWorkerCaller {
    fn begin(_: DirectCallerCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { pending: DirectCallPending::Idle })
    }

    #[request]
    fn call_worker(
        &mut self,
        req: DirectCallReq,
        turn: &mut Turn<'_, Self>,
    ) -> Result<aethereal_actor::Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        self.pending = DirectCallPending::Waiting { held, tool: req.tool, input: req.input, caller: req.caller };
        turn.to(path::<AgentBus>(())).ask_bare(&aethereal_bloomery_agent::ReadAgentTools { target: req.target })?;
        Ok(aethereal_actor::Reply::Later(later))
    }

    #[answer]
    fn on_tools(
        &mut self,
        answered: Answered<aethereal_bloomery_agent::AgentToolsSnapshot>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let pending = core::mem::replace(&mut self.pending, DirectCallPending::Idle);
        let DirectCallPending::Waiting { held, tool, input, caller } = pending else {
            return Ok(());
        };
        let Answered::Yes(snap) = answered else {
            turn.answer(held, &Called::Refused(Str::from_static("ReadAgentTools failed")))?;
            return Ok(());
        };
        let ToolsEndpoint::Offered(worker) = snap.worker else {
            turn.answer(held, &Called::Refused(Str::from_static("agent has no live Tooling worker")))?;
            return Ok(());
        };
        self.pending = DirectCallPending::Waiting { held, tool: tool.clone(), input: input.clone(), caller };
        turn.to(worker).ask_bare(&Call { tool, input, caller })?;
        Ok(())
    }

    #[answer]
    fn on_called(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let pending = core::mem::replace(&mut self.pending, DirectCallPending::Idle);
        let DirectCallPending::Waiting { held, .. } = pending else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(called) => called,
            Answered::No(why) => Called::Refused(text!("worker call unanswered: {why:?}")),
        };
        turn.answer(held, &reply)?;
        Ok(())
    }
}

/// Helper invoking `tool` directly on `agent_id`'s live `Tooling` worker with `caller` via `DirectWorkerCaller`.
fn call_actor_worker_directly<I: Plain>(
    harness: &mut Harness<Headless>,
    target: ActorPath,
    tool: &str,
    input: &I,
    caller: Caller,
) -> Result<Called, Unheard> {
    let helper = harness.root::<DirectWorkerCaller>();
    let input_bytes = to_bytes(input).map_err(|why| Unheard::Program(format!("encode tool input: {why}")))?;
    let input_blob = harness.put(input_bytes)?;
    let asked = harness.ask(helper, &DirectCallReq { target, tool: Str::copy_str(tool), input: input_blob, caller })?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(called) => Ok(called),
        other @ Answered::No(_) => {
            Err(Unheard::Program(format!("direct worker call `{tool}` did not answer: {other:?}")))
        }
    }
}

fn call_agent_worker_directly<I: Plain>(
    harness: &mut Harness<Headless>,
    agent_id: AgentId,
    tool: &str,
    input: &I,
    caller: Caller,
) -> Result<Called, Unheard> {
    let bridge = harness.root::<Colony>();
    let target = harness
        .state(bridge)?
        .roster()
        .get(agent_id)
        .map(|record| record.actor_path.clone())
        .ok_or_else(|| Unheard::Program(format!("unknown agent {agent_id}")))?;
    call_actor_worker_directly(harness, target, tool, input, caller)
}

/// Creates a root agent of `archetype` as the colony's human does, and answers its id.
fn create_agent(
    harness: &mut Harness<Headless>,
    label: &'static str,
    provider: &'static str,
    archetype: KindName,
    lifetime: AgentLifetime,
) -> Result<AgentId, Unheard> {
    let bridge = harness.root::<Colony>();
    let create = ColonyAction::CreateAgent {
        project: StageId::Void,
        label: Str::from_static(label),
        archetype: ColonyArchetypeChoice::Kind(archetype),
        provider: Str::from_static(provider),
        model: Str::empty(),
        lifetime,
    };
    harness.tell(bridge, &create)?;
    harness.settle();

    let labelled = harness.state(bridge)?.roster().iter().filter(|record| record.label == label);
    let created = labelled.map(|record| record.agent_id).max();
    created.ok_or_else(|| Unheard::Program(format!("agent `{label}` was not created")))
}

/// Creates a persistent root `DefaultAgent` locked to `provider`, and answers its id.
fn create_default_agent(
    harness: &mut Harness<Headless>,
    label: &'static str,
    provider: &'static str,
) -> Result<AgentId, Unheard> {
    create_agent(harness, label, provider, DefaultAgent::NAME, AgentLifetime::Persistent)
}

/// The path the colony's agents stand under.
fn supervisor_of(harness: &mut Harness<Headless>) -> Result<ActorPath, Unheard> {
    let bridge = harness.root::<Colony>();

    Ok(harness.state(bridge)?.roster().supervisor().clone())
}

/// The human's inbox, as the bridge projects it from the live `HumanActor`.
fn read_colony_inbox(harness: &mut Harness<Headless>) -> Result<aethereal_bloomery_agent::HumanInbox, Unheard> {
    let bridge = harness.root::<Colony>();

    Ok(harness.state(bridge)?.effective_inbox())
}

fn publish_starter_agents_active(harness: &mut Harness<Headless>, expect_head: Seq) -> Result<Seq, Unheard> {
    let wasm = aethereal_bloomery_agents::wasm().to_vec();
    let mut batch = Batch::new();
    let wasm_ref = batch.stage(&Blob(wasm)).expect("stage starter agents wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), wasm_ref);
    let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");
    append_events(harness, expect_head, &batch)
}

fn wait_until_human_live(harness: &mut Harness<Headless>, bridge: ActorRef<Colony>) {
    let mut live = false;
    waiting::until(BUDGET, || {
        harness.settle();
        live = harness.state(bridge).is_ok_and(|bridge| {
            matches!(bridge.live_human(), LiveHumanActor::Live { concrete_path, .. } if concrete_path.as_str().contains(':'))
        });
        live
    });
    assert!(live, "live replaceable HumanActor did not boot on ACTIVE_AGENTS publish");
}

fn build_wasm_colony_harness_with_settings(
    label: &str,
    settings: ColonyConfig,
) -> Result<(Harness<Headless>, Scratch), Unheard> {
    let dir = Scratch::new(label);
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
            .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    mount_colony_roots(&mut harness, settings)?;
    harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
    harness.settle();
    Ok((harness, dir))
}

/// Helper building a full guest-enabled Headless harness with `StageBus`, `AgentBus`, and `Colony`.
fn build_wasm_colony_harness(label: &str) -> Result<(Harness<Headless>, Scratch), Unheard> {
    let dir = Scratch::new(label);
    let harness = build_wasm_colony_harness_over(dir.named("journal"))?;
    Ok((harness, dir))
}

/// The same harness over the journal at `journal_root`, so a second one over the same root is a restart.
fn build_wasm_colony_harness_over(journal_root: String) -> Result<Harness<Headless>, Unheard> {
    let journal = JournalSettings { root: journal_root, ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
            .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    mount_colony_roots(&mut harness, ColonyConfig::default())?;
    harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
    harness.settle();
    Ok(harness)
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "full end-to-end live WASM spawn, session-local tools, and reactive hot-reload test"
)]
fn live_default_agent_spawns_projects_session_tools_and_hot_reloads_reactively() -> Result<(), Unheard> {
    // Catches broken automatic live `DefaultAgent` WASM spawning on creation (both before and after `ACTIVE_AGENTS`
    // publishes), broken session-local `OfferScoped` isolation (leaking `set_code_source` into peer `describe_agent` /
    // `call_agent_tool`), broken `Caller` identity delivery from `AcpSessions` -> `Colony` -> WASM actor, and
    // broken reactive `(tree_hash, crate)` hot-reload / revert / `Inherit` restoration / invalid-WASM preservation.
    use aethereal_bloomery_agent::CodeSource;
    use aethereal_bloomery_agents::{
        AutoReplyUpdate, ReadSelfStateIn, ReadSelfStateOut, SetCodeSourceIn, SetCodeSourceOut, SetSelfNoteIn,
    };
    use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain};
    use aethereal_bloomery_tree::{Commit, Tree};

    let (mut harness, _dir) = build_wasm_colony_harness("reactive_self_edit_e2e")?;
    let bridge = harness.root::<Colony>();
    let sessions = harness.root::<AcpSessions>();

    // 1. Create `agent_a` BEFORE `ACTIVE_AGENTS` publishes to prove pending agents spawn once `ACTIVE_AGENTS` lands!
    let agent_a = create_default_agent(&mut harness, "Alpha", "claude")?;

    let session_a = SessionId::parse("reactive-session-a").expect("valid session id");
    let session_b = SessionId::parse("reactive-session-b").expect("valid session id");
    harness.tell(bridge, &BindAgentSession { agent_id: agent_a, session: session_a.clone() })?;

    // 2. Publish real compiled `aethereal-bloomery-agents` `.wasm` via `ACTIVE_AGENTS` + open `session_a`.
    let real_wasm_bytes = aethereal_bloomery_agents::wasm().to_vec();
    let mut batch = Batch::new();
    let active_wasm_ref = batch.stage(&Blob(real_wasm_bytes.clone())).expect("stage active agents wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), active_wasm_ref);
    let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");
    batch
        .event(
            &SessionOpened {
                session: session_a.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile("claude"),
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::from_static("self-editing test session"),
                tools: Vec::new(),
                slots: BTreeMap::new(),
                max_tool_result_bytes: 65_536,
            },
            Cause::Seed,
        )
        .expect("stage SessionOpened for session_a");
    let mut head = append_events(&mut harness, Seq::ZERO, &batch)?;

    // Verify only the 5 fixed colony tools exist (NO `hot_swap_self`!).
    assert_eq!(FIXED_COLONY_TOOL_NAMES.len(), 3);
    assert!(!FIXED_COLONY_TOOL_NAMES.contains(&"hot_swap_self"));
    for tool_name in FIXED_COLONY_TOOL_NAMES {
        wait_until_mcp_has_tool(&mut harness, &session_a, tool_name, true);
    }
    wait_until_mcp_has_tool(&mut harness, &session_a, "hot_swap_self", false);

    // 3. Verify `agent_a`'s live `DefaultAgent` WASM actor auto-spawned once `ACTIVE_AGENTS` published and projected
    // its session-local tools (`set_code_source`, `read_self_state`, `set_self_note`) straight into `session_a`'s Mcp!
    for local_tool in ["set_code_source", "read_self_state", "set_self_note"] {
        wait_until_mcp_has_tool(&mut harness, &session_a, local_tool, true);
    }

    // 4. Create `agent_b` AFTER `ACTIVE_AGENTS` is already published and bind `session_b` -> auto-spawns immediately!
    let agent_b = create_default_agent(&mut harness, "Beta", "claude")?;
    harness.tell(bridge, &BindAgentSession { agent_id: agent_b, session: session_b.clone() })?;
    harness.settle();
    let mut open_b = Batch::new();
    open_b
        .event(
            &SessionOpened {
                session: session_b.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile("claude"),
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::from_static("peer agent test session"),
                tools: Vec::new(),
                slots: BTreeMap::new(),
                max_tool_result_bytes: 65_536,
            },
            Cause::Seed,
        )
        .expect("stage SessionOpened for session_b");
    let _ = append_events(&mut harness, head, &open_b)?;
    wait_until_mcp_has_tool(&mut harness, &session_b, "set_code_source", true);

    // 5. Verify session-local isolation: peer `session_b` CANNOT see `agent_a`'s `set_code_source` in `describe_agent`
    // and CANNOT invoke it via `call_agent_tool`!
    let path_a = text!("default_agent:{}", agent_a.raw());
    let described_a = call_fixed_tool(&mut harness, &session_b, &DescribeAgent { path: Some(path_a.clone()) })?;
    let described_a: AgentDescribed = output_of(&mut harness, &described_a);
    assert!(
        !described_a.tools.iter().any(|t| t.name.as_str() == "set_code_source"),
        "peer `describe_agent` must NEVER expose session-local `set_code_source`: {:?}",
        described_a.tools
    );

    let peer_call = call_fixed_tool(
        &mut harness,
        &session_b,
        &CallAgentTool {
            path: Some(path_a.clone()),
            tool: Str::from_static("set_code_source"),
            input: json(r#"{"source":"Inherit"}"#),
        },
    )?;
    assert!(
        matches!(peer_call, Called::Refused(_)),
        "peer `call_agent_tool` must refuse session-local tools: {peer_call:?}"
    );

    // Defense-in-depth: even if `agent_a`'s live WASM worker is called directly with `session_b`'s ToolScope,
    // `DefaultAgent`'s Rust `Caller` guard REFUSES it!
    let scope_a = harness.state(sessions)?.session_scope(&session_a).expect("scope_a minted");
    let scope_b = harness.state(sessions)?.session_scope(&session_b).expect("scope_b minted");
    let direct_peer_refused = call_agent_worker_directly(
        &mut harness,
        agent_a,
        "set_code_source",
        &SetCodeSourceIn { source: CodeSource::Branch(HeadRef::DeskAgent(agent_a)) },
        Caller::Scoped { scope: scope_b },
    )?;
    assert!(
        matches!(direct_peer_refused, Called::Refused(_)),
        "unrelated peer ToolScope must be refused by DefaultAgent::set_code_source: {direct_peer_refused:?}"
    );

    // Mutate note on the initial `Origin::Head` DefaultAgent instance so we can prove reactive hot-reload spawns a
    // brand-new locked WASM instance!
    let noted = call_agent_worker_directly(
        &mut harness,
        agent_a,
        "set_self_note",
        &SetSelfNoteIn { note: Str::from_static("before-swap"), auto_reply: AutoReplyUpdate::Keep },
        Caller::Scoped { scope: scope_a },
    )?;
    assert!(matches!(noted, Called::Output(_)));

    // 6. Call `set_code_source(Branch(DeskAgent(agent_a)))` using `agent_a`'s own unforgeable `ToolScope`!
    let branch_a = HeadRef::DeskAgent(agent_a);
    let switched = call_agent_worker_directly(
        &mut harness,
        agent_a,
        "set_code_source",
        &SetCodeSourceIn { source: CodeSource::Branch(branch_a.clone()) },
        Caller::Scoped { scope: scope_a },
    )?;
    let switched_out: SetCodeSourceOut = output_of(&mut harness, &switched);
    assert_eq!(switched_out.source, CodeSource::Branch(branch_a.clone()));
    harness.settle();

    // Effective code source is now Branch(DeskAgent(agent_a)), while the existing live actor stays running until a
    // build exists for its branch tree!
    let owned = ResolvedCodeSource::Branch { owner: agent_a, branch: branch_a.clone() };
    assert_eq!(effective_code_source(harness.state(bridge)?.roster(), agent_a), Ok(owned));

    let still_old = call_agent_worker_directly(
        &mut harness,
        agent_a,
        "read_self_state",
        &ReadSelfStateIn {},
        Caller::Scoped { scope: scope_a },
    )?;
    let still_old: ReadSelfStateOut = output_of(&mut harness, &still_old);
    assert_eq!(still_old.last_note.as_str(), "before-swap");

    // 7. Append `commit_1` (`tree_1`) on `branch/desk-agent-<agent_a>` + `BuildRequested` + `BuildCompleted(wasm_1)` ->
    // `Colony` reactively stages `wasm_1` via `Library::StageBytes` and swaps `agent_a` onto a fresh locked actor!
    let mut build1_batch = Batch::new();
    let tree_1_ref = build1_batch.stage(&Tree { entries: BTreeMap::new() }).expect("stage tree_1");
    let commit_1_ref = build1_batch
        .stage(&Commit { tree: tree_1_ref, parents: Vec::new(), message: Str::from_static("v1"), author: None })
        .expect("stage commit_1");
    let wasm_1_ref = build1_batch.stage(&Blob(real_wasm_bytes)).expect("stage wasm_1");
    let analyse_blob = build1_batch.stage(&Blob(b"analyse".to_vec())).expect("stage analyse");
    let emit_blob = build1_batch.stage(&Blob(b"emit".to_vec())).expect("stage emit");
    let link_blob = build1_batch.stage(&Blob(b"link".to_vec())).expect("stage link");
    let toolchain_ref = build1_batch
        .stage(&SabiToolchain { analyse: analyse_blob, emit: emit_blob, link: link_blob })
        .expect("stage toolchain");
    let base_ref = build1_batch
        .stage(&BaseLayer {
            triple: Str::from_static("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .expect("stage base");
    let graph_ref = build1_batch
        .stage(&BuildGraph { target: Str::from_static("aethereal-bloomery-agents"), crates: Vec::new() })
        .expect("stage graph");
    // Flush any pending `AgentStateSaved` append so `req_1_seq` matches the real committed `BuildRequested` seq.
    waiting::until(BUDGET, || {
        harness.settle();
        harness.state(bridge).is_ok_and(|s| !s.has_pending_state_saves())
    });
    head = current_journal_head(&mut harness)?;
    let req_1_seq = Seq::new(head.value() + 2);
    build1_batch
        .event(
            &HeadMoved { symbol: branch_a.to_symbol().expect("branch symbol"), to: commit_1_ref.erase() },
            Cause::Seed,
        )
        .expect("stage HeadMoved commit_1");
    build1_batch
        .event(
            &BuildRequested {
                target: Str::from_static("aethereal-bloomery-agents"),
                tree: tree_1_ref,
                toolchain: toolchain_ref,
                base: base_ref,
                graph: graph_ref,
            },
            Cause::Seed,
        )
        .expect("stage BuildRequested 1");
    build1_batch
        .event(
            &BuildCompleted {
                build: req_1_seq,
                target: Str::from_static("aethereal-bloomery-agents"),
                wasm: wasm_1_ref,
                diagnostics: Str::empty(),
                cached_steps: 0,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("stage BuildCompleted 1");
    let _ = append_events(&mut harness, head, &build1_batch)?;

    // Wait until reactive swap completes (`last_known_good_wasm == Verified(wasm_1_ref)` AND live actor target is
    // `Locked` on `wasm_1_ref`), verifying durable `DefaultAgent` state (`"before-swap"`) survives the swap cleanly!
    let mut swapped_to_v1 = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let on_locked = harness.state(bridge).is_ok_and(|s| {
            matches!(s.live_actor_target(agent_a), Some(ActiveActorTarget::Locked { wasm, .. }) if *wasm == wasm_1_ref)
        });
        if !on_locked {
            return false;
        }
        let record = harness.state(bridge).ok().and_then(|bridge| bridge.roster().get(agent_a));
        if let Some(last_known_good_wasm) = record.map(|record| record.last_known_good_wasm) {
            if last_known_good_wasm == KnownGoodWasm::Verified(wasm_1_ref) {
                let res = call_agent_worker_directly(
                    &mut harness,
                    agent_a,
                    "read_self_state",
                    &ReadSelfStateIn {},
                    Caller::Scoped { scope: scope_a },
                );
                if let Ok(res) = res {
                    if matches!(res, Called::Output(_)) {
                        let state: ReadSelfStateOut = output_of(&mut harness, &res);
                        if state.last_note.as_str() == "before-swap" {
                            swapped_to_v1 = true;
                            return true;
                        }
                    }
                }
            }
        }
        false
    });
    assert!(swapped_to_v1, "reactive hot-reload did not swap agent_a onto locked build while preserving durable state");

    // Mark the locked v1 actor so we can verify invalid-WASM preserves it and `Inherit` swaps off it!
    let noted_v1 = call_agent_worker_directly(
        &mut harness,
        agent_a,
        "set_self_note",
        &SetSelfNoteIn { note: Str::from_static("locked-v1"), auto_reply: AutoReplyUpdate::Keep },
        Caller::Scoped { scope: scope_a },
    )?;
    assert!(matches!(noted_v1, Called::Output(_)));

    // 8. Move `branch_a` to `commit_2` (`tree_2`) with an INVALID `.wasm` build -> previous locked v1 actor MUST stay
    // completely intact!
    let mut bad_batch = Batch::new();
    let mut tree_2_entries = BTreeMap::new();
    let dummy_blob = bad_batch.stage(&Blob(b"v2-src".to_vec())).expect("stage dummy");
    tree_2_entries.insert(
        aethereal_bloomery_tree::Name::parse("marker.txt").expect("segment"),
        aethereal_bloomery_tree::Node::File(dummy_blob),
    );
    let tree_2_ref = bad_batch.stage(&Tree { entries: tree_2_entries }).expect("stage tree_2");
    let commit_2_ref = bad_batch
        .stage(&Commit {
            tree: tree_2_ref,
            parents: vec![commit_1_ref],
            message: Str::from_static("v2-bad"),
            author: None,
        })
        .expect("stage commit_2");
    let bad_wasm_ref = bad_batch.stage(&Blob(b"not-a-valid-wasm".to_vec())).expect("stage bad wasm");
    waiting::until(BUDGET, || {
        harness.settle();
        harness.state(bridge).is_ok_and(|s| !s.has_pending_state_saves())
    });
    head = current_journal_head(&mut harness)?;
    let req_2_seq = Seq::new(head.value() + 2);
    bad_batch
        .event(
            &HeadMoved { symbol: branch_a.to_symbol().expect("branch symbol"), to: commit_2_ref.erase() },
            Cause::Seed,
        )
        .expect("stage HeadMoved commit_2");
    bad_batch
        .event(
            &BuildRequested {
                target: Str::from_static("aethereal-bloomery-agents"),
                tree: tree_2_ref,
                toolchain: toolchain_ref,
                base: base_ref,
                graph: graph_ref,
            },
            Cause::Seed,
        )
        .expect("stage BuildRequested 2");
    bad_batch
        .event(
            &BuildCompleted {
                build: req_2_seq,
                target: Str::from_static("aethereal-bloomery-agents"),
                wasm: bad_wasm_ref,
                diagnostics: Str::empty(),
                cached_steps: 0,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("stage BuildCompleted 2");
    head = append_events(&mut harness, head, &bad_batch)?;
    for _ in 0..10 {
        harness.settle();
    }

    let after_bad = call_agent_worker_directly(
        &mut harness,
        agent_a,
        "read_self_state",
        &ReadSelfStateIn {},
        Caller::Scoped { scope: scope_a },
    )?;
    let after_bad: ReadSelfStateOut = output_of(&mut harness, &after_bad);
    assert_eq!(after_bad.last_note.as_str(), "locked-v1", "invalid WASM must keep previous live actor untouched");

    // 9. Revert branch back to `commit_1` (`HeadMoved` -> `commit_1`) AND switch back to `Inherit` via
    // `set_code_source(Inherit)` -> swaps cleanly back to `Origin::Head` from `ACTIVE_AGENTS`!
    let mut revert_batch = Batch::new();
    revert_batch
        .event(
            &HeadMoved { symbol: branch_a.to_symbol().expect("branch symbol"), to: commit_1_ref.erase() },
            Cause::Seed,
        )
        .expect("stage revert HeadMoved");
    let _head = append_events(&mut harness, head, &revert_batch)?;
    harness.settle();

    let back_to_inherit = call_agent_worker_directly(
        &mut harness,
        agent_a,
        "set_code_source",
        &SetCodeSourceIn { source: CodeSource::Inherit },
        Caller::Scoped { scope: scope_a },
    )?;
    let back_out: SetCodeSourceOut = output_of(&mut harness, &back_to_inherit);
    assert_eq!(back_out.source, CodeSource::Inherit);

    let mut swapped_to_inherit = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let on_head =
            harness.state(bridge).is_ok_and(|s| matches!(s.live_actor_target(agent_a), Some(ActiveActorTarget::Head)));
        if !on_head {
            return false;
        }
        let bridge = harness.state(bridge).ok();
        if let Some(Ok(effective_source)) = bridge.map(|bridge| effective_code_source(bridge.roster(), agent_a)) {
            if effective_source == ResolvedCodeSource::EngineMain {
                let res = call_agent_worker_directly(
                    &mut harness,
                    agent_a,
                    "read_self_state",
                    &ReadSelfStateIn {},
                    Caller::Scoped { scope: scope_a },
                );
                if let Ok(res) = res {
                    if matches!(res, Called::Output(_)) {
                        let state: ReadSelfStateOut = output_of(&mut harness, &res);
                        if state.last_note.as_str() == "locked-v1" {
                            swapped_to_inherit = true;
                            return true;
                        }
                    }
                }
            }
        }
        false
    });
    assert!(swapped_to_inherit, "switching back to CodeSource::Inherit must swap cleanly back to Origin::Head");
    wait_until_mcp_has_tool(&mut harness, &session_a, "set_code_source", true);

    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.local_v1_cfg")]
struct LocalV1Cfg;

#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agent_bridge.test.local_v1")]
struct LocalV1Agent;

#[aethereal_bloomery_agent::agent(label = "LocalV1", bundle = false)]
#[tools]
#[actor(parent = Anywhere, key = u64)]
impl LocalV1Agent {
    fn begin(_: LocalV1Cfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent_begin(turn)?;
        offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self)
    }

    /// Session-local tool v1.
    #[tool]
    fn local_alpha(&mut self) -> Str {
        Str::from_static("alpha")
    }
}

aethereal_bloomery_agent::impl_agent_handlers!(LocalV1Agent);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.local_v2_cfg")]
struct LocalV2Cfg;

#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agent_bridge.test.local_v2")]
struct LocalV2Agent;

#[aethereal_bloomery_agent::agent(label = "LocalV2", bundle = false)]
#[tools]
#[actor(parent = Anywhere, key = u64)]
impl LocalV2Agent {
    fn begin(_: LocalV2Cfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent_begin(turn)?;
        offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self)
    }

    /// Session-local tool v2 added after reload.
    #[tool]
    fn local_beta(&mut self) -> Str {
        Str::from_static("beta")
    }
}

aethereal_bloomery_agent::impl_agent_handlers!(LocalV2Agent);

#[test]
fn hot_reload_dynamically_replaces_session_local_offer_scoped_tools() -> Result<(), Unheard> {
    // Catches stale session-local `OfferScoped` tools lingering in `Mcp` after an agent actor reloads with a new
    // `Tooling` worker and changed `session_tools`, or session-local tools leaking into peer `describe_agent`.
    let (mut harness, _dir) = build_colony_harness("session_local_reload", ColonyConfig::default())?;
    let bridge = harness.root::<Colony>();

    let agent_a = create_default_agent(&mut harness, "LocalOwner", "claude")?;
    let agent_b = create_default_agent(&mut harness, "Peer", "claude")?;

    let session_a = SessionId::parse("local-reload-a").expect("session a");
    let session_b = SessionId::parse("local-reload-b").expect("session b");
    harness.tell(bridge, &BindAgentSession { agent_id: agent_a, session: session_a.clone() })?;
    harness.tell(bridge, &BindAgentSession { agent_id: agent_b, session: session_b.clone() })?;

    let mut batch = Batch::new();
    for sid in [&session_a, &session_b] {
        batch
            .event(
                &SessionOpened {
                    session: sid.clone(),
                    driver: SessionDriver::Acp(AcpDriver {
                        agent: profile("claude"),
                        model: None,
                        mode: None,
                        external_session_id: None,
                    }),
                    system: Str::from_static("local tool test"),
                    tools: Vec::new(),
                    slots: BTreeMap::new(),
                    max_tool_result_bytes: 65_536,
                },
                Cause::Seed,
            )
            .expect("stage SessionOpened");
    }
    let _head = append_events(&mut harness, Seq::ZERO, &batch)?;
    wait_until_mcp_has_tool(&mut harness, &session_a, "list_agents", true);
    wait_until_mcp_has_tool(&mut harness, &session_b, "list_agents", true);

    // 1. Bind V1 offering `local_alpha` as a session-local tool -> appears in `session_a`, invisible to `session_b`!
    let v1_path = spawn_test_local_v1(&mut harness, 101)?;
    harness.tell(bridge, &BindAgentActorPath { agent_id: agent_a, actor: v1_path.clone() })?;

    wait_until_mcp_has_tool(&mut harness, &session_a, "local_alpha", true);
    wait_until_mcp_has_tool(&mut harness, &session_b, "local_alpha", false);

    let v1_logical = logical_actor_path(&v1_path);
    let peer_desc = call_fixed_tool(&mut harness, &session_b, &DescribeAgent { path: Some(text!("{v1_logical}")) })?;
    let peer_desc: AgentDescribed = output_of(&mut harness, &peer_desc);
    assert!(peer_desc.tools.is_empty(), "session-local `local_alpha` must not appear in peer describe_agent");

    // 2. Reload onto V2 offering `local_beta` -> `local_alpha` is withdrawn and `local_beta` appears dynamically!
    let v2_path = spawn_test_local_v2(&mut harness, 102)?;
    harness.tell(bridge, &BindAgentActorPath { agent_id: agent_a, actor: v2_path })?;

    wait_until_mcp_has_tool(&mut harness, &session_a, "local_beta", true);
    wait_until_mcp_has_tool(&mut harness, &session_a, "local_alpha", false);
    wait_until_mcp_has_tool(&mut harness, &session_b, "local_beta", false);

    Ok(())
}

#[test]
fn live_human_actor_boots_runs_auto_triage_and_projects_to_desk() -> Result<(), Unheard> {
    // End-to-end proof (Requirement 1):
    // 1. Live replaceable `HumanActor` boots automatically on `ACTIVE_AGENTS` publish at singleton logical path
    //    `.../bloomery.agents.human`.
    // 2. Mail addressed to `HumanActor`'s logical `ActorPath` delivers directly into `HumanActor::on_mail` (running
    //    its real Rust `AutoTriagePolicy` — Manual vs AutoReadMessages vs AutoResolvePlainMessages).
    // 3. Desk (`Colony`) and the bridge's own projection come directly from live `HumanActor`, and Desk
    //    `MarkInboxRead` / `ResolveInboxEntry` actions mutate live `HumanActor` with zero duplicate host inbox.
    use aethereal_bloomery_agent::{AgentMail, DeliverMail};

    let (mut harness, _dir) = build_wasm_colony_harness("live_human_actor_e2e")?;
    let bridge = harness.root::<Colony>();
    let bus = harness.root::<AgentBus>();
    let colony = harness.root::<Colony>();

    // Before ACTIVE_AGENTS publishes, HumanActor is Unspawned.
    assert!(matches!(harness.state(bridge)?.live_human(), LiveHumanActor::Unspawned));

    let _head = publish_starter_agents_active(&mut harness, Seq::ZERO)?;
    wait_until_human_live(&mut harness, bridge);

    let supervisor = supervisor_of(&mut harness)?;
    let LiveHumanActor::Live { logical_path, concrete_path, .. } = harness.state(bridge)?.live_human() else {
        panic!("HumanActor must be live after ACTIVE_AGENTS publish");
    };
    assert_eq!(logical_path, &colony_human_path(&supervisor));
    let logical_path = logical_path.clone();
    assert!(concrete_path.as_str().ends_with(":0"), "first replaceable singleton gen must be `:0`: {concrete_path}");

    let sender = colony_agent_path(&supervisor, aethereal_bloomery_agents::DefaultAgent::NAME, 7);

    // Policy = Manual: plain message arrives unread and unresolved.
    harness.tell(
        bus,
        &DeliverMail {
            to: logical_path.clone(),
            mail: AgentMail::new(sender.clone(), Str::from_static("Manual triage item")).at_millis(1_000),
        },
    )?;
    harness.settle();

    let inbox_manual = read_colony_inbox(&mut harness)?;
    assert_eq!(inbox_manual.entries.len(), 1);
    assert!(!inbox_manual.entries[0].read);
    assert!(!inbox_manual.entries[0].resolved);
    let first_id = inbox_manual.entries[0].id;

    // Switch live HumanActor to AutoReadMessages -> next plain message auto-marked read by Rust `HumanActor::on_mail`!
    let policy = AutoTriagePolicy::AutoReadMessages;
    harness.tell(bridge, &ColonyAction::SetHumanAutoTriage { policy })?;
    harness.settle();
    harness.tell(
        bus,
        &DeliverMail {
            to: logical_path.clone(),
            mail: AgentMail::new(sender.clone(), Str::from_static("Auto-read message")).at_millis(2_000),
        },
    )?;
    harness.settle();

    let inbox_read = read_colony_inbox(&mut harness)?;
    assert_eq!(inbox_read.entries.len(), 2);
    assert!(inbox_read.entries[1].read, "AutoReadMessages must mark plain mail read inside HumanActor::on_mail");
    assert!(!inbox_read.entries[1].resolved);

    // Switch live HumanActor to AutoResolvePlainMessages via Colony action -> next plain mail auto-resolved!
    harness.tell(colony, &ColonyAction::SetHumanAutoTriage { policy: AutoTriagePolicy::AutoResolvePlainMessages })?;
    harness.settle();
    harness.tell(
        bus,
        &DeliverMail {
            to: logical_path.clone(),
            mail: AgentMail::new(sender, Str::from_static("Auto-resolve message")).at_millis(3_000),
        },
    )?;
    harness.settle();

    // Also forward Desk `MarkInboxRead` + `ResolveInboxEntry` for the first entry -> live HumanActor updates!
    harness.tell(colony, &ColonyAction::MarkInboxRead { entry_id: first_id })?;
    harness.tell(colony, &ColonyAction::ResolveInboxEntry { entry_id: first_id })?;
    harness.settle();

    let inbox_final = read_colony_inbox(&mut harness)?;
    assert_eq!(inbox_final.entries.len(), 3);
    assert!(inbox_final.entries[0].read && inbox_final.entries[0].resolved);
    assert!(inbox_final.entries[2].read && inbox_final.entries[2].resolved);

    // Verify Colony snapshot projected directly from live HumanActor!
    let mut synced = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(ask) = harness.ask(colony, &ReadColonySnapshot) else {
            return false;
        };
        harness.settle();
        if let Ok(Answered::Yes(snap)) = harness.answer(ask) {
            if snap.inbox.entries.len() == 3 && snap.inbox.entries[0].resolved {
                synced = true;
                return true;
            }
        }
        false
    });
    assert!(synced, "Colony snapshot must project live HumanActor inbox state");
    Ok(())
}

#[test]
fn locked_human_actor_hotswap_respawns_same_logical_slot_and_rolls_back_on_invalid_wasm() -> Result<(), Unheard> {
    // End-to-end proof (Requirement 3):
    // 1. Live `HumanActor` hot-swaps via `Origin::Locked` onto a branch build at the EXACT same logical slot
    //    (`.../human:0` -> `.../human:1`, ADR-0076 generation bump, zero `next_spawn_slot`).
    // 2. Moving the branch to an invalid `.wasm` build preserves the live locked generation untouched.
    // 3. Reverting to `CodeSource::Inherit` respawns back on `Origin::Head` at the exact same logical slot (`:2`).
    use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain};
    use aethereal_bloomery_tree::{Commit, Tree};

    let (mut harness, _dir) = build_wasm_colony_harness("human_same_slot_hotswap")?;
    let bridge = harness.root::<Colony>();

    let mut head = publish_starter_agents_active(&mut harness, Seq::ZERO)?;
    wait_until_human_live(&mut harness, bridge);

    let human = harness.state(bridge)?.live_human();
    let LiveHumanActor::Live { logical_path: log0, concrete_path: gen0, .. } = human else {
        panic!("expected live HumanActor gen 0");
    };
    assert!(gen0.as_str().ends_with(":0"), "initial generation must be `:0`: {gen0}");
    let log0 = log0.clone();

    // Switch HumanActor to Branch("human-custom") and publish a valid compiled WASM build for its branch tree.
    let human_branch = HeadRef::Branch(Str::from_static("human-custom"));
    let source = CodeSource::Branch(human_branch.clone());
    harness.tell(bridge, &AgentBusEvent::CodeSourceChanged { actor: log0.clone(), source })?;
    harness.settle();

    let mut b1 = Batch::new();
    let tree_1 = b1.stage(&Tree { entries: BTreeMap::new() }).expect("tree 1");
    let commit_1 = b1
        .stage(&Commit { tree: tree_1, parents: Vec::new(), message: Str::from_static("human-v1"), author: None })
        .expect("commit 1");
    let wasm_1 = b1.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("wasm 1");
    let analyse = b1.stage(&Blob(b"a".to_vec())).expect("a");
    let emit = b1.stage(&Blob(b"e".to_vec())).expect("e");
    let link = b1.stage(&Blob(b"l".to_vec())).expect("l");
    let toolchain = b1.stage(&SabiToolchain { analyse, emit, link }).expect("tc");
    let base = b1
        .stage(&BaseLayer {
            triple: Str::from_static("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .expect("base");
    let graph = b1
        .stage(&BuildGraph { target: Str::from_static("aethereal-bloomery-agents"), crates: Vec::new() })
        .expect("graph");
    let req_1 = Seq::new(head.value() + 2);
    b1.event(&HeadMoved { symbol: human_branch.to_symbol().expect("sym"), to: commit_1.erase() }, Cause::Seed)
        .expect("head move");
    b1.event(
        &BuildRequested { target: Str::from_static("aethereal-bloomery-agents"), tree: tree_1, toolchain, base, graph },
        Cause::Seed,
    )
    .expect("build req");
    b1.event(
        &BuildCompleted {
            build: req_1,
            target: Str::from_static("aethereal-bloomery-agents"),
            wasm: wasm_1,
            diagnostics: Str::empty(),
            cached_steps: 0,
            ran_steps: 1,
        },
        Cause::Seed,
    )
    .expect("build done");
    head = append_events(&mut harness, head, &b1)?;

    // Wait for same-slot respawn to `:1` behind the EXACT SAME logical `ActorPath`!
    let mut swapped_gen1 = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if let Ok(state) = harness.state(bridge) {
            if let LiveHumanActor::Live { logical_path, concrete_path, target, .. } = state.live_human() {
                if *logical_path == log0
                    && concrete_path.as_str().ends_with(":1")
                    && matches!(target, ActiveActorTarget::Locked { wasm, .. } if *wasm == wasm_1)
                {
                    swapped_gen1 = true;
                    return true;
                }
            }
        }
        false
    });
    assert!(swapped_gen1, "HumanActor must respawn at the exact same logical slot (`:0` -> `:1`)");

    // Push invalid WASM build for commit_2 -> live `:1` HumanActor MUST stay intact (zero crash / zero generation churn)!
    let mut b2 = Batch::new();
    let mut entries2 = BTreeMap::new();
    let blob2 = b2.stage(&Blob(b"bad".to_vec())).expect("blob2");
    entries2.insert(
        aethereal_bloomery_tree::Name::parse("broken.rs").expect("name"),
        aethereal_bloomery_tree::Node::File(blob2),
    );
    let tree_2 = b2.stage(&Tree { entries: entries2 }).expect("tree 2");
    let commit_2 = b2
        .stage(&Commit { tree: tree_2, parents: vec![commit_1], message: Str::from_static("bad"), author: None })
        .expect("commit 2");
    let bad_wasm = b2.stage(&Blob(b"corrupt-wasm-bytes".to_vec())).expect("bad wasm");
    let req_2 = Seq::new(head.value() + 2);
    b2.event(&HeadMoved { symbol: human_branch.to_symbol().expect("sym"), to: commit_2.erase() }, Cause::Seed)
        .expect("head move 2");
    b2.event(
        &BuildRequested { target: Str::from_static("aethereal-bloomery-agents"), tree: tree_2, toolchain, base, graph },
        Cause::Seed,
    )
    .expect("build req 2");
    b2.event(
        &BuildCompleted {
            build: req_2,
            target: Str::from_static("aethereal-bloomery-agents"),
            wasm: bad_wasm,
            diagnostics: Str::empty(),
            cached_steps: 0,
            ran_steps: 1,
        },
        Cause::Seed,
    )
    .expect("build done 2");
    let _head = append_events(&mut harness, head, &b2)?;
    harness.settle();

    let after_bad = harness.state(bridge)?.live_human();
    assert!(
        matches!(
            after_bad,
            LiveHumanActor::Live { concrete_path, target: ActiveActorTarget::Locked { wasm, .. }, .. }
            if concrete_path.as_str().ends_with(":1") && *wasm == wasm_1
        ),
        "invalid WASM candidate must keep live `:1` HumanActor untouched"
    );

    // Revert HumanActor to Inherit -> respawns on Origin::Head at `:2` behind the exact same logical path!
    let source = CodeSource::Inherit;
    harness.tell(bridge, &AgentBusEvent::CodeSourceChanged { actor: log0.clone(), source })?;
    let mut reverted_gen2 = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if let Ok(state) = harness.state(bridge) {
            if let LiveHumanActor::Live { logical_path, concrete_path, target, .. } = state.live_human() {
                if *logical_path == log0 && concrete_path.as_str().ends_with(":2") && *target == ActiveActorTarget::Head
                {
                    reverted_gen2 = true;
                    return true;
                }
            }
        }
        false
    });
    assert!(reverted_gen2, "HumanActor must revert to Origin::Head at same logical slot (`:2`)");
    Ok(())
}

#[test]
fn journal_events_dispatch_to_live_build_medic_at_zero_llm_tokens() -> Result<(), Unheard> {
    // End-to-end proof (Requirement 5):
    // Journal `HeadMoved` and `BuildCompleted` entries scan through `Colony` and dispatch via `AgentEvent`
    // (`on = [HeadMoved, BuildCompleted, BuildFailed]`) directly into live compiled WASM `BuildMedic::on_event`
    // at `0` LLM tokens (`cortex_requests` remains completely empty).
    use aethereal_bloomery_agents::{BuildMedic, ReadEventStatsIn, ReadEventStatsOut};
    use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain};
    use aethereal_bloomery_tree::{Commit, Tree};

    let (mut harness, _dir) = build_wasm_colony_harness("journal_event_dispatch_medic")?;
    let bridge = harness.root::<Colony>();

    let mut head = publish_starter_agents_active(&mut harness, Seq::ZERO)?;
    wait_until_human_live(&mut harness, bridge);

    let medic_id = create_agent(&mut harness, "Build Medic", "claude", BuildMedic::NAME, AgentLifetime::Persistent)?;

    // Wait until live BuildMedic WASM offers its tools on AgentBus.
    let mut medic_ready = false;
    waiting::until(BUDGET, || {
        harness.settle();
        matches!(
            call_agent_worker_directly(&mut harness, medic_id, "read_event_stats", &ReadEventStatsIn {}, Caller::Owner),
            Ok(Called::Output(_))
        )
        .then(|| {
            medic_ready = true;
            true
        })
        .unwrap_or(false)
    });
    assert!(medic_ready, "live BuildMedic WASM actor did not offer `read_event_stats`");

    // Append a HeadMoved + BuildCompleted entry to Journal -> Colony must dispatch both via BroadcastEvent!
    let mut b = Batch::new();
    let tree = b.stage(&Tree { entries: BTreeMap::new() }).expect("tree");
    let commit =
        b.stage(&Commit { tree, parents: Vec::new(), message: Str::from_static("evt"), author: None }).expect("commit");
    let wasm_blob = b.stage(&Blob(b"dummy-wasm".to_vec())).expect("wasm");
    let analyse = b.stage(&Blob(b"a".to_vec())).expect("a");
    let emit = b.stage(&Blob(b"e".to_vec())).expect("e");
    let link = b.stage(&Blob(b"l".to_vec())).expect("l");
    let toolchain = b.stage(&SabiToolchain { analyse, emit, link }).expect("tc");
    let base = b
        .stage(&BaseLayer {
            triple: Str::from_static("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .expect("base");
    let graph = b.stage(&BuildGraph { target: Str::from_static("demo"), crates: Vec::new() }).expect("graph");
    let branch_sym = HeadRef::Branch(Str::from_static("medic-watch")).to_symbol().expect("sym");
    let req_seq = Seq::new(head.value() + 2);
    b.event(&HeadMoved { symbol: branch_sym, to: commit.erase() }, Cause::Seed).expect("head");
    b.event(&BuildRequested { target: Str::from_static("demo"), tree, toolchain, base, graph }, Cause::Seed)
        .expect("req");
    b.event(
        &BuildCompleted {
            build: req_seq,
            target: Str::from_static("demo"),
            wasm: wasm_blob,
            diagnostics: Str::empty(),
            cached_steps: 0,
            ran_steps: 1,
        },
        Cause::Seed,
    )
    .expect("done");
    head = append_events(&mut harness, head, &b)?;

    let mut received = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if let Ok(called @ Called::Output(_)) =
            call_agent_worker_directly(&mut harness, medic_id, "read_event_stats", &ReadEventStatsIn {}, Caller::Owner)
        {
            let stats: ReadEventStatsOut = output_of(&mut harness, &called);
            if stats.events_seen >= 2 && stats.last_event_seq == head {
                received = true;
                return true;
            }
        }
        false
    });
    assert!(received, "BuildMedic::on_event must receive Journal HeadMoved + BuildCompleted via BroadcastEvent");

    assert!(harness.state(bridge)?.cortex_requests().is_empty(), "on_event dispatch must run at strictly 0 LLM tokens");
    Ok(())
}

#[test]
fn describe_agent_returns_manifest_metadata_and_acp_offers_strictly_three_colony_tools() -> Result<(), Unheard> {
    // End-to-end proof (Requirements 4 & 6):
    // 1. Fixed ACP colony tools are strictly `["list_agents", "describe_agent", "call_agent_tool"]` (retired host
    //    `send_mail`/`spawn_agent` shortcuts are absent; `DefaultAgent`'s own session-local `send_mail`/`spawn_child`
    //    /`terminate_child`/`set_code_source` are projected straight into its own `Mcp` scope!).
    // 2. `describe_agent` returns `path`, `parent_path`, `crate_name`, `source_file`, and `code_source` directly from
    //    `bloomery.agents` `AgentManifest` — including for `path: Some("human")`!
    let (mut harness, _dir) = build_wasm_colony_harness("describe_manifest_and_3_tools")?;
    let bridge = harness.root::<Colony>();

    let agent_id = create_default_agent(&mut harness, "Builder", "claude")?;
    let session_id = SessionId::parse("manifest-describe-session").expect("session id");
    harness.tell(bridge, &BindAgentSession { agent_id, session: session_id.clone() })?;

    let head = publish_starter_agents_active(&mut harness, Seq::ZERO)?;
    let mut open_batch = Batch::new();
    open_batch
        .event(
            &SessionOpened {
                session: session_id.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile("claude"),
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::from_static("describe test"),
                tools: Vec::new(),
                slots: BTreeMap::new(),
                max_tool_result_bytes: 65_536,
            },
            Cause::Seed,
        )
        .expect("SessionOpened");
    let _head = append_events(&mut harness, head, &open_batch)?;
    wait_until_human_live(&mut harness, bridge);

    assert_eq!(FIXED_COLONY_TOOL_NAMES, &["list_agents", "describe_agent", "call_agent_tool"]);
    for tool_name in FIXED_COLONY_TOOL_NAMES {
        wait_until_mcp_has_tool(&mut harness, &session_id, tool_name, true);
    }
    // Host `spawn_agent` shortcut is retired; DefaultAgent's session-local tools are offered natively!
    wait_until_mcp_has_tool(&mut harness, &session_id, "spawn_agent", false);
    for local_tool in ["set_code_source", "send_mail", "send_patch", "spawn_child", "terminate_child"] {
        wait_until_mcp_has_tool(&mut harness, &session_id, local_tool, true);
    }

    // `describe_agent(path: None)` returns self's live manifest metadata.
    let self_desc = call_fixed_tool(&mut harness, &session_id, &DescribeAgent { path: None })?;
    let self_desc: AgentDescribed = output_of(&mut harness, &self_desc);
    assert_eq!(self_desc.agent.path.as_str(), format!("default_agent:{}", agent_id.raw()));
    assert_eq!(self_desc.agent.parent_path.as_str(), "");
    assert_eq!(self_desc.agent.crate_name.as_str(), "aethereal-bloomery-agents");
    assert_eq!(self_desc.agent.source_file.as_str(), "crates/aethereal-bloomery-agents/src/default_agent.rs");
    assert_eq!(self_desc.agent.code_source, CodeSource::Inherit);

    // `describe_agent(path: Some("human"))` discovers live HumanActor's crate, source file, and shared inbox tools!
    let human_desc = call_fixed_tool(&mut harness, &session_id, &DescribeAgent { path: Some(text!("human")) })?;
    let human_desc: AgentDescribed = output_of(&mut harness, &human_desc);
    assert_eq!(human_desc.agent.path.as_str(), "human");
    assert_eq!(human_desc.agent.parent_path.as_str(), "");
    assert_eq!(human_desc.agent.crate_name.as_str(), "aethereal-bloomery-agents");
    assert_eq!(human_desc.agent.source_file.as_str(), "crates/aethereal-bloomery-agents/src/human.rs");
    assert!(
        human_desc.tools.iter().any(|t| t.name.as_str() == "list_inbox"),
        "live HumanActor must advertise shared `list_inbox` tool: {:?}",
        human_desc.tools
    );

    // `list_agents` lists both `"human"` and `"default_agent:1"` with manifest metadata.
    let listed = call_fixed_tool(
        &mut harness,
        &session_id,
        &ListAgents { parent_path: None, archetype: None, include_archived: None, limit: None },
    )?;
    let listed: AgentList = output_of(&mut harness, &listed);
    assert_eq!(listed.self_path.as_str(), format!("default_agent:{}", agent_id.raw()));
    assert!(listed.agents.iter().any(|a| a.path.as_str() == "human"));
    assert!(listed.agents.iter().any(|a| a.path == listed.self_path));
    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "full end-to-end WASM PatchProposal verification and bounce test")]
fn live_default_agent_send_patch_verifies_in_human_actor_and_bounces_compile_failures() -> Result<(), Unheard> {
    // Catches broken end-to-end receiver-owned `PatchProposal` verification across live WASM `DefaultAgent`,
    // `AgentBus`, `Colony` (`VerifyPatchJob` over `Vault`), and live WASM `HumanActor`:
    // 1. Passing `(head_tree, crate)` patch lands enriched in `HumanInbox` + Desk/InboxStage projection with real diff.
    // 2. Failing `(head_tree, crate)` patch bounces compiler diagnostics straight back to `DefaultAgent` at 0 LLM
    //    tokens without polluting `HumanInbox`.
    use aethereal_bloomery_agent::{
        DataLinkPatch, InboxEntryKind, PatchProposal, ProposalBuildRef, ProposalCrateTarget, ProposalTree,
    };
    use aethereal_bloomery_agents::{PatchReviewer, SendPatchIn, SendPatchOut};
    use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildFailed, BuildGraph, BuildRequested, SabiToolchain};
    use aethereal_bloomery_tree::{Commit, Name, Node, Tree};
    use aethereal_data::{Budget, from_bytes};

    let (mut harness, _dir) = build_wasm_colony_harness("receiver_patch_verify_and_bounce")?;
    let bridge = harness.root::<Colony>();

    let mut seed = Batch::new();
    let base_blob = seed.stage(&Blob(b"pub fn speed() -> u32 { 1 }\n".to_vec())).expect("stage base blob");
    let mut base_src = Tree::empty();
    base_src.entries.insert(Name::parse("lib.rs").expect("name"), Node::File(base_blob));
    let base_src_ref = seed.stage(&base_src).expect("stage base src");
    let mut base_root = Tree::empty();
    base_root.entries.insert(Name::parse("src").expect("name"), Node::Directory(base_src_ref));
    let base_tree = seed.stage(&base_root).expect("stage base tree");
    let main_commit = seed
        .stage(&Commit { tree: base_tree, parents: Vec::new(), message: Str::from_static("main"), author: None })
        .expect("stage main commit");
    seed.event(
        &HeadMoved { symbol: aethereal_bloomery_views::MAIN_SOURCE.symbol(), to: main_commit.erase() },
        Cause::Seed,
    )
    .expect("main head");

    // Publish compiled starter WASM agents so both `HumanActor` and `DefaultAgent` boot live.
    let starter_wasm = aethereal_bloomery_agents::wasm();
    let wasm_ref = seed.stage(&Blob(starter_wasm.to_vec())).expect("stage starter wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from("starter").expect("key"), wasm_ref);
    let set_ref = seed.stage(&AgentSet { bundles }).expect("stage agent set");
    seed.event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed).expect("active agents");
    let mut head = append_events(&mut harness, Seq::ZERO, &seed)?;
    wait_until_human_live(&mut harness, bridge);

    // Create a root `DefaultAgent` and wait until its live WASM instance registers.
    let agent_id = create_default_agent(&mut harness, "Builder", "agy")?;
    let expected_logical = colony_agent_path(
        &supervisor_of(&mut harness)?,
        aethereal_bloomery_agents::DefaultAgent::NAME,
        u64::from(agent_id.raw()),
    );
    let mut default_ready = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let roster = harness.state(bridge).map(Colony::roster);
        if !roster.is_ok_and(|roster| roster.get(agent_id).is_some_and(|a| a.actor_path == expected_logical)) {
            return false;
        }
        if matches!(
            call_actor_worker_directly(
                &mut harness,
                expected_logical.clone(),
                "read_self_state",
                &aethereal_bloomery_agents::ReadSelfStateIn {},
                Caller::Owner,
            ),
            Ok(Called::Output(_))
        ) {
            default_ready = true;
            return true;
        }
        false
    });
    assert!(default_ready, "live WASM DefaultAgent did not boot");

    // 1. Seed a passing branch commit + cached Sabi build for `(good_tree, aethereal-bloomery-agents)`.
    let good_branch = HeadRef::DeskAgent(agent_id);
    let mut good_batch = Batch::new();
    let good_blob = good_batch.stage(&Blob(b"pub fn speed() -> u32 { 2 }\n".to_vec())).expect("good blob");
    let mut good_src = Tree::empty();
    good_src.entries.insert(Name::parse("lib.rs").expect("name"), Node::File(good_blob));
    let good_src_ref = good_batch.stage(&good_src).expect("good src");
    let mut good_root = Tree::empty();
    good_root.entries.insert(Name::parse("src").expect("name"), Node::Directory(good_src_ref));
    let good_tree = good_batch.stage(&good_root).expect("good tree");
    let good_commit = good_batch
        .stage(&Commit {
            tree: good_tree,
            parents: vec![main_commit],
            message: Str::from_static("Double speed"),
            author: None,
        })
        .expect("good commit");
    let toolchain =
        good_batch.stage(&SabiToolchain { analyse: wasm_ref, emit: wasm_ref, link: wasm_ref }).expect("toolchain");
    let base = good_batch
        .stage(&BaseLayer {
            triple: Str::from_static("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            artifacts: Vec::new(),
            test_harness: Default::default(),
        })
        .expect("base");
    let graph =
        good_batch.stage(&BuildGraph { target: Str::from_static("demo-agent"), crates: Vec::new() }).expect("graph");
    good_batch
        .event(&HeadMoved { symbol: good_branch.to_symbol().expect("sym"), to: good_commit.erase() }, Cause::Seed)
        .expect("branch move");
    good_batch
        .event(
            &BuildRequested { target: Str::from_static("demo-agent"), tree: good_tree, toolchain, base, graph },
            Cause::Seed,
        )
        .expect("build req");
    head = append_events(&mut harness, head, &good_batch)?;
    let good_build_seq = head;

    let mut done_batch = Batch::new();
    done_batch
        .event(
            &BuildCompleted {
                build: good_build_seq,
                target: Str::from_static("demo-agent"),
                wasm: wasm_ref,
                diagnostics: Str::empty(),
                cached_steps: 2,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("build completed");
    head = append_events(&mut harness, head, &done_batch)?;
    harness.settle();

    // Invoke `send_patch` on live WASM `DefaultAgent` -> `HumanActor` verifies -> lands enriched in `HumanInbox`!
    let proposal = PatchProposal::new(good_branch.clone(), Str::from_static("Double movement speed"))
        .with_head_tree(good_tree)
        .with_crate_dir(Str::from_static("crates/demo-agent"))
        .with_build(good_build_seq);
    let send_in = SendPatchIn { reviewer: PatchReviewer::DefaultSupervisor, proposal };
    let call_res =
        call_actor_worker_directly(&mut harness, expected_logical.clone(), "send_patch", &send_in, Caller::Owner)?;
    let Called::Output(out_bytes) = call_res else {
        panic!("send_patch on live WASM DefaultAgent must succeed");
    };
    let sent: SendPatchOut =
        from_bytes(harness.read(&out_bytes).expect("read"), &mut Budget::new(16 * 1024)).expect("decode");
    assert!(aethereal_bloomery_agent::is_human_actor_path(&sent.reviewer));

    let mut verified_in_inbox = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(inbox) = read_colony_inbox(&mut harness) else {
            return false;
        };
        if inbox.entries.iter().any(|entry| {
            entry.kind == InboxEntryKind::Patch
                && entry.title.as_str() == "Double movement speed"
                && entry.attachments.iter().any(|link| matches!(link.patch, DataLinkPatch::Patch(_)))
        }) {
            verified_in_inbox = true;
            return true;
        }
        false
    });
    assert!(
        verified_in_inbox,
        "verified PatchProposal must land enriched in HumanInbox: {:?}",
        read_colony_inbox(&mut harness)?
    );

    // 2. Seed a failing branch commit + `BuildFailed` and send a `PatchProposal` -> must bounce straight back to
    //    `DefaultAgent` at 0 LLM tokens without adding a second entry to `HumanInbox`!
    let mut bad_batch = Batch::new();
    let bad_blob = bad_batch.stage(&Blob(b"pub fn speed() -> u32 { \"nope\" }\n".to_vec())).expect("bad blob");
    let mut bad_src = Tree::empty();
    bad_src.entries.insert(Name::parse("lib.rs").expect("name"), Node::File(bad_blob));
    let bad_src_ref = bad_batch.stage(&bad_src).expect("bad src");
    let mut bad_root = Tree::empty();
    bad_root.entries.insert(Name::parse("src").expect("name"), Node::Directory(bad_src_ref));
    let bad_tree = bad_batch.stage(&bad_root).expect("bad tree");
    let bad_commit = bad_batch
        .stage(&Commit {
            tree: bad_tree,
            parents: vec![good_commit],
            message: Str::from_static("Broken"),
            author: None,
        })
        .expect("bad commit");
    bad_batch
        .event(&HeadMoved { symbol: good_branch.to_symbol().expect("sym"), to: bad_commit.erase() }, Cause::Seed)
        .expect("bad branch move");
    bad_batch
        .event(
            &BuildRequested { target: Str::from_static("demo-agent"), tree: bad_tree, toolchain, base, graph },
            Cause::Seed,
        )
        .expect("bad build req");
    head = append_events(&mut harness, head, &bad_batch)?;
    let bad_build_seq = head;

    let mut fail_batch = Batch::new();
    fail_batch
        .event(
            &BuildFailed {
                build: bad_build_seq,
                target: Str::from_static("demo-agent"),
                failed_crate: Str::from_static("demo-agent"),
                detail: Str::from_static("error[E0308]: mismatched types expected u32, found &str"),
                diagnostics: Str::from_static("error[E0308]: mismatched types"),
            },
            Cause::Seed,
        )
        .expect("build failed");
    let _head = append_events(&mut harness, head, &fail_batch)?;
    harness.settle();

    let bad_proposal = PatchProposal::new(good_branch, Str::from_static("Broken speed edit"))
        .with_head_tree(bad_tree)
        .with_crate_dir(Str::from_static("crates/demo-agent"));
    assert_eq!(bad_proposal.build_ref, ProposalBuildRef::Unbuilt);
    assert_eq!(bad_proposal.head_tree, ProposalTree::Exact(bad_tree));
    assert_eq!(bad_proposal.crate_target, ProposalCrateTarget::CrateDir(Str::from_static("crates/demo-agent")));

    let bad_called = call_actor_worker_directly(
        &mut harness,
        expected_logical,
        "send_patch",
        &SendPatchIn { reviewer: PatchReviewer::Human, proposal: bad_proposal },
        Caller::Owner,
    )?;
    assert!(matches!(bad_called, Called::Output(_)));

    let mut bounced_to_sender = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(state) = harness.state(bridge) else {
            return false;
        };
        if state.cortex_requests().iter().any(|req| {
            matches!(
                req,
                CortexRequest::Prompt { agent_id: id, request }
                    if *id == agent_id && request.text.as_str().contains("error[E0308]: mismatched types")
            )
        }) {
            bounced_to_sender = true;
            return true;
        }
        false
    });
    assert!(bounced_to_sender, "HumanActor must bounce CompileFailed diagnostic back to DefaultAgent");

    let final_inbox = read_colony_inbox(&mut harness)?;
    assert_eq!(
        final_inbox.entries.len(),
        1,
        "broken patch must NOT enqueue into HumanInbox when BounceFailuresToSender is active: {:?}",
        final_inbox.entries
    );
    Ok(())
}

#[test]
fn live_default_agent_triggers_compaction_and_idle_hibernation_through_agent_bridge() -> Result<(), Unheard> {
    // Catches broken host-to-actor `CompactionPolicy` delivery in `AgentIdentity`, broken `TurnDone` token threshold
    // evaluation in live WASM `DefaultAgent::on_turn_done`, or broken `ScheduleSelf` -> `BridgeTimer::AgentWakeup` ->
    // `DefaultAgent::on_timer` -> `CortexRequest::Hibernate`.
    use crate::runtime::colony::ForwardTurnDone;
    use aethereal_bloomery_agent::{AgentSessionId, TurnDone};

    let custom_policy =
        CompactionPolicy { compact_after_tokens: 40_000, idle_hibernate_seconds: 1, compact_before_hibernate: false };
    let settings = ColonyConfig { compaction: CompactionTable::with_default(custom_policy), ..ColonyConfig::default() };
    let (mut harness, _dir) = build_wasm_colony_harness_with_settings("actor_owned_compaction_idle", settings)?;
    let bridge = harness.root::<Colony>();

    let mut seed = Batch::new();
    let wasm_ref = seed.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from("starter").expect("key"), wasm_ref);
    let set_ref = seed.stage(&AgentSet { bundles }).expect("stage set");
    seed.event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed).expect("active agents");
    let _head = append_events(&mut harness, Seq::ZERO, &seed)?;
    wait_until_human_live(&mut harness, bridge);

    let agent_id = create_default_agent(&mut harness, "Compactor", "agy")?;
    let expected_logical = colony_agent_path(
        &supervisor_of(&mut harness)?,
        aethereal_bloomery_agents::DefaultAgent::NAME,
        u64::from(agent_id.raw()),
    );
    let mut ready = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if matches!(
            call_actor_worker_directly(
                &mut harness,
                expected_logical.clone(),
                "read_self_state",
                &aethereal_bloomery_agents::ReadSelfStateIn {},
                Caller::Owner,
            ),
            Ok(Called::Output(_))
        ) {
            ready = true;
            return true;
        }
        false
    });
    assert!(ready, "live WASM DefaultAgent did not boot");

    // Deliver `TurnDone` crossing the 40_000 token threshold -> live WASM DefaultAgent triggers `Compact` AND arms
    // its 1s idle hibernation timer!
    let done = TurnDone::completed(AgentSessionId::new(agent_id, 1), Str::from_static("Big refactor done"))
        .with_tokens(52_000, 200_000);
    harness.tell(bridge, &ForwardTurnDone { target: agent_id, done })?;
    harness.settle();

    let after_turn = harness.state(bridge)?.cortex_requests();
    assert!(
        after_turn.contains(&CortexRequest::Compact { agent_id }),
        "live WASM DefaultAgent must emit Compact when TurnDone crosses policy threshold: {:?}",
        after_turn
    );
    assert!(
        !after_turn.contains(&CortexRequest::Hibernate { agent_id }),
        "must not hibernate before idle timer elapses"
    );

    // Wait for the 1s idle timeout -> `Colony` delivers `AgentTimer` -> live WASM `DefaultAgent` triggers
    // `Hibernate`!
    let mut hibernated = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(state) = harness.state(bridge) else {
            return false;
        };
        if state.cortex_requests().contains(&CortexRequest::Hibernate { agent_id }) {
            hibernated = true;
            return true;
        }
        false
    });
    assert!(
        hibernated,
        "live WASM DefaultAgent must emit Hibernate when its idle timer fires: {:?}",
        harness.state(bridge)?.cortex_requests()
    );
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end Desk AgentCreated, AgentGenerationOpened, archive/restore, and restart replay verification"
)]
fn desk_agent_created_and_generation_opened_bind_colony_and_local_tools_end_to_end() -> Result<(), Unheard> {
    // Catches missing Desk `AgentCreated` / `AgentGenerationOpened` / `AgentRosterChanged` folding in `Colony`,
    // mismatched `AgentId` allocation (such as `AgentId::MAIN` or non-sequential Desk IDs), missing `BindSessionColony`
    // propagation into `AcpSessions`, missing live `DefaultAgent` session-local tools in `Mcp`, and broken journal
    // replay across restarts.
    use aethereal_bloomery_acp::SessionColony;
    use aethereal_bloomery_agent::CodeSource;
    use aethereal_bloomery_agents::{SetCodeSourceIn, SetCodeSourceOut};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentGenerationOpened, AgentModelChoice, AgentRole, AgentRosterChanged,
        AgentRosterState, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };

    let dir = Scratch::new("desk_agent_colony_binding_e2e");
    let journal_root = dir.named("journal");

    let build_harness = |root: String| -> Result<Harness<Headless>, Unheard> {
        let journal = JournalSettings { root, ..JournalSettings::default() };
        let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
        let mut harness = Harness::of(
            Headless::program()
                .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
                .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
                .root::<Files>()
                .root::<Library>()
                .root::<aethereal_tools::Tools>()
                .root::<Tcp>()
                .root_by::<NativeJournal>(journal)
                .root_by_default::<NativeDriver>()
                .root_by_default::<ReplayedColonyReactors>()
                .root::<Processes>()
                .root_with::<Acp>(AcpSettings::default())
                .root::<Mcp>()
                .root_by::<NativeAcpSessions>(acp_sessions)
                .root_with::<AcpStack>(acp_stack_defaults()),
        )?;
        mount_colony_roots(&mut harness, ColonyConfig::default())?;
        harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
        harness.settle();
        Ok(harness)
    };

    let main_id = AgentId::MAIN;
    let desk_id = AgentId::new(7);
    let main_session = agent_wire_session_id(main_id.session(1)).expect("main gen1 session");
    let desk_session_g1 = agent_wire_session_id(desk_id.session(1)).expect("desk gen1 session");
    let desk_session_g2 = agent_wire_session_id(desk_id.session(2)).expect("desk gen2 session");

    let required_local_tools = [
        "set_code_source",
        "send_patch",
        "send_mail",
        "spawn_child",
        "terminate_child",
        "read_self_state",
        "set_self_note",
        "set_compaction_policy",
    ];

    let mut head;
    {
        let mut harness = build_harness(journal_root.clone())?;
        let bridge = harness.root::<Colony>();
        let sessions = harness.root::<AcpSessions>();

        // 1. Publish bundled `ACTIVE_AGENTS` + real Desk `AgentCreated` events for `AgentId::MAIN` (0) and `AgentId(7)`
        //    plus their `SessionOpened` entries WITHOUT ever sending `CreateAgent` or `BindAgentSession`.
        let mut batch = Batch::new();
        let active_wasm_ref =
            batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage active agents wasm");
        let mut bundles = BTreeMap::new();
        bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), active_wasm_ref);
        let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
        batch
            .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
            .expect("stage ACTIVE_AGENTS");

        for (agent_id, session, role, title) in [
            (main_id, main_session.clone(), AgentRole::Main, Str::from_static("Main")),
            (desk_id, desk_session_g1.clone(), AgentRole::Agent, Str::from_static("Stage Builder")),
        ] {
            batch
                .event(
                    &AgentCreated {
                        agent_id,
                        session: session.clone(),
                        generation: 1,
                        branch: HeadRef::DeskAgent(agent_id),
                        role,
                        scope: AgentScope::General,
                        title,
                        config: AgentConfig {
                            profile: profile("claude"),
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
            batch
                .event(
                    &SessionOpened {
                        session,
                        driver: SessionDriver::Acp(AcpDriver {
                            agent: profile("claude"),
                            model: None,
                            mode: None,
                            external_session_id: None,
                        }),
                        system: Str::from_static("desk agent session"),
                        tools: Vec::new(),
                        slots: BTreeMap::new(),
                        max_tool_result_bytes: 65_536,
                    },
                    Cause::Seed,
                )
                .expect("stage SessionOpened");
        }
        head = append_events(&mut harness, Seq::ZERO, &batch)?;

        // 2. Verify BOTH `AgentId::MAIN` and `AgentId(7)` appear in `Mcp` with all 3 fixed colony tools AND all live
        //    WASM `DefaultAgent` session-local tools!
        for session in [&main_session, &desk_session_g1] {
            for tool_name in FIXED_COLONY_TOOL_NAMES {
                wait_until_mcp_has_tool(&mut harness, session, tool_name, true);
            }
            for local_tool in required_local_tools {
                wait_until_mcp_has_tool(&mut harness, session, local_tool, true);
            }
        }

        // Verify exact durable AgentIds were preserved without inventing mismatched IDs.
        for id in [main_id, desk_id] {
            let record = harness.state(bridge)?.roster().get(id).expect("Desk agent record");
            assert_eq!(record.app_branch, HeadRef::DeskAgent(id));
        }

        // Verify `describe_agent` works end-to-end on the Desk-bound Main session.
        let described_desk =
            call_fixed_tool(&mut harness, &main_session, &DescribeAgent { path: Some(text!("default_agent:7")) })?;
        let described_desk: AgentDescribed = output_of(&mut harness, &described_desk);
        assert_eq!(described_desk.agent.label.as_str(), "Stage Builder");

        // Verify `set_code_source` works end-to-end with `desk_session_g1`'s minted `ToolScope`!
        let scope_g1 = harness.state(sessions)?.session_scope(&desk_session_g1).expect("desk g1 scope");
        let switched = call_agent_worker_directly(
            &mut harness,
            desk_id,
            "set_code_source",
            &SetCodeSourceIn { source: CodeSource::Branch(HeadRef::DeskAgent(desk_id)) },
            Caller::Scoped { scope: scope_g1 },
        )?;
        let switched_out: SetCodeSourceOut = output_of(&mut harness, &switched);
        assert_eq!(switched_out.source, CodeSource::Branch(HeadRef::DeskAgent(desk_id)));
        harness.settle();

        let owned = ResolvedCodeSource::Branch { owner: desk_id, branch: HeadRef::DeskAgent(desk_id) };
        assert_eq!(effective_code_source(harness.state(bridge)?.roster(), desk_id), Ok(owned));

        // 3. Rotate `AgentId(7)` via `AgentGenerationOpened` to generation 2 (`agent-7-g2`) + open its ACP session.
        let mut gen2_batch = Batch::new();
        gen2_batch
            .event(
                &AgentGenerationOpened {
                    agent_id: desk_id,
                    session: desk_session_g2.clone(),
                    generation: 2,
                    branch: HeadRef::DeskAgent(desk_id),
                    config: AgentConfig {
                        profile: profile("claude"),
                        model: AgentModelChoice::ProviderDefault,
                        thought_level: AgentThoughtLevel::High,
                    },
                    reason: Str::from_static("Continued session"),
                },
                Cause::Seed,
            )
            .expect("stage AgentGenerationOpened");
        gen2_batch
            .event(
                &SessionOpened {
                    session: desk_session_g2.clone(),
                    driver: SessionDriver::Acp(AcpDriver {
                        agent: profile("claude"),
                        model: None,
                        mode: None,
                        external_session_id: None,
                    }),
                    system: Str::from_static("desk agent gen2 session"),
                    tools: Vec::new(),
                    slots: BTreeMap::new(),
                    max_tool_result_bytes: 65_536,
                },
                Cause::Seed,
            )
            .expect("stage SessionOpened gen2");
        head = append_events(&mut harness, head, &gen2_batch)?;

        // Old generation 1 session is unbound; generation 2 receives all 3 fixed colony tools + all local tools!
        wait_until_mcp_has_tool(&mut harness, &desk_session_g1, "list_agents", false);
        wait_until_mcp_has_tool(&mut harness, &desk_session_g1, "set_code_source", false);
        for tool_name in FIXED_COLONY_TOOL_NAMES {
            wait_until_mcp_has_tool(&mut harness, &desk_session_g2, tool_name, true);
        }
        for local_tool in required_local_tools {
            wait_until_mcp_has_tool(&mut harness, &desk_session_g2, local_tool, true);
        }

        // Verify `set_code_source(Inherit)` works under generation 2's newly pushed `ToolScope`!
        let scope_g2 = harness.state(sessions)?.session_scope(&desk_session_g2).expect("desk g2 scope");
        let reset = call_agent_worker_directly(
            &mut harness,
            desk_id,
            "set_code_source",
            &SetCodeSourceIn { source: CodeSource::Inherit },
            Caller::Scoped { scope: scope_g2 },
        )?;
        let reset_out: SetCodeSourceOut = output_of(&mut harness, &reset);
        assert_eq!(reset_out.source, CodeSource::Inherit);

        // 4. Archive and restore via `AgentRosterChanged` -> unbinds & rebinds cleanly without duplicating agents.
        let mut archive_batch = Batch::new();
        archive_batch
            .event(&AgentRosterChanged { agent_id: desk_id, state: AgentRosterState::Archived }, Cause::Seed)
            .expect("stage archive");
        head = append_events(&mut harness, head, &archive_batch)?;
        wait_until_mcp_has_tool(&mut harness, &desk_session_g2, "list_agents", false);
        wait_until_mcp_has_tool(&mut harness, &desk_session_g2, "set_code_source", false);

        let mut restore_batch = Batch::new();
        restore_batch
            .event(&AgentRosterChanged { agent_id: desk_id, state: AgentRosterState::Active }, Cause::Seed)
            .expect("stage restore");
        head = append_events(&mut harness, head, &restore_batch)?;
        for tool_name in FIXED_COLONY_TOOL_NAMES {
            wait_until_mcp_has_tool(&mut harness, &desk_session_g2, tool_name, true);
        }
        for local_tool in required_local_tools {
            wait_until_mcp_has_tool(&mut harness, &desk_session_g2, local_tool, true);
        }
    }

    // 5. Simulate full Bloomery restart against the same persisted journal: `Colony` must replay `AgentCreated` +
    //    `AgentGenerationOpened` + `ACTIVE_AGENTS` automatically, bind `main_session` and `desk_session_g2` (NOT stale
    //    `desk_session_g1`) in `AcpSessions`, and boot live `DefaultAgent` actors for both!
    {
        let mut restarted = build_harness(journal_root)?;
        let sessions = restarted.root::<AcpSessions>();

        let mut replayed = false;
        waiting::until(BUDGET, || {
            restarted.settle();
            let Ok(state) = restarted.state(sessions) else {
                return false;
            };
            let main_bound = state.session_colony(&main_session) == SessionColony::Agent(main_id);
            let desk_g2_bound = state.session_colony(&desk_session_g2) == SessionColony::Agent(desk_id);
            let desk_g1_unbound = state.session_colony(&desk_session_g1) == SessionColony::Unbound;
            if !(main_bound && desk_g2_bound && desk_g1_unbound) {
                return false;
            }
            let main_live = matches!(
                call_agent_worker_directly(
                    &mut restarted,
                    main_id,
                    "read_self_state",
                    &aethereal_bloomery_agents::ReadSelfStateIn {},
                    Caller::Owner,
                ),
                Ok(Called::Output(_))
            );
            let desk_live = matches!(
                call_agent_worker_directly(
                    &mut restarted,
                    desk_id,
                    "read_self_state",
                    &aethereal_bloomery_agents::ReadSelfStateIn {},
                    Caller::Owner,
                ),
                Ok(Called::Output(_))
            );
            replayed = main_live && desk_live;
            replayed
        });
        assert!(replayed, "restarted Colony must replay Desk agents, bind AcpSessions, and boot DefaultAgent");

        // Opening a new generation after restart immediately exposes all 3 fixed colony tools + all local tools in Mcp.
        let main_session_g2 = agent_wire_session_id(main_id.session(2)).expect("main gen2 session");
        let mut post_restart = Batch::new();
        post_restart
            .event(
                &AgentGenerationOpened {
                    agent_id: main_id,
                    session: main_session_g2.clone(),
                    generation: 2,
                    branch: HeadRef::DeskAgent(main_id),
                    config: AgentConfig {
                        profile: profile("claude"),
                        model: AgentModelChoice::ProviderDefault,
                        thought_level: AgentThoughtLevel::ProviderDefault,
                    },
                    reason: Str::from_static("Post-restart continuation"),
                },
                Cause::Seed,
            )
            .expect("stage post-restart AgentGenerationOpened");
        post_restart
            .event(
                &SessionOpened {
                    session: main_session_g2.clone(),
                    driver: SessionDriver::Acp(AcpDriver {
                        agent: profile("claude"),
                        model: None,
                        mode: None,
                        external_session_id: None,
                    }),
                    system: Str::from_static("post-restart main gen2"),
                    tools: Vec::new(),
                    slots: BTreeMap::new(),
                    max_tool_result_bytes: 65_536,
                },
                Cause::Seed,
            )
            .expect("stage post-restart SessionOpened");
        let _head = append_events(&mut restarted, head, &post_restart)?;

        for tool_name in FIXED_COLONY_TOOL_NAMES {
            wait_until_mcp_has_tool(&mut restarted, &main_session_g2, tool_name, true);
        }
        for local_tool in required_local_tools {
            wait_until_mcp_has_tool(&mut restarted, &main_session_g2, local_tool, true);
        }

        // Next locally allocated root agent ID must stay strictly above Desk's `AgentId(7)` (no collisions!).
        let next_id = create_default_agent(&mut restarted, "AfterRestart", "claude")?;
        assert!(next_id.raw() > desk_id.raw(), "allocated id {next_id} must exceed replayed Desk id {desk_id}");
    }

    Ok(())
}

#[test]
fn late_agent_created_and_active_agents_bind_already_opened_empty_acp_session() -> Result<(), Unheard> {
    // Catches startup ordering races where `SessionOpened` (even with empty static tools) lands and prewarms in
    // `AcpSessions` BEFORE `AgentCreated` or `ACTIVE_AGENTS` finishes booting `DefaultAgent`.
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };

    let (mut harness, _dir) = build_wasm_colony_harness("late_colony_bind_ordering")?;
    let agent_id = AgentId::new(3);
    let session = agent_wire_session_id(agent_id.session(1)).expect("agent 3 gen1 session");

    // 1. Open the ACP session FIRST with zero static tools and zero colony binding.
    let mut open_batch = Batch::new();
    open_batch
        .event(
            &SessionOpened {
                session: session.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile("claude"),
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::from_static("early opened session"),
                tools: Vec::new(),
                slots: BTreeMap::new(),
                max_tool_result_bytes: 65_536,
            },
            Cause::Seed,
        )
        .expect("stage SessionOpened");
    let head = append_events(&mut harness, Seq::ZERO, &open_batch)?;
    harness.settle();

    // 2. Append `AgentCreated` + `ACTIVE_AGENTS` AFTER the session has already attempted prewarm.
    let mut late_batch = Batch::new();
    let wasm_ref = late_batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), wasm_ref);
    let set_ref = late_batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    late_batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");
    late_batch
        .event(
            &AgentCreated {
                agent_id,
                session: session.clone(),
                generation: 1,
                branch: HeadRef::DeskAgent(agent_id),
                role: AgentRole::Agent,
                scope: AgentScope::General,
                title: Str::from_static("Late Bound"),
                config: AgentConfig {
                    profile: profile("claude"),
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
    let _head = append_events(&mut harness, head, &late_batch)?;

    // 3. `AcpSession` must re-offer into `Mcp` and expose all 3 fixed colony tools + live `DefaultAgent` tools!
    for tool_name in FIXED_COLONY_TOOL_NAMES {
        wait_until_mcp_has_tool(&mut harness, &session, tool_name, true);
    }
    for local_tool in ["set_code_source", "send_patch", "send_mail", "spawn_child", "terminate_child"] {
        wait_until_mcp_has_tool(&mut harness, &session, local_tool, true);
    }

    Ok(())
}

#[test]
fn invalid_active_agents_bundle_emits_deduplicated_human_inbox_alert() -> Result<(), Unheard> {
    // Catches silent `Level::Warn`-only skipping of corrupt `ACTIVE_AGENTS` bundles, which leaves agents missing
    // `set_code_source`/`send_patch` with no visible Desk/Inbox alert, and catches duplicate alert spam when a later
    // `ACTIVE_AGENTS` update still references the same broken `(bundle_key, module_digest)`.
    let (mut harness, _dir) = build_wasm_colony_harness("invalid_active_agents_alert")?;
    let bridge = harness.root::<Colony>();

    // 1. Publish a valid `starter_agents` bundle (so live `HumanActor` boots) alongside one corrupt bundle.
    let mut batch1 = Batch::new();
    let starter_ref = batch1.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage starter wasm");
    let bad_ref_v1 = batch1.stage(&Blob(b"not-a-valid-wasm-v1".to_vec())).expect("stage corrupt bundle v1");
    let bad_key = FixedStr::<64>::try_from_str("broken_worker").expect("bad key");
    let starter_key = FixedStr::<64>::try_from_str("starter_agents").expect("starter key");
    let mut bundles1 = BTreeMap::new();
    bundles1.insert(bad_key, bad_ref_v1);
    bundles1.insert(starter_key, starter_ref);
    let set1_ref = batch1.stage(&AgentSet { bundles: bundles1 }).expect("stage AgentSet 1");
    batch1
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set1_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS 1");
    let head = append_events(&mut harness, Seq::ZERO, &batch1)?;

    wait_until_human_live(&mut harness, bridge);

    let mut alert_seen = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(inbox) = read_colony_inbox(&mut harness) else {
            return false;
        };
        let matching: Vec<_> = inbox
            .entries
            .iter()
            .filter(|entry| {
                entry.kind == InboxEntryKind::CompileError
                    && !entry.read
                    && !entry.resolved
                    && entry.title.as_str().contains("broken_worker")
                    && entry.body.as_str().contains("agents/active")
                    && entry.body.as_str().contains("manifest validation failed")
            })
            .collect();
        if matching.len() == 1 {
            alert_seen = true;
            return true;
        }
        false
    });
    assert!(alert_seen, "invalid ACTIVE_AGENTS bundle must surface an unread CompileError alert in HumanInbox");

    // 2. Re-publish a new `AgentSet` (different artifact digest) still carrying the exact same broken
    // `(broken_worker, bad_ref_v1)` pair; deduplication must prevent spamming a second alert.
    let mut batch2 = Batch::new();
    let probe_ref = batch2.stage(&Blob(synthetic_agent_wasm_bytes())).expect("stage probe wasm");
    let mut bundles2 = BTreeMap::new();
    bundles2.insert(bad_key, bad_ref_v1);
    bundles2.insert(starter_key, starter_ref);
    bundles2.insert(FixedStr::<64>::try_from_str("extra_probe").expect("probe key"), probe_ref);
    let set2_ref = batch2.stage(&AgentSet { bundles: bundles2 }).expect("stage AgentSet 2");
    batch2
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set2_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS 2");
    let head = append_events(&mut harness, head, &batch2)?;

    let mut second_set_loaded = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(state) = harness.state(bridge) else {
            return false;
        };
        if state.deployed_agents().iter().any(|agent| agent.bundle_key.as_str() == "extra_probe") {
            second_set_loaded = true;
            return true;
        }
        false
    });
    assert!(second_set_loaded, "second ACTIVE_AGENTS set did not finish loading");

    let inbox_after_dup = read_colony_inbox(&mut harness)?;
    let dup_count =
        inbox_after_dup.entries.iter().filter(|entry| entry.title.as_str().contains("broken_worker")).count();
    assert_eq!(
        dup_count, 1,
        "reloading the same failed (bundle_key, module_digest) must not emit duplicate HumanInbox alerts: {inbox_after_dup:?}"
    );

    // 3. Publish a distinct corrupt digest under the same bundle key; this new broken digest MUST emit a new alert.
    let mut batch3 = Batch::new();
    let bad_ref_v2 = batch3.stage(&Blob(b"not-a-valid-wasm-v2".to_vec())).expect("stage corrupt bundle v2");
    let mut bundles3 = BTreeMap::new();
    bundles3.insert(bad_key, bad_ref_v2);
    bundles3.insert(starter_key, starter_ref);
    let set3_ref = batch3.stage(&AgentSet { bundles: bundles3 }).expect("stage AgentSet 3");
    batch3
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set3_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS 3");
    let _head = append_events(&mut harness, head, &batch3)?;

    let mut second_alert_seen = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(inbox) = read_colony_inbox(&mut harness) else {
            return false;
        };
        let count = inbox.entries.iter().filter(|entry| entry.title.as_str().contains("broken_worker")).count();
        if count == 2 {
            second_alert_seen = true;
            return true;
        }
        false
    });
    assert!(second_alert_seen, "a new broken module digest for the same bundle key must emit a new HumanInbox alert");

    // 4. Even when the ONLY bundle in `ACTIVE_AGENTS` fails (so `HumanActor` never boots), `read_colony_inbox` must
    // still surface the actionable CompileError alert rather than returning an empty mailbox.
    let (mut unbooted_harness, _dir2) = build_wasm_colony_harness("invalid_only_active_agents_alert")?;
    let mut solo_batch = Batch::new();
    let corrupt_starter = solo_batch.stage(&Blob(b"corrupt-starter-wasm".to_vec())).expect("stage corrupt starter");
    let mut solo_bundles = BTreeMap::new();
    solo_bundles.insert(FixedStr::<64>::try_from_str("broken_starter").expect("key"), corrupt_starter);
    let solo_set = solo_batch.stage(&AgentSet { bundles: solo_bundles }).expect("stage solo AgentSet");
    solo_batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: solo_set.erase() }, Cause::Seed)
        .expect("stage solo ACTIVE_AGENTS");
    let _solo_head = append_events(&mut unbooted_harness, Seq::ZERO, &solo_batch)?;

    let mut unbooted_alert_seen = false;
    waiting::until(BUDGET, || {
        unbooted_harness.settle();
        let Ok(inbox) = read_colony_inbox(&mut unbooted_harness) else {
            return false;
        };
        if inbox.entries.iter().any(|entry| {
            entry.kind == InboxEntryKind::CompileError
                && entry.title.as_str().contains("broken_starter")
                && entry.body.as_str().contains("manifest validation failed")
        }) {
            unbooted_alert_seen = true;
            return true;
        }
        false
    });
    assert!(
        unbooted_alert_seen,
        "invalid ACTIVE_AGENTS bundle must remain visible in HumanInbox even when HumanActor cannot boot"
    );

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.mock_verify_tools_mode")]
enum MockVerifyTestMode {
    Pass { passed_count: u32 },
    FailTest { test_name: Str, message: Str },
    MissingHarness,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.mock_verify_tools_cfg")]
struct MockVerifyToolsCfg {
    next_build_seq: Seq,
    test_wasm: aethereal_bloomery_journal::Ref<Blob>,
    mode: MockVerifyTestMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.mock_verify_tools_set_mode")]
struct SetMockVerifyTestMode {
    next_build_seq: Seq,
    mode: MockVerifyTestMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.mock_verify_tools_stats_req")]
struct ReadMockVerifyToolsStats;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.mock_verify_tools_stats")]
struct MockVerifyToolsStats {
    planned_unit_dirs: Vec<Str>,
    build_requests: u32,
    listed_calls: u32,
    run_batches: Vec<Vec<u32>>,
}

#[derive(Bound)]
#[kind(name = "bloomery.test.mock_verify_tools")]
struct MockVerifyTools {
    next_build_seq: Seq,
    test_wasm: aethereal_bloomery_journal::Ref<Blob>,
    mode: MockVerifyTestMode,
    planned_unit_dirs: Vec<Str>,
    build_requests: u32,
    listed_calls: u32,
    run_batches: Vec<Vec<u32>>,
}

#[aethereal_tools::tools]
#[actor(parent = Anywhere)]
impl MockVerifyTools {
    fn begin(cfg: MockVerifyToolsCfg) -> Result<Self, Fault> {
        Ok(Self {
            next_build_seq: cfg.next_build_seq,
            test_wasm: cfg.test_wasm,
            mode: cfg.mode,
            planned_unit_dirs: Vec::new(),
            build_requests: 0,
            listed_calls: 0,
            run_batches: Vec::new(),
        })
    }

    #[tell]
    fn set_mode(&mut self, msg: SetMockVerifyTestMode) -> Result<(), Fault> {
        self.next_build_seq = msg.next_build_seq;
        self.mode = msg.mode;
        Ok(())
    }

    #[request]
    fn read_stats(
        &mut self,
        _: ReadMockVerifyToolsStats,
    ) -> Result<aethereal_actor::Reply<MockVerifyToolsStats>, Fault> {
        Ok(aethereal_actor::Reply::Now(MockVerifyToolsStats {
            planned_unit_dirs: self.planned_unit_dirs.clone(),
            build_requests: self.build_requests,
            listed_calls: self.listed_calls,
            run_batches: self.run_batches.clone(),
        }))
    }

    #[tool(spec)]
    fn plan_crate_graph(
        &mut self,
        input: aethereal_bloomery_programs::PlanCrateGraph,
    ) -> Result<aethereal_bloomery_build::BuildGraph, Str> {
        assert_eq!(input.mode, aethereal_bloomery_programs::PlanMode::UnitTests);
        self.planned_unit_dirs.push(input.crate_dir.clone());
        let leaf = input.crate_dir.as_str().rsplit('/').next().unwrap_or(input.crate_dir.as_str());
        Ok(aethereal_bloomery_build::BuildGraph { target: Str::copy_str(leaf), crates: Vec::new() })
    }

    #[tool(spec)]
    fn request_build(
        &mut self,
        _input: aethereal_bloomery_programs::RequestBuild,
    ) -> Result<aethereal_bloomery_programs::BuildQueued, Str> {
        self.build_requests = self.build_requests.saturating_add(1);
        Ok(aethereal_bloomery_programs::BuildQueued { build: self.next_build_seq })
    }

    #[tool(spec)]
    fn list_tests(
        &mut self,
        input: aethereal_bloomery_test::ListTests,
    ) -> Result<aethereal_bloomery_test::TestList, Str> {
        use aethereal_bloomery_test::{TestIgnore, TestItemMeta, TestKind, TestList, TestShouldPanic};

        self.listed_calls = self.listed_calls.saturating_add(1);
        let tests = vec![
            TestItemMeta {
                index: 0,
                name: Str::from_static("layout::measures_width"),
                source_file: Str::from_static("src/lib.rs"),
                source_line: 10,
                ignore: TestIgnore::Run,
                should_panic: TestShouldPanic::No,
                kind: TestKind::Unit,
                is_bench: false,
            },
            TestItemMeta {
                index: 1,
                name: Str::from_static("layout::wraps_lines"),
                source_file: Str::from_static("src/lib.rs"),
                source_line: 24,
                ignore: TestIgnore::Run,
                should_panic: TestShouldPanic::No,
                kind: TestKind::Unit,
                is_bench: false,
            },
            TestItemMeta {
                index: 2,
                name: Str::from_static("layout::slow_ignored"),
                source_file: Str::from_static("src/lib.rs"),
                source_line: 40,
                ignore: TestIgnore::Ignored,
                should_panic: TestShouldPanic::No,
                kind: TestKind::Unit,
                is_bench: false,
            },
            TestItemMeta {
                index: 3,
                name: Str::from_static("layout::bench_draw"),
                source_file: Str::from_static("src/lib.rs"),
                source_line: 55,
                ignore: TestIgnore::Run,
                should_panic: TestShouldPanic::No,
                kind: TestKind::Unit,
                is_bench: true,
            },
        ];

        Ok(TestList { wasm: input.wasm, tests })
    }

    #[tool(spec)]
    fn run_test_batch(
        &mut self,
        input: aethereal_bloomery_test::RunTests,
    ) -> Result<aethereal_bloomery_test::TestReport, Str> {
        use aethereal_bloomery_test::{TestCaseOutcome, TestCaseRecord, TestReport};

        self.run_batches.push(input.tests.clone());
        let cases = match &self.mode {
            MockVerifyTestMode::Pass { .. } => vec![
                TestCaseRecord {
                    name: Str::from_static("layout::measures_width"),
                    source_file: Str::from_static("src/lib.rs"),
                    source_line: 10,
                    duration_millis: 2,
                    outcome: TestCaseOutcome::Passed,
                },
                TestCaseRecord {
                    name: Str::from_static("layout::wraps_lines"),
                    source_file: Str::from_static("src/lib.rs"),
                    source_line: 24,
                    duration_millis: 3,
                    outcome: TestCaseOutcome::Passed,
                },
            ],
            MockVerifyTestMode::FailTest { test_name, message } => vec![
                TestCaseRecord {
                    name: Str::from_static("layout::measures_width"),
                    source_file: Str::from_static("src/lib.rs"),
                    source_line: 10,
                    duration_millis: 2,
                    outcome: TestCaseOutcome::Passed,
                },
                TestCaseRecord {
                    name: test_name.clone(),
                    source_file: Str::from_static("src/lib.rs"),
                    source_line: 24,
                    duration_millis: 4,
                    outcome: TestCaseOutcome::Failed { message: message.clone() },
                },
            ],
            MockVerifyTestMode::MissingHarness => Vec::new(),
        };

        Ok(TestReport { wasm: input.wasm, cases, total_duration_millis: 5 })
    }
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end WASM unit-test verification, caching, bounce, and fallback test")]
fn live_patch_verification_runs_wasm_unit_tests_caches_builds_bounces_failures_and_degrades_without_harness()
-> Result<(), Unheard> {
    // Catches `VerifyPatchProposal` skipping WASM unit tests on edited library crates, clobbering guest cdylib builds
    // in `completed_by_tree`, failing to reuse cached `(tree, test_target)` test builds, failing to bounce `TestsFailed`
    // diagnostics back to `DefaultAgent` at 0 LLM tokens, or falsely failing when `BaseLayer::test_harness` is absent.
    use aethereal_bloomery_agent::{DataLinkPatch, InboxEntryKind, PatchProposal};
    use aethereal_bloomery_agents::{PatchReviewer, SendPatchIn};
    use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildFailed, BuildGraph, BuildRequested, SabiToolchain};
    use aethereal_bloomery_journal::Ref;
    use aethereal_bloomery_tree::{Commit, Name, Node, Tree};
    use aethereal_tools::{Offer, Offered, Tools};

    fn stage_dir<const N: usize>(batch: &mut Batch, entries: [(&str, Node); N]) -> Ref<Tree> {
        let map: BTreeMap<Name, Node> =
            entries.into_iter().map(|(label, node)| (Name::parse(label).expect("valid name"), node)).collect();
        batch.stage(&Tree::new(map)).expect("tree stages")
    }

    fn stage_workspace_tree(batch: &mut Batch, lib_src: &[u8]) -> Ref<Tree> {
        let root_toml = Node::File(
            batch
                .stage(&Blob(b"[workspace]\nmembers = [\"crates/shared-ui\", \"crates/desk-guest\"]\n".to_vec()))
                .expect("root toml"),
        );
        let ui_toml = Node::File(batch.stage(&Blob(b"[package]\nname = \"shared-ui\"\n".to_vec())).expect("ui toml"));
        let ui_lib = Node::File(batch.stage(&Blob(lib_src.to_vec())).expect("ui lib"));
        let ui_src = stage_dir(batch, [("lib.rs", ui_lib)]);
        let ui_dir = stage_dir(batch, [("Cargo.toml", ui_toml), ("src", Node::Directory(ui_src))]);

        let guest_toml = Node::File(
            batch
                .stage(&Blob(
                    b"[package]\nname = \"desk-guest\"\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n[dependencies]\nshared-ui = { path = \"../shared-ui\" }\n"
                        .to_vec(),
                ))
                .expect("guest toml"),
        );
        let guest_lib = Node::File(batch.stage(&Blob(b"pub fn draw() {}\n".to_vec())).expect("guest lib"));
        let guest_src = stage_dir(batch, [("lib.rs", guest_lib)]);
        let guest_dir = stage_dir(batch, [("Cargo.toml", guest_toml), ("src", Node::Directory(guest_src))]);

        let crates_dir =
            stage_dir(batch, [("desk-guest", Node::Directory(guest_dir)), ("shared-ui", Node::Directory(ui_dir))]);

        stage_dir(batch, [("Cargo.toml", root_toml), ("crates", Node::Directory(crates_dir))])
    }

    let (mut harness, _dir) = build_wasm_colony_harness("verify_wasm_unit_tests_e2e")?;
    let bridge = harness.root::<Colony>();
    let tools = harness.root::<Tools>();

    let mut seed = Batch::new();
    let base_tree = stage_workspace_tree(&mut seed, b"pub fn width() -> u32 { 1 }\n");
    let main_commit = seed
        .stage(&Commit { tree: base_tree, parents: Vec::new(), message: Str::from_static("main"), author: None })
        .expect("stage main commit");
    seed.event(
        &HeadMoved { symbol: aethereal_bloomery_views::MAIN_SOURCE.symbol(), to: main_commit.erase() },
        Cause::Seed,
    )
    .expect("main head");

    let starter_wasm = aethereal_bloomery_agents::wasm();
    let wasm_ref = seed.stage(&Blob(starter_wasm.to_vec())).expect("stage starter wasm");
    let test_wasm_ref = seed.stage(&Blob(b"\0asm\x01\0\0\0test-module".to_vec())).expect("stage test wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from("starter").expect("key"), wasm_ref);
    let set_ref = seed.stage(&AgentSet { bundles }).expect("stage agent set");
    seed.event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed).expect("active agents");
    let toolchain =
        seed.stage(&SabiToolchain { analyse: wasm_ref, emit: wasm_ref, link: wasm_ref }).expect("toolchain");
    let base = seed
        .stage(&BaseLayer {
            triple: Str::from_static("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            artifacts: Vec::new(),
            test_harness: Default::default(),
        })
        .expect("base");
    let guest_graph =
        seed.stage(&BuildGraph { target: Str::from_static("desk-guest"), crates: Vec::new() }).expect("g");
    let test_graph = seed.stage(&BuildGraph { target: Str::from_static("shared-ui"), crates: Vec::new() }).expect("t");

    let mut head = append_events(&mut harness, Seq::ZERO, &seed)?;
    wait_until_human_live(&mut harness, bridge);

    // Create a live WASM `DefaultAgent`.
    let agent_id = create_default_agent(&mut harness, "Tester", "agy")?;
    let default_logical = colony_agent_path(
        &supervisor_of(&mut harness)?,
        aethereal_bloomery_agents::DefaultAgent::NAME,
        u64::from(agent_id.raw()),
    );
    let mut default_ready = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if matches!(
            call_actor_worker_directly(
                &mut harness,
                default_logical.clone(),
                "read_self_state",
                &aethereal_bloomery_agents::ReadSelfStateIn {},
                Caller::Owner,
            ),
            Ok(Called::Output(_))
        ) {
            default_ready = true;
            return true;
        }
        false
    });
    assert!(default_ready, "live WASM DefaultAgent did not boot");

    // 1. Seed commit v2 editing `crates/shared-ui` + passing guest `desk-guest` build AND unit-test build for `shared-ui`.
    let branch = HeadRef::DeskAgent(agent_id);
    let mut v2_batch = Batch::new();
    let v2_tree = stage_workspace_tree(&mut v2_batch, b"pub fn width() -> u32 { 2 }\n");
    let v2_commit = v2_batch
        .stage(&Commit { tree: v2_tree, parents: vec![main_commit], message: Str::from_static("v2"), author: None })
        .expect("v2 commit");
    v2_batch
        .event(&HeadMoved { symbol: branch.to_symbol().expect("sym"), to: v2_commit.erase() }, Cause::Seed)
        .expect("move branch");
    v2_batch
        .event(
            &BuildRequested {
                target: Str::from_static("desk-guest"),
                tree: v2_tree,
                toolchain,
                base,
                graph: guest_graph,
            },
            Cause::Seed,
        )
        .expect("guest req");
    head = append_events(&mut harness, head, &v2_batch)?;
    let v2_guest_build = head;

    let mut v2_done = Batch::new();
    v2_done
        .event(
            &BuildCompleted {
                build: v2_guest_build,
                target: Str::from_static("desk-guest"),
                wasm: wasm_ref,
                diagnostics: Str::empty(),
                cached_steps: 1,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("guest done");
    v2_done
        .event(
            &BuildRequested {
                target: Str::from_static("shared-ui"),
                tree: v2_tree,
                toolchain,
                base,
                graph: test_graph,
            },
            Cause::Seed,
        )
        .expect("test req");
    head = append_events(&mut harness, head, &v2_done)?;
    let v2_test_build = head;

    let mut v2_test_done = Batch::new();
    v2_test_done
        .event(
            &BuildCompleted {
                build: v2_test_build,
                target: Str::from_static("shared-ui"),
                wasm: test_wasm_ref,
                diagnostics: Str::empty(),
                cached_steps: 0,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("test done");
    head = append_events(&mut harness, head, &v2_test_done)?;
    harness.settle();

    // Register MockVerifyTools with `Tools` so `VerifyPatchProposal` executes unit tests!
    harness.add_root::<MockVerifyTools>(
        &(),
        MockVerifyToolsCfg {
            next_build_seq: v2_test_build,
            test_wasm: test_wasm_ref,
            mode: MockVerifyTestMode::Pass { passed_count: 2 },
        },
    )?;
    let mock_tools = harness.root::<MockVerifyTools>();
    let offered =
        harness.ask(tools, &Offer { tools: MockVerifyTools::tool_sheets(), worker: mock_tools.protocol() })?;
    harness.settle();
    assert_eq!(harness.answer(offered)?, Answered::Yes(Offered::Yes));

    // Send patch v2 -> must run unit tests on `crates/shared-ui` and land in HumanInbox with test summary!
    let proposal_v2 = PatchProposal::new(branch.clone(), Str::from_static("Update shared-ui width"))
        .with_head_tree(v2_tree)
        .with_build(v2_guest_build);
    let _ = call_actor_worker_directly(
        &mut harness,
        default_logical.clone(),
        "send_patch",
        &SendPatchIn { reviewer: PatchReviewer::DefaultSupervisor, proposal: proposal_v2.clone() },
        Caller::Owner,
    )?;

    let mut v2_verified = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(inbox) = read_colony_inbox(&mut harness) else {
            return false;
        };
        if inbox.entries.iter().any(|entry| {
            entry.kind == InboxEntryKind::Patch
                && entry.title.as_str() == "Update shared-ui width"
                && entry.body.as_str().contains("2 tests passed (1 ignored)")
                && entry.attachments.iter().any(|link| matches!(link.patch, DataLinkPatch::Patch(_)))
        }) {
            v2_verified = true;
            return true;
        }
        false
    });
    assert!(
        v2_verified,
        "passing WASM unit tests must record test summary in HumanInbox: {:?}",
        read_colony_inbox(&mut harness)?
    );

    let stats1_ask = harness.ask(mock_tools, &ReadMockVerifyToolsStats)?;
    harness.settle();
    let Answered::Yes(stats1) = harness.answer(stats1_ask)? else {
        panic!("expected stats");
    };
    assert_eq!(stats1.planned_unit_dirs, vec![Str::from_static("crates/shared-ui")]);
    assert_eq!(stats1.build_requests, 1);
    assert_eq!(stats1.run_batches, vec![vec![0, 1]], "must skip ignored and bench tests");

    // Re-send same tree -> must hit `completed_test_by_tree` cache (0 new `request_build` calls)!
    let proposal_v2_again =
        PatchProposal::new(branch.clone(), Str::from_static("Update shared-ui width (cached)")).with_head_tree(v2_tree);
    let _ = call_actor_worker_directly(
        &mut harness,
        default_logical.clone(),
        "send_patch",
        &SendPatchIn { reviewer: PatchReviewer::DefaultSupervisor, proposal: proposal_v2_again },
        Caller::Owner,
    )?;
    let mut cached_verified = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(inbox) = read_colony_inbox(&mut harness) else {
            return false;
        };
        if inbox.entries.iter().any(|entry| entry.title.as_str() == "Update shared-ui width (cached)") {
            cached_verified = true;
            return true;
        }
        false
    });
    assert!(cached_verified, "cached test build re-verification must succeed");

    let stats2_ask = harness.ask(mock_tools, &ReadMockVerifyToolsStats)?;
    harness.settle();
    let Answered::Yes(stats2) = harness.answer(stats2_ask)? else {
        panic!("expected stats2");
    };
    assert_eq!(stats2.build_requests, 1, "cached (tree, test_target) must skip request_build");
    assert_eq!(stats2.run_batches.len(), 2);

    // 2. Seed commit v3 with failing WASM unit test -> must bounce to DefaultAgent at 0 LLM tokens, keeping Inbox at 2!
    let mut v3_batch = Batch::new();
    let v3_tree = stage_workspace_tree(&mut v3_batch, b"pub fn width() -> u32 { 0 }\n");
    let v3_commit = v3_batch
        .stage(&Commit { tree: v3_tree, parents: vec![v2_commit], message: Str::from_static("v3"), author: None })
        .expect("v3 commit");
    v3_batch
        .event(&HeadMoved { symbol: branch.to_symbol().expect("sym"), to: v3_commit.erase() }, Cause::Seed)
        .expect("move v3");
    v3_batch
        .event(
            &BuildRequested {
                target: Str::from_static("desk-guest"),
                tree: v3_tree,
                toolchain,
                base,
                graph: guest_graph,
            },
            Cause::Seed,
        )
        .expect("v3 guest req");
    head = append_events(&mut harness, head, &v3_batch)?;
    let v3_guest_build = head;

    let mut v3_done = Batch::new();
    v3_done
        .event(
            &BuildCompleted {
                build: v3_guest_build,
                target: Str::from_static("desk-guest"),
                wasm: wasm_ref,
                diagnostics: Str::empty(),
                cached_steps: 1,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("v3 guest done");
    v3_done
        .event(
            &BuildRequested {
                target: Str::from_static("shared-ui"),
                tree: v3_tree,
                toolchain,
                base,
                graph: test_graph,
            },
            Cause::Seed,
        )
        .expect("v3 test req");
    head = append_events(&mut harness, head, &v3_done)?;
    let v3_test_build = head;

    let mut v3_test_done = Batch::new();
    v3_test_done
        .event(
            &BuildCompleted {
                build: v3_test_build,
                target: Str::from_static("shared-ui"),
                wasm: test_wasm_ref,
                diagnostics: Str::empty(),
                cached_steps: 0,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("v3 test done");
    head = append_events(&mut harness, head, &v3_test_done)?;
    harness.tell(
        mock_tools,
        &SetMockVerifyTestMode {
            next_build_seq: v3_test_build,
            mode: MockVerifyTestMode::FailTest {
                test_name: Str::from_static("layout::wraps_lines"),
                message: Str::from_static("expected 42, got 0"),
            },
        },
    )?;
    harness.settle();

    let proposal_v3 = PatchProposal::new(branch.clone(), Str::from_static("Broken layout wrap"))
        .with_head_tree(v3_tree)
        .with_build(v3_guest_build);
    let _ = call_actor_worker_directly(
        &mut harness,
        default_logical.clone(),
        "send_patch",
        &SendPatchIn { reviewer: PatchReviewer::DefaultSupervisor, proposal: proposal_v3 },
        Caller::Owner,
    )?;

    let mut bounced_to_sender = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(state) = harness.state(bridge) else {
            return false;
        };
        if state.cortex_requests().iter().any(|req| {
            matches!(
                req,
                CortexRequest::Prompt { agent_id: id, request }
                    if *id == agent_id && request.text.as_str().contains("expected 42, got 0")
            )
        }) {
            bounced_to_sender = true;
            return true;
        }
        false
    });
    assert!(
        bounced_to_sender,
        "failing WASM unit test must bounce exact diagnostics straight to sender: {:?}",
        harness.state(bridge)?.cortex_requests()
    );
    assert_eq!(read_colony_inbox(&mut harness)?.entries.len(), 2, "failing WASM unit test must not pollute HumanInbox");

    // 3. Seed commit v4 whose test build fails with missing wasm32 test harness -> must degrade cleanly to Skipped!
    let mut v4_batch = Batch::new();
    let v4_tree = stage_workspace_tree(&mut v4_batch, b"pub fn width() -> u32 { 4 }\n");
    let v4_commit = v4_batch
        .stage(&Commit { tree: v4_tree, parents: vec![v3_commit], message: Str::from_static("v4"), author: None })
        .expect("v4 commit");
    v4_batch
        .event(&HeadMoved { symbol: branch.to_symbol().expect("sym"), to: v4_commit.erase() }, Cause::Seed)
        .expect("move v4");
    v4_batch
        .event(
            &BuildRequested {
                target: Str::from_static("desk-guest"),
                tree: v4_tree,
                toolchain,
                base,
                graph: guest_graph,
            },
            Cause::Seed,
        )
        .expect("v4 guest req");
    head = append_events(&mut harness, head, &v4_batch)?;
    let v4_guest_build = head;

    let mut v4_done = Batch::new();
    v4_done
        .event(
            &BuildCompleted {
                build: v4_guest_build,
                target: Str::from_static("desk-guest"),
                wasm: wasm_ref,
                diagnostics: Str::empty(),
                cached_steps: 1,
                ran_steps: 1,
            },
            Cause::Seed,
        )
        .expect("v4 guest done");
    v4_done
        .event(
            &BuildRequested {
                target: Str::from_static("shared-ui"),
                tree: v4_tree,
                toolchain,
                base,
                graph: test_graph,
            },
            Cause::Seed,
        )
        .expect("v4 test req");
    head = append_events(&mut harness, head, &v4_done)?;
    let v4_test_build = head;

    let mut v4_test_fail = Batch::new();
    v4_test_fail
        .event(
            &BuildFailed {
                build: v4_test_build,
                target: Str::from_static("shared-ui"),
                failed_crate: Str::from_static("shared-ui"),
                detail: Str::from_static("the base layer holds no wasm32 test harness (`test`)"),
                diagnostics: Str::empty(),
            },
            Cause::Seed,
        )
        .expect("v4 test fail");
    let _head = append_events(&mut harness, head, &v4_test_fail)?;
    harness.tell(
        mock_tools,
        &SetMockVerifyTestMode { next_build_seq: v4_test_build, mode: MockVerifyTestMode::MissingHarness },
    )?;
    harness.settle();

    let proposal_v4 = PatchProposal::new(branch, Str::from_static("Unseeded harness patch"))
        .with_head_tree(v4_tree)
        .with_build(v4_guest_build);
    let _ = call_actor_worker_directly(
        &mut harness,
        default_logical,
        "send_patch",
        &SendPatchIn { reviewer: PatchReviewer::DefaultSupervisor, proposal: proposal_v4 },
        Caller::Owner,
    )?;

    let mut degraded_verified = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(inbox) = read_colony_inbox(&mut harness) else {
            return false;
        };
        if inbox.entries.iter().any(|entry| {
            entry.kind == InboxEntryKind::Patch
                && entry.title.as_str() == "Unseeded harness patch"
                && entry.body.as_str().contains("tests skipped")
        }) {
            degraded_verified = true;
            return true;
        }
        false
    });
    assert!(
        degraded_verified,
        "missing wasm32 test harness must degrade cleanly to Skipped instead of bouncing: {:?}",
        read_colony_inbox(&mut harness)?
    );

    Ok(())
}

#[test]
fn live_wasm_default_agent_resolves_relative_mail_and_persists_state_across_restart() -> Result<(), Unheard> {
    // Catches silent drops on colony-relative `send_mail` (`"default_agent:<N>"`, `"human"`) and lost durable
    // `DefaultAgent` state (`last_note`, `auto_reply_enabled`, counters) when Bloomery restarts against the same
    // persisted `Journal`.
    use aethereal_bloomery_agents::{AutoReplyUpdate, ReadSelfStateIn, ReadSelfStateOut, SendMailIn, SetSelfNoteIn};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };

    let dir = Scratch::new("default_agent_relative_mail_and_restart_state");
    let journal_root = dir.named("journal");
    let agent_id = AgentId::new(32);
    let session = agent_wire_session_id(agent_id.session(1)).expect("agent session");

    let build_harness = |root: String| -> Result<Harness<Headless>, Unheard> {
        let journal = JournalSettings { root, ..JournalSettings::default() };
        let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
        let mut harness = Harness::of(
            Headless::program()
                .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
                .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
                .root::<Files>()
                .root::<Library>()
                .root::<aethereal_tools::Tools>()
                .root::<Tcp>()
                .root_by::<NativeJournal>(journal)
                .root_by_default::<NativeDriver>()
                .root_by_default::<ReplayedColonyReactors>()
                .root::<Processes>()
                .root_with::<Acp>(AcpSettings::default())
                .root::<Mcp>()
                .root_by::<NativeAcpSessions>(acp_sessions)
                .root_with::<AcpStack>(acp_stack_defaults()),
        )?;
        mount_colony_roots(&mut harness, ColonyConfig::default())?;
        harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
        harness.settle();
        Ok(harness)
    };

    let pre_restart_state: ReadSelfStateOut;
    {
        let mut harness = build_harness(journal_root.clone())?;
        let bridge = harness.root::<Colony>();

        let mut batch = Batch::new();
        let starter_ref = batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage starter");
        let mut bundles = BTreeMap::new();
        bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), starter_ref);
        let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
        batch
            .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
            .expect("stage ACTIVE_AGENTS");
        batch
            .event(
                &AgentCreated {
                    agent_id,
                    session: session.clone(),
                    generation: 1,
                    branch: HeadRef::DeskAgent(agent_id),
                    role: AgentRole::Main,
                    scope: AgentScope::General,
                    title: Str::from_static("Persistent"),
                    config: AgentConfig {
                        profile: profile("claude"),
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
        let _head = append_events(&mut harness, Seq::ZERO, &batch)?;

        let mut ready = false;
        waiting::until(BUDGET, || {
            harness.settle();
            let live = matches!(
                call_agent_worker_directly(
                    &mut harness,
                    agent_id,
                    "read_self_state",
                    &ReadSelfStateIn {},
                    Caller::Owner,
                ),
                Ok(Called::Output(_))
            );
            let human_ready = read_colony_inbox(&mut harness).is_ok();
            ready = live && human_ready;
            ready
        });
        assert!(ready, "live DefaultAgent and HumanActor did not boot");

        // 1. Set durable note + enable 0-token ping reflex.
        let note_res = call_agent_worker_directly(
            &mut harness,
            agent_id,
            "set_self_note",
            &SetSelfNoteIn { note: Str::from_static("survives full restart"), auto_reply: AutoReplyUpdate::Enabled },
            Caller::Owner,
        )?;
        assert!(matches!(note_res, Called::Output(_)), "set_self_note failed: {note_res:?}");

        // 2. Send `"ping"` to self using colony-relative path `"default_agent:32"` and send mail to `"human"`.
        let ping_res = call_agent_worker_directly(
            &mut harness,
            agent_id,
            "send_mail",
            &SendMailIn {
                to: ActorPath::new("default_agent:32"),
                body: Str::from_static("ping"),
                attachments: Vec::new(),
            },
            Caller::Owner,
        )?;
        assert!(matches!(ping_res, Called::Output(_)), "send_mail ping failed: {ping_res:?}");

        let human_res = call_agent_worker_directly(
            &mut harness,
            agent_id,
            "send_mail",
            &SendMailIn {
                to: ActorPath::new("human"),
                body: Str::from_static("hello human from relative path"),
                attachments: Vec::new(),
            },
            Caller::Owner,
        )?;
        assert!(matches!(human_res, Called::Output(_)), "send_mail human failed: {human_res:?}");

        // 3. Wait for ping/pong mail reflex, HumanInbox refresh, AND Journal `AgentStateSaved` commit.
        let mut observed = None;
        waiting::until(BUDGET, || {
            harness.settle();
            let call = call_agent_worker_directly(
                &mut harness,
                agent_id,
                "read_self_state",
                &ReadSelfStateIn {},
                Caller::Owner,
            );
            let Ok(res) = call else {
                return false;
            };
            if !matches!(res, Called::Output(_)) {
                return false;
            }
            let state: ReadSelfStateOut = output_of(&mut harness, &res);
            let Ok(inbox) = read_colony_inbox(&mut harness) else {
                return false;
            };
            let human_saw_mail =
                inbox.entries.iter().any(|entry| entry.body.as_str() == "hello human from relative path");
            let flushed = harness.state(bridge).is_ok_and(|s| !s.has_pending_state_saves());
            if state.mail_count >= 2 && state.reflex_count >= 4 && human_saw_mail && flushed {
                observed = Some(state);
                return true;
            }
            false
        });
        pre_restart_state = observed.expect("DefaultAgent ping reflex, HumanInbox mail, and state flush must settle");
        assert_eq!(pre_restart_state.last_note.as_str(), "survives full restart");
        assert!(pre_restart_state.auto_reply_enabled);
    }

    // 4. Boot a brand-new harness against the SAME persisted Journal and assert durable DefaultAgent state restored!
    {
        let mut restarted = build_harness(journal_root)?;
        let mut restored_state = None;
        waiting::until(BUDGET, || {
            restarted.settle();
            let call = call_agent_worker_directly(
                &mut restarted,
                agent_id,
                "read_self_state",
                &ReadSelfStateIn {},
                Caller::Owner,
            );
            let Ok(res) = call else {
                return false;
            };
            if !matches!(res, Called::Output(_)) {
                return false;
            }
            let state: ReadSelfStateOut = output_of(&mut restarted, &res);
            if state.last_note == pre_restart_state.last_note {
                restored_state = Some(state);
                return true;
            }
            false
        });
        let restored = restored_state.expect("DefaultAgent must restore durable state after full app restart");
        assert_eq!(restored.last_note.as_str(), "survives full restart");
        assert!(restored.auto_reply_enabled);
        assert_eq!(restored.mail_count, pre_restart_state.mail_count);
        assert_eq!(restored.reflex_count, pre_restart_state.reflex_count);
    }

    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end verification of live turn status across StageBus, list_agents, and DefaultAgent"
)]
fn live_turn_events_update_stage_colony_and_list_agents_thinking_status() -> Result<(), Unheard> {
    // Catches `Colony` leaving working agents stuck in `AgentStatus::Resting` during active LLM turns across
    // both `StageBus` (Colony sidebar / chat icons) and `AcpSessions` (`list_agents` / `describe_agent`), as well as
    // failing to settle back on `TurnCompleted`, `SessionCancelled`, `SessionFaulted`, `AgentGenerationOpened`, or
    // preserving `AgentStatus::Paused` when paused mid-turn.
    use aethereal_bloomery_llm::{SessionCancelled, SessionFaulted, TurnCompleted, TurnStopReason, UserPrompted};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentGenerationOpened, AgentModelChoice, AgentPrompted, AgentRole, AgentScope,
        AgentThoughtLevel, agent_wire_session_id,
    };

    let (mut harness, _dir) = build_wasm_colony_harness("live_turn_thinking_status")?;
    let colony = harness.root::<Colony>();

    let main_id = AgentId::MAIN;
    let worker_id = AgentId::new(32);
    let main_session = agent_wire_session_id(main_id.session(1)).expect("main session");
    let worker_session_g1 = agent_wire_session_id(worker_id.session(1)).expect("worker g1 session");
    let worker_session_g2 = agent_wire_session_id(worker_id.session(2)).expect("worker g2 session");

    let mut batch = Batch::new();
    let wasm_ref = batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage agents wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), wasm_ref);
    let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");

    for (agent_id, session, role, title) in [
        (main_id, main_session.clone(), AgentRole::Main, Str::from_static("Main")),
        (worker_id, worker_session_g1.clone(), AgentRole::Agent, Str::from_static("Worker 32")),
    ] {
        batch
            .event(
                &AgentCreated {
                    agent_id,
                    session,
                    generation: 1,
                    branch: HeadRef::DeskAgent(agent_id),
                    role,
                    scope: AgentScope::General,
                    title,
                    config: AgentConfig {
                        profile: profile("claude"),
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
    }
    batch
        .event(
            &SessionOpened {
                session: main_session.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile("claude"),
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::from_static("main colony observer session"),
                tools: Vec::new(),
                slots: BTreeMap::new(),
                max_tool_result_bytes: 65_536,
            },
            Cause::Seed,
        )
        .expect("stage main SessionOpened");
    let mut head = append_events(&mut harness, Seq::ZERO, &batch)?;

    for tool_name in FIXED_COLONY_TOOL_NAMES {
        wait_until_mcp_has_tool(&mut harness, &main_session, tool_name, true);
    }

    let wait_for_status = |harness: &mut Harness<Headless>, expected: AgentStatus| -> Result<(), Unheard> {
        let mut matched = false;
        waiting::until(BUDGET, || {
            harness.settle();
            let Ok(snap_ask) = harness.ask(colony, &ReadColonySnapshot) else {
                return false;
            };
            harness.settle();
            let stage_ok = matches!(
                harness.answer(snap_ask),
                Ok(Answered::Yes(snap))
                    if snap.agents.iter().any(|a| a.agent_id == worker_id && a.status == expected)
            );
            let listed = call_fixed_tool(
                harness,
                &main_session,
                &ListAgents { parent_path: None, archetype: None, include_archived: None, limit: None },
            );
            let Ok(listed_call) = listed else {
                return false;
            };
            let listed: AgentList = output_of(harness, &listed_call);
            let acp_ok =
                listed.agents.iter().any(|entry| entry.path.as_str() == "default_agent:32" && entry.status == expected);
            if stage_ok && acp_ok {
                matched = true;
                return true;
            }
            false
        });
        assert!(matched, "worker 32 must reach {expected:?} in both StageBus and list_agents");
        Ok(())
    };

    wait_for_status(&mut harness, AgentStatus::Resting)?;

    // 1. Live `AgentPrompted` (Desk prompt submission) immediately flips worker 32 to `Thinking`.
    let mut prompt_batch = Batch::new();
    prompt_batch
        .event(
            &AgentPrompted {
                agent_id: worker_id,
                content: Str::from_static("Inspect the colony"),
                media: Vec::new(),
                sources: Vec::new(),
            },
            Cause::Seed,
        )
        .expect("stage AgentPrompted");
    head = append_events(&mut harness, head, &prompt_batch)?;
    wait_for_status(&mut harness, AgentStatus::Thinking)?;

    // 2. Live `TurnCompleted` (EndTurn) flips worker 32 back to `Resting` in both `StageBus` and `list_agents`.
    let mut done_batch = Batch::new();
    done_batch
        .event(
            &TurnCompleted {
                session: worker_session_g1.clone(),
                stop_reason: TurnStopReason::EndTurn,
                assistant_text: Str::from_static("All clear"),
                slots: BTreeMap::new(),
            },
            Cause::Seed,
        )
        .expect("stage TurnCompleted EndTurn");
    head = append_events(&mut harness, head, &done_batch)?;
    wait_for_status(&mut harness, AgentStatus::Resting)?;

    // 3. Direct live `UserPrompted` -> `Thinking`, then `TurnCompleted(Refusal)` -> `Error`.
    let mut direct_prompt = Batch::new();
    direct_prompt
        .event(
            &UserPrompted {
                session: worker_session_g1.clone(),
                content: Str::from_static("Run second turn"),
                attachments: Vec::new(),
            },
            Cause::Seed,
        )
        .expect("stage UserPrompted");
    head = append_events(&mut harness, head, &direct_prompt)?;
    wait_for_status(&mut harness, AgentStatus::Thinking)?;

    let mut refused_batch = Batch::new();
    refused_batch
        .event(
            &TurnCompleted {
                session: worker_session_g1.clone(),
                stop_reason: TurnStopReason::Refusal,
                assistant_text: Str::from_static("provider refused"),
                slots: BTreeMap::new(),
            },
            Cause::Seed,
        )
        .expect("stage TurnCompleted Refusal");
    head = append_events(&mut harness, head, &refused_batch)?;
    wait_for_status(&mut harness, AgentStatus::Error)?;

    // 4. Opening a fresh generation resets `Error` back to `Resting`, then `UserPrompted` -> `SessionCancelled`
    //    returns cleanly to `Resting`, and `UserPrompted` -> `SessionFaulted` transitions to `Error`.
    let mut gen2_batch = Batch::new();
    gen2_batch
        .event(
            &AgentGenerationOpened {
                agent_id: worker_id,
                session: worker_session_g2.clone(),
                generation: 2,
                branch: HeadRef::DeskAgent(worker_id),
                config: AgentConfig {
                    profile: profile("claude"),
                    model: AgentModelChoice::ProviderDefault,
                    thought_level: AgentThoughtLevel::ProviderDefault,
                },
                reason: Str::from_static("Resumed after refusal"),
            },
            Cause::Seed,
        )
        .expect("stage AgentGenerationOpened");
    head = append_events(&mut harness, head, &gen2_batch)?;
    wait_for_status(&mut harness, AgentStatus::Resting)?;

    let mut gen2_prompt = Batch::new();
    gen2_prompt
        .event(
            &UserPrompted {
                session: worker_session_g2.clone(),
                content: Str::from_static("Turn to cancel"),
                attachments: Vec::new(),
            },
            Cause::Seed,
        )
        .expect("stage gen2 UserPrompted");
    head = append_events(&mut harness, head, &gen2_prompt)?;
    wait_for_status(&mut harness, AgentStatus::Thinking)?;

    let mut cancel_batch = Batch::new();
    cancel_batch
        .event(
            &SessionCancelled { session: worker_session_g2.clone(), reason: Str::from_static("stopped by user") },
            Cause::Seed,
        )
        .expect("stage SessionCancelled");
    head = append_events(&mut harness, head, &cancel_batch)?;
    wait_for_status(&mut harness, AgentStatus::Resting)?;

    let mut fault_prompt = Batch::new();
    fault_prompt
        .event(
            &UserPrompted {
                session: worker_session_g2.clone(),
                content: Str::from_static("Turn to fault"),
                attachments: Vec::new(),
            },
            Cause::Seed,
        )
        .expect("stage fault UserPrompted");
    head = append_events(&mut harness, head, &fault_prompt)?;
    wait_for_status(&mut harness, AgentStatus::Thinking)?;

    let mut fault_batch = Batch::new();
    fault_batch
        .event(
            &SessionFaulted { session: worker_session_g2.clone(), detail: Str::from_static("upstream disconnect") },
            Cause::Seed,
        )
        .expect("stage SessionFaulted");
    head = append_events(&mut harness, head, &fault_batch)?;
    wait_for_status(&mut harness, AgentStatus::Error)?;

    // 5. Pausing mid-turn preserves `Paused` even if a late `TurnCompleted` arrives for that session.
    control_agent(&mut harness, worker_id, AgentControl::Pause)?;
    wait_for_status(&mut harness, AgentStatus::Paused)?;

    let mut late_done = Batch::new();
    late_done
        .event(
            &TurnCompleted {
                session: worker_session_g2,
                stop_reason: TurnStopReason::EndTurn,
                assistant_text: Str::from_static("late completion"),
                slots: BTreeMap::new(),
            },
            Cause::Seed,
        )
        .expect("stage late TurnCompleted");
    let _head = append_events(&mut harness, head, &late_done)?;
    harness.settle();
    wait_for_status(&mut harness, AgentStatus::Paused)?;

    Ok(())
}

#[test]
fn an_agent_paused_before_its_actor_is_live_is_told_when_it_spawns() -> Result<(), Unheard> {
    // Catches a pause sent while no actor stands at the agent's path being dropped for good: the actor that spawns
    // later never hears of it, and goes on taking mail and turns while the colony shows it paused.
    let (mut harness, _dir) = build_wasm_colony_harness("paused_before_spawn")?;
    let bridge = harness.root::<Colony>();
    let agent_id = create_default_agent(&mut harness, "Worker", "claude")?;

    // No agent module is published yet, so the agent has a record and no actor.
    assert!(harness.state(bridge)?.live_actor_target(agent_id).is_none());
    control_agent(&mut harness, agent_id, AgentControl::Pause)?;

    let _head = publish_starter_agents_active(&mut harness, Seq::ZERO)?;
    let mut self_state = Err(Unheard::Program("the agent's actor did not boot".into()));
    waiting::until(BUDGET, || {
        harness.settle();
        self_state = call_agent_worker_directly(
            &mut harness,
            agent_id,
            "read_self_state",
            &aethereal_bloomery_agents::ReadSelfStateIn {},
            Caller::Owner,
        );
        matches!(self_state, Ok(Called::Output(_)))
    });
    let read: aethereal_bloomery_agents::ReadSelfStateOut = output_of(&mut harness, &self_state?);
    assert!(read.paused, "the actor must hold the pause its record shows");

    Ok(())
}

#[test]
fn an_agent_paused_before_its_actor_is_bound_is_told_when_it_is_bound() -> Result<(), Unheard> {
    // Catches the same lost pause for an agent whose actor the bridge does not spawn itself, a nested child: the
    // bridge first hears of that actor when it registers or is bound, and must hand it the standing pause then.
    let (mut harness, _dir) = build_colony_harness("paused_before_bound", ColonyConfig::default())?;
    let bridge = harness.root::<Colony>();
    let agent_id = create_default_agent(&mut harness, "Worker", "claude")?;
    control_agent(&mut harness, agent_id, AgentControl::Pause)?;

    let human_path = colony_human_path(&supervisor_of(&mut harness)?);
    let cfg = ProbeAgentCfg { budget: 1, relay: ProbeRelay::Inactive, human_path };
    let (probe, actor) = spawn_test_probe(&mut harness, 0, cfg)?;
    assert!(harness.state(probe)?.controls.is_empty());
    harness.tell(bridge, &BindAgentActorPath { agent_id, actor })?;
    harness.settle();
    assert_eq!(harness.state(probe)?.controls, vec![AgentControl::Pause]);

    Ok(())
}

/// Whether an agent is paused, as the colony shows it and as its live actor holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PauseSeen {
    colony: bool,
    actor: bool,
}

const PAUSED_ON_BOTH_SIDES: PauseSeen = PauseSeen { colony: true, actor: true };
const RUNNING_ON_BOTH_SIDES: PauseSeen = PauseSeen { colony: false, actor: false };

/// Waits until `agent_id`'s live actor holds the saved `note`, then reads its pause from both sides.
fn pause_seen_once_noted(harness: &mut Harness<Headless>, agent_id: AgentId, note: &Str) -> Result<PauseSeen, Unheard> {
    use aethereal_bloomery_agents::{ReadSelfStateIn, ReadSelfStateOut};

    let bridge = harness.root::<Colony>();
    let mut read = Err(Unheard::Program("the agent's actor did not boot".into()));
    waiting::until(BUDGET, || {
        harness.settle();
        let called =
            call_agent_worker_directly(harness, agent_id, "read_self_state", &ReadSelfStateIn {}, Caller::Owner);
        let Ok(called @ Called::Output(_)) = called else {
            return false;
        };
        let state: ReadSelfStateOut = output_of(harness, &called);
        let is_noted = state.last_note == *note;
        read = Ok(state);
        is_noted
    });

    let read = read?;
    assert_eq!(read.last_note, *note, "the actor must hold its saved state");
    let record = harness.state(bridge)?.roster().get(agent_id).expect("agent record");
    Ok(PauseSeen { colony: record.is_paused(), actor: read.paused })
}

/// Creates a root agent over the published starter agents and saves `note` in its state.
fn spawn_noted_agent(harness: &mut Harness<Headless>, note: &Str) -> Result<AgentId, Unheard> {
    use aethereal_bloomery_agents::{AutoReplyUpdate, SetSelfNoteIn};

    publish_starter_agents_active(harness, Seq::ZERO)?;
    let agent_id = create_default_agent(harness, "Worker", "claude")?;

    pause_seen_once_noted(harness, agent_id, &Str::empty())?;
    let input = SetSelfNoteIn { note: note.clone(), auto_reply: AutoReplyUpdate::Keep };
    let noted = call_agent_worker_directly(harness, agent_id, "set_self_note", &input, Caller::Owner)?;
    assert!(matches!(noted, Called::Output(_)), "set_self_note failed: {noted:?}");
    Ok(agent_id)
}

/// Spawns a child of `spec` under `parent` as the parent's own actor asks, and answers its id.
fn spawn_child(harness: &mut Harness<Headless>, parent: AgentId, spec: SpawnAgentSpec) -> Result<AgentId, Unheard> {
    let bridge = harness.root::<Colony>();
    let actor = harness.state(bridge)?.roster().get(parent).expect("parent record").actor_path.clone();
    harness.tell(bridge, &AgentBusEvent::SpawnRequested { actor, spec })?;
    harness.settle();

    let spawned = harness.state(bridge)?.roster().iter().map(|record| record.agent_id).max();
    assert!(spawned > Some(parent), "no child was spawned under {parent}");
    spawned.ok_or_else(|| Unheard::Program("the colony has no agents".into()))
}

/// Applies `control` to `agent_id` as the operator does, and lets everything it causes finish.
fn control_agent(harness: &mut Harness<Headless>, agent_id: AgentId, control: AgentControl) -> Result<(), Unheard> {
    let bridge = harness.root::<Colony>();
    let reason = Str::from_static("operator");
    harness.tell(bridge, &ColonyAction::ControlAgent { agent_id, control, reason })?;
    harness.settle();
    Ok(())
}

/// Waits until every state the agents have saved is in the journal.
fn wait_until_states_are_journaled(harness: &mut Harness<Headless>) {
    let bridge = harness.root::<Colony>();
    let mut journaled = false;
    waiting::until(BUDGET, || {
        harness.settle();
        journaled = harness.state(bridge).is_ok_and(|bridge| !bridge.has_pending_state_saves());
        journaled
    });
    assert!(journaled, "the saved agent states did not reach the journal");
}

/// Journals a finished build of the starter agents at the head of `branch`.
fn publish_starter_build_on(harness: &mut Harness<Headless>, branch: &HeadRef) -> Result<(), Unheard> {
    use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain, TestHarness};
    use aethereal_bloomery_tree::{Commit, Tree};

    let target = Str::from_static("aethereal-bloomery-agents");
    let mut batch = Batch::new();
    let tree = batch.stage(&Tree { entries: BTreeMap::new() }).expect("stage tree");
    let commit = Commit { tree, parents: Vec::new(), message: Str::from_static("v1"), author: None };
    let commit = batch.stage(&commit).expect("stage commit");
    let wasm = batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage wasm");
    let stage = batch.stage(&Blob(b"stage".to_vec())).expect("stage toolchain stage");
    let toolchain = batch.stage(&SabiToolchain { analyse: stage, emit: stage, link: stage }).expect("stage toolchain");
    let base = BaseLayer {
        triple: Str::from_static("wasm32-unknown-unknown"),
        sysroot_libraries: Vec::new(),
        libraries: Vec::new(),
        test_harness: TestHarness::Absent,
        artifacts: Vec::new(),
    };
    let base = batch.stage(&base).expect("stage base");
    let graph = batch.stage(&BuildGraph { target: target.clone(), crates: Vec::new() }).expect("stage graph");

    // The build is named by the sequence number its request will take, the second event after the head.
    wait_until_states_are_journaled(harness);
    let head = current_journal_head(harness)?;
    let build = Seq::new(head.value() + 2);
    let moved = HeadMoved { symbol: branch.to_symbol().expect("branch symbol"), to: commit.erase() };
    batch.event(&moved, Cause::Seed).expect("stage HeadMoved");
    let requested = BuildRequested { target: target.clone(), tree, toolchain, base, graph };
    batch.event(&requested, Cause::Seed).expect("stage BuildRequested");
    let completed = BuildCompleted { build, target, wasm, diagnostics: Str::empty(), cached_steps: 0, ran_steps: 1 };
    batch.event(&completed, Cause::Seed).expect("stage BuildCompleted");
    append_events(harness, head, &batch)?;
    Ok(())
}

/// Puts `agent_id` on a build of its own branch, so that giving the branch up swaps its actor back in one turn.
fn swap_onto_branch_build(harness: &mut Harness<Headless>, agent_id: AgentId) -> Result<(), Unheard> {
    let bridge = harness.root::<Colony>();
    let branch = HeadRef::DeskAgent(agent_id);
    publish_starter_build_on(harness, &branch)?;
    harness.tell(bridge, &ColonyAction::OpenCodeBranch { agent_id, branch })?;

    let mut is_on_branch = false;
    waiting::until(BUDGET, || {
        harness.settle();
        is_on_branch = harness
            .state(bridge)
            .is_ok_and(|bridge| matches!(bridge.live_actor_target(agent_id), Some(ActiveActorTarget::Locked { .. })));
        is_on_branch
    });
    assert!(is_on_branch, "the agent did not swap onto its branch's build");
    Ok(())
}

#[test]
fn an_agent_resumed_between_two_generations_is_running_in_the_next() -> Result<(), Unheard> {
    // Catches a resume sent while the slot stands empty being lost: the next generation takes up the pause its
    // predecessor saved, and drops all its mail while the colony shows it resting.
    let (mut harness, _dir) = build_wasm_colony_harness("resumed_between_generations")?;
    let note = Str::from_static("kept across the swap");
    let agent_id = spawn_noted_agent(&mut harness, &note)?;
    let bridge = harness.root::<Colony>();

    swap_onto_branch_build(&mut harness, agent_id)?;
    control_agent(&mut harness, agent_id, AgentControl::Pause)?;
    assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, PAUSED_ON_BOTH_SIDES);

    // Both are in the bridge's mailbox before it takes either, so the resume is handled after the turn that ends the
    // old generation and before the one that hears it ended and spawns the next.
    harness.tell(bridge, &ColonyAction::ResetCodeBranch { agent_id })?;
    control_agent(&mut harness, agent_id, AgentControl::Resume)?;
    assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, RUNNING_ON_BOTH_SIDES);
    assert_eq!(harness.state(bridge)?.live_actor_target(agent_id), Some(&ActiveActorTarget::Head));

    Ok(())
}

#[test]
fn an_agent_archived_while_paused_is_running_when_it_is_restored() -> Result<(), Unheard> {
    // Catches a pause that archiving ended coming back with the agent's saved state when it is restored.
    let (mut harness, _dir) = build_wasm_colony_harness("archived_while_paused")?;
    let note = Str::from_static("kept across the archive");
    let agent_id = spawn_noted_agent(&mut harness, &note)?;
    let bridge = harness.root::<Colony>();

    control_agent(&mut harness, agent_id, AgentControl::Pause)?;
    assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, PAUSED_ON_BOTH_SIDES);
    control_agent(&mut harness, agent_id, AgentControl::Archive)?;
    assert!(harness.state(bridge)?.live_actor_target(agent_id).is_none());

    harness.tell(bridge, &ColonyAction::RestoreAgent { agent_id, restore_subtree: false })?;
    assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, RUNNING_ON_BOTH_SIDES);

    Ok(())
}

#[test]
fn a_new_generation_keeps_the_error_its_agent_shows() -> Result<(), Unheard> {
    // Catches the word that an agent is not paused, which each new generation is given, making it report itself ready
    // and so wiping an error the operator has not seen.
    let (mut harness, _dir) = build_wasm_colony_harness("error_across_generations")?;
    let note = Str::from_static("kept across the swap");
    let agent_id = spawn_noted_agent(&mut harness, &note)?;
    let bridge = harness.root::<Colony>();
    swap_onto_branch_build(&mut harness, agent_id)?;
    assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, RUNNING_ON_BOTH_SIDES);

    let record = harness.state(bridge)?.roster().get(agent_id).expect("agent record");
    let failed = AgentBusEvent::StatusReported {
        actor: record.actor_path.clone(),
        status: AgentStatus::Error,
        detail: Str::from_static("turn failed"),
    };
    harness.tell(bridge, &failed)?;
    harness.tell(bridge, &ColonyAction::ResetCodeBranch { agent_id })?;
    assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, RUNNING_ON_BOTH_SIDES);
    assert_eq!(harness.state(bridge)?.live_actor_target(agent_id), Some(&ActiveActorTarget::Head));

    let record = harness.state(bridge)?.roster().get(agent_id).expect("agent record");
    assert_eq!((record.status, record.status_detail.as_str()), (AgentStatus::Error, "turn failed"));

    Ok(())
}

/// What becomes of an agent's pause before the colony restarts.
#[derive(Debug, Clone, Copy)]
enum PauseFate {
    Stands,
    EndedBy(AgentControl),
    /// The Desk archives the agent and takes it back, both through the journal.
    EndedByDeskArchive,
}

#[test]
fn a_restart_keeps_the_pauses_that_stand_and_none_that_ended() -> Result<(), Unheard> {
    // Catches a pause the restarted colony has forgotten while the actor still holds it, and any way of ending a pause
    // that the journal is not told of, which would bring the pause back with the restart.
    use aethereal_bloomery_agents::{AutoReplyUpdate, SetSelfNoteIn};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentRosterChanged, AgentRosterState, AgentScope,
        AgentThoughtLevel, agent_wire_session_id,
    };

    let dir = Scratch::new("pauses_across_restart");
    let note = Str::from_static("kept across the restart");
    let agents = [
        (AgentId::new(32), PauseFate::Stands),
        (AgentId::new(33), PauseFate::EndedBy(AgentControl::Resume)),
        (AgentId::new(34), PauseFate::EndedBy(AgentControl::Wake)),
        (AgentId::new(35), PauseFate::EndedBy(AgentControl::Archive)),
        (AgentId::new(36), PauseFate::EndedByDeskArchive),
    ];
    {
        let mut harness = build_wasm_colony_harness_over(dir.named("journal"))?;
        let head = publish_starter_agents_active(&mut harness, Seq::ZERO)?;

        // Agents the Desk creates are journaled, so the restarted colony has them too.
        let mut batch = Batch::new();
        for (agent_id, _) in agents {
            let created = AgentCreated {
                agent_id,
                session: agent_wire_session_id(agent_id.session(1)).expect("agent session"),
                generation: 1,
                branch: HeadRef::DeskAgent(agent_id),
                role: AgentRole::Main,
                scope: AgentScope::General,
                title: Str::from_static("Worker"),
                config: AgentConfig {
                    profile: profile("claude"),
                    model: AgentModelChoice::ProviderDefault,
                    thought_level: AgentThoughtLevel::ProviderDefault,
                },
                initial_prompt: None,
                initial_media: Vec::new(),
                system_prompt: Str::empty(),
            };
            batch.event(&created, Cause::Seed).expect("stage AgentCreated");
        }
        append_events(&mut harness, head, &batch)?;

        for (agent_id, fate) in agents {
            pause_seen_once_noted(&mut harness, agent_id, &Str::empty())?;
            let input = SetSelfNoteIn { note: note.clone(), auto_reply: AutoReplyUpdate::Keep };
            let noted = call_agent_worker_directly(&mut harness, agent_id, "set_self_note", &input, Caller::Owner)?;
            assert!(matches!(noted, Called::Output(_)), "set_self_note failed: {noted:?}");

            // The pause is in the journal before it ends, so that its end has to be written too.
            control_agent(&mut harness, agent_id, AgentControl::Pause)?;
            assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, PAUSED_ON_BOTH_SIDES);
            wait_until_states_are_journaled(&mut harness);

            match fate {
                PauseFate::Stands => {}
                PauseFate::EndedBy(control) => control_agent(&mut harness, agent_id, control)?,
                PauseFate::EndedByDeskArchive => {
                    for state in [AgentRosterState::Archived, AgentRosterState::Active] {
                        let mut batch = Batch::new();
                        batch.event(&AgentRosterChanged { agent_id, state }, Cause::Seed).expect("stage roster");
                        let head = current_journal_head(&mut harness)?;
                        append_events(&mut harness, head, &batch)?;
                    }
                    assert_eq!(pause_seen_once_noted(&mut harness, agent_id, &note)?, RUNNING_ON_BOTH_SIDES);
                }
            }
            wait_until_states_are_journaled(&mut harness);
        }
    }

    let mut restarted = build_wasm_colony_harness_over(dir.named("journal"))?;
    for (agent_id, fate) in agents {
        let expected = match fate {
            PauseFate::Stands => PAUSED_ON_BOTH_SIDES,
            PauseFate::EndedBy(_) | PauseFate::EndedByDeskArchive => RUNNING_ON_BOTH_SIDES,
        };
        assert_eq!(pause_seen_once_noted(&mut restarted, agent_id, &note)?, expected, "{fate:?}");
    }

    // What the restarted colony took up from the journal it can end like any other pause.
    let (held, _) = agents[0];
    control_agent(&mut restarted, held, AgentControl::Resume)?;
    assert_eq!(pause_seen_once_noted(&mut restarted, held, &note)?, RUNNING_ON_BOTH_SIDES);

    Ok(())
}

#[test]
fn cold_restart_replay_never_leaves_historical_or_crashed_turns_stuck_in_thinking() -> Result<(), Unheard> {
    // Catches journal replay leaving completed or crash-interrupted historical turns stuck in `AgentStatus::Thinking`
    // after a cold restart when no live LLM turn is running.
    use aethereal_bloomery_llm::{SessionFaulted, TurnCompleted, TurnStopReason, UserPrompted};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };

    let dir = Scratch::new("cold_restart_replay_turn_status");
    let journal_root = dir.named("journal");

    let completed_id = AgentId::new(10);
    let crashed_id = AgentId::new(11);
    let faulted_id = AgentId::new(12);
    let completed_session = agent_wire_session_id(completed_id.session(1)).expect("completed session");
    let crashed_session = agent_wire_session_id(crashed_id.session(1)).expect("crashed session");
    let faulted_session = agent_wire_session_id(faulted_id.session(1)).expect("faulted session");

    // Seed historical journal entries before `Colony` ever boots.
    {
        let mut seed_harness =
            Harness::of(Headless::program().root::<Files>().root_by::<NativeJournal>(JournalSettings {
                root: journal_root.clone(),
                ..JournalSettings::default()
            }))?;
        seed_harness.settle();

        let mut batch = Batch::new();
        for (agent_id, session, title, initial_prompt) in [
            (completed_id, completed_session.clone(), "Completed", Some(Str::from_static("Initial done"))),
            (crashed_id, crashed_session.clone(), "Crashed Mid-Turn", Some(Str::from_static("Initial crashed"))),
            (faulted_id, faulted_session.clone(), "Faulted", None),
        ] {
            batch
                .event(
                    &AgentCreated {
                        agent_id,
                        session,
                        generation: 1,
                        branch: HeadRef::DeskAgent(agent_id),
                        role: AgentRole::Agent,
                        scope: AgentScope::General,
                        title: Str::from_static(title),
                        config: AgentConfig {
                            profile: profile("claude"),
                            model: AgentModelChoice::ProviderDefault,
                            thought_level: AgentThoughtLevel::ProviderDefault,
                        },
                        initial_prompt,
                        initial_media: Vec::new(),
                        system_prompt: Str::empty(),
                    },
                    Cause::Seed,
                )
                .expect("stage AgentCreated");
        }
        batch
            .event(
                &UserPrompted {
                    session: completed_session.clone(),
                    content: Str::from_static("Historical turn"),
                    attachments: Vec::new(),
                },
                Cause::Seed,
            )
            .expect("stage completed UserPrompted");
        batch
            .event(
                &TurnCompleted {
                    session: completed_session,
                    stop_reason: TurnStopReason::EndTurn,
                    assistant_text: Str::from_static("Done"),
                    slots: BTreeMap::new(),
                },
                Cause::Seed,
            )
            .expect("stage completed TurnCompleted");
        batch
            .event(
                &UserPrompted {
                    session: crashed_session,
                    content: Str::from_static("Interrupted by crash"),
                    attachments: Vec::new(),
                },
                Cause::Seed,
            )
            .expect("stage crashed UserPrompted");
        batch
            .event(
                &UserPrompted {
                    session: faulted_session.clone(),
                    content: Str::from_static("Faulted historical turn"),
                    attachments: Vec::new(),
                },
                Cause::Seed,
            )
            .expect("stage faulted UserPrompted");
        batch
            .event(
                &SessionFaulted { session: faulted_session, detail: Str::from_static("session crashed") },
                Cause::Seed,
            )
            .expect("stage SessionFaulted");
        let _head = append_events_raw(&mut seed_harness, Seq::ZERO, &batch)?;
    }

    // Boot a fresh `Colony` + `StageBus` against the persisted journal and verify replay settles accurately.
    let mut restarted = Harness::of(
        Headless::program()
            .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
            .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(JournalSettings { root: journal_root, ..JournalSettings::default() })
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(AcpSessionsSettings::default())
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    mount_colony_roots(&mut restarted, ColonyConfig::default())?;
    restarted.settle();

    let colony_actor = restarted.root::<Colony>();
    let bridge = restarted.root::<Colony>();
    let mut synced = false;
    waiting::until(BUDGET, || {
        restarted.settle();
        let Ok(snap_ask) = restarted.ask(colony_actor, &ReadColonySnapshot) else {
            return false;
        };
        restarted.settle();
        if let Ok(Answered::Yes(snap)) = restarted.answer(snap_ask) {
            if snap.agents.len() == 3 {
                synced = true;
                return true;
            }
        }
        false
    });
    assert!(synced, "restarted Colony must replay all 3 Desk agents to Colony");

    let roster = restarted.state(bridge)?.roster();
    let status_in_bridge = |id: AgentId| roster.get(id).expect("agent").status;
    assert_eq!(status_in_bridge(completed_id), AgentStatus::Resting);
    assert_eq!(
        status_in_bridge(crashed_id),
        AgentStatus::Resting,
        "uncompleted historical turn must not leave crashed agent stuck in Thinking after cold restart"
    );
    assert_eq!(status_in_bridge(faulted_id), AgentStatus::Error);

    let snap_ask = restarted.ask(colony_actor, &ReadColonySnapshot)?;
    restarted.settle();
    let Answered::Yes(colony_snap) = restarted.answer(snap_ask)? else {
        panic!("ReadColonySnapshot after restart");
    };
    let status_in_stage = |id: AgentId| colony_snap.agents.iter().find(|a| a.agent_id == id).expect("row").status;
    assert_eq!(status_in_stage(completed_id), AgentStatus::Resting);
    assert_eq!(status_in_stage(crashed_id), AgentStatus::Resting);
    assert_eq!(status_in_stage(faulted_id), AgentStatus::Error);

    Ok(())
}

#[test]
fn actor_cortex_prompt_and_stop_turn_update_thinking_status() -> Result<(), Unheard> {
    // Catches autonomous `agent::prompt_with` (`AgentBusEvent::PromptRequested` -> `CortexRequest::Prompt`) leaving
    // `AgentRoster` / `StageBus` in `Resting`, and `ControlAgent::StopTurn` failing to clear `Thinking` back to
    // `Resting`.
    let (mut harness, _dir) = build_wasm_colony_harness("actor_cortex_prompt_thinking_status")?;
    let bridge = harness.root::<Colony>();
    let colony = harness.root::<Colony>();

    let mut seed = Batch::new();
    let wasm_ref = seed.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage wasm");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from("starter").expect("key"), wasm_ref);
    let set_ref = seed.stage(&AgentSet { bundles }).expect("stage set");
    seed.event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");
    let _head = append_events(&mut harness, Seq::ZERO, &seed)?;
    wait_until_human_live(&mut harness, bridge);

    let agent_id = create_default_agent(&mut harness, "Mail Wakeup", "claude")?;
    let supervisor = supervisor_of(&mut harness)?;
    let expected_logical =
        colony_agent_path(&supervisor, aethereal_bloomery_agents::DefaultAgent::NAME, u64::from(agent_id.raw()));
    let mut ready = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if matches!(
            call_actor_worker_directly(
                &mut harness,
                expected_logical.clone(),
                "read_self_state",
                &aethereal_bloomery_agents::ReadSelfStateIn {},
                Caller::Owner,
            ),
            Ok(Called::Output(_))
        ) {
            ready = true;
            return true;
        }
        false
    });
    assert!(ready, "live WASM DefaultAgent did not boot");

    // Non-ping mail wakes `DefaultAgent::on_mail` -> `agent::prompt_with` -> `PromptRequested` -> `Thinking`.
    let body = Str::from_static("Please investigate");
    harness.tell(bridge, &ColonyAction::SendHumanMail { target: agent_id, body })?;
    let mut thinking = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(snap_ask) = harness.ask(colony, &ReadColonySnapshot) else {
            return false;
        };
        harness.settle();
        if let Ok(Answered::Yes(snap)) = harness.answer(snap_ask) {
            if snap.agents.iter().any(|a| a.agent_id == agent_id && a.status == AgentStatus::Thinking) {
                thinking = true;
                return true;
            }
        }
        false
    });
    assert!(thinking, "autonomous agent::prompt_with must flip status to Thinking in Colony");

    // `ControlAgent::StopTurn` clears `Thinking` back to `Resting`.
    control_agent(&mut harness, agent_id, AgentControl::StopTurn)?;

    let snap_ask = harness.ask(colony, &ReadColonySnapshot)?;
    harness.settle();
    let Answered::Yes(after_stop) = harness.answer(snap_ask)? else {
        panic!("ReadColonySnapshot after StopTurn");
    };
    let row = after_stop.agents.iter().find(|a| a.agent_id == agent_id).expect("agent row");
    assert_eq!(row.status, AgentStatus::Resting);

    Ok(())
}

#[test]
fn colony_runtime_retries_view_watches_until_reactors_deploy() -> Result<(), Unheard> {
    // Catches `Colony::begin` permanently giving up when `Reactors` has not yet deployed `ACTIVE_REACTORS`
    // (real startup race where `Colony` begins before `Boot` deploys views): `BridgeTimer::RetryWatches`
    // must re-subscribe all 4 `Watched` handles once `ACTIVE_REACTORS` lands and project durable agents to `Colony`.
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };

    let dir = Scratch::new("colony_retry_watches_before_deploy");
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;

    // Mount Colony + Colony BEFORE deploying ACTIVE_REACTORS so initial WatchView asks answer NotDeployed!
    harness.add_root::<aethereal_bloomery_stage::StageBus>(&(), aethereal_bloomery_stage::StageBusConfig)?;
    harness.add_root::<aethereal_bloomery_stage::ReviewQueue>(&(), aethereal_bloomery_stage::ReviewQueueConfig)?;
    harness.add_root::<AgentBus>(&(), AgentBusConfig)?;
    harness.add_root::<Colony>(&(), ColonyConfig::default())?;
    harness.settle();

    // Now deploy colony views and append an AgentCreated event.
    ensure_colony_views_deployed(&mut harness)?;
    let worker_id = AgentId::new(41);
    let mut batch = Batch::new();
    batch
        .event(
            &AgentCreated {
                agent_id: worker_id,
                session: agent_wire_session_id(worker_id.session(1)).expect("session"),
                generation: 1,
                branch: HeadRef::DeskAgent(worker_id),
                role: AgentRole::Main,
                scope: AgentScope::General,
                title: Str::from_static("Late Deployed Worker"),
                config: AgentConfig {
                    profile: profile("claude"),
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
    let head = current_journal_head(&mut harness)?;
    let _ = append_events(&mut harness, head, &batch)?;

    let colony = harness.root::<Colony>();
    let mut synced = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(ask) = harness.ask(colony, &ReadColonySnapshot) else {
            return false;
        };
        harness.settle();
        let Ok(Answered::Yes(snap)) = harness.answer(ask) else {
            return false;
        };
        if snap.agents.iter().any(|agent| agent.agent_id == worker_id) {
            synced = true;
            return true;
        }
        false
    });
    assert!(synced, "Colony must retry NotDeployed view watches and sync durable agents to Colony");
    Ok(())
}

#[test]
#[cfg(unix)]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end verification of Prompt/Interrupt/Compact/Hibernate and multi-tool context_tokens"
)]
fn agent_cortex_verbs_and_multi_tool_compaction_end_to_end() -> Result<(), Unheard> {
    // Catches:
    // 1. Multi-tool turns over-counting context_tokens from cumulative Claude `result.usage` cache reads.
    // 2. Premature `compaction_count` incrementing on request rather than completed compaction.
    // 3. `AgentBusEvent::{PromptRequested, InterruptRequested, CompactRequested, HibernateRequested}` not being
    //    dispatched to the agent's live ACP session.
    use aethereal_acp::{AgentProfile, AgentProtocol};
    use aethereal_bloomery_acp::{AcpStreamEvent, AcpStreamEvents, AcpTurnTelemetry, StreamEvent, SubscribeStream};
    use aethereal_bloomery_agents::{ReadSelfStateIn, ReadSelfStateOut};
    use aethereal_bloomery_journal::{EntriesRead, ReadEntries};
    use aethereal_bloomery_llm::{SessionCompacted, SessionFaulted, TurnCompleted, UserPrompted};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };
    use aethereal_data::from_bytes;

    #[derive(Bound)]
    #[kind(name = "bloomery.colony_test.stream_recorder")]
    struct StreamRecorder {
        events: Vec<StreamEvent>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.colony_test.stream_recorder_cfg")]
    struct StreamRecorderCfg;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.colony_test.watch_session")]
    struct WatchSession(SessionId);

    #[actor(parent = Anywhere, depends(AcpSessions))]
    impl StreamRecorder {
        fn begin(_: StreamRecorderCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self { events: Vec::new() })
        }

        #[tell]
        fn watch(&mut self, watch: WatchSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let listener = turn.me().protocol::<AcpStreamEvents>();
            turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: watch.0, listener })?;
            Ok(())
        }

        #[tell]
        fn on_stream(&mut self, event: AcpStreamEvent) -> Result<(), Fault> {
            self.events.push(event.event);
            Ok(())
        }
    }

    const FAKE_CLAUDE_SCRIPT: &str = r#"
import json, sys

session_id = "claude-e2e-1"
blocked = False

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    t = msg.get("type")
    if t == "control_request":
        req_id = msg.get("request_id", "")
        sub = msg.get("request", {}).get("subtype", "")
        if sub == "initialize":
            emit({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": req_id,
                    "response": {
                        "models": [{"value": "claude-sonnet-4-6"}],
                        "current_permission_mode": "default",
                        "account": {"loggedIn": True},
                    },
                },
            })
            emit({"type": "system", "subtype": "init", "session_id": session_id, "model": "claude-sonnet-4-6", "permissionMode": "default"})
        elif sub == "interrupt":
            emit({"type": "control_response", "response": {"subtype": "success", "request_id": req_id}})
            if blocked:
                blocked = False
                emit({"type": "result", "subtype": "interrupted", "is_error": False, "stop_reason": "cancelled", "session_id": session_id})
        else:
            emit({"type": "control_response", "response": {"subtype": "success", "request_id": req_id}})
    elif t == "user":
        blocks = msg.get("message", {}).get("content", [])
        text = " ".join(b.get("text", "") for b in blocks if b.get("type") == "text")
        if "multi-tool-turn" in text:
            rounds = [
                (100, 25000, 5000, 300),
                (60, 30300, 400, 250),
                (50, 30900, 450, 220),
                (45, 31500, 400, 230),
                (40, 32000, 400, 500),
            ]
            for idx, (inp, cr, cw, out) in enumerate(rounds):
                emit({
                    "type": "assistant",
                    "session_id": session_id,
                    "message": {
                        "role": "assistant",
                        "content": [{"type": "text", "text": f"round-{idx} "}],
                        "usage": {
                            "input_tokens": inp,
                            "cache_read_input_tokens": cr,
                            "cache_creation_input_tokens": cw,
                            "output_tokens": out,
                        },
                    },
                })
            emit({
                "type": "result",
                "subtype": "success",
                "is_error": False,
                "stop_reason": "end_turn",
                "session_id": session_id,
                "usage": {
                    "input_tokens": 295,
                    "output_tokens": 1500,
                    "cache_read_input_tokens": 149700,
                    "cache_creation_input_tokens": 6650,
                },
            })
        elif "heavy-turn" in text:
            emit({
                "type": "assistant",
                "session_id": session_id,
                "message": {
                    "role": "assistant",
                    "content": [{"type": "text", "text": "heavy done"}],
                    "usage": {
                        "input_tokens": 1000,
                        "cache_read_input_tokens": 115000,
                        "cache_creation_input_tokens": 3000,
                        "output_tokens": 1000,
                    },
                },
            })
            emit({
                "type": "result",
                "subtype": "success",
                "is_error": False,
                "stop_reason": "end_turn",
                "session_id": session_id,
                "usage": {
                    "input_tokens": 1000,
                    "output_tokens": 1000,
                    "cache_read_input_tokens": 115000,
                    "cache_creation_input_tokens": 3000,
                },
            })
        elif "block-until-interrupt" in text:
            blocked = True
            emit({"type": "stream_event", "session_id": session_id, "event": {"type": "message_start"}})
            emit({
                "type": "stream_event",
                "session_id": session_id,
                "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "working..."}},
            })
        elif text.strip() == "/compact":
            emit({
                "type": "assistant",
                "session_id": session_id,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Compacted summary: preserved task state"}]},
            })
            emit({"type": "result", "subtype": "success", "is_error": False, "stop_reason": "end_turn", "session_id": session_id})
        else:
            emit({
                "type": "assistant",
                "session_id": session_id,
                "message": {"role": "assistant", "content": [{"type": "text", "text": "ok"}]},
            })
            emit({"type": "result", "subtype": "success", "is_error": False, "stop_reason": "end_turn", "session_id": session_id})
"#;

    let dir = Scratch::new("colony_cortex_verbs_e2e");
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let claude_profile =
        aethereal_acp::protocol::AgentProfileName::parse(Str::from_static("claude")).expect("claude profile");
    let fake_profile = AgentProfile {
        program: Str::from_static("python3"),
        args: vec![Str::from_static("-u"), Str::from_static("-c"), Str::from_static(FAKE_CLAUDE_SCRIPT)],
        working_dir: None,
        env_set: Vec::new(),
        env_remove: Vec::new(),
        client_capabilities: aethereal_acp::protocol::ClientCapabilities::default(),
        protocol: AgentProtocol::ClaudeStreamJson,
    };
    let acp_settings = AcpSettings::default().with_profile(claude_profile, fake_profile);
    let acp_sessions = AcpSessionsSettings { prewarm: false, ..AcpSessionsSettings::default() };

    let mut harness = Harness::of(
        Headless::program()
            .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
            .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(acp_settings)
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    let custom_policy =
        CompactionPolicy { compact_after_tokens: 100_000, idle_hibernate_seconds: 1, compact_before_hibernate: false };
    mount_colony_roots(
        &mut harness,
        ColonyConfig { compaction: CompactionTable::with_default(custom_policy), ..ColonyConfig::default() },
    )?;
    harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
    harness.add_root::<StreamRecorder>(&(), StreamRecorderCfg)?;
    let recorder = harness.root::<StreamRecorder>();
    harness.settle();

    let bridge = harness.root::<Colony>();
    let agent_id = AgentId::new(71);
    let session = agent_wire_session_id(agent_id.session(1)).expect("agent session");

    let mut batch = Batch::new();
    let starter_ref = batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage starter");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), starter_ref);
    let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");
    batch
        .event(
            &AgentCreated {
                agent_id,
                session: session.clone(),
                generation: 1,
                branch: HeadRef::DeskAgent(agent_id),
                role: AgentRole::Main,
                scope: AgentScope::General,
                title: Str::from_static("Cortex E2E"),
                config: AgentConfig {
                    profile: profile("claude"),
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
    batch
        .event(
            &SessionOpened {
                session: session.clone(),
                driver: SessionDriver::Acp(AcpDriver {
                    agent: profile("claude"),
                    model: None,
                    mode: None,
                    external_session_id: None,
                }),
                system: Str::empty(),
                slots: BTreeMap::new(),
                tools: Vec::new(),
                max_tool_result_bytes: 0,
            },
            Cause::Seed,
        )
        .expect("stage SessionOpened");
    let _ = append_events(&mut harness, Seq::ZERO, &batch)?;
    harness.tell(recorder, &WatchSession(session.clone()))?;

    let mut ready = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if matches!(
            call_agent_worker_directly(&mut harness, agent_id, "read_self_state", &ReadSelfStateIn {}, Caller::Owner),
            Ok(Called::Output(_))
        ) {
            ready = true;
            return true;
        }
        false
    });
    assert!(ready, "live WASM DefaultAgent did not boot");

    let read_entries = |h: &mut Harness<Headless>| -> Vec<aethereal_bloomery_journal::Entry> {
        let j = h.root::<Journal>();
        let ask = h.ask(j, &ReadEntries { since: Seq::ZERO, limit: 256 }).expect("ask entries");
        h.settle();
        match h.answer(ask).expect("answer entries") {
            Answered::Yes(EntriesRead::Read { entries, .. }) => from_bytes::<Vec<aethereal_bloomery_journal::Entry>>(
                h.read(&entries).expect("read entries"),
                &mut Budget::new(1 << 22),
            )
            .expect("decode entries"),
            _ => panic!("unexpected ReadEntries answer"),
        }
    };

    // 1. Prompt via AgentMail -> DefaultAgent::on_mail -> prompt_with -> AcpSessions -> fake Claude (5-tool turn).
    harness
        .tell(bridge, &ColonyAction::SendHumanMail { target: agent_id, body: Str::from_static("multi-tool-turn") })?;

    let mut turn1_state: Option<ReadSelfStateOut> = None;
    waiting::until(BUDGET, || {
        harness.settle();
        let call =
            call_agent_worker_directly(&mut harness, agent_id, "read_self_state", &ReadSelfStateIn {}, Caller::Owner);
        let Ok(res) = call else {
            return false;
        };
        if !matches!(res, Called::Output(_)) {
            return false;
        }
        let state: ReadSelfStateOut = output_of(&mut harness, &res);
        if state.turn_count >= 1 {
            turn1_state = Some(state);
            return true;
        }
        false
    });
    let turn1_state = turn1_state.expect("multi-tool prompt must deliver to live ACP session and finish turn 1");
    assert_eq!(
        turn1_state.compaction_count, 0,
        "multi-tool turn at 32.9k single-call context (149.7k cumulative cache reads) must NOT trigger compaction"
    );

    let entries_after_t1 = read_entries(&mut harness);
    assert!(
        entries_after_t1.iter().any(|e| {
            e.kind_key == UserPrompted::KEY
                && from_bytes::<UserPrompted>(&e.payload, &mut Budget::new(1 << 20))
                    .is_ok_and(|p| p.session == session && p.content.as_str() == "multi-tool-turn")
        }),
        "PromptRequested must append UserPrompted for the live ACP session"
    );
    let t1_telemetry = entries_after_t1
        .iter()
        .filter(|e| e.kind_key == AcpTurnTelemetry::KEY)
        .filter_map(|e| from_bytes::<AcpTurnTelemetry>(&e.payload, &mut Budget::new(1 << 20)).ok())
        .next()
        .expect("turn 1 AcpTurnTelemetry must be recorded");
    assert_eq!(t1_telemetry.context_tokens, 32_940);
    assert!(
        !entries_after_t1.iter().any(|e| e.kind_key == SessionCompacted::KEY),
        "no SessionCompacted may be emitted after 32.9k multi-tool turn"
    );

    // 2. Heavy turn crossing 100k threshold -> CompactRequested -> AcpSessions::CompactSession -> SessionCompacted ->
    //    ColonySessionCompacted -> AgentCompacted -> DefaultAgent.compaction_count == 1!
    harness.tell(bridge, &ColonyAction::SendHumanMail { target: agent_id, body: Str::from_static("heavy-turn") })?;
    let mut turn2_compacted = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let call =
            call_agent_worker_directly(&mut harness, agent_id, "read_self_state", &ReadSelfStateIn {}, Caller::Owner);
        let Ok(res) = call else {
            return false;
        };
        if !matches!(res, Called::Output(_)) {
            return false;
        }
        let state: ReadSelfStateOut = output_of(&mut harness, &res);
        if state.turn_count >= 2 && state.compaction_count == 1 {
            turn2_compacted = true;
            return true;
        }
        false
    });
    assert!(turn2_compacted, "heavy turn must trigger real SessionCompacted and increment compaction_count to 1");
    let entries_after_t2 = read_entries(&mut harness);
    assert!(
        entries_after_t2.iter().any(|e| {
            e.kind_key == SessionCompacted::KEY
                && from_bytes::<SessionCompacted>(&e.payload, &mut Budget::new(1 << 20)).is_ok_and(|c| {
                    c.session == session
                        && c.summary_messages.iter().any(|m| {
                            m.content.iter().any(|b| {
                                matches!(
                                    b,
                                    aethereal_bloomery_llm::ContentBlock::Text(t)
                                        if t.as_str().contains("Compacted summary: preserved task state")
                                )
                            })
                        })
                })
        }),
        "CompactRequested must run real /compact and commit SessionCompacted with non-empty summary to Journal"
    );

    // 3. Blocking turn -> AgentControl::StopTurn -> InterruptRequested -> AcpSessions::CancelTurn -> clean
    //    TurnCompleted with ZERO SessionFaulted!
    harness.tell(
        bridge,
        &ColonyAction::SendHumanMail { target: agent_id, body: Str::from_static("block-until-interrupt") },
    )?;
    let mut streaming = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(rec) = harness.state(recorder) else {
            return false;
        };
        if rec.events.iter().any(|ev| {
            matches!(
                ev,
                StreamEvent::Update(aethereal_acp::protocol::SessionUpdate::AgentMessageChunk { text, .. })
                    if text.as_str() == "working..."
            )
        }) {
            streaming = true;
            return true;
        }
        false
    });
    assert!(streaming, "blocking turn did not start streaming from fake Claude");

    control_agent(&mut harness, agent_id, AgentControl::StopTurn)?;
    let mut interrupted_cleanly = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let entries = read_entries(&mut harness);
        let completed_count = entries
            .iter()
            .filter(|e| e.kind_key == TurnCompleted::KEY)
            .filter_map(|e| from_bytes::<TurnCompleted>(&e.payload, &mut Budget::new(1 << 20)).ok())
            .filter(|c| c.session == session)
            .count();
        if completed_count >= 3 {
            interrupted_cleanly = true;
            return true;
        }
        false
    });
    assert!(interrupted_cleanly, "InterruptRequested must cancel active turn cleanly and record TurnCompleted");
    let entries_after_t3 = read_entries(&mut harness);
    assert!(
        !entries_after_t3.iter().any(|e| e.kind_key == SessionFaulted::KEY),
        "client-requested turn interrupt must NOT fault the durable session"
    );

    // 4. Idle timer fires -> HibernateRequested -> AcpSessions::HibernateSession -> StreamEvent::SessionHibernated.
    let mut hibernated = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(rec) = harness.state(recorder) else {
            return false;
        };
        if rec.events.iter().any(|ev| matches!(ev, StreamEvent::SessionHibernated)) {
            hibernated = true;
            return true;
        }
        false
    });
    assert!(hibernated, "HibernateRequested must hibernate the live ACP session and emit SessionHibernated");
    Ok(())
}

#[test]
fn spawned_child_appears_in_colony_ui_snapshot_inherits_parent_branch_and_cleans_up_on_terminate() -> Result<(), Unheard>
{
    // Catches dynamically spawned WASM children (`spawn_child`) being omitted from `self.roster` / `ColonySnapshot`,
    // missing ancestor `CodeSource::Branch` inheritance, or lingering after `terminate_child`.
    use aethereal_bloomery_agent::{ColonyCodeOverride, ColonyParent};
    use aethereal_bloomery_agents::{
        BuildMedic, ChildSpawnConfig, ReadSelfStateIn, SetCodeSourceIn, SpawnChildIn, TerminateChildIn,
    };
    use aethereal_bloomery_journal::ProjectId;
    use aethereal_bloomery_stage::StageId;
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };

    let dir = Scratch::new("colony_spawned_child_ui_and_branch");
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: false, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
            .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    mount_colony_roots(&mut harness, ColonyConfig::default())?;
    harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
    harness.settle();

    let bridge = harness.root::<Colony>();
    let parent_id = AgentId::new(54);
    let project_id = ProjectId::new(7);
    let session = agent_wire_session_id(parent_id.session(1)).expect("parent session");

    let mut batch = Batch::new();
    let starter_ref = batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage starter");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), starter_ref);
    let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");
    batch
        .event(
            &AgentCreated {
                agent_id: parent_id,
                session,
                generation: 1,
                branch: HeadRef::DeskAgent(parent_id),
                role: AgentRole::Main,
                scope: AgentScope::Project(project_id),
                title: Str::from_static("Parent On Branch"),
                config: AgentConfig {
                    profile: profile("claude"),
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
    let _ = append_events(&mut harness, Seq::ZERO, &batch)?;

    let mut parent_live = false;
    waiting::until(BUDGET, || {
        harness.settle();
        if matches!(
            call_agent_worker_directly(&mut harness, parent_id, "read_self_state", &ReadSelfStateIn {}, Caller::Owner),
            Ok(Called::Output(_))
        ) {
            parent_live = true;
            return true;
        }
        false
    });
    assert!(parent_live, "parent DefaultAgent did not boot");

    // Put parent on its own `CodeSource::Branch(HeadRef::DeskAgent(54))`.
    let set_src = call_agent_worker_directly(
        &mut harness,
        parent_id,
        "set_code_source",
        &SetCodeSourceIn { source: CodeSource::Branch(HeadRef::DeskAgent(parent_id)) },
        Caller::Owner,
    )?;
    assert!(matches!(set_src, Called::Output(_)), "set_code_source failed: {set_src:?}");
    harness.settle();

    // Spawn a dynamic WASM child via the parent's live `spawn_child` tool.
    let spawn_res = call_agent_worker_directly(
        &mut harness,
        parent_id,
        "spawn_child",
        &SpawnChildIn { archetype: BuildMedic::NAME, key: 7, config: ChildSpawnConfig::Default },
        Caller::Owner,
    )?;
    assert!(matches!(spawn_res, Called::Output(_)), "spawn_child failed: {spawn_res:?}");

    // Verify the child appears in the Desk UI `ColonySnapshot` with parent, project, and ancestor code branch!
    let mut found_child = None;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(ask) = harness.ask(bridge, &ReadColonySnapshot) else {
            return false;
        };
        harness.settle();
        if let Ok(Answered::Yes(snap)) = harness.answer(ask) {
            if let Some(child) = snap.agents.iter().find(|a| a.parent == ColonyParent::Agent(parent_id)) {
                found_child = Some(child.clone());
                return true;
            }
        }
        false
    });
    let child = found_child.expect("spawned child must appear in ColonySnapshot with ColonyParent::Agent(parent_id)");
    assert_eq!(child.parent, ColonyParent::Agent(parent_id));
    assert_eq!(child.project, StageId::Project(project_id));
    assert_eq!(child.lifetime, AgentLifetime::Ephemeral);
    assert_eq!(child.code_override, ColonyCodeOverride::FollowingAncestor(parent_id));
    assert_eq!(
        effective_code_source(harness.state(bridge)?.roster(), child.agent_id),
        Ok(ResolvedCodeSource::Branch { owner: parent_id, branch: HeadRef::DeskAgent(parent_id) })
    );

    // Terminate child via parent's `terminate_child` tool and verify it disappears cleanly from UI snapshot & roster!
    let term_res = call_agent_worker_directly(
        &mut harness,
        parent_id,
        "terminate_child",
        &TerminateChildIn { archetype: BuildMedic::NAME, key: 7 },
        Caller::Owner,
    )?;
    assert!(matches!(term_res, Called::Output(_)), "terminate_child failed: {term_res:?}");

    let mut removed = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(ask) = harness.ask(bridge, &ReadColonySnapshot) else {
            return false;
        };
        harness.settle();
        if let Ok(Answered::Yes(snap)) = harness.answer(ask) {
            if !snap.agents.iter().any(|a| a.agent_id == child.agent_id) {
                removed = true;
                return true;
            }
        }
        false
    });
    assert!(removed, "terminated dynamic child must disappear cleanly from ColonySnapshot");
    assert!(harness.state(bridge)?.roster().get(child.agent_id).is_none());
    Ok(())
}

#[test]
fn legacy_agent_bridge_saved_state_restores_onto_colony_agent() -> Result<(), Unheard> {
    // Catches `AgentStateSaved` checkpoints keyed under the legacy `bloomery.agent_bridge/...` supervisor root being
    // orphaned after the `AgentBridge` -> `Colony` host rename.
    use aethereal_bloomery_agent::AgentStateSaved;
    use aethereal_bloomery_agents::{DefaultAgentState, PolicySource, ReadSelfStateIn, ReadSelfStateOut};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };
    use aethereal_data::to_envelope_bytes;

    let dir = Scratch::new("colony_legacy_agent_bridge_state_restore");
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: false, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
            .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<aethereal_tools::Tools>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by_default::<ReplayedColonyReactors>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    mount_colony_roots(&mut harness, ColonyConfig::default())?;
    harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
    harness.settle();

    let agent_id = AgentId::new(1);
    let session = agent_wire_session_id(agent_id.session(1)).expect("session");
    let legacy_state = DefaultAgentState {
        turn_count: 7,
        reflex_count: 3,
        timer_count: 1,
        event_count: 2,
        mail_count: 4,
        last_note: Str::from_static("migrated from agent_bridge"),
        auto_reply_enabled: true,
        code_source: CodeSource::Inherit,
        policy: CompactionPolicy::default(),
        policy_source: PolicySource::HostDefault,
        compaction_count: 2,
        hibernation_count: 1,
    };
    let state_envelope = to_envelope_bytes(&legacy_state).expect("encode DefaultAgentState envelope");

    let mut batch = Batch::new();
    let starter_ref = batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage starter");
    let mut bundles = BTreeMap::new();
    bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), starter_ref);
    let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
    batch
        .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
        .expect("stage ACTIVE_AGENTS");
    batch
        .event(
            &AgentCreated {
                agent_id,
                session,
                generation: 1,
                branch: HeadRef::DeskAgent(agent_id),
                role: AgentRole::Main,
                scope: AgentScope::General,
                title: Str::from_static("Legacy Restored"),
                config: AgentConfig {
                    profile: profile("claude"),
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
    batch
        .event(
            &AgentStateSaved {
                actor: ActorPath::new("bloomery.agent_bridge/bloomery.agents.default_agent:1"),
                state_envelope,
            },
            Cause::Seed,
        )
        .expect("stage legacy AgentStateSaved");
    let _ = append_events(&mut harness, Seq::ZERO, &batch)?;

    let mut restored: Option<ReadSelfStateOut> = None;
    waiting::until(BUDGET, || {
        harness.settle();
        let call =
            call_agent_worker_directly(&mut harness, agent_id, "read_self_state", &ReadSelfStateIn {}, Caller::Owner);
        let Ok(res) = call else {
            return false;
        };
        if !matches!(res, Called::Output(_)) {
            return false;
        }
        let state: ReadSelfStateOut = output_of(&mut harness, &res);
        if state.last_note.as_str() == "migrated from agent_bridge" {
            restored = Some(state);
            return true;
        }
        false
    });
    let restored = restored.expect("Colony must restore legacy bloomery.agent_bridge saved state onto bloomery.colony");
    assert_eq!(restored.turn_count, 7);
    assert_eq!(restored.mail_count, 4);
    assert_eq!(restored.compaction_count, 2);
    assert!(restored.auto_reply_enabled);
    Ok(())
}

#[test]
fn agent_state_save_retries_and_commits_after_head_moved_conflict() -> Result<(), Unheard> {
    // Catches `Colony::flush_agent_saves` dropping `dirty_state_saves` when `Journal::Append` returns
    // `Appended::HeadMoved`: the failed actors must be re-queued, retried against `actual`, and committed cleanly.
    use aethereal_bloomery_agent::AgentStateSaved;
    use aethereal_bloomery_agents::{
        AutoReplyUpdate, DefaultAgentState, ReadSelfStateIn, ReadSelfStateOut, SetSelfNoteIn,
    };
    use aethereal_bloomery_journal::{EntriesRead, ReadEntries};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, agent_wire_session_id,
    };
    use aethereal_data::{from_bytes, from_envelope_bytes};

    let dir = Scratch::new("colony_state_save_head_moved_retry");
    let journal_root = dir.named("journal");
    let agent_id = AgentId::new(19);
    let session = agent_wire_session_id(agent_id.session(1)).expect("session");

    let build_harness = |root: String| -> Result<Harness<Headless>, Unheard> {
        let journal = JournalSettings { root, ..JournalSettings::default() };
        let acp_sessions = AcpSessionsSettings { prewarm: false, ..AcpSessionsSettings::default() };
        let mut harness = Harness::of(
            Headless::program()
                .with_guests(std::sync::Arc::new(aethereal_chassis_headless::guest::Runtime::default()))
                .with_engine(EngineSettings { read_limit: 16 << 20, ..EngineSettings::default() })
                .root::<Files>()
                .root::<Library>()
                .root::<aethereal_tools::Tools>()
                .root::<Tcp>()
                .root_by::<NativeJournal>(journal)
                .root_by_default::<NativeDriver>()
                .root_by_default::<ReplayedColonyReactors>()
                .root::<Processes>()
                .root_with::<Acp>(AcpSettings::default())
                .root::<Mcp>()
                .root_by::<NativeAcpSessions>(acp_sessions)
                .root_with::<AcpStack>(acp_stack_defaults()),
        )?;
        mount_colony_roots(&mut harness, ColonyConfig::default())?;
        harness.add_root::<DirectWorkerCaller>(&(), DirectCallerCfg)?;
        harness.settle();
        Ok(harness)
    };

    {
        let mut harness = build_harness(journal_root.clone())?;
        let bridge = harness.root::<Colony>();

        let mut batch = Batch::new();
        let starter_ref = batch.stage(&Blob(aethereal_bloomery_agents::wasm().to_vec())).expect("stage starter");
        let mut bundles = BTreeMap::new();
        bundles.insert(FixedStr::<64>::try_from_str("starter_agents").expect("key"), starter_ref);
        let set_ref = batch.stage(&AgentSet { bundles }).expect("stage AgentSet");
        batch
            .event(&HeadMoved { symbol: ACTIVE_AGENTS.symbol(), to: set_ref.erase() }, Cause::Seed)
            .expect("stage ACTIVE_AGENTS");
        batch
            .event(
                &AgentCreated {
                    agent_id,
                    session: session.clone(),
                    generation: 1,
                    branch: HeadRef::DeskAgent(agent_id),
                    role: AgentRole::Main,
                    scope: AgentScope::General,
                    title: Str::from_static("Retry Agent"),
                    config: AgentConfig {
                        profile: profile("claude"),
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
        let _ = append_events(&mut harness, Seq::ZERO, &batch)?;

        let mut ready = false;
        waiting::until(BUDGET, || {
            harness.settle();
            if matches!(
                call_agent_worker_directly(
                    &mut harness,
                    agent_id,
                    "read_self_state",
                    &ReadSelfStateIn {},
                    Caller::Owner,
                ),
                Ok(Called::Output(_))
            ) {
                ready = true;
                return true;
            }
            false
        });
        assert!(ready, "DefaultAgent did not boot");

        // Advance the Journal head directly WITHOUT letting Colony's views observe the new head first, so the
        // concurrent `AgentStateSaved` flush hits `Appended::HeadMoved { actual }` and MUST retry!
        let head = current_journal_head(&mut harness)?;
        let mut bump = Batch::new();
        let blob_ref = bump.stage(&Blob(b"head-bump".to_vec())).expect("stage bump");
        bump.event(
            &HeadMoved { symbol: aethereal_bloomery_journal::Symbol::new("test.head_bump"), to: blob_ref.erase() },
            Cause::Seed,
        )
        .expect("stage HeadMoved");
        let journal = harness.root::<Journal>();
        let raw_bump = to_bytes(&bump).expect("encode bump");
        let bump_bytes = harness.put(raw_bump)?;
        let _ = harness.ask(journal, &Append { expect_head: head, batch: bump_bytes })?;

        let note_res = call_agent_worker_directly(
            &mut harness,
            agent_id,
            "set_self_note",
            &SetSelfNoteIn { note: Str::from_static("survives head conflict"), auto_reply: AutoReplyUpdate::Keep },
            Caller::Owner,
        )?;
        assert!(matches!(note_res, Called::Output(_)), "set_self_note failed: {note_res:?}");

        let mut committed = false;
        waiting::until(BUDGET, || {
            harness.settle();
            if harness.state(bridge).is_ok_and(|s| s.has_pending_state_saves()) {
                return false;
            }
            let Ok(ask) = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 256 }) else {
                return false;
            };
            harness.settle();
            let Ok(Answered::Yes(EntriesRead::Read { entries, .. })) = harness.answer(ask) else {
                return false;
            };
            let decoded = from_bytes::<Vec<aethereal_bloomery_journal::Entry>>(
                harness.read(&entries).expect("read entries"),
                &mut Budget::new(1 << 22),
            );
            let Ok(entries) = decoded else {
                return false;
            };
            if entries.iter().filter(|e| e.kind_key == AgentStateSaved::KEY).any(|e| {
                from_bytes::<AgentStateSaved>(&e.payload, &mut Budget::new(1 << 20)).ok().is_some_and(|saved| {
                    from_envelope_bytes::<DefaultAgentState>(&saved.state_envelope, &mut Budget::new(1 << 20))
                        .is_ok_and(|state| state.last_note.as_str() == "survives head conflict")
                })
            }) {
                committed = true;
                return true;
            }
            false
        });
        assert!(committed, "AgentStateSaved must retry after Appended::HeadMoved and commit to Journal");
    }

    // Confirm cold restart reads the retried checkpoint cleanly.
    let mut restarted = build_harness(journal_root)?;
    let mut restored_note = Str::empty();
    waiting::until(BUDGET, || {
        restarted.settle();
        let call =
            call_agent_worker_directly(&mut restarted, agent_id, "read_self_state", &ReadSelfStateIn {}, Caller::Owner);
        let Ok(res) = call else {
            return false;
        };
        if !matches!(res, Called::Output(_)) {
            return false;
        }
        let state: ReadSelfStateOut = output_of(&mut restarted, &res);
        if state.last_note.as_str() == "survives head conflict" {
            restored_note = state.last_note;
            return true;
        }
        false
    });
    assert_eq!(restored_note.as_str(), "survives head conflict");
    Ok(())
}
