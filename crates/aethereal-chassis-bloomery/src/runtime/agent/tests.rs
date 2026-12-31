//! Unit and end-to-end integration tests for the Colony Host Runtime (`AgentBridge`) and fixed LLM colony tool bridge
//! on `AcpSessions` / `Mcp` (Bloomery ADR-0005 §2.2–2.7, ADR-0006).

use super::bus::{
    AgentBridge, AgentBridgeConfig, AgentBridgeSettings, BindAgentActorPath, BindAgentSession, CodeBuildResult,
    CodeInheritance, ControlAgent, ControlAgentResult, CortexRequest, CreateRootAgent, CreateRootResult, KeepAgent,
    OpenCodeBranch, OpenCodeBranchResult, PromoteCodeBranch, PromoteCodeBranchResult, QueryCodeInheritance,
    QueryColonyState, ReadColonyInbox, RecordCodeBuild, RecordCodeBuildResult, RestoreAgent, RestoreAgentResult,
    SelectAgent, SendHumanMail, SweepEphemeralArchives, UpdateAgentModel, UpdateAgentModelResult,
};
use super::code::{
    CodeError, CodeSource, PromotionTarget, complete_code_promotion, effective_code_source, nearest_code_ancestor,
    open_code_branch, plan_code_promotion, record_compile_failure, record_good_wasm,
};
use super::policy::{CircuitBreaker, CircuitBreakerDecision, CompactionPolicy, CompactionTable};
use super::roster::{AgentRoster, EphemeralArchivePolicy, EphemeralTimerState, RootAgentSpec, RosterError};
use crate::host::{NativeAcpSessions, NativeDriver, NativeJournal};
use aethereal_acp::{Acp, AcpSettings};
use aethereal_actor::section as declared;
use aethereal_actor::{Actor, ActorRef, Answered, Anywhere, Beginning, Declared, Fault, Root, Table as _, Turn, actor};
use aethereal_bloomery_acp::{
    AcpSessions, AcpSessionsSettings, AcpStack, AgentDescribed, AgentList, CallAgentTool, ColonyAgentSpawned,
    ColonySpawnAgent, DescribeAgent, FIXED_COLONY_TOOL_NAMES, ListAgents, SendAgentMail, SpawnAgent, SpawnedAgent,
    ThoughtLevel, defaults as acp_stack_defaults,
};
use aethereal_bloomery_agent::agent::{
    begin as agent_begin, offer_tools, prompt as agent_prompt, report_status, schedule_after, send_mail,
};
use aethereal_bloomery_agent::manifest::section as agent_section;
use aethereal_bloomery_agent::{
    ACTIVE_AGENTS, AGENT_SECTION_NAME, AgentBus, AgentBusConfig, AgentControl, AgentLifetime, AgentMail, AgentSet,
    AgentStatus, DefaultAgent, InboxEntryId, InboxEntryKind, Recipient, SpawnAgentSpec, TimerToken, agent,
};
use aethereal_bloomery_journal::{
    AgentId, Append, Appended, Batch, Blob, Cause, HeadMoved, HeadRef, Journal, JournalSettings, Seq,
};
use aethereal_bloomery_llm::{AcpDriver, AgentProfileName, ModelId, SessionDriver, SessionId, SessionOpened};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{
    ActorPath, Budget, FixedStr, Json, JsonView, Kind, PathSegment, Plain, Str, read_json, text, to_bytes,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.probe_relay")]
enum ProbeRelay {
    Inactive,
    ForwardTo(AgentId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.test.probe_cfg")]
struct ProbeAgentCfg {
    budget: u32,
    self_id: AgentId,
    relay: ProbeRelay,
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
    self_id: AgentId,
    relay: ProbeRelay,
    paused: bool,
    mail_bodies: Vec<Str>,
    timers: Vec<TimerToken>,
    controls: Vec<AgentControl>,
}

#[agent(label = "Probe Agent", prompt = "Inspect colony invariants.", bundle = false)]
#[tools]
#[actor(parent = Anywhere, key = u64)]
impl ProbeAgent {
    fn begin(cfg: ProbeAgentCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent_begin(turn)?;
        offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self {
            budget: cfg.budget,
            self_id: cfg.self_id,
            relay: cfg.relay,
            paused: false,
            mail_bodies: Vec::new(),
            timers: Vec::new(),
            controls: Vec::new(),
        })
    }

    /// Updates this probe agent's budget and returns previous and current values.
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
        if let ProbeRelay::ForwardTo(peer) = self.relay {
            if mail.body.as_str() == "ping" {
                let next = AgentMail::new(Recipient::Agent(self.self_id), Str::from_static("ping"));
                send_mail(turn, Recipient::Agent(peer), next)?;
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
    fn trigger_self_ops(&mut self, _: TriggerSelfOps, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        agent_prompt(turn, Str::from_static("Review deferred note"))?;
        let self_mail = AgentMail::new(Recipient::Agent(self.self_id), Str::from_static("self-note"));
        send_mail(turn, Recipient::Agent(self.self_id), self_mail)?;
        schedule_after(turn, 10, TimerToken::new(77))?;
        let human_mail = AgentMail::new(Recipient::Agent(self.self_id), Str::from_static("Needs operator review"));
        send_mail(turn, Recipient::Human, human_mail)?;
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

fn keyed_root<T: Actor<Key = u64> + Root>(harness: &mut Harness<Headless>, key: u64) -> (ActorRef<T>, ActorPath) {
    let actor_path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let Some(seated) = harness.host().engine().table().found(&actor_path, Declared::of::<T>().key()) else {
        panic!("missing keyed root {} ({key})", T::NAME);
    };
    (ActorRef::found(seated), actor_path)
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

fn build_colony_harness(label: &str, settings: AgentBridgeSettings) -> Result<(Harness<Headless>, Scratch), Unheard> {
    let dir = Scratch::new(label);
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let acp_sessions = AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 20, ..EngineSettings::default() })
            .root::<Files>()
            .root::<Library>()
            .root::<Tcp>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(acp_sessions)
            .root_with::<AcpStack>(acp_stack_defaults()),
    )?;
    harness.add_root::<aethereal_bloomery_stage::StageBus>(&(), aethereal_bloomery_stage::StageBusConfig)?;
    harness.add_root::<AgentBus>(&(), AgentBusConfig)?;
    harness.add_root::<AgentBridge>(&(), AgentBridgeConfig { settings })?;
    harness.settle();
    Ok((harness, dir))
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
    assert_eq!(effective_code_source(&roster, root), Ok(CodeSource::EngineMain));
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
        Ok(CodeSource::Branch { owner: parent, branch: parent_branch.clone() })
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
        Ok(CodeSource::Branch { owner: child, branch: child_branch.clone() })
    );
    assert_eq!(
        nearest_code_ancestor(&roster, child),
        Ok(PromotionTarget::AncestorBranch { owner: parent, branch: parent_branch.clone() })
    );

    // Skipping Parent straight to engine/main MUST be refused!
    assert_eq!(
        plan_code_promotion(&roster, child, Some(&HeadRef::EngineMain)),
        Err(CodeError::PromotionSkippedAncestor {
            agent: child,
            requested_target: HeadRef::EngineMain,
            required_ancestor: Some(parent),
            required_target: parent_branch.clone(),
        })
    );

    // Promoting Child monotonically into Parent clears Child's override; Child & Grandchild now inherit Parent's branch.
    let plan = plan_code_promotion(&roster, child, Some(&parent_branch)).expect("monotonic child promotion");
    assert_eq!(plan.target, PromotionTarget::AncestorBranch { owner: parent, branch: parent_branch.clone() });
    assert_eq!(complete_code_promotion(&mut roster, child), Ok(child_branch));
    assert_eq!(
        effective_code_source(&roster, child),
        Ok(CodeSource::Branch { owner: parent, branch: parent_branch.clone() })
    );
    assert_eq!(
        effective_code_source(&roster, grandchild),
        Ok(CodeSource::Branch { owner: parent, branch: parent_branch.clone() })
    );

    // Now Parent has no code-owning ancestor, so Parent promotes to HumanInbox -> engine/main.
    let parent_plan =
        plan_code_promotion(&roster, parent, Some(&HeadRef::EngineMain)).expect("parent promotes to main");
    assert_eq!(parent_plan.target, PromotionTarget::HumanInboxEngineMain);
    assert_eq!(complete_code_promotion(&mut roster, parent), Ok(parent_branch));
    assert_eq!(effective_code_source(&roster, parent), Ok(CodeSource::EngineMain));
    assert_eq!(effective_code_source(&roster, child), Ok(CodeSource::EngineMain));
    assert_eq!(effective_code_source(&roster, grandchild), Ok(CodeSource::EngineMain));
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
    assert_eq!(roster.select_agent(Some(worker_a), 50_000), Ok(None));
    assert_eq!(roster.get(worker_a).expect("worker A").ephemeral_timer, EphemeralTimerState::HeldBySelection);

    // Keep promotes worker B to Persistent and permanently disables auto-archive.
    roster.keep_agent(worker_b).expect("keep worker B");
    assert_eq!(roster.get(worker_b).expect("worker B").lifetime, AgentLifetime::Persistent);
    assert_eq!(roster.get(worker_b).expect("worker B").ephemeral_timer, EphemeralTimerState::Inactive);

    // Sweeping far past the original 61_000ms deadline archives NEITHER worker A (held) nor worker B (kept).
    assert!(roster.sweep_ephemeral_archives(120_000).is_empty());

    // Deselecting worker A at t=120_000ms restarts a full fresh 60s countdown (180_000ms).
    assert_eq!(roster.select_agent(None, 120_000), Ok(Some((worker_a, 180_000))));
    assert!(roster.sweep_ephemeral_archives(179_999).is_empty());

    // At t=180_000ms worker A auto-archives, while worker B stays persistent and live.
    assert_eq!(roster.sweep_ephemeral_archives(180_000), vec![worker_a]);
    assert!(roster.get(worker_a).expect("worker A").archived);
    assert!(!roster.get(worker_b).expect("worker B").archived);

    // Restoring worker A unarchives it cleanly as Persistent.
    assert_eq!(roster.restore_agent(worker_a, false), Ok(vec![worker_a]));
    let restored = roster.get(worker_a).expect("restored worker A");
    assert!(!restored.archived);
    assert_eq!(restored.lifetime, AgentLifetime::Persistent);
    assert_eq!(restored.status, AgentStatus::Resting);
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
        Err(RosterError::MaxDepthExceeded { parent: d2, depth: 3, max_depth: 2 })
    );

    // Model and effort mutate cleanly within the locked provider; switching providers is rejected.
    roster
        .update_model_and_effort(d1, Some(&claude), Some(model("claude-sonnet-4-6")), Some(ThoughtLevel::High))
        .expect("update model and effort within locked provider");
    assert_eq!(roster.get(d1).expect("d1").model, Some(model("claude-sonnet-4-6")));
    assert_eq!(roster.get(d1).expect("d1").effort, Some(ThoughtLevel::High));
    assert_eq!(
        roster.update_model_and_effort(d1, Some(&gemini), Some(model("gemini-2.5-pro")), None),
        Err(RosterError::ProviderLocked { agent: d1, locked: claude, requested: gemini })
    );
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

    let resolved_sonnet = table.policy_for(&claude, Some(&sonnet));
    assert_eq!(resolved_sonnet.compact_after_tokens, 180_000);
    assert_eq!(resolved_sonnet.idle_hibernate_seconds, 600);
    assert!(!table.should_compact(&claude, Some(&sonnet), 179_999));
    assert!(table.should_compact(&claude, Some(&sonnet), 180_000));

    let resolved_haiku = table.policy_for(&claude, Some(&haiku));
    assert_eq!(resolved_haiku.compact_after_tokens, 150_000);
    assert_eq!(resolved_haiku.idle_hibernate_seconds, 240);

    let resolved_gemini = table.policy_for(&gemini, None);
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
        None,
    )
    .expect("record compile failure");

    assert_eq!(report.retained_wasm, Some(good_wasm));
    assert_eq!(roster.get(worker).expect("worker").last_known_good_wasm, Some(good_wasm));
    assert_eq!(roster.get(worker).expect("worker").status, AgentStatus::Error);
    assert_eq!(roster.get(parent).expect("parent").status, AgentStatus::Resting);
    assert_eq!(roster.get(sibling).expect("sibling").status, AgentStatus::Resting);
    assert_eq!(report.inbox_entry.kind, InboxEntryKind::CompileError);
    assert_eq!(report.inbox_entry.sender, Recipient::Agent(worker));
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
    // Catches broken host runtime coordination across `AgentBus` + `AgentBridge`: Pause/StopTurn/Archive subtree
    // cascades, autonomous turn circuit-breaker pausing and posting to `HumanInbox`, non-blocking self-messaging
    // (`PromptSelf`, async self `SendMail`, `ScheduleSelf`), and last-known-good rollback via `RecordCodeBuild`.
    let settings = AgentBridgeSettings {
        max_depth: 4,
        ephemeral_archive: EphemeralArchivePolicy::AfterSeconds(10),
        max_autonomous_hops: 3,
        compaction: CompactionTable::default(),
    };
    let (mut harness, _dir) = build_colony_harness("colony_cascades", settings)?;
    let bridge = harness.root::<AgentBridge>();

    let created_root = harness.ask(
        bridge,
        &CreateRootAgent { spec: RootAgentSpec::persistent_default(Str::from_static("Root"), profile("claude")) },
    )?;
    harness.settle();
    let Answered::Yes(CreateRootResult::Created { agent_id: root_id }) = harness.answer(created_root)? else {
        panic!("root agent was not created");
    };

    let spawned_child = harness.ask(
        bridge,
        &ColonySpawnAgent {
            parent: root_id,
            spec: SpawnAgentSpec::persistent(ProbeAgent::NAME, Str::from_static("Child")),
        },
    )?;
    harness.settle();
    let Answered::Yes(ColonyAgentSpawned::Spawned { agent_id: child_id, .. }) = harness.answer(spawned_child)? else {
        panic!("child agent was not spawned");
    };

    let spawned_grandchild = harness.ask(
        bridge,
        &ColonySpawnAgent {
            parent: child_id,
            spec: SpawnAgentSpec::ephemeral(ProbeAgent::NAME, Str::from_static("Grandchild")),
        },
    )?;
    harness.settle();
    let grandchild_id = match harness.answer(spawned_grandchild)? {
        Answered::Yes(ColonyAgentSpawned::Spawned { agent_id, .. }) => agent_id,
        other => panic!("grandchild agent was not spawned: {other:?}"),
    };

    // Spawn real ProbeAgent actors for child and grandchild (child relays "ping" <-> grandchild to trip circuit breaker).
    harness.add_root::<ProbeAgent>(
        &1,
        ProbeAgentCfg { budget: 5, self_id: child_id, relay: ProbeRelay::ForwardTo(grandchild_id) },
    )?;
    harness.add_root::<ProbeAgent>(
        &2,
        ProbeAgentCfg { budget: 8, self_id: grandchild_id, relay: ProbeRelay::ForwardTo(child_id) },
    )?;
    harness.settle();

    let (child_ref, child_path) = keyed_root::<ProbeAgent>(&mut harness, 1);
    let (grandchild_ref, grandchild_path) = keyed_root::<ProbeAgent>(&mut harness, 2);
    harness.tell(bridge, &BindAgentActorPath { agent_id: child_id, actor: child_path })?;
    harness.tell(bridge, &BindAgentActorPath { agent_id: grandchild_id, actor: grandchild_path })?;
    harness.settle();

    // 1. Test non-blocking self-messaging (`PromptSelf`, async self `SendMail`, `ScheduleSelf`, `Recipient::Human`).
    harness.tell(child_ref, &TriggerSelfOps)?;
    harness.settle();

    // Wait for the real non-blocking 10ms ScheduleSelf Sleep timer to deliver AgentTimer to child_ref!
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

    let state_q = harness.ask(bridge, &QueryColonyState)?;
    harness.settle();
    let Answered::Yes(state) = harness.answer(state_q)? else {
        panic!("QueryColonyState did not reply");
    };
    assert!(
        state
            .cortex_requests
            .iter()
            .any(|req| matches!(req, CortexRequest::Prompt { agent_id, .. } if *agent_id == child_id))
    );
    assert!(
        state
            .inbox
            .entries
            .iter()
            .any(|e| e.kind == InboxEntryKind::Message && e.body.as_str() == "Needs operator review")
    );

    // 2. Test Pause & StopTurn cascades across root -> child -> grandchild.
    let stop_q = harness
        .ask(bridge, &ControlAgent { agent_id: root_id, control: AgentControl::StopTurn, reason: Str::empty() })?;
    harness.settle();
    let Answered::Yes(ControlAgentResult::Applied { affected }) = harness.answer(stop_q)? else {
        panic!("StopTurn failed");
    };
    assert_eq!(affected, vec![root_id, child_id, grandchild_id]);

    let pause_q = harness.ask(
        bridge,
        &ControlAgent { agent_id: root_id, control: AgentControl::Pause, reason: Str::from_static("Operator brake") },
    )?;
    harness.settle();
    let Answered::Yes(ControlAgentResult::Applied { affected }) = harness.answer(pause_q)? else {
        panic!("Pause failed");
    };
    assert_eq!(affected, vec![root_id, child_id, grandchild_id]);

    let g_state_q = harness.ask(grandchild_ref, &ReadProbeState)?;
    harness.settle();
    let Answered::Yes(g_state) = harness.answer(g_state_q)? else {
        panic!("grandchild probe did not reply");
    };
    assert_eq!(g_state.controls, vec![AgentControl::StopTurn, AgentControl::Pause]);

    // Resume subtree before triggering autonomous ping-pong circuit breaker.
    let _ = harness
        .ask(bridge, &ControlAgent { agent_id: root_id, control: AgentControl::Resume, reason: Str::empty() })?;
    harness.settle();

    // 3. Human sends "ping" to child -> child <-> grandchild bounce autonomously until cap (3) trips circuit breaker!
    harness.tell(
        bridge,
        &SendHumanMail { target: child_id, mail: AgentMail::new(Recipient::Human, Str::from_static("ping")) },
    )?;
    harness.settle();

    let after_cb_q = harness.ask(bridge, &QueryColonyState)?;
    harness.settle();
    let Answered::Yes(after_cb) = harness.answer(after_cb_q)? else {
        panic!("QueryColonyState failed after circuit breaker");
    };
    assert!(after_cb.circuit_breaker_tripped, "circuit breaker must trip on autonomous ping-pong");
    assert!(after_cb.inbox.entries.iter().any(|e| e.kind == InboxEntryKind::CircuitBreaker));
    let child_rec = after_cb.agents.iter().find(|a| a.agent_id == child_id).expect("child record");
    let grandchild_rec = after_cb.agents.iter().find(|a| a.agent_id == grandchild_id).expect("grandchild record");
    assert_eq!(child_rec.status, AgentStatus::Paused);
    assert_eq!(grandchild_rec.status, AgentStatus::Paused);

    // 4. Last-known-good rollback + CompileError entry via bridge commands.
    let mut batch = Batch::new();
    let good_wasm = batch.stage(&Blob(b"good-v1".to_vec())).expect("stage good wasm");
    let _ = harness.ask(
        bridge,
        &RecordCodeBuild { agent_id: child_id, outcome: CodeBuildResult::Succeeded { wasm: good_wasm } },
    )?;
    let open_res = harness
        .ask(bridge, &OpenCodeBranch { agent_id: child_id, branch: HeadRef::Branch(Str::from_static("child-code")) })?;
    harness.settle();
    assert_eq!(harness.answer(open_res)?, Answered::Yes(OpenCodeBranchResult::Opened));

    let fail_res = harness.ask(
        bridge,
        &RecordCodeBuild {
            agent_id: child_id,
            outcome: CodeBuildResult::Failed {
                source_branch: HeadRef::Branch(Str::from_static("child-code")),
                diagnostic: Str::from_static("syntax error in on_mail"),
                attachment: None,
            },
        },
    )?;
    harness.settle();
    let Answered::Yes(RecordCodeBuildResult::RolledBack { report }) = harness.answer(fail_res)? else {
        panic!("expected RolledBack");
    };
    assert_eq!(report.retained_wasm, Some(good_wasm));

    let code_q = harness.ask(bridge, &QueryCodeInheritance { agent_id: child_id })?;
    harness.settle();
    let Answered::Yes(CodeInheritance::Resolved { last_known_good_wasm, .. }) = harness.answer(code_q)? else {
        panic!("expected CodeInheritance::Resolved");
    };
    assert_eq!(last_known_good_wasm, Some(good_wasm));

    let inbox_q = harness.ask(bridge, &ReadColonyInbox)?;
    harness.settle();
    let Answered::Yes(inbox) = harness.answer(inbox_q)? else {
        panic!("ReadColonyInbox failed");
    };
    assert!(inbox.entries.iter().any(|e| e.kind == InboxEntryKind::CompileError));

    // 5. Promote child codeBranch to engine/main (no code-owning parent) -> emits Patch in HumanInbox!
    let diff_blob = batch.stage(&Blob(b"--- a\n+++ b\n".to_vec())).expect("stage diff");
    let promote_res = harness.ask(
        bridge,
        &PromoteCodeBranch {
            agent_id: child_id,
            requested_target: Some(HeadRef::EngineMain),
            summary: Str::from_static("Promote child reflex"),
            diff_blob,
            build_ids: Vec::new(),
            patch_ref: None,
        },
    )?;
    harness.settle();
    assert!(matches!(
        harness.answer(promote_res)?,
        Answered::Yes(PromoteCodeBranchResult::SubmittedToHumanInbox { .. })
    ));

    // 6. Archive persistent root cascades to child + grandchild; RestoreAgent restores whole subtree cleanly!
    let archive_q = harness
        .ask(bridge, &ControlAgent { agent_id: root_id, control: AgentControl::Archive, reason: Str::empty() })?;
    harness.settle();
    let Answered::Yes(ControlAgentResult::Applied { affected }) = harness.answer(archive_q)? else {
        panic!("Archive failed");
    };
    assert_eq!(affected, vec![root_id, child_id, grandchild_id]);

    let restore_q = harness.ask(bridge, &RestoreAgent { agent_id: root_id, restore_subtree: true })?;
    harness.settle();
    let Answered::Yes(RestoreAgentResult::Restored { agents }) = harness.answer(restore_q)? else {
        panic!("Restore failed");
    };
    assert_eq!(agents, vec![root_id, child_id, grandchild_id]);

    // 7. Ephemeral hold-on-select + Keep via bridge commands.
    harness.tell(grandchild_ref, &MarkDone)?;
    harness.settle();
    harness.tell(bridge, &SelectAgent { agent_id: Some(grandchild_id) })?;
    harness.tell(bridge, &KeepAgent { agent_id: grandchild_id })?;
    harness.tell(bridge, &SelectAgent { agent_id: None })?;
    harness.tell(bridge, &SweepEphemeralArchives)?;
    harness.settle();

    let end_q = harness.ask(bridge, &QueryColonyState)?;
    harness.settle();
    let Answered::Yes(end_state) = harness.answer(end_q)? else {
        panic!("QueryColonyState failed");
    };
    let g_final = end_state.agents.iter().find(|a| a.agent_id == grandchild_id).expect("grandchild");
    assert!(!g_final.archived);
    assert_eq!(g_final.lifetime, AgentLifetime::Persistent);

    // 8. Model update within locked provider succeeds, provider switch refused.
    let model_ok = harness.ask(
        bridge,
        &UpdateAgentModel {
            agent_id: root_id,
            provider: Some(profile("claude")),
            model: Some(model("claude-opus-4-6")),
            effort: Some(ThoughtLevel::High),
        },
    )?;
    harness.settle();
    assert_eq!(harness.answer(model_ok)?, Answered::Yes(UpdateAgentModelResult::Updated));

    let model_bad = harness.ask(
        bridge,
        &UpdateAgentModel {
            agent_id: root_id,
            provider: Some(profile("gemini")),
            model: Some(model("gemini-2.5-pro")),
            effort: None,
        },
    )?;
    harness.settle();
    assert!(matches!(
        harness.answer(model_bad)?,
        Answered::Yes(UpdateAgentModelResult::Refused { error: RosterError::ProviderLocked { .. } })
    ));

    Ok(())
}

#[test]
fn active_agents_loader_validates_manifest_and_publishes_via_library_and_mcp_colony_tools_dispatch_end_to_end()
-> Result<(), Unheard> {
    // Catches broken `ACTIVE_AGENTS` (`agents/active`) manifest validation / `Library::PublishBytes` publishing, or
    // broken fixed LLM colony tool dispatch (`list_agents`, `describe_agent`, `call_agent_tool`, `send_mail`,
    // `spawn_agent`) across `AgentBridge` -> `AcpSessions` -> `AcpSession` -> `Mcp` -> live `#[agent]` + `#[tools]`.
    let settings = AgentBridgeSettings { max_depth: 1, ..AgentBridgeSettings::default() };
    let (mut harness, _dir) = build_colony_harness("colony_mcp_tools", settings)?;
    let bridge = harness.root::<AgentBridge>();

    // Create root agent (id 1), spawn its live ProbeAgent actor, and bind its ACP session BEFORE opening the session.
    let root_ask = harness.ask(
        bridge,
        &CreateRootAgent { spec: RootAgentSpec::persistent_default(Str::from_static("Watchdog"), profile("claude")) },
    )?;
    harness.settle();
    let Answered::Yes(CreateRootResult::Created { agent_id: root_id }) = harness.answer(root_ask)? else {
        panic!("root agent creation failed");
    };

    harness.add_root::<ProbeAgent>(&10, ProbeAgentCfg { budget: 3, self_id: root_id, relay: ProbeRelay::Inactive })?;
    harness.settle();
    let (probe_ref, probe_path) = keyed_root::<ProbeAgent>(&mut harness, 10);

    let session_id = SessionId::parse("colony-session-1").expect("session id");
    harness.tell(bridge, &BindAgentActorPath { agent_id: root_id, actor: probe_path })?;
    harness.tell(bridge, &BindAgentSession { agent_id: root_id, session: session_id.clone() })?;
    harness.settle();

    // 1. Append an `AgentSet` with a valid synthetic `.wasm` module to `ACTIVE_AGENTS` + `SessionOpened` in `Journal`.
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

    // Wait until all 5 fixed colony tools are offered in `Mcp` for our colony-bound session scope!
    for tool_name in FIXED_COLONY_TOOL_NAMES {
        wait_until_mcp_has_tool(&mut harness, &session_id, tool_name, true);
    }

    // Verify ACTIVE_AGENTS bundle validated cleanly via `read_agent_manifest`!
    let mut deployed_ok = false;
    waiting::until(BUDGET, || {
        harness.settle();
        let Ok(asked) = harness.ask(bridge, &QueryColonyState) else {
            return false;
        };
        harness.settle();
        if let Ok(Answered::Yes(state)) = harness.answer(asked) {
            if state.deployed_agents.len() == 1
                && state.deployed_agents[0].manifest.actor_kind == ProbeAgent::NAME
                && state.deployed_agents[0].offers_tooling
            {
                deployed_ok = true;
                return true;
            }
        }
        false
    });
    assert!(deployed_ok, "ACTIVE_AGENTS bundle did not validate and load on AgentBridge");

    // 2. Call `list_agents` through the session's scoped `Tooling` endpoint: whole, then cut short by its limit.
    let everyone = ListAgents { parent_id: None, archetype: None, include_archived: None, limit: None };
    let listed = call_fixed_tool(&mut harness, &session_id, &everyone)?;
    let listed: AgentList = output_of(&mut harness, &listed);
    let ids: Vec<AgentId> = listed.agents.iter().map(|agent| agent.agent_id).collect();
    assert_eq!((listed.self_agent_id, listed.omitted), (root_id, 0));
    assert!(ids.contains(&root_id), "{ids:?}");
    let none = call_fixed_tool(&mut harness, &session_id, &ListAgents { limit: Some(0), ..everyone })?;
    let none: AgentList = output_of(&mut harness, &none);
    assert_eq!((none.agents.len(), none.omitted as usize), (0, ids.len()));

    // 3. Call `describe_agent` and verify `reset_budget` tool sheet appears.
    let described = call_fixed_tool(&mut harness, &session_id, &DescribeAgent { agent_id: None })?;
    let described: AgentDescribed = output_of(&mut harness, &described);
    assert_eq!(described.agent.agent_id, root_id);
    assert!(described.tools.iter().any(|tool| tool.name == "reset_budget"), "{described:?}");

    // 4. Call `call_agent_tool` -> dispatches live `reset_budget` directly on ProbeAgent!
    let reset = CallAgentTool { agent_id: None, tool: text!("reset_budget"), input: json(r#"{"budget":10}"#) };
    let called = call_fixed_tool(&mut harness, &session_id, &reset)?;
    let ToolAnswer { output } = output_of(&mut harness, &called);
    let called_tree = read_json(output.as_str(), &mut Budget::for_json(output.as_str())).expect("valid JSON");
    assert_eq!(JsonView::root(&called_tree).field("previous").and_then(|v| v.i64()), Some(3));
    assert_eq!(JsonView::root(&called_tree).field("current").and_then(|v| v.i64()), Some(10));

    // 5. Call `send_mail` to `to_human: true` -> lands in AgentBridge's HumanInbox!
    let to_human = SendAgentMail { to_human: Some(true), agent_id: None, body: text!("Audit complete") };
    let mailed_human = call_fixed_tool(&mut harness, &session_id, &to_human)?;
    assert!(matches!(mailed_human, Called::Output(_)), "send_mail to human failed: {mailed_human:?}");
    let inbox_q = harness.ask(bridge, &ReadColonyInbox)?;
    harness.settle();
    let Answered::Yes(inbox) = harness.answer(inbox_q)? else {
        panic!("ReadColonyInbox failed");
    };
    assert!(inbox.entries.iter().any(|e| e.body.as_str() == "Audit complete" && e.sender == Recipient::Agent(root_id)));

    // 6. Call `send_mail` to self (typed numeric `agent_id`) -> delivered directly to ProbeAgent!
    let to_self = SendAgentMail { to_human: None, agent_id: Some(root_id), body: text!("from-mcp-cortex") };
    let mailed_self = call_fixed_tool(&mut harness, &session_id, &to_self)?;
    assert!(matches!(mailed_self, Called::Output(_)), "send_mail to self failed: {mailed_self:?}");

    let probe_q = harness.ask(probe_ref, &ReadProbeState)?;
    harness.settle();
    let Answered::Yes(probe_snap) = harness.answer(probe_q)? else {
        panic!("ReadProbeState failed");
    };
    assert!(probe_snap.mail_bodies.iter().any(|b| b.as_str() == "from-mcp-cortex"));

    // 7. Call `spawn_agent` -> spawns depth-1 ephemeral child cleanly!
    let subworker = SpawnAgent {
        label: text!("Subworker"),
        archetype: None,
        lifetime: None,
        initial_prompt: Some(text!("Check shaders")),
    };
    let spawned = call_fixed_tool(&mut harness, &session_id, &subworker)?;
    let SpawnedAgent { agent_id: child_id, depth, lifetime } = output_of(&mut harness, &spawned);
    assert_eq!((depth, lifetime), (1, AgentLifetime::Ephemeral));

    // 8. Rebind session to depth-1 child and verify `spawn_agent` at depth 2 is refused by `max_depth = 1`.
    harness.tell(bridge, &BindAgentSession { agent_id: child_id, session: session_id.clone() })?;
    harness.settle();
    let too_deep = call_fixed_tool(&mut harness, &session_id, &SpawnAgent { label: text!("TooDeep"), ..subworker })?;
    assert!(matches!(too_deep, Called::Refused(_)), "spawn past max_depth must be refused: {too_deep:?}");

    // Refuses malformed send_mail setting both to_human and agent_id.
    let ambiguous = SendAgentMail { agent_id: Some(root_id), ..to_human };
    let bad_mail = call_fixed_tool(&mut harness, &session_id, &ambiguous)?;
    assert!(matches!(bad_mail, Called::Refused(_)), "ambiguous send_mail must be refused: {bad_mail:?}");

    // 9. Unbinding the session from the colony revokes all 5 fixed colony tools from `Mcp` immediately.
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
fn stage_bus_colony_actions_drive_agent_bridge_and_direct_zero_token_tools() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{
        ColonyDeskDirective, ReadStageSnapshot, StageBus, StageBusCommand, StageColonyAction, SubscribeColonyDirectives,
    };

    #[derive(Debug, Default, Plain)]
    #[kind(name = "bloomery.agent_bridge.test.directive_sink_cfg")]
    struct DirectiveSinkCfg;

    #[derive(Debug, Default, Plain)]
    #[kind(name = "bloomery.agent_bridge.test.directive_sink")]
    struct DirectiveSink {
        directives: Vec<ColonyDeskDirective>,
    }

    #[actor(parent = Anywhere, depends(StageBus))]
    impl DirectiveSink {
        fn begin(_: DirectiveSinkCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(aethereal_actor::path::<StageBus>(())).send(&SubscribeColonyDirectives)?;
            Ok(Self::default())
        }

        #[tell]
        fn on_directive(&mut self, directive: ColonyDeskDirective, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.directives.push(directive);
            Ok(())
        }
    }

    let (mut harness, _dir) = build_colony_harness("stage_bus_colony_actions", AgentBridgeSettings::default())?;
    let bus = harness.root::<StageBus>();
    let bridge = harness.root::<AgentBridge>();
    harness.add_root::<DirectiveSink>(&(), DirectiveSinkCfg)?;
    let sink = harness.root::<DirectiveSink>();
    harness.settle();

    // Create a root agent via AgentBridge and bind our live ProbeAgent actor so `/` direct 0-token tool calls work.
    let created = harness.ask(
        bridge,
        &CreateRootAgent {
            spec: RootAgentSpec {
                archetype: ProbeAgent::NAME,
                label: Str::from_static("Probe"),
                lifetime: AgentLifetime::Ephemeral,
                provider: profile("claude"),
                model: Some(model("claude-sonnet")),
                effort: None,
                code_branch: None,
            },
        },
    )?;
    harness.settle();
    let Answered::Yes(CreateRootResult::Created { agent_id }) = harness.answer(created)? else {
        panic!("root agent must be created");
    };

    let raw_id = u64::from(agent_id.raw());
    harness
        .add_root::<ProbeAgent>(&raw_id, ProbeAgentCfg { budget: 3, self_id: agent_id, relay: ProbeRelay::Inactive })?;
    let probe_path = ActorPath::from_root(&PathSegment::new(ProbeAgent::NAME, &raw_id));
    harness.tell(bridge, &BindAgentActorPath { agent_id, actor: probe_path })?;
    harness.settle();

    // 1. KeepAgent, OpenCodeBranch, ResetCodeBranch, UpdateSettings via StageBus.
    harness.tell(bus, &StageBusCommand::Colony(StageColonyAction::KeepAgent { agent_id }))?;
    harness.tell(
        bus,
        &StageBusCommand::Colony(StageColonyAction::OpenCodeBranch {
            agent_id,
            branch: HeadRef::Project(aethereal_bloomery_journal::ProjectId::new(1)),
        }),
    )?;
    harness.tell(
        bus,
        &StageBusCommand::Colony(StageColonyAction::UpdateSettings {
            max_spawn_depth: 6,
            max_autonomous_hops: 14,
            ephemeral_auto_archive_seconds: Some(900),
            compact_after_tokens: Some(40_000),
            idle_hibernate_seconds: Some(600),
        }),
    )?;
    harness.settle();

    let snap_ask = harness.ask(bus, &ReadStageSnapshot)?;
    harness.settle();
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("ReadStageSnapshot after StageColonyAction");
    };
    assert_eq!(snap.colony.max_spawn_depth, 6);
    assert_eq!(snap.colony.max_autonomous_hops, 14);
    assert_eq!(snap.colony.ephemeral_auto_archive_seconds, Some(900));
    let row = snap.colony.agents.iter().find(|a| a.agent_id == agent_id).expect("agent synced to StageBus");
    assert_eq!(row.lifetime, AgentLifetime::Persistent, "KeepAgent promoted Ephemeral -> Persistent");
    assert!(row.code_branch.is_some(), "OpenCodeBranch assigned own code branch");

    harness.tell(bus, &StageBusCommand::Colony(StageColonyAction::ResetCodeBranch { agent_id }))?;
    harness.tell(
        bus,
        &StageBusCommand::Colony(StageColonyAction::ControlAgent {
            agent_id,
            control: AgentControl::Archive,
            reason: None,
        }),
    )?;
    harness.settle();
    harness
        .tell(bus, &StageBusCommand::Colony(StageColonyAction::RestoreAgent { agent_id, restore_subtree: false }))?;
    harness.settle();

    // 2. Direct `/` 0-token tool invocation through StageBus -> AgentBridge -> ProbeAgent -> ColonyDeskDirective::ToolResult.
    harness.tell(
        bus,
        &StageBusCommand::Colony(StageColonyAction::InvokeAgentTool {
            agent_id,
            tool_name: Str::from_static("reset_budget"),
            arguments_json: Str::from_static(r#"{"budget":9}"#),
        }),
    )?;
    harness.settle();

    let directives = &harness.state(sink)?.directives;
    let tool_result = directives
        .iter()
        .find_map(|d| match d {
            ColonyDeskDirective::ToolResult(res) => Some(res),
            _ => None,
        })
        .expect("direct 0-token tool invocation must emit ColonyDeskDirective::ToolResult");
    assert!(tool_result.succeeded, "tool call succeeded: {:?}", tool_result.output);
    assert_eq!(tool_result.tool_name.as_str(), "reset_budget");
    assert!(tool_result.output.as_str().contains(r#""current":9"#));

    Ok(())
}
