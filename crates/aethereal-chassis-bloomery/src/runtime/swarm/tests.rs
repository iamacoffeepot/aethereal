//! Deterministic actor-harness tests for [`SwarmDirector`]: role-fenced `InfoFence` ACP session spawning,
//! all six Swarm MCP tool round-trips, multi-panel verdict aggregation, suggestion deduplication & resolution,
//! safe immediate and deferred live graph mutations, and `PauseSwarmRun` (`HibernateSession`) vs `StopSwarmRun`.

use super::{
    AnswerSwarmTasteFork, AppendState, MutateSwarmGraph, PauseSwarmRun, QuerySwarmDirector, ResolveSwarmSuggestion,
    ResumeSwarmRun, ScanState, StartSwarmRun, StopSwarmRun, SwarmCommandAck, SwarmDirector, SwarmDirectorSnapshot,
    expected_session_tool_names, swarm_slot_session_id,
};
use aethereal_acp::protocol::{PermissionDecision, PermissionOption, PermissionRequest, RpcId};
use aethereal_acp::{Acp, AcpSettings};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_acp::{AcpSessions, PermissionPolicy, SessionStage};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, HeadMoved, Journal, JournalSettings,
    ReadEntries, Seq,
};
use aethereal_bloomery_llm::{SessionCancelled, SessionOpened, UserPrompted};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_programs::{
    SwarmPostBoard, SwarmProposeSuggestion, SwarmPublishReport, SwarmReadBoard, SwarmSubmitArtifact, SwarmSubmitVerdict,
};
use aethereal_bloomery_stage::{
    BranchDiffStatus, DiffBranch, ReadStageSnapshot, StageBus, StageBusCommand, StageSwarmAction, StageSwarmNodeKind,
    StageSwarmStatus,
};
use aethereal_bloomery_swarm::{
    InfoFence, Node, NodeId, NodeKind, OracleRef, PauseReason, RunStatus, SlotConfig, StageId, SuggestionCategory,
    SuggestionResolution, SwarmBoardPosted, SwarmGraphOp, SwarmRunCompleted, SwarmRunPaused, SwarmRunStarted,
    SwarmTasteForkRaised, SwarmVerdictRecorded, VerdictKind, atelier, code_advisor_watchers, council, foundry,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{MAIN_SOURCE, RELEASE_HEAD, Release, ReleaseVersion, TREE_PROGRAMS_KEY};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{Budget, FixedStr, Kind, Plain, Str, from_bytes, text, to_bytes};
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_substrate::Host as _;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_tools::{CallTool, Called, Caller, ListTools, ToolSpec, Tools};
use std::collections::BTreeMap;
use std::env::temp_dir;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempSwarmDir(PathBuf);

impl TempSwarmDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture creates an isolated temp journal directory")]
    fn new(label: &str) -> Self {
        let id = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = temp_dir().join(format!("bloomery-swarm-director-{label}-{}-{id}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }
}

impl Drop for TempSwarmDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture removes its isolated temp journal directory")]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn settle_swarm(harness: &mut Harness<Headless>) {
    let director = harness.root::<SwarmDirector>();
    let mut settled = false;
    waiting::until(BUDGET, || {
        harness.settle_blocking();
        if let Ok(state) = harness.state(director) {
            let no_appends = state.pending_appends.is_empty() && state.append_state == AppendState::Idle;
            let no_scans = state.scan_state == ScanState::Idle;
            let no_deferred = state.deferred_effects.is_empty() && !state.genesis_loading();
            let no_acks = state.waiting_acks.is_empty();
            let live = !matches!(state.startup_phase, super::StartupPhase::ReadingHead);
            settled = no_appends && no_scans && no_deferred && no_acks && live;
        }
        settled
    });
    assert!(settled, "timed out waiting for SwarmDirector to settle");
}

fn build_swarm_harness(label: &str) -> Result<(Harness<Headless>, TempSwarmDir), Unheard> {
    let dir = TempSwarmDir::new(label);
    let journal = JournalSettings { root: dir.0.join("journal").display().to_string(), ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Tools>()
            .root_with::<Journal>(journal)
            .root::<Driver>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root::<AcpSessions>()
            .root::<StageBus>()
            .root::<SwarmDirector>(),
    )?;
    settle_swarm(&mut harness);
    Ok((harness, dir))
}

fn seed_genesis_heads(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::new(BTreeMap::new())).expect("stage empty tree");
    let commit = batch
        .stage(&Commit { parents: Vec::new(), tree, message: Str::from_static("seed main"), author: None })
        .expect("stage seed commit");
    let programs_blob = batch.stage(&Blob(b"swarm-programs".to_vec())).expect("stage programs blob");
    let reactors_ref = batch
        .stage(&aethereal_bloomery_reactor::ReactorSet {
            views: BTreeMap::new(),
            reactors: BTreeMap::new(),
            loop_budgets: BTreeMap::new(),
        })
        .expect("stage reactor set");
    let mut programs = BTreeMap::new();
    programs.insert(FixedStr::<64>::try_from_str(TREE_PROGRAMS_KEY).expect("valid key"), programs_blob);
    let release = batch
        .stage(&Release {
            version: ReleaseVersion::new(0, 1, 0),
            source: commit,
            programs,
            screens: BTreeMap::new(),
            reactors: reactors_ref,
        })
        .expect("stage release");
    batch
        .event(&HeadMoved { symbol: RELEASE_HEAD.symbol(), to: release.erase() }, Cause::Seed)
        .expect("stage release head");
    batch.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: commit.erase() }, Cause::Seed).expect("stage main head");

    let bytes = to_bytes(&batch).expect("encode seed batch");
    let handle = harness.put(bytes)?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: handle })?;
    settle_swarm(harness);
    match harness.answer(asked)? {
        Answered::Yes(Appended::Committed { head, .. }) => Ok(head),
        other => Err(Unheard::Program(format!("seed append failed: {other:?}"))),
    }
}

fn read_all_journal_entries(harness: &mut Harness<Headless>) -> Result<Vec<Entry>, Unheard> {
    settle_swarm(harness);
    let journal = harness.root::<Journal>();
    let mut all = Vec::new();
    let mut since = Seq::ZERO;
    loop {
        let asked = harness.ask(journal, &ReadEntries { since, limit: 128 })?;
        harness.settle_blocking();
        let Answered::Yes(EntriesRead::Read { entries, head }) = harness.answer(asked)? else {
            return Err(Unheard::Program(String::from("ReadEntries did not answer")));
        };
        let bytes = harness.read(&entries).expect("entries blob");
        let page = from_bytes::<Vec<Entry>>(bytes, &mut Budget::new(bytes.len().saturating_mul(4).max(65_536)))
            .expect("decode journal entries");
        for entry in page {
            since = since.max(entry.seq);
            all.push(entry);
        }
        if since >= head {
            break;
        }
    }
    Ok(all)
}

fn decoded_events<T: Plain + Kind>(entries: &[Entry]) -> Vec<T> {
    entries
        .iter()
        .filter(|entry| entry.kind_key == T::KEY)
        .map(|entry| from_bytes::<T>(&entry.payload, &mut Budget::new(1 << 20)).expect("decode event"))
        .collect()
}

fn query_director(harness: &mut Harness<Headless>) -> Result<SwarmDirectorSnapshot, Unheard> {
    let director = harness.root::<SwarmDirector>();
    let asked = harness.ask(director, &QuerySwarmDirector)?;
    settle_swarm(harness);
    match harness.answer(asked)? {
        Answered::Yes(snapshot) => Ok(snapshot),
        other @ Answered::No(_) => Err(Unheard::Program(format!("QuerySwarmDirector failed: {other:?}"))),
    }
}

fn call_swarm_tool<T: ToolSpec>(harness: &mut Harness<Headless>, input: &T::Input) -> Result<T::Output, Unheard>
where
    T::Output: Plain,
{
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    settle_swarm(harness);
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        return Err(Unheard::Program(String::from("ListTools did not answer")));
    };
    let blob = harness.put(to_bytes(input).expect("encode tool input"))?;
    let call =
        CallTool { tool: Str::from_static(T::NAME), input: blob, revision: sheets.revision, caller: Caller::Owner };
    let asked = harness.ask(tools, &call)?;
    settle_swarm(harness);
    match harness.answer(asked)? {
        Answered::Yes(Called::Output(output_blob)) => {
            let bytes = harness.read(&output_blob).expect("tool output blob");
            Ok(from_bytes::<T::Output>(bytes, &mut Budget::new(1 << 20)).expect("decode tool output"))
        }
        other => Err(Unheard::Program(format!("tool `{}` failed: {other:?}", T::NAME))),
    }
}

fn permission_request(tool_name: &str) -> PermissionRequest {
    PermissionRequest {
        request_id: RpcId::Number(1),
        session_id: text!("slot"),
        tool_call_id: Some(text!("call-1")),
        name: Some(Str::copy_str(tool_name)),
        title: None,
        raw_input: None,
        options: vec![
            PermissionOption {
                option_id: Str::from_static("allow"),
                name: Str::from_static("Allow"),
                kind: Some(Str::from_static("allow_once")),
            },
            PermissionOption {
                option_id: Str::from_static("deny"),
                name: Str::from_static("Deny"),
                kind: Some(Str::from_static("reject_once")),
            },
        ],
    }
}

#[test]
fn foundry_run_spawns_architect_with_exact_scoped_worker_tool_allowlist() -> Result<(), Unheard> {
    // Catches SwarmDirector failing to register its 6 MCP tools, failing to append SwarmRunStarted/SessionOpened/
    // UserPrompted in FIFO order, or drifting from `aethereal_bloomery_swarm::offered_tools(InfoFence::ScopedWorker)`.
    let (mut harness, _dir) = build_swarm_harness("foundry-start")?;
    let _ = seed_genesis_heads(&mut harness)?;

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    settle_swarm(&mut harness);
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("ListTools must answer");
    };
    let offered_names: Vec<&str> = sheets.tools.iter().map(|sheet| sheet.name.as_str()).collect();
    for expected in [
        <SwarmReadBoard as ToolSpec>::NAME,
        <SwarmPostBoard as ToolSpec>::NAME,
        <SwarmSubmitArtifact as ToolSpec>::NAME,
        <SwarmSubmitVerdict as ToolSpec>::NAME,
        <SwarmProposeSuggestion as ToolSpec>::NAME,
        <SwarmPublishReport as ToolSpec>::NAME,
    ] {
        assert!(offered_names.contains(&expected), "missing registered Swarm tool `{expected}`");
    }

    let director = harness.root::<SwarmDirector>();
    let graph = foundry(text!("ui-widgets"), vec![OracleRef::labeled(text!("cargo xtask check browser"))]);
    let asked = harness.ask(
        director,
        &StartSwarmRun {
            run_id: text!("foundry-1"),
            project_id: text!("pong"),
            goal: text!("Build Lightbox widget"),
            graph,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(asked)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-1") }));

    let entries = read_all_journal_entries(&mut harness)?;
    let started = decoded_events::<SwarmRunStarted>(&entries);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].run_id.as_str(), "foundry-1");

    let expected_session = swarm_slot_session_id("foundry-1", &NodeId::from_static("architect")).expect("session id");
    let opened = decoded_events::<SessionOpened>(&entries);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].session, expected_session);

    let actual_tools: Vec<&str> = opened[0].tools.iter().map(|offer| offer.tool_name.as_str()).collect();
    assert_eq!(actual_tools, expected_session_tool_names(InfoFence::ScopedWorker));

    let offered_tool_names: Vec<_> = opened[0].tools.iter().map(|offer| offer.tool_name.clone()).collect();
    let allow = PermissionDecision::Selected { option_id: Str::from_static("allow") };
    let deny = PermissionDecision::Selected { option_id: Str::from_static("deny") };
    assert_eq!(
        PermissionPolicy::OfferedToolsOnly.decide(
            &permission_request("mcp__bloomery__edit_file"),
            None,
            &offered_tool_names
        ),
        allow
    );
    assert_eq!(
        PermissionPolicy::OfferedToolsOnly.decide(
            &permission_request("mcp__bloomery__swarm_submit_artifact"),
            None,
            &offered_tool_names
        ),
        allow
    );
    assert_eq!(
        PermissionPolicy::OfferedToolsOnly.decide(&permission_request("edit_file"), None, &offered_tool_names),
        deny
    );
    assert_eq!(PermissionPolicy::OfferedToolsOnly.decide(&permission_request("bash"), None, &offered_tool_names), deny);

    let prompts = decoded_events::<UserPrompted>(&entries);
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].session, expected_session);
    assert_eq!(prompts[0].content.as_str(), "Build Lightbox widget");

    let state = harness.state(director)?;
    assert_eq!(state.bound_session_stages.get(&expected_session), Some(&SessionStage::Project(text!("pong"))));

    Ok(())
}

fn submit_atelier_panel_verdicts(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    let judge_1 = call_swarm_tool::<SwarmSubmitVerdict>(
        harness,
        &SwarmSubmitVerdict {
            run_id: text!("atelier-1"),
            gate_id: NodeId::from_static("blind-visual-panel"),
            judge_id: text!("panelist-1"),
            kind: VerdictKind::Pass,
            summary: text!("Silhouette and gaze read cleanly"),
            must_fix: Vec::new(),
            do_not_regress: vec![text!("crisp jawline")],
        },
    )?;
    assert!(!judge_1.quorum_reached);

    let judge_2 = call_swarm_tool::<SwarmSubmitVerdict>(
        harness,
        &SwarmSubmitVerdict {
            run_id: text!("atelier-1"),
            gate_id: NodeId::from_static("blind-visual-panel"),
            judge_id: text!("panelist-2"),
            kind: VerdictKind::TasteFork,
            summary: text!("Warm vs cool rim lighting is a style preference"),
            must_fix: Vec::new(),
            do_not_regress: Vec::new(),
        },
    )?;
    assert!(!judge_2.quorum_reached);

    let judge_3 = call_swarm_tool::<SwarmSubmitVerdict>(
        harness,
        &SwarmSubmitVerdict {
            run_id: text!("atelier-1"),
            gate_id: NodeId::from_static("blind-visual-panel"),
            judge_id: text!("panelist-3"),
            kind: VerdictKind::Pass,
            summary: text!("Proportions match canon"),
            must_fix: Vec::new(),
            do_not_regress: Vec::new(),
        },
    )?;
    assert!(judge_3.quorum_reached);
    Ok(())
}

fn assert_suggestion_dedupe(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    let sug_1 = call_swarm_tool::<SwarmProposeSuggestion>(
        harness,
        &SwarmProposeSuggestion {
            run_id: text!("atelier-1"),
            category: SuggestionCategory::Perf,
            dedupe_key: text!("  Shader-Alloc "),
            title: text!("Reuse uniform scratch buffer"),
            location: text!("shaders/hero.wgsl"),
            rationale: text!("Eliminates per-frame staging allocation"),
        },
    )?;
    let sug_2 = call_swarm_tool::<SwarmProposeSuggestion>(
        harness,
        &SwarmProposeSuggestion {
            run_id: text!("atelier-1"),
            category: SuggestionCategory::Perf,
            dedupe_key: text!("shader-alloc"),
            title: text!("Reuse uniform scratch buffer (v2)"),
            location: text!("shaders/hero.wgsl"),
            rationale: text!("Updated rationale"),
        },
    )?;
    assert!(!sug_1.deduplicated);
    assert!(sug_2.deduplicated);
    assert_eq!(sug_1.suggestion_id, sug_2.suggestion_id);
    Ok(())
}

#[test]
fn tool_round_trips_board_artifact_multipanel_verdict_and_dedupe() -> Result<(), Unheard> {
    // Catches broken MCP tool serialization, missing board pagination, premature multi-panel quorum before all blind
    // judges submit, missing TasteFork auto-raise on panel split, or broken case-insensitive suggestion deduplication.
    let (mut harness, _dir) = build_swarm_harness("tool-round-trips")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();

    let atelier_run = harness.ask(
        director,
        &StartSwarmRun {
            run_id: text!("atelier-1"),
            project_id: text!("hero-lookdev"),
            goal: text!("Portrait turnaround"),
            graph: atelier(text!("assets/hero"), vec![OracleRef::labeled(text!("canon/hero.md"))]),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(atelier_run)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("atelier-1") }));

    let post_1 = call_swarm_tool::<SwarmPostBoard>(
        &mut harness,
        &SwarmPostBoard {
            run_id: text!("atelier-1"),
            kind: text!("handoff"),
            body: text!("Round 1 draft rendered"),
            artifact_digests: Vec::new(),
        },
    )?;
    let post_2 = call_swarm_tool::<SwarmPostBoard>(
        &mut harness,
        &SwarmPostBoard {
            run_id: text!("atelier-1"),
            kind: text!("note"),
            body: text!("Lighting calibrated"),
            artifact_digests: Vec::new(),
        },
    )?;
    assert_eq!(post_1.seq, 1);
    assert_eq!(post_2.seq, 2);

    let slice = call_swarm_tool::<SwarmReadBoard>(
        &mut harness,
        &SwarmReadBoard { run_id: text!("atelier-1"), since_seq: 1, limit: 10 },
    )?;
    assert_eq!(slice.head_seq, 2);
    assert_eq!(slice.posts.len(), 1);
    assert_eq!(slice.posts[0].body.as_str(), "Lighting calibrated");

    let submitted = call_swarm_tool::<SwarmSubmitArtifact>(
        &mut harness,
        &SwarmSubmitArtifact {
            run_id: text!("atelier-1"),
            node_id: NodeId::from_static("lookdev-lane"),
            branch: Some(text!("branch/swarm-atelier-1-lookdev-lane")),
            summary: text!("Hero turnaround v1"),
            artifact_digests: Vec::new(),
        },
    )?;
    assert!(submitted.accepted);

    submit_atelier_panel_verdicts(&mut harness)?;

    let entries = read_all_journal_entries(&mut harness)?;
    let verdicts = decoded_events::<SwarmVerdictRecorded>(&entries);
    assert_eq!(verdicts.len(), 1);
    assert_eq!(verdicts[0].verdict.kind, VerdictKind::TasteFork);
    let forks = decoded_events::<SwarmTasteForkRaised>(&entries);
    assert_eq!(forks.len(), 1);

    let answered_fork = harness.ask(
        director,
        &AnswerSwarmTasteFork {
            run_id: text!("atelier-1"),
            fork_id: forks[0].fork_id.clone(),
            choice: text!("Approve warm rim lighting"),
            approve_advance: true,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(answered_fork)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("atelier-1") }));

    assert_suggestion_dedupe(&mut harness)?;

    let snapshot = query_director(&mut harness)?;
    let atelier_state = snapshot.runs.iter().find(|run| run.run_id.as_str() == "atelier-1").expect("atelier run");
    assert_eq!(atelier_state.open_suggestions, 1);
    assert_eq!(atelier_state.waiting_taste_forks, 0);
    assert_eq!(atelier_state.status, RunStatus::Running);
    Ok(())
}

#[test]
fn council_publish_report_records_board_post_and_completes_run() -> Result<(), Unheard> {
    // Catches broken `swarm_publish_report` board persistence or missing `SwarmRunCompleted` transition on Council.
    let (mut harness, _dir) = build_swarm_harness("council-report")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();

    let council_run = harness.ask(
        director,
        &StartSwarmRun {
            run_id: text!("council-1"),
            project_id: text!("audit"),
            goal: text!("Audit rendering seams"),
            graph: council(vec![OracleRef::labeled(text!("ADR-0056"))]),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(council_run)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("council-1") }));

    let report_ack = call_swarm_tool::<SwarmPublishReport>(
        &mut harness,
        &SwarmPublishReport {
            run_id: text!("council-1"),
            node_id: NodeId::from_static("synthesizer"),
            title: text!("Rendering Seam Audit"),
            body: text!("1. Keep viewport residency automatic."),
        },
    )?;
    assert_eq!(report_ack.seq, 1);

    let final_entries = read_all_journal_entries(&mut harness)?;
    let board_posts = decoded_events::<SwarmBoardPosted>(&final_entries);
    assert!(board_posts.iter().any(|post| post.run_id.as_str() == "council-1" && post.kind.as_str() == "report"));
    let completed = decoded_events::<SwarmRunCompleted>(&final_entries);
    assert!(completed.iter().any(|done| done.run_id.as_str() == "council-1"));

    let final_snapshot = query_director(&mut harness)?;
    let council_state = final_snapshot.runs.iter().find(|run| run.run_id.as_str() == "council-1").expect("council run");
    assert_eq!(council_state.status, RunStatus::Completed);
    Ok(())
}

#[test]
fn resolve_suggestion_promotes_and_dismisses_cleanly() -> Result<(), Unheard> {
    // Catches broken `ResolveSwarmSuggestion` promotion dispatch or dismissed counter accounting.
    let (mut harness, _dir) = build_swarm_harness("resolve-suggestions")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: text!("foundry-sug"),
            project_id: text!("desk"),
            goal: text!("Refine topology layout"),
            graph: foundry(text!("ui-widgets"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-sug") }));

    let sug_promote = call_swarm_tool::<SwarmProposeSuggestion>(
        &mut harness,
        &SwarmProposeSuggestion {
            run_id: text!("foundry-sug"),
            category: SuggestionCategory::Simplify,
            dedupe_key: text!("flatten-hit-test"),
            title: text!("Flatten nested edge hit-test"),
            location: text!("src/graph.rs"),
            rationale: text!("Removes duplicate coordinate walk"),
        },
    )?;
    let sug_dismiss = call_swarm_tool::<SwarmProposeSuggestion>(
        &mut harness,
        &SwarmProposeSuggestion {
            run_id: text!("foundry-sug"),
            category: SuggestionCategory::Boilerplate,
            dedupe_key: text!("nit-rename"),
            title: text!("Rename local temp"),
            location: text!("src/lib.rs"),
            rationale: text!("Minor naming nit"),
        },
    )?;

    let dismiss_ack = harness.ask(
        director,
        &ResolveSwarmSuggestion {
            run_id: text!("foundry-sug"),
            suggestion_id: sug_dismiss.suggestion_id,
            action: SuggestionResolution::Dismissed,
            target_worker: None,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(dismiss_ack)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-sug") }));

    let promote_ack = harness.ask(
        director,
        &ResolveSwarmSuggestion {
            run_id: text!("foundry-sug"),
            suggestion_id: sug_promote.suggestion_id,
            action: SuggestionResolution::Promoted,
            target_worker: Some(NodeId::from_static("builder")),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(promote_ack)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-sug") }));

    let snapshot = query_director(&mut harness)?;
    let run = snapshot.runs.iter().find(|r| r.run_id.as_str() == "foundry-sug").expect("foundry run");
    assert_eq!(run.open_suggestions, 0);
    assert_eq!(run.dismissed_suggestions, 1);

    let builder_session = swarm_slot_session_id("foundry-sug", &NodeId::from_static("builder")).expect("session id");
    let entries = read_all_journal_entries(&mut harness)?;
    let prompts = decoded_events::<UserPrompted>(&entries);
    assert!(
        prompts.iter().any(|prompt| prompt.session == builder_session
            && prompt.content.as_str().contains("Flatten nested edge hit-test"))
    );

    Ok(())
}

#[test]
fn mutate_swarm_graph_applies_safe_immediately_and_defers_in_flight_worker() -> Result<(), Unheard> {
    // Catches non-destructive mutations stalling behind active workers, or destructive mutations mutating an in-flight
    // worker without either deferring to turn completion or cancelling when `interrupt = true`.
    let (mut harness, _dir) = build_swarm_harness("mutate-graph")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: text!("foundry-mut"),
            project_id: text!("engine"),
            goal: text!("Upgrade renderer pass"),
            graph: foundry(text!("render-pass"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-mut") }));

    let extra_watcher = Node {
        id: NodeId::from_static("perf-watcher"),
        stage_id: StageId::from_static("stage-watch"),
        title: text!("Perf Watcher"),
        kind: NodeKind::Watcher { card: code_advisor_watchers(), slot: SlotConfig::local(InfoFence::ReadOnlyWatcher) },
    };
    let immediate = harness.ask(
        director,
        &MutateSwarmGraph {
            run_id: text!("foundry-mut"),
            ops: vec![SwarmGraphOp::AddNode(extra_watcher)],
            interrupt: false,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(immediate)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-mut") }));

    let after_immediate = query_director(&mut harness)?;
    let run = after_immediate.runs.iter().find(|r| r.run_id.as_str() == "foundry-mut").expect("run");
    assert_eq!(run.graph_version, 2);
    assert_eq!(run.pending_mutations, 0);

    let deferred = harness.ask(
        director,
        &MutateSwarmGraph {
            run_id: text!("foundry-mut"),
            ops: vec![SwarmGraphOp::UpdateNodeConfig {
                node: NodeId::from_static("architect"),
                slot: SlotConfig { model: text!("claude-sonnet"), ..SlotConfig::local(InfoFence::ScopedWorker) },
            }],
            interrupt: false,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(deferred)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-mut") }));

    let after_deferred = query_director(&mut harness)?;
    let run_deferred = after_deferred.runs.iter().find(|r| r.run_id.as_str() == "foundry-mut").expect("run");
    assert_eq!(run_deferred.graph_version, 2);
    assert_eq!(run_deferred.pending_mutations, 1);

    let interrupt_mutation = harness.ask(
        director,
        &MutateSwarmGraph {
            run_id: text!("foundry-mut"),
            ops: vec![SwarmGraphOp::UpdateNodeConfig {
                node: NodeId::from_static("architect"),
                slot: SlotConfig { model: text!("claude-opus"), ..SlotConfig::local(InfoFence::ScopedWorker) },
            }],
            interrupt: true,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(
        harness.answer(interrupt_mutation)?,
        Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-mut") })
    );

    let arch_session = swarm_slot_session_id("foundry-mut", &NodeId::from_static("architect")).expect("session id");
    let entries = read_all_journal_entries(&mut harness)?;
    let cancellations = decoded_events::<SessionCancelled>(&entries);
    assert!(cancellations.iter().any(|cancel| cancel.session == arch_session));

    Ok(())
}

#[test]
fn pause_swarm_run_hibernates_active_slots_without_cancelling() -> Result<(), Unheard> {
    // Catches `PauseSwarmRun` cancelling durable sessions instead of sending `HibernateSession`, or failing to restore
    // `RunStatus::Running` on `ResumeSwarmRun` and cancelling on `StopSwarmRun`.
    let (mut harness, _dir) = build_swarm_harness("pause-hibernate")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: text!("foundry-pause"),
            project_id: text!("pong"),
            goal: text!("Tune paddle physics"),
            graph: foundry(text!("pong-core"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-pause") }));

    let paused = harness
        .ask(director, &PauseSwarmRun { run_id: text!("foundry-pause"), reason: PauseReason::OwnerRequested })?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(paused)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-pause") }));

    let arch_session = swarm_slot_session_id("foundry-pause", &NodeId::from_static("architect")).expect("session id");
    let snapshot = query_director(&mut harness)?;
    let run = snapshot.runs.iter().find(|r| r.run_id.as_str() == "foundry-pause").expect("run");
    assert_eq!(run.status, RunStatus::Paused(PauseReason::OwnerRequested));
    assert!(snapshot.hibernated_sessions.contains(&arch_session));
    assert!(snapshot.cancelled_sessions.is_empty());

    let entries = read_all_journal_entries(&mut harness)?;
    assert_eq!(decoded_events::<SwarmRunPaused>(&entries).len(), 1);
    assert!(decoded_events::<SessionCancelled>(&entries).is_empty());

    let resumed = harness.ask(director, &ResumeSwarmRun { run_id: text!("foundry-pause") })?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(resumed)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-pause") }));

    let resumed_snapshot = query_director(&mut harness)?;
    let resumed_run = resumed_snapshot.runs.iter().find(|r| r.run_id.as_str() == "foundry-pause").expect("run");
    assert_eq!(resumed_run.status, RunStatus::Running);

    let stopped =
        harness.ask(director, &StopSwarmRun { run_id: text!("foundry-pause"), summary: text!("Stopped by owner") })?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(stopped)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("foundry-pause") }));

    let final_entries = read_all_journal_entries(&mut harness)?;
    let cancellations = decoded_events::<SessionCancelled>(&final_entries);
    assert!(cancellations.iter().any(|cancel| cancel.session == arch_session));

    Ok(())
}

fn advance_main_head_cas(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    settle_swarm(harness);
    let journal = harness.root::<Journal>();
    let head_query = harness.ask(journal, &GetHead)?;
    harness.settle_blocking();
    let Answered::Yes(HeadIs { head: mut expect_head }) = harness.answer(head_query)? else {
        panic!("GetHead must answer");
    };
    let mut head_batch = Batch::new();
    let tree = head_batch.stage(&Tree::new(BTreeMap::new())).expect("stage tree");
    let commit = head_batch
        .stage(&Commit { parents: Vec::new(), tree, message: Str::from_static("canonical advance"), author: None })
        .expect("stage commit");
    head_batch
        .event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: commit.erase() }, Cause::Seed)
        .expect("stage main head move");
    let encoded_head = to_bytes(&head_batch).expect("encode batch");
    let mut committed = false;
    for _ in 0..8 {
        let head_blob = harness.put(encoded_head.clone())?;
        let head_asked = harness.ask(journal, &Append { expect_head, batch: head_blob })?;
        settle_swarm(harness);
        match harness.answer(head_asked)? {
            Answered::Yes(Appended::Committed { .. }) => {
                committed = true;
                break;
            }
            Answered::Yes(Appended::HeadMoved { actual }) => {
                expect_head = actual;
            }
            other => panic!("unexpected Append reply: {other:?}"),
        }
    }
    assert!(committed, "MAIN_SOURCE HeadMoved batch must commit");
    settle_swarm(harness);
    Ok(())
}

fn assert_permission_fence(opened: &SessionOpened, fence: InfoFence, allowed_tool: &str, forbidden: &[&str]) {
    let actual: Vec<&str> = opened.tools.iter().map(|offer| offer.tool_name.as_str()).collect();
    assert_eq!(actual, expected_session_tool_names(fence));
    let offered_names: Vec<_> = opened.tools.iter().map(|offer| offer.tool_name.clone()).collect();
    let allow = PermissionDecision::Selected { option_id: Str::from_static("allow") };
    let deny = PermissionDecision::Selected { option_id: Str::from_static("deny") };
    for tool in forbidden {
        assert_eq!(
            PermissionPolicy::OfferedToolsOnly.decide(&permission_request(tool), None, &offered_names),
            deny,
            "{fence:?} must deny `{tool}`"
        );
    }
    assert_eq!(
        PermissionPolicy::OfferedToolsOnly.decide(&permission_request(allowed_tool), None, &offered_names),
        allow,
        "{fence:?} must allow `{allowed_tool}`"
    );
}

#[test]
fn visual_only_and_read_only_watcher_enforce_strict_tool_fences() -> Result<(), Unheard> {
    // Catches source or write tools leaking into blind `VisualOnly` evaluators or `ReadOnlyWatcher` sessions, or
    // mutable live project stage tools leaking past `SessionStage::Unscoped`.
    let (mut harness, _dir) = build_swarm_harness("fence-enforcement")?;
    let _head = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: text!("atelier-fence"),
            project_id: text!("sculpt"),
            goal: text!("Evaluate sculpt turnaround"),
            graph: atelier(text!("assets/sculpt"), vec![OracleRef::labeled(text!("refs/sheet.png"))]),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: text!("atelier-fence") }));

    let _ = call_swarm_tool::<SwarmSubmitArtifact>(
        &mut harness,
        &SwarmSubmitArtifact {
            run_id: text!("atelier-fence"),
            node_id: NodeId::from_static("lookdev-lane"),
            branch: Some(text!("branch/swarm-atelier-fence-lookdev-lane")),
            summary: text!("Rendered 3 views"),
            artifact_digests: Vec::new(),
        },
    )?;

    advance_main_head_cas(&mut harness)?;

    let visual_session =
        swarm_slot_session_id("atelier-fence", &NodeId::from_static("blind-visual-panel")).expect("session");
    let watcher_session =
        swarm_slot_session_id("atelier-fence", &NodeId::from_static("budget-watcher")).expect("session");

    let entries = read_all_journal_entries(&mut harness)?;
    let opened = decoded_events::<SessionOpened>(&entries);
    let visual_opened = opened.iter().find(|item| item.session == visual_session).expect("visual-gate SessionOpened");
    let watcher_opened = opened.iter().find(|item| item.session == watcher_session).expect("watcher SessionOpened");

    assert!(visual_opened.slots.is_empty(), "VisualOnly evaluator must not declare a source workspace slot");
    assert_permission_fence(
        visual_opened,
        InfoFence::VisualOnly,
        "mcp__bloomery__swarm_submit_verdict",
        &[
            "mcp__bloomery__read_file",
            "mcp__bloomery__edit_file",
            "mcp__bloomery__search_tree",
            "mcp__bloomery__commit_workspace",
            "mcp__bloomery__submit_patch",
        ],
    );
    assert_permission_fence(
        watcher_opened,
        InfoFence::ReadOnlyWatcher,
        "mcp__bloomery__swarm_propose_suggestion",
        &[
            "mcp__bloomery__edit_file",
            "mcp__bloomery__commit_workspace",
            "mcp__bloomery__submit_patch",
            "mcp__bloomery__swarm_post_board",
            "mcp__bloomery__swarm_submit_artifact",
        ],
    );

    let director_state = harness.state(director)?;
    assert_eq!(director_state.bound_session_stages.get(&visual_session), Some(&SessionStage::Unscoped));
    assert_eq!(director_state.bound_session_stages.get(&watcher_session), Some(&SessionStage::Unscoped));

    Ok(())
}

fn read_stage_snapshot(harness: &mut Harness<Headless>) -> Result<aethereal_bloomery_stage::StageHubSnapshot, Unheard> {
    let bus = harness.root::<StageBus>();
    let asked = harness.ask(bus, &ReadStageSnapshot)?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(snapshot) => Ok(snapshot),
        other @ Answered::No(_) => Err(Unheard::Program(format!("ReadStageSnapshot failed: {other:?}"))),
    }
}

#[test]
fn stage_bus_swarm_bridge_launch_pause_resume_directive_gate_suggestion_and_stop() -> Result<(), Unheard> {
    // Catches broken StageBus <-> SwarmDirector wiring for Launch, Pause, Resume, PostDirective, InjectExpertGate,
    // ResolveSuggestion, ArchiveRun/UnarchiveRun, and Stop, or missing StageSwarmSnapshot republication.
    let (mut harness, _dir) = build_swarm_harness("stage-bus-bridge")?;
    seed_genesis_heads(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Before Launch, StageBus holds zero swarms (lazy DraftSwarmTab allocates zero sessions).
    let before = read_stage_snapshot(&mut harness)?;
    assert!(before.swarm.runs.is_empty(), "zero swarm runs must exist before Launch");

    // 1. Launch via StageBusCommand::Swarm -> SwarmDirector starts real run & publishes StageSwarmSnapshot.
    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::Launch {
            project_id: Str::from_static("pong"),
            blueprint: aethereal_bloomery_swarm::SwarmBlueprint::Foundry,
            title: Str::from_static("Pong Polish"),
            goal: Str::from_static("Tighten paddle physics and add audio"),
            branch: Str::from_static("engine/main"),
        }),
    )?;
    settle_swarm(&mut harness);

    let after_launch = read_stage_snapshot(&mut harness)?;
    assert_eq!(after_launch.swarm.runs.len(), 1, "Launch must publish one active swarm run onto StageBus");
    let run = &after_launch.swarm.runs[0];
    let run_id = run.run_id.clone();
    assert_eq!(run.project_id.as_str(), "pong");
    assert_eq!(run.title.as_str(), "Pong Polish");
    assert_eq!(run.status, StageSwarmStatus::Running);
    assert_eq!(after_launch.swarm.active_count_for_project("pong"), 1);

    // 2. Pause -> Resume via StageBusCommand::Swarm.
    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::Pause { run_id: run_id.clone() }))?;
    settle_swarm(&mut harness);
    let paused_snap = read_stage_snapshot(&mut harness)?;
    assert_eq!(paused_snap.swarm.runs[0].status, StageSwarmStatus::Paused, "Pause must project Paused status");

    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::Resume { run_id: run_id.clone() }))?;
    settle_swarm(&mut harness);
    let resumed_snap = read_stage_snapshot(&mut harness)?;
    assert_eq!(resumed_snap.swarm.runs[0].status, StageSwarmStatus::Running, "Resume must project Running status");

    // 3. PostDirective -> appears on Board stream in StageSwarmSnapshot.
    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::PostDirective {
            run_id: run_id.clone(),
            target_node: None,
            message: Str::from_static("Keep frame budget under 1.0ms"),
        }),
    )?;
    settle_swarm(&mut harness);
    let board_snap = read_stage_snapshot(&mut harness)?;
    assert!(
        board_snap.swarm.runs[0].board.iter().any(|post| post.body.as_str().contains("Keep frame budget under 1.0ms")),
        "Owner directive must appear in StageSwarmSnapshot board stream",
    );

    // 4. InjectExpertGate -> live topology mutation increments graph_version & inserts new ExpertGate node.
    let before_version = board_snap.swarm.runs[0].graph_version;
    let worker_node = board_snap.swarm.runs[0]
        .nodes
        .iter()
        .find(|node| node.kind == StageSwarmNodeKind::Worker && node.id.as_str() == "builder")
        .or_else(|| board_snap.swarm.runs[0].nodes.iter().find(|node| node.kind == StageSwarmNodeKind::Worker))
        .expect("foundry graph has a worker node");
    let worker_stage_id = worker_node.stage_id.clone();
    let worker_node_id = worker_node.id.clone();
    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::InjectExpertGate {
            run_id: run_id.clone(),
            stage_id: worker_stage_id,
            after_node: worker_node_id,
            role: Str::from_static("Pixel-Parity Gate"),
        }),
    )?;
    settle_swarm(&mut harness);
    let gate_snap = read_stage_snapshot(&mut harness)?;
    assert!(
        gate_snap.swarm.runs[0].graph_version > before_version,
        "InjectExpertGate must advance graph_version via SwarmGraphMutated",
    );
    assert!(
        gate_snap.swarm.runs[0]
            .nodes
            .iter()
            .any(|node| node.kind == StageSwarmNodeKind::ExpertGate && node.title.as_str().contains("Parity Gate")),
        "Injected ExpertGate must appear in projected topology nodes",
    );

    verify_stage_bus_suggestions_archive_and_stop(&mut harness, bus, run_id)
}

fn verify_stage_bus_suggestions_archive_and_stop(
    harness: &mut Harness<Headless>,
    bus: ActorRef<StageBus>,
    run_id: Str,
) -> Result<(), Unheard> {
    // 5. Propose two suggestions via MCP tool, then Promote one and Dismiss the other via StageBusCommand::Swarm.
    let ack_a = call_swarm_tool::<SwarmProposeSuggestion>(
        harness,
        &SwarmProposeSuggestion {
            run_id: run_id.clone(),
            category: SuggestionCategory::Perf,
            dedupe_key: Str::from_static("hot-loop-alloc"),
            title: Str::from_static("Hoist Vec allocation out of render loop"),
            location: Str::from_static("src/render.rs:42"),
            rationale: Str::from_static("Avoids per-frame heap allocation"),
        },
    )?;
    let ack_b = call_swarm_tool::<SwarmProposeSuggestion>(
        harness,
        &SwarmProposeSuggestion {
            run_id: run_id.clone(),
            category: SuggestionCategory::Simplify,
            dedupe_key: Str::from_static("unused-helper"),
            title: Str::from_static("Inline single-call helper"),
            location: Str::from_static("src/util.rs:12"),
            rationale: Str::from_static("Removes indirection"),
        },
    )?;
    settle_swarm(harness);

    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::ResolveSuggestion {
            run_id: run_id.clone(),
            suggestion_id: ack_a.suggestion_id,
            resolution: SuggestionResolution::Promoted,
        }),
    )?;
    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::ResolveSuggestion {
            run_id: run_id.clone(),
            suggestion_id: ack_b.suggestion_id,
            resolution: SuggestionResolution::Dismissed,
        }),
    )?;
    settle_swarm(harness);
    let sug_snap = read_stage_snapshot(harness)?;
    assert_eq!(sug_snap.swarm.runs[0].open_suggestion_count(), 0);
    assert_eq!(sug_snap.swarm.runs[0].dismissed_suggestion_count(), 1);

    // 6. Archive -> Unarchive -> Stop via StageBusCommand::Swarm.
    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::ArchiveRun { run_id: run_id.clone() }))?;
    settle_swarm(harness);
    let archived_snap = read_stage_snapshot(harness)?;
    assert_eq!(archived_snap.swarm.archived_count_for_project("pong"), 1);
    assert_eq!(archived_snap.swarm.active_count_for_project("pong"), 0);

    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::UnarchiveRun { run_id: run_id.clone() }))?;
    settle_swarm(harness);
    let unarchived_snap = read_stage_snapshot(harness)?;
    assert_eq!(unarchived_snap.swarm.archived_count_for_project("pong"), 0);
    assert_eq!(unarchived_snap.swarm.active_count_for_project("pong"), 1);

    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::Stop { run_id }))?;
    settle_swarm(harness);
    let stopped_snap = read_stage_snapshot(harness)?;
    assert_eq!(stopped_snap.swarm.runs[0].status, StageSwarmStatus::Completed, "Stop must complete the swarm run");
    assert_eq!(stopped_snap.swarm.active_count_for_project("pong"), 0);
    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn source_tools_diff_branch_inspects_swarm_branch_read_only_without_mutating_main() -> Result<(), Unheard> {
    // Catches `diff_branch` mutating `engine/main` or failing to compute read-only added/modified unified diffs
    // against `engine/main` for an isolated `branch/swarm-*` branch.
    use crate::runtime::SourceTools;
    use crate::runtime::release::bundled_views_wasm;
    use aethereal_bloomery_journal::{Head, Symbol};
    use aethereal_bloomery_reactor::{ReactorSet, ReactorSettings, Reactors, View as _, ViewRef};
    use aethereal_bloomery_tree::{Name, Node as TreeNode};
    use aethereal_bloomery_views::{ACTIVE_REACTORS, BranchView};
    use aethereal_chassis_headless::FileRoots;
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_files::Files;
    use aethereal_library::Library;
    use aethereal_substrate::EngineSettings;
    use aethereal_tools::Toolbox;
    use std::sync::Arc;

    let dir = TempSwarmDir::new("diff-branch-readonly");
    let journal_cfg = JournalSettings {
        root: dir.0.join("journal").display().to_string(),
        most_artifact_bytes: 1 << 26,
        ..JournalSettings::default()
    };
    let reactors_cfg = ReactorSettings {
        view_snapshot_dir: dir.0.join("snapshots").display().to_string(),
        ..ReactorSettings::default()
    };
    let at = |name: &str| dir.0.join(name).display().to_string();
    let roots = FileRoots { assets: at("assets"), save: at("save"), code: at("code"), cache: at("cache"), readers: 2 };

    let mut harness = Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .with_guests(Arc::new(Runtime::default()))
            .root_with::<Files>(roots)
            .root::<Library>()
            .root_with::<Journal>(journal_cfg)
            .root_with::<Reactors>(reactors_cfg)
            .root::<Tools>()
            .root::<Toolbox<(SourceTools,), Tools>>(),
    )?;

    let views_bytes = bundled_views_wasm().expect("bundled views wasm present");
    let journal = harness.root::<Journal>();

    // Stage BranchView + engine/main commit + isolated branch/swarm-1-worker commit.
    let mut batch = Batch::new();
    let views_blob = batch.stage(&Blob(views_bytes.to_vec()))?;
    let mut set = ReactorSet::default();
    set.views.insert(BranchView::NAME, ViewRef { bundle: views_blob, name: BranchView::NAME });
    let set_ref = batch.stage(&set)?;
    batch.event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed)?;

    let main_lib = batch.stage(&Blob(
        b"pub fn speed() -> u32 { 4 }
"
        .to_vec(),
    ))?;
    let main_tree = batch
        .stage(&Tree::new(BTreeMap::from([(Name::parse("lib.rs").expect("valid name"), TreeNode::File(main_lib))])))?;
    let main_commit = batch.stage(&Commit {
        tree: main_tree,
        parents: Vec::new(),
        message: Str::from_static("main"),
        author: Some(Str::from_static("owner")),
    })?;
    batch.event(&MAIN_SOURCE.move_to(main_commit).into_event(), Cause::Seed)?;

    let swarm_lib = batch.stage(&Blob(
        b"pub fn speed() -> u32 { 8 }
"
        .to_vec(),
    ))?;
    let swarm_extra = batch.stage(&Blob(
        b"pub fn boost() -> bool { true }
"
        .to_vec(),
    ))?;
    let swarm_tree = batch.stage(&Tree::new(BTreeMap::from([
        (Name::parse("lib.rs").expect("valid name"), TreeNode::File(swarm_lib)),
        (Name::parse("swarm.rs").expect("valid name"), TreeNode::File(swarm_extra)),
    ])))?;
    let swarm_commit = batch.stage(&Commit {
        tree: swarm_tree,
        parents: vec![main_commit],
        message: Str::from_static("swarm worker commit"),
        author: Some(Str::from_static("swarm")),
    })?;
    let swarm_head = Symbol::new("branch/swarm-1-worker");
    batch.event(&Head::<Commit>::new(swarm_head).move_to(swarm_commit).into_event(), Cause::Seed)?;

    let head_before = {
        let ask = harness.ask(journal, &GetHead)?;
        let Answered::Yes(HeadIs { head }) = harness.answer(ask)? else {
            panic!("GetHead failed");
        };
        let bytes = harness.put(to_bytes(&batch)?)?;
        let app = harness.ask(journal, &Append { expect_head: head, batch: bytes })?;
        let Answered::Yes(Appended::Committed { head: committed, .. }) = harness.answer(app)? else {
            panic!("Append failed");
        };
        committed
    };

    assert_diff_branch_output_and_readonly(&mut harness, head_before)
}

#[cfg(feature = "bundled")]
fn assert_diff_branch_output_and_readonly(harness: &mut Harness<Headless>, head_before: Seq) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    // Wait until BranchView has folded both heads and `diff_branch` answers cleanly.
    let tools = harness.root::<Tools>();
    let diff = harness.wait_until(|harness| {
        let listed = harness.ask(tools, &ListTools)?;
        let Answered::Yes(sheets) = harness.answer(listed)? else {
            return Ok(None);
        };
        if !sheets.tools.iter().any(|sheet| sheet.name.as_str() == <DiffBranch as ToolSpec>::NAME) {
            return Ok(None);
        }
        let req = DiffBranch { branch: Str::from_static("branch/swarm-1-worker"), base: None };
        let input = harness.put(to_bytes(&req)?)?;
        let asked = harness.ask(
            tools,
            &CallTool {
                tool: Str::from_static(<DiffBranch as ToolSpec>::NAME),
                revision: sheets.revision,
                input,
                caller: Caller::Owner,
            },
        )?;
        let Answered::Yes(called) = harness.answer(asked)? else {
            return Ok(None);
        };
        match called {
            Called::Output(bytes) => {
                let decoded: aethereal_bloomery_stage::BranchDiff =
                    from_bytes(harness.read(&bytes).expect("diff_branch output bytes"), &mut Budget::new(1 << 20))?;
                Ok(Some(decoded))
            }
            Called::Refused(_) | Called::Image { .. } => Ok(None),
        }
    })?;

    assert_eq!(diff.branch.as_str(), "branch/swarm-1-worker");
    assert_eq!(diff.base.as_str(), "engine/main");
    assert_eq!(diff.files.len(), 2, "expected modified lib.rs + added swarm.rs");
    assert_eq!(diff.files[0].path.as_str(), "lib.rs");
    assert_eq!(diff.files[0].status, BranchDiffStatus::Modified);
    assert_eq!(diff.files[0].added_lines, 1);
    assert_eq!(diff.files[0].removed_lines, 1);
    assert_eq!(diff.files[1].path.as_str(), "swarm.rs");
    assert_eq!(diff.files[1].status, BranchDiffStatus::Added);
    assert_eq!(diff.files[1].added_lines, 1);

    // Verify journal head did NOT move at all (strictly read-only inspection, engine/main untouched).
    let head_after_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head: head_after }) = harness.answer(head_after_ask)? else {
        panic!("GetHead failed");
    };
    assert_eq!(head_after, head_before, "diff_branch must be strictly read-only and never append to Journal");
    Ok(())
}
