//! Deterministic actor-harness tests for [`SwarmDirector`]: role-fenced `InfoFence` ACP session spawning,
//! all six Swarm MCP tool round-trips, multi-panel verdict aggregation, suggestion deduplication & resolution,
//! safe immediate and deferred live graph mutations, and `PauseSwarmRun` (`HibernateSession`) vs `StopSwarmRun`.

use super::{
    AnswerSwarmTasteFork, AppendState, MutateSwarmGraph, PauseSwarmRun, QuerySwarmDirector, ResolveSwarmSuggestion,
    ResumeSwarmRun, ScanState, StartSwarmRun, StopSwarmRun, SwarmCommandAck, SwarmDirector, SwarmDirectorSnapshot,
    expected_session_tool_names, swarm_slot_session_id,
};
use crate::runtime::release::bundled_programs_wasm;
use aethereal_acp::protocol::{PermissionDecision, PermissionOption, PermissionRequest, RpcId};
use aethereal_acp::{Acp, AcpSettings};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_acp::{PermissionPolicy, SessionStage};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, HeadMoved, HeadRef, Journal,
    JournalSettings, ProjectId, ReadEntries, Ref, Seq, StageId as WorkspaceStageId, SwarmRunId,
};
use aethereal_bloomery_llm::{
    MediaRef, MediaType, SessionCancelled, SessionId, SessionOpened, ToolCallInput, ToolCallSettled, ToolName,
    UserPrompted,
};
use aethereal_bloomery_programs::{
    SwarmPostBoard, SwarmProposeSuggestion, SwarmPublishReport, SwarmReadBoard, SwarmSubmitArtifact, SwarmSubmitVerdict,
};
use aethereal_bloomery_stage::{
    BranchDiffStatus, DiffBranch, ReadStageSnapshot, StageBus, StageBusCommand, StageSwarmAction, StageSwarmNodeKind,
    StageSwarmStatus,
};
use aethereal_bloomery_swarm::{
    InfoFence, Node, NodeId, NodeKind, OracleRef, OracleThreshold, PauseReason, RunStatus, SlotConfig, StageId,
    SuggestionCategory, SuggestionResolution, SwarmBoardPosted, SwarmGraphOp, SwarmRunCompleted, SwarmRunPaused,
    SwarmRunStarted, SwarmSlotKey, SwarmTasteForkRaised, SwarmVerdictRecorded, TasteForkId, VerdictKind, atelier,
    code_advisor_watchers, council, foundry,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{MAIN_SOURCE, RELEASE_HEAD, Release, ReleaseVersion, TREE_PROGRAMS_KEY};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::Digest;
use aethereal_data::{Budget, FixedStr, Kind, Plain, Str, from_bytes, text, to_bytes};
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_substrate::Host as _;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_tools::{CallTool, Called, Caller, ListTools, ToolSpec, Tools};
use std::collections::BTreeMap;
use std::env::temp_dir;
use std::fs;
use std::path::Path;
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
            .root_by::<crate::host::NativeJournal>(journal)
            .root_by_default::<crate::host::NativeDriver>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by_default::<crate::host::NativeAcpSessions>()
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
    let programs_bytes = bundled_programs_wasm().map_or_else(|| b"swarm-programs".to_vec(), <[u8]>::to_vec);
    let programs_blob = batch.stage(&Blob(programs_bytes)).expect("stage programs blob");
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
            run_id: SwarmRunId::new(22),
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
            goal: text!("Build Lightbox widget"),
            graph,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(asked)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(22) }));

    let entries = read_all_journal_entries(&mut harness)?;
    let started = decoded_events::<SwarmRunStarted>(&entries);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].run_id, SwarmRunId::new(22));

    let expected_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(22), NodeId::from_static("architect")))
            .expect("session id");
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
    assert_eq!(state.bound_session_stages.get(&expected_session), Some(&SessionStage::Project(ProjectId::new(1))));

    Ok(())
}

fn submit_atelier_panel_verdicts(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    let judge_1 = call_swarm_tool::<SwarmSubmitVerdict>(
        harness,
        &SwarmSubmitVerdict {
            run_id: SwarmRunId::new(23),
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
            run_id: SwarmRunId::new(23),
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
            run_id: SwarmRunId::new(23),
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
            run_id: SwarmRunId::new(23),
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
            run_id: SwarmRunId::new(23),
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
            run_id: SwarmRunId::new(23),
            stage: WorkspaceStageId::Project(ProjectId::new(57)),
            goal: text!("Portrait turnaround"),
            graph: atelier(text!("assets/hero"), vec![OracleRef::labeled(text!("canon/hero.md"))]),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(atelier_run)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(23) }));

    let post_1 = call_swarm_tool::<SwarmPostBoard>(
        &mut harness,
        &SwarmPostBoard {
            run_id: SwarmRunId::new(23),
            kind: text!("handoff"),
            body: text!("Round 1 draft rendered"),
            artifact_digests: Vec::new(),
        },
    )?;
    let post_2 = call_swarm_tool::<SwarmPostBoard>(
        &mut harness,
        &SwarmPostBoard {
            run_id: SwarmRunId::new(23),
            kind: text!("note"),
            body: text!("Lighting calibrated"),
            artifact_digests: Vec::new(),
        },
    )?;
    assert_eq!(post_1.seq, 1);
    assert_eq!(post_2.seq, 2);

    let slice = call_swarm_tool::<SwarmReadBoard>(
        &mut harness,
        &SwarmReadBoard { run_id: SwarmRunId::new(23), since_seq: 1, limit: 10 },
    )?;
    assert_eq!(slice.head_seq, 2);
    assert_eq!(slice.posts.len(), 1);
    assert_eq!(slice.posts[0].body.as_str(), "Lighting calibrated");

    let submitted = call_swarm_tool::<SwarmSubmitArtifact>(
        &mut harness,
        &SwarmSubmitArtifact {
            run_id: SwarmRunId::new(23),
            node_id: NodeId::from_static("lookdev-lane"),
            branch: Some(HeadRef::Branch(Str::from_static("swarm-atelier-1-lookdev-lane"))),
            summary: text!("Hero turnaround v1"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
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
            run_id: SwarmRunId::new(23),
            fork_id: forks[0].fork_id.clone(),
            choice: text!("Approve warm rim lighting"),
            approve_advance: true,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(
        harness.answer(answered_fork)?,
        Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(23) })
    );

    assert_suggestion_dedupe(&mut harness)?;

    let snapshot = query_director(&mut harness)?;
    let atelier_state = snapshot.runs.iter().find(|run| run.run_id == SwarmRunId::new(23)).expect("atelier run");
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
            run_id: SwarmRunId::new(24),
            stage: WorkspaceStageId::Project(ProjectId::new(58)),
            goal: text!("Audit rendering seams"),
            graph: council(vec![OracleRef::labeled(text!("ADR-0056"))]),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(council_run)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(24) }));

    let report_ack = call_swarm_tool::<SwarmPublishReport>(
        &mut harness,
        &SwarmPublishReport {
            run_id: SwarmRunId::new(24),
            node_id: NodeId::from_static("synthesizer"),
            title: text!("Rendering Seam Audit"),
            body: text!("1. Keep viewport residency automatic."),
        },
    )?;
    assert_eq!(report_ack.seq, 1);

    let final_entries = read_all_journal_entries(&mut harness)?;
    let board_posts = decoded_events::<SwarmBoardPosted>(&final_entries);
    assert!(board_posts.iter().any(|post| post.run_id == SwarmRunId::new(24) && post.kind.as_str() == "report"));
    let completed = decoded_events::<SwarmRunCompleted>(&final_entries);
    assert!(completed.iter().any(|done| done.run_id == SwarmRunId::new(24)));

    let final_snapshot = query_director(&mut harness)?;
    let council_state = final_snapshot.runs.iter().find(|run| run.run_id == SwarmRunId::new(24)).expect("council run");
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
            run_id: SwarmRunId::new(25),
            stage: WorkspaceStageId::Project(ProjectId::new(59)),
            goal: text!("Refine topology layout"),
            graph: foundry(text!("ui-widgets"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(25) }));

    let sug_promote = call_swarm_tool::<SwarmProposeSuggestion>(
        &mut harness,
        &SwarmProposeSuggestion {
            run_id: SwarmRunId::new(25),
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
            run_id: SwarmRunId::new(25),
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
            run_id: SwarmRunId::new(25),
            suggestion_id: sug_dismiss.suggestion_id,
            action: SuggestionResolution::Dismissed,
            target_worker: None,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(dismiss_ack)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(25) }));

    let promote_ack = harness.ask(
        director,
        &ResolveSwarmSuggestion {
            run_id: SwarmRunId::new(25),
            suggestion_id: sug_promote.suggestion_id,
            action: SuggestionResolution::Promoted,
            target_worker: Some(NodeId::from_static("builder")),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(promote_ack)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(25) }));

    let snapshot = query_director(&mut harness)?;
    let run = snapshot.runs.iter().find(|r| r.run_id == SwarmRunId::new(25)).expect("foundry run");
    assert_eq!(run.open_suggestions, 0);
    assert_eq!(run.dismissed_suggestions, 1);

    let builder_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(25), NodeId::from_static("builder")))
            .expect("session id");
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
            run_id: SwarmRunId::new(26),
            stage: WorkspaceStageId::Project(ProjectId::new(60)),
            goal: text!("Upgrade renderer pass"),
            graph: foundry(text!("render-pass"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(26) }));

    let extra_watcher = Node {
        id: NodeId::from_static("perf-watcher"),
        stage_id: StageId::from_static("stage-watch"),
        title: text!("Perf Watcher"),
        kind: NodeKind::Watcher { card: code_advisor_watchers(), slot: SlotConfig::local(InfoFence::ReadOnlyWatcher) },
    };
    let immediate = harness.ask(
        director,
        &MutateSwarmGraph {
            run_id: SwarmRunId::new(26),
            ops: vec![SwarmGraphOp::AddNode(extra_watcher)],
            interrupt: false,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(immediate)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(26) }));

    let after_immediate = query_director(&mut harness)?;
    let run = after_immediate.runs.iter().find(|r| r.run_id == SwarmRunId::new(26)).expect("run");
    assert_eq!(run.graph_version, 2);
    assert_eq!(run.pending_mutations, 0);

    let deferred = harness.ask(
        director,
        &MutateSwarmGraph {
            run_id: SwarmRunId::new(26),
            ops: vec![SwarmGraphOp::UpdateNodeConfig {
                node: NodeId::from_static("architect"),
                slot: SlotConfig { model: text!("claude-sonnet"), ..SlotConfig::local(InfoFence::ScopedWorker) },
            }],
            interrupt: false,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(deferred)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(26) }));

    let after_deferred = query_director(&mut harness)?;
    let run_deferred = after_deferred.runs.iter().find(|r| r.run_id == SwarmRunId::new(26)).expect("run");
    assert_eq!(run_deferred.graph_version, 2);
    assert_eq!(run_deferred.pending_mutations, 1);

    let interrupt_mutation = harness.ask(
        director,
        &MutateSwarmGraph {
            run_id: SwarmRunId::new(26),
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
        Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(26) })
    );

    let arch_session = swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(26), NodeId::from_static("architect")))
        .expect("session id");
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
            run_id: SwarmRunId::new(27),
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
            goal: text!("Tune paddle physics"),
            graph: foundry(text!("pong-core"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(27) }));

    let paused =
        harness.ask(director, &PauseSwarmRun { run_id: SwarmRunId::new(27), reason: PauseReason::OwnerRequested })?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(paused)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(27) }));

    let arch_session = swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(27), NodeId::from_static("architect")))
        .expect("session id");
    let snapshot = query_director(&mut harness)?;
    let run = snapshot.runs.iter().find(|r| r.run_id == SwarmRunId::new(27)).expect("run");
    assert_eq!(run.status, RunStatus::Paused(PauseReason::OwnerRequested));
    assert!(snapshot.hibernated_sessions.contains(&arch_session));
    assert!(snapshot.cancelled_sessions.is_empty());

    let entries = read_all_journal_entries(&mut harness)?;
    assert_eq!(decoded_events::<SwarmRunPaused>(&entries).len(), 1);
    assert!(decoded_events::<SessionCancelled>(&entries).is_empty());

    let resumed = harness.ask(director, &ResumeSwarmRun { run_id: SwarmRunId::new(27) })?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(resumed)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(27) }));

    let resumed_snapshot = query_director(&mut harness)?;
    let resumed_run = resumed_snapshot.runs.iter().find(|r| r.run_id == SwarmRunId::new(27)).expect("run");
    assert_eq!(resumed_run.status, RunStatus::Running);

    let stopped =
        harness.ask(director, &StopSwarmRun { run_id: SwarmRunId::new(27), summary: text!("Stopped by owner") })?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(stopped)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(27) }));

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
            run_id: SwarmRunId::new(28),
            stage: WorkspaceStageId::Project(ProjectId::new(10)),
            goal: text!("Evaluate sculpt turnaround"),
            graph: atelier(text!("assets/sculpt"), vec![OracleRef::labeled(text!("refs/sheet.png"))]),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(28) }));

    let _ = call_swarm_tool::<SwarmSubmitArtifact>(
        &mut harness,
        &SwarmSubmitArtifact {
            run_id: SwarmRunId::new(28),
            node_id: NodeId::from_static("lookdev-lane"),
            branch: Some(HeadRef::Branch(Str::from_static("swarm-atelier-fence-lookdev-lane"))),
            summary: text!("Rendered 3 views"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
        },
    )?;

    advance_main_head_cas(&mut harness)?;

    let visual_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(28), NodeId::from_static("blind-visual-panel")))
            .expect("session");
    let watcher_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(28), NodeId::from_static("budget-watcher")))
            .expect("session");

    let entries = read_all_journal_entries(&mut harness)?;
    let opened = decoded_events::<SessionOpened>(&entries);
    let visual_opened = opened.iter().find(|item| item.session == visual_session).expect("visual-gate SessionOpened");
    let watcher_opened = opened.iter().find(|item| item.session == watcher_session).expect("watcher SessionOpened");

    assert!(visual_opened.slots.is_empty(), "VisualOnly evaluator must not declare a source workspace slot");
    assert_permission_fence(
        visual_opened,
        InfoFence::VisualOnly,
        "mcp__bloomery__read_artifact_image",
        &[
            "mcp__bloomery__read_file",
            "mcp__bloomery__edit_file",
            "mcp__bloomery__search_tree",
            "mcp__bloomery__commit_workspace",
            "mcp__bloomery__submit_patch",
            "mcp__bloomery__swarm_read_board",
            "mcp__bloomery__swarm_post_board",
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
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
            blueprint: aethereal_bloomery_swarm::SwarmBlueprint::Foundry,
            title: Str::from_static("Pong Polish"),
            goal: Str::from_static("Tighten paddle physics and add audio"),
            branch: Some(HeadRef::EngineMain),
        }),
    )?;
    settle_swarm(&mut harness);

    let after_launch = read_stage_snapshot(&mut harness)?;
    assert_eq!(after_launch.swarm.runs.len(), 1, "Launch must publish one active swarm run onto StageBus");
    let run = &after_launch.swarm.runs[0];
    let run_id = run.run_id;
    assert_eq!(run.stage, WorkspaceStageId::Project(ProjectId::new(1)));
    assert_eq!(run.title.as_str(), "Pong Polish");
    assert_eq!(run.status, StageSwarmStatus::Running);
    assert_eq!(after_launch.swarm.active_count_for_stage(WorkspaceStageId::Project(ProjectId::new(1))), 1);

    // 2. Pause -> Resume via StageBusCommand::Swarm.
    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::Pause { run_id }))?;
    settle_swarm(&mut harness);
    let paused_snap = read_stage_snapshot(&mut harness)?;
    assert_eq!(paused_snap.swarm.runs[0].status, StageSwarmStatus::Paused, "Pause must project Paused status");

    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::Resume { run_id }))?;
    settle_swarm(&mut harness);
    let resumed_snap = read_stage_snapshot(&mut harness)?;
    assert_eq!(resumed_snap.swarm.runs[0].status, StageSwarmStatus::Running, "Resume must project Running status");

    // 3. PostDirective -> appears on Board stream in StageSwarmSnapshot.
    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::PostDirective {
            run_id,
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
            run_id,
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
    run_id: SwarmRunId,
) -> Result<(), Unheard> {
    // 5. Propose two suggestions via MCP tool, then Promote one and Dismiss the other via StageBusCommand::Swarm.
    let ack_a = call_swarm_tool::<SwarmProposeSuggestion>(
        harness,
        &SwarmProposeSuggestion {
            run_id,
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
            run_id,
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
            run_id,
            suggestion_id: ack_a.suggestion_id,
            resolution: SuggestionResolution::Promoted,
        }),
    )?;
    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::ResolveSuggestion {
            run_id,
            suggestion_id: ack_b.suggestion_id,
            resolution: SuggestionResolution::Dismissed,
        }),
    )?;
    settle_swarm(harness);
    let sug_snap = read_stage_snapshot(harness)?;
    assert_eq!(sug_snap.swarm.runs[0].open_suggestion_count(), 0);
    assert_eq!(sug_snap.swarm.runs[0].dismissed_suggestion_count(), 1);

    // 6. Archive -> Unarchive -> Stop via StageBusCommand::Swarm.
    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::ArchiveRun { run_id }))?;
    settle_swarm(harness);
    let archived_snap = read_stage_snapshot(harness)?;
    assert_eq!(archived_snap.swarm.archived_count_for_stage(WorkspaceStageId::Project(ProjectId::new(1))), 1);
    assert_eq!(archived_snap.swarm.active_count_for_stage(WorkspaceStageId::Project(ProjectId::new(1))), 0);

    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::UnarchiveRun { run_id }))?;
    settle_swarm(harness);
    let unarchived_snap = read_stage_snapshot(harness)?;
    assert_eq!(unarchived_snap.swarm.archived_count_for_stage(WorkspaceStageId::Project(ProjectId::new(1))), 0);
    assert_eq!(unarchived_snap.swarm.active_count_for_stage(WorkspaceStageId::Project(ProjectId::new(1))), 1);

    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::Stop { run_id }))?;
    settle_swarm(harness);
    let stopped_snap = read_stage_snapshot(harness)?;
    assert_eq!(stopped_snap.swarm.runs[0].status, StageSwarmStatus::Completed, "Stop must complete the swarm run");
    assert_eq!(stopped_snap.swarm.active_count_for_stage(WorkspaceStageId::Project(ProjectId::new(1))), 0);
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
    use aethereal_bloomery_reactor::{ReactorSet, ReactorSettings, View as _, ViewRef};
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
            .root_by::<crate::host::NativeJournal>(journal_cfg)
            .root_by::<crate::host::NativeReactors>(reactors_cfg)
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

const TEST_JPEG_4X2: &[u8] = &[
    255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 219, 0, 67, 0, 2, 1, 1, 1, 1, 1, 2,
    1, 1, 1, 2, 2, 2, 2, 2, 4, 3, 2, 2, 2, 2, 5, 4, 4, 3, 4, 6, 5, 6, 6, 6, 5, 6, 6, 6, 7, 9, 8, 6, 7, 9, 7, 6, 6, 8,
    11, 8, 9, 10, 10, 10, 10, 10, 6, 8, 11, 12, 11, 10, 12, 9, 10, 10, 10, 255, 219, 0, 67, 1, 2, 2, 2, 2, 2, 2, 5, 3,
    3, 5, 10, 7, 6, 7, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10,
    10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 255, 192,
    0, 17, 8, 0, 2, 0, 4, 3, 1, 34, 0, 2, 17, 1, 3, 17, 1, 255, 196, 0, 31, 0, 0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0,
    0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 255, 196, 0, 181, 16, 0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1,
    125, 1, 2, 3, 0, 4, 17, 5, 18, 33, 49, 65, 6, 19, 81, 97, 7, 34, 113, 20, 50, 129, 145, 161, 8, 35, 66, 177, 193,
    21, 82, 209, 240, 36, 51, 98, 114, 130, 9, 10, 22, 23, 24, 25, 26, 37, 38, 39, 40, 41, 42, 52, 53, 54, 55, 56, 57,
    58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87, 88, 89, 90, 99, 100, 101, 102, 103, 104, 105, 106, 115,
    116, 117, 118, 119, 120, 121, 122, 131, 132, 133, 134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151, 152, 153,
    154, 162, 163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183, 184, 185, 186, 194, 195, 196, 197,
    198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215, 216, 217, 218, 225, 226, 227, 228, 229, 230, 231, 232, 233,
    234, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 255, 196, 0, 31, 1, 0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0,
    0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 255, 196, 0, 181, 17, 0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2,
    119, 0, 1, 2, 3, 17, 4, 5, 33, 49, 6, 18, 65, 81, 7, 97, 113, 19, 34, 50, 129, 8, 20, 66, 145, 161, 177, 193, 9,
    35, 51, 82, 240, 21, 98, 114, 209, 10, 22, 36, 52, 225, 37, 241, 23, 24, 25, 26, 38, 39, 40, 41, 42, 53, 54, 55,
    56, 57, 58, 67, 68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87, 88, 89, 90, 99, 100, 101, 102, 103, 104, 105, 106,
    115, 116, 117, 118, 119, 120, 121, 122, 130, 131, 132, 133, 134, 135, 136, 137, 138, 146, 147, 148, 149, 150, 151,
    152, 153, 154, 162, 163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180, 181, 182, 183, 184, 185, 186, 194, 195,
    196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213, 214, 215, 216, 217, 218, 226, 227, 228, 229, 230, 231, 232,
    233, 234, 242, 243, 244, 245, 246, 247, 248, 249, 250, 255, 218, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 249, 126,
    138, 40, 175, 196, 207, 245, 0, 255, 217,
];

fn encode_test_png_rgba(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xffff_ffff;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xedb8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }
    fn push_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], payload: &[u8]) {
        out.extend_from_slice(&u32::try_from(payload.len()).unwrap_or(0).to_be_bytes());
        out.extend_from_slice(&chunk_type);
        out.extend_from_slice(payload);
        let mut crc_buf = Vec::with_capacity(4 + payload.len());
        crc_buf.extend_from_slice(&chunk_type);
        crc_buf.extend_from_slice(payload);
        out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
    }
    fn adler32(data: &[u8]) -> u32 {
        let mut s1: u32 = 1;
        let mut s2: u32 = 0;
        for &b in data {
            s1 = (s1 + u32::from(b)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        (s2 << 16) | s1
    }

    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut png, *b"IHDR", &ihdr);

    let row_bytes = usize::try_from(width).unwrap_or(0) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * usize::try_from(height).unwrap_or(0));
    for _ in 0..height {
        raw.extend_from_slice(&[0]);
        for _ in 0..width {
            raw.extend_from_slice(&rgba);
        }
    }
    let mut zlib = Vec::with_capacity(raw.len() + 11);
    zlib.extend_from_slice(&[0x78, 0x01, 0x01]);
    let len16 = u16::try_from(raw.len()).unwrap_or(0);
    zlib.extend_from_slice(&len16.to_le_bytes());
    zlib.extend_from_slice(&(!len16).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    push_chunk(&mut png, *b"IDAT", &zlib);
    push_chunk(&mut png, *b"IEND", &[]);
    png
}

fn encode_test_webp_vp8l(width: u32, height: u32) -> Vec<u8> {
    let w_minus = (width - 1) & 0x3fff;
    let h_minus = (height - 1) & 0x3fff;
    let bits: u32 = w_minus | (h_minus << 14);
    let mut chunk = vec![0x2f];
    chunk.extend_from_slice(&bits.to_le_bytes());
    chunk.extend_from_slice(&[0x00, 0x00, 0x00]);
    let riff_size = u32::try_from(4 + 8 + chunk.len()).unwrap_or(0);
    let mut webp = Vec::new();
    webp.extend_from_slice(b"RIFF");
    webp.extend_from_slice(&riff_size.to_le_bytes());
    webp.extend_from_slice(b"WEBP");
    webp.extend_from_slice(b"VP8L");
    webp.extend_from_slice(&u32::try_from(chunk.len()).unwrap_or(0).to_le_bytes());
    webp.extend_from_slice(&chunk);
    webp
}

fn stage_journal_blob(harness: &mut Harness<Headless>, bytes: Vec<u8>) -> Result<Ref<Blob>, Unheard> {
    let journal = harness.root::<Journal>();
    let mut batch = Batch::new();
    let blob_ref = batch.stage(&Blob(bytes)).expect("stage blob");
    let anchor = aethereal_bloomery_stage::StageSwarmBoardPost {
        seq: 0,
        author: Str::from_static("test-seed"),
        kind: Str::from_static("artifact"),
        body: Str::from_static("staged test blob"),
        image_blob: Some(blob_ref),
        artifact_digests: vec![blob_ref.digest()],
    };
    batch.event(&anchor, Cause::Seed).expect("stage anchor event");
    let encoded = to_bytes(&batch).expect("encode blob batch");

    let head_asked = harness.ask(journal, &GetHead)?;
    harness.settle_blocking();
    let Answered::Yes(HeadIs { head }) = harness.answer(head_asked)? else {
        panic!("GetHead failed");
    };
    let mut expect_head = head;
    for _ in 0..8 {
        let handle = harness.put(encoded.clone())?;
        let asked = harness.ask(journal, &Append { expect_head, batch: handle })?;
        settle_swarm(harness);
        match harness.answer(asked)? {
            Answered::Yes(Appended::Committed { .. }) => return Ok(blob_ref),
            Answered::Yes(Appended::HeadMoved { actual }) => expect_head = actual,
            other => panic!("unexpected Append reply: {other:?}"),
        }
    }
    panic!("could not commit staged blob");
}

fn call_tool_raw<T: ToolSpec<Input = T> + Plain>(
    harness: &mut Harness<Headless>,
    input: &T,
) -> Result<Called, Unheard> {
    let tools = harness.root::<Tools>();
    let list_asked = harness.ask(tools, &ListTools)?;
    harness.settle_blocking();
    let Answered::Yes(listed) = harness.answer(list_asked)? else {
        panic!("ListTools failed");
    };
    let encoded = to_bytes(input).expect("encode tool input");
    let handle = harness.put(encoded)?;
    let asked = harness.ask(
        tools,
        &CallTool { tool: Str::from_static(T::NAME), revision: listed.revision, input: handle, caller: Caller::Owner },
    )?;
    settle_swarm(harness);
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("CallTool unanswered for `{}`", T::NAME);
    };
    Ok(called)
}

#[test]
fn read_artifact_image_validates_png_jpeg_webp_and_rejects_non_image_and_oversized_blobs() -> Result<(), Unheard> {
    // Catches `read_artifact_image` failing to load real PNG/JPEG/WebP blobs by Digest, failing to extract
    // dimensions, or leaking non-image text/source or oversized blobs past the host VisualOnly fence.
    use aethereal_bloomery_llm::MediaType;
    use aethereal_bloomery_programs::{ReadArtifactImage, ReadArtifactImageOutput};

    let (mut harness, _dir) = build_swarm_harness("read-artifact-image")?;
    let _head = seed_genesis_heads(&mut harness)?;

    let png_bytes = encode_test_png_rgba(12, 8, [44, 180, 120, 255]);
    let png_ref = stage_journal_blob(&mut harness, png_bytes.clone())?;
    let jpeg_ref = stage_journal_blob(&mut harness, TEST_JPEG_4X2.to_vec())?;
    let webp_bytes = encode_test_webp_vp8l(16, 10);
    let webp_ref = stage_journal_blob(&mut harness, webp_bytes.clone())?;
    let source_ref = stage_journal_blob(&mut harness, b"fn secret_source() -> u32 { 42 }".to_vec())?;
    let bad_png_ref = stage_journal_blob(&mut harness, b"\x89PNG\r\n\x1a\ncorrupted".to_vec())?;
    let oversized_ref = stage_journal_blob(&mut harness, vec![0u8; super::images::MAX_ARTIFACT_IMAGE_BYTES + 64])?;

    let png_out: ReadArtifactImageOutput =
        call_swarm_tool::<ReadArtifactImage>(&mut harness, &ReadArtifactImage { digest: png_ref.digest() })?;
    assert_eq!(png_out.media_type, MediaType::ImagePng);
    assert_eq!((png_out.width_pixels, png_out.height_pixels), (12, 8));
    assert_eq!(png_out.bytes, png_bytes);

    let jpeg_out: ReadArtifactImageOutput =
        call_swarm_tool::<ReadArtifactImage>(&mut harness, &ReadArtifactImage { digest: jpeg_ref.digest() })?;
    assert_eq!(jpeg_out.media_type, MediaType::ImageJpeg);
    assert_eq!((jpeg_out.width_pixels, jpeg_out.height_pixels), (4, 2));

    let webp_out: ReadArtifactImageOutput =
        call_swarm_tool::<ReadArtifactImage>(&mut harness, &ReadArtifactImage { digest: webp_ref.digest() })?;
    assert_eq!(webp_out.media_type, MediaType::ImageWebp);
    assert_eq!((webp_out.width_pixels, webp_out.height_pixels), (16, 10));
    assert_eq!(webp_out.bytes, webp_bytes);

    for (label, digest) in [
        ("source text", source_ref.digest()),
        ("corrupted PNG", bad_png_ref.digest()),
        ("oversized blob", oversized_ref.digest()),
        ("missing digest", Digest::of(b"missing-blob")),
    ] {
        let reply = call_tool_raw(&mut harness, &ReadArtifactImage { digest })?;
        assert!(matches!(reply, Called::Refused(_)), "read_artifact_image must refuse {label}, got: {reply:?}");
    }

    Ok(())
}

fn submit_atelier_lookdev_round(
    harness: &mut Harness<Headless>,
    summary: &str,
    digest: Digest,
    triangles: &str,
    frame_millis: &str,
) -> Result<(), Unheard> {
    use aethereal_bloomery_swarm::MetricReadout;
    let _ = call_swarm_tool::<SwarmSubmitArtifact>(
        harness,
        &SwarmSubmitArtifact {
            run_id: SwarmRunId::new(9),
            node_id: NodeId::from_static("lookdev-lane"),
            branch: Some(HeadRef::Branch(Str::from_static("swarm-atelier-v3-lookdev"))),
            summary: text!("{summary}"),
            artifact_digests: vec![digest],
            metrics: vec![
                MetricReadout::lower_is_better(text!("triangles"), text!("tris"), text!("{triangles}")),
                MetricReadout::lower_is_better(text!("frame_millis"), text!("millis"), text!("{frame_millis}")),
            ],
        },
    )?;
    Ok(())
}

fn append_captured_sandbox_png(
    harness: &mut Harness<Headless>,
    session: SessionId,
    png_ref: Ref<Blob>,
) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let mut cap_batch = Batch::new();
    cap_batch
        .event(
            &ToolCallSettled {
                session,
                tool_use_id: text!("cap-1"),
                tool_name: ToolName::parse("capture_ui_sandbox").expect("tool name"),
                input: ToolCallInput::Omitted,
                content: text!("Captured 16x12"),
                attachments: vec![MediaRef { media_type: MediaType::ImagePng, data: png_ref }],
                is_error: false,
                slot_updates: BTreeMap::new(),
            },
            Cause::Seed,
        )
        .expect("stage ToolCallSettled");
    let cap_bytes = to_bytes(&cap_batch).expect("encode ToolCallSettled");
    let head_asked = harness.ask(journal, &GetHead)?;
    harness.settle_blocking();
    let Answered::Yes(HeadIs { head }) = harness.answer(head_asked)? else {
        panic!("GetHead failed");
    };
    let mut expect_head = head;
    for _ in 0..8 {
        let cap_handle = harness.put(cap_bytes.clone())?;
        let cap_asked = harness.ask(journal, &Append { expect_head, batch: cap_handle })?;
        settle_swarm(harness);
        match harness.answer(cap_asked)? {
            Answered::Yes(Appended::Committed { .. }) => return Ok(()),
            Answered::Yes(Appended::HeadMoved { actual }) => expect_head = actual,
            other => panic!("ToolCallSettled batch unexpected reply: {other:?}"),
        }
    }
    panic!("ToolCallSettled batch must commit");
}

fn submit_atelier_panel_votes(
    harness: &mut Harness<Headless>,
    votes: &[(&'static str, VerdictKind)],
    summary: &str,
    must_fix: Option<(&str, &str, &str)>,
) -> Result<(), Unheard> {
    use aethereal_bloomery_swarm::MustFixItem;
    let items = must_fix.map_or_else(Vec::new, |(loc, defect, target)| {
        vec![MustFixItem {
            location: text!("{loc}"),
            observable_defect: text!("{defect}"),
            concrete_fix_target: text!("{target}"),
        }]
    });
    for &(judge, kind) in votes {
        let _ = call_swarm_tool::<SwarmSubmitVerdict>(
            harness,
            &SwarmSubmitVerdict {
                run_id: SwarmRunId::new(9),
                gate_id: NodeId::from_static("blind-visual-panel"),
                judge_id: Str::from_static(judge),
                kind,
                summary: text!("{summary}"),
                must_fix: items.clone(),
                do_not_regress: vec![text!("Crisp binocular eye gaze")],
            },
        )?;
    }
    Ok(())
}

fn assert_atelier_stage_projection(
    harness: &mut Harness<Headless>,
    oracle_digest: Digest,
    r2_digest: Digest,
) -> Result<TasteForkId, Unheard> {
    use aethereal_bloomery_stage::{CritiqueVerdict, MetricStatus, ReviewDomain};
    let stage_snap = read_stage_snapshot(harness)?;
    let run_view = stage_snap.swarm.runs.iter().find(|r| r.run_id == SwarmRunId::new(9)).expect("atelier-v3 projected");
    assert!(run_view.visual_rounds.len() >= 3, "expected Oracle + R1 + R2 visual rounds");
    let oracle_node = run_view.nodes.iter().find(|n| n.id.as_str() == "oracle").expect("oracle node");
    assert_eq!(oracle_node.artifact_digests, vec![oracle_digest]);
    let worker_node = run_view.nodes.iter().find(|n| n.id.as_str() == "lookdev-lane").expect("worker node");
    assert_eq!(worker_node.visual_rounds.len(), 2);
    let gate_node = run_view.nodes.iter().find(|n| n.id.as_str() == "blind-visual-panel").expect("gate node");
    assert!(!gate_node.visual_rounds.is_empty(), "VisualGate node must project evaluated visual rounds");
    assert_eq!(run_view.active_forks.len(), 1);
    let fork_card = run_view.active_forks[0].review_card.as_ref().expect("TasteFork must carry DomainReviewCard");
    assert_eq!(fork_card.domain, ReviewDomain::Visual);
    assert_eq!(fork_card.comparisons.len(), 1);
    assert_eq!(fork_card.comparisons[0].before_blob.map(|b| b.digest()), Some(oracle_digest));
    assert_eq!(fork_card.comparisons[0].after_blob.digest(), r2_digest);
    assert_eq!(fork_card.metrics.len(), 2);
    assert_eq!(fork_card.metrics[0].status(), MetricStatus::Pass);
    assert_eq!(fork_card.metrics[1].status(), MetricStatus::Pass);
    assert_eq!(fork_card.critiques.len(), 1);
    assert_eq!(fork_card.critiques[0].verdict, CritiqueVerdict::NeedsWork);
    Ok(run_view.active_forks[0].fork_id.clone())
}

#[test]
#[allow(clippy::too_many_lines, reason = "full multi-round Atelier visual gatekeeping E2E test")]
fn atelier_visual_gatekeeping_rounds_taste_fork_and_domain_review_card() -> Result<(), Unheard> {
    // Catches broken end-to-end Phase 3 Atelier visual gatekeeping (BlindFresh R1 -> Rework ->
    // ChecklistDelta R2 -> TasteFork -> DomainReviewCard -> AnswerTasteFork -> EnqueuePatch).

    let (mut harness, _dir) = build_swarm_harness("visual-gatekeeping-e2e")?;
    let _head = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();

    let oracle_png = stage_journal_blob(&mut harness, encode_test_png_rgba(16, 12, [90, 120, 210, 255]))?;
    let r1_png = stage_journal_blob(&mut harness, encode_test_png_rgba(16, 12, [190, 90, 90, 255]))?;
    let r2_png = stage_journal_blob(&mut harness, encode_test_png_rgba(16, 12, [80, 190, 130, 255]))?;

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(9),
            stage: WorkspaceStageId::Project(ProjectId::new(10)),
            goal: text!("Hero portrait lookdev"),
            graph: atelier(
                text!("assets/hero"),
                vec![
                    OracleRef::pinned(text!("refs/hero_canon.png"), ProjectId::new(11), oracle_png.digest()),
                    OracleRef::with_threshold(
                        text!("Triangles <= 260000"),
                        OracleThreshold::max(
                            text!("triangles"),
                            text!("Triangles"),
                            text!("tris"),
                            260_000_000_000,
                            text!("260000"),
                        ),
                    ),
                    OracleRef::with_threshold(
                        text!("Frame Time <= 1.0 millis"),
                        OracleThreshold::max(
                            text!("frame_millis"),
                            text!("Frame Time"),
                            text!("millis"),
                            1_000_000,
                            text!("1.0"),
                        ),
                    ),
                ],
            ),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(9) }));

    submit_atelier_lookdev_round(&mut harness, "SECRET_R1_PROSE_MUST_NOT_LEAK", r1_png.digest(), "274000", "1.15")?;

    let gate_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(9), NodeId::from_static("blind-visual-panel")))
            .expect("gate session");
    let entries_r1 = read_all_journal_entries(&mut harness)?;
    let r1_prompts: Vec<UserPrompted> = decoded_events::<UserPrompted>(&entries_r1)
        .into_iter()
        .filter(|prompt| prompt.session == gate_session)
        .collect();
    assert_eq!(r1_prompts.len(), 1);
    let r1_text = r1_prompts[0].content.as_str();
    assert!(r1_text.contains("Round 1 · BlindFresh"));
    assert!(r1_text.contains(&format!("{}", r1_png.digest())));
    assert!(r1_text.contains(&format!("{}", oracle_png.digest())));
    assert!(r1_text.contains("Triangles <= 260000"));
    assert!(!r1_text.contains("SECRET_R1_PROSE_MUST_NOT_LEAK"));

    submit_atelier_panel_votes(
        &mut harness,
        &[("panel-a", VerdictKind::Rework), ("panel-b", VerdictKind::Rework), ("panel-c", VerdictKind::Rework)],
        "Chin shadow flat",
        Some(("view:three-quarter", "Chin cast shadow too faint", "Deepen chin ambient occlusion by 15%")),
    )?;

    submit_atelier_lookdev_round(&mut harness, "SECRET_R2_PROSE_MUST_NOT_LEAK", r2_png.digest(), "248000", "0.82")?;

    let entries_r2 = read_all_journal_entries(&mut harness)?;
    let r2_prompts: Vec<UserPrompted> = decoded_events::<UserPrompted>(&entries_r2)
        .into_iter()
        .filter(|prompt| prompt.session == gate_session)
        .collect();
    assert_eq!(r2_prompts.len(), 2);
    let r2_text = r2_prompts[1].content.as_str();
    assert!(r2_text.contains("Round 2 · ChecklistDelta"));
    assert!(r2_text.contains(&format!("{}", r2_png.digest())));
    assert!(r2_text.contains(&format!("{}", r1_png.digest())));
    assert!(r2_text.contains("Chin cast shadow too faint"));
    assert!(r2_text.contains("Crisp binocular eye gaze"));
    assert!(!r2_text.contains("SECRET_R2_PROSE_MUST_NOT_LEAK"));

    submit_atelier_panel_votes(
        &mut harness,
        &[("panel-a", VerdictKind::Pass), ("panel-b", VerdictKind::Pass), ("panel-c", VerdictKind::TasteFork)],
        "Warm vs cool rim split",
        None,
    )?;

    let fork_id = assert_atelier_stage_projection(&mut harness, oracle_png.digest(), r2_png.digest())?;
    let answered = harness.ask(
        director,
        &AnswerSwarmTasteFork {
            run_id: SwarmRunId::new(9),
            fork_id,
            choice: text!("Approve warm rim"),
            approve_advance: true,
        },
    )?;
    settle_swarm(&mut harness);
    assert!(matches!(harness.answer(answered)?, Answered::Yes(SwarmCommandAck::Accepted { .. })));

    let dir_snap = query_director(&mut harness)?;
    let atelier_patch = dir_snap
        .queued_patches
        .iter()
        .find(|p| p.run_id == SwarmRunId::new(9))
        .expect("approved TasteFork must enqueue patch");
    assert!(atelier_patch.review_card.is_some(), "Atelier EnqueuePatch must carry assembled DomainReviewCard");
    Ok(())
}

#[test]
fn crystallize_visual_gatekeeping_auto_captures_ui_sandbox_and_attaches_review_card() -> Result<(), Unheard> {
    // Catches broken Crystallize visual gatekeeping (`capture_ui_sandbox` auto-association + Oracle numeric bounds
    // + Parity Gate Pass -> EnqueuePatch with attached DomainReviewCard).
    use aethereal_bloomery_stage::{CritiqueVerdict, MetricStatus};
    use aethereal_bloomery_swarm::{MetricReadout, crystallize};

    let (mut harness, _dir) = build_swarm_harness("visual-gatekeeping-crystallize")?;
    let _head = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();
    let oracle_png = stage_journal_blob(&mut harness, encode_test_png_rgba(16, 12, [90, 120, 210, 255]))?;
    let crys_png = stage_journal_blob(&mut harness, encode_test_png_rgba(16, 12, [100, 140, 200, 255]))?;
    let crys_started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(10),
            stage: WorkspaceStageId::Project(ProjectId::new(10)),
            goal: text!("Port prototype to runtime"),
            graph: crystallize(
                text!("crates/runtime-hero"),
                vec![
                    OracleRef::pinned(text!("refs/prototype_lock.png"), ProjectId::new(12), oracle_png.digest()),
                    OracleRef::with_threshold(
                        text!("Pixel Diff <= 0.02 %"),
                        OracleThreshold::max(
                            text!("pixel_diff"),
                            text!("Pixel Diff"),
                            text!("%"),
                            20_000,
                            text!("0.02"),
                        ),
                    ),
                ],
            ),
        },
    )?;
    settle_swarm(&mut harness);
    assert!(matches!(harness.answer(crys_started)?, Answered::Yes(SwarmCommandAck::Accepted { .. })));

    let _ = call_swarm_tool::<SwarmSubmitArtifact>(
        &mut harness,
        &SwarmSubmitArtifact {
            run_id: SwarmRunId::new(10),
            node_id: NodeId::from_static("converter"),
            branch: Some(HeadRef::Branch(Str::from_static("swarm-crys-v1-converter"))),
            summary: text!("Converted mesh"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
        },
    )?;

    let builder_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(10), NodeId::from_static("parity-builder")))
            .expect("parity-builder session");
    append_captured_sandbox_png(&mut harness, builder_session, crys_png)?;

    // Submit with empty artifact_digests -> SwarmDirector merges auto-captured `crys_png` digest!
    let _ = call_swarm_tool::<SwarmSubmitArtifact>(
        &mut harness,
        &SwarmSubmitArtifact {
            run_id: SwarmRunId::new(10),
            node_id: NodeId::from_static("parity-builder"),
            branch: Some(HeadRef::Branch(Str::from_static("swarm-crys-v1-parity"))),
            summary: text!("Built wasm32 parity runtime"),
            artifact_digests: Vec::new(),
            metrics: vec![MetricReadout::lower_is_better(text!("pixel_diff"), text!("%"), text!("0.01"))],
        },
    )?;

    let _ = call_swarm_tool::<SwarmSubmitVerdict>(
        &mut harness,
        &SwarmSubmitVerdict {
            run_id: SwarmRunId::new(10),
            gate_id: NodeId::from_static("parity-gate"),
            judge_id: text!("parity-judge"),
            kind: VerdictKind::Pass,
            summary: text!("All parity bounds pass"),
            must_fix: Vec::new(),
            do_not_regress: vec![text!("Bit-identical wasm32 output")],
        },
    )?;

    let final_snap = query_director(&mut harness)?;
    let crys_patch = final_snap
        .queued_patches
        .iter()
        .find(|p| p.run_id == SwarmRunId::new(10))
        .expect("Crystallize pass must enqueue patch");
    let crys_card = crys_patch.review_card.as_ref().expect("Crystallize patch must carry DomainReviewCard");
    assert_eq!(crys_card.comparisons.len(), 1);
    assert_eq!(crys_card.comparisons[0].before_blob.map(|b| b.digest()), Some(oracle_png.digest()));
    assert_eq!(crys_card.comparisons[0].after_blob.digest(), crys_png.digest());
    assert_eq!(crys_card.metrics.len(), 1);
    assert_eq!(crys_card.metrics[0].status(), MetricStatus::Pass);
    assert_eq!(crys_card.critiques.len(), 1);
    assert_eq!(crys_card.critiques[0].verdict, CritiqueVerdict::Approve);
    Ok(())
}

#[test]
fn pinned_cross_project_branch_links_read_through_and_enforce_read_only_write_fence() {
    // Catches broken #1162 BranchLink composition, `follow` accidentally set to true, or writes succeeding inside a
    // read-only cross-project pinned mount.
    use super::federation::{mount_fulfilled_artifact_link, mount_pinned_links_in_tree};
    use aethereal_bloomery_swarm::{PinnedMount, PinnedMountKind};
    use aethereal_bloomery_tree::{
        BlobWrite as _, MemoryStore, Name, Node, Tree, TreeError, TreePath, TreeWrite as _, lookup, write,
    };

    let mut store = MemoryStore::new();
    let upstream_blob = store.write_blob(&Blob(b"wren-sculpt-mesh-v1".to_vec())).expect("write upstream blob");
    let exports_tree = store
        .write_tree(&Tree::new(BTreeMap::from([(
            Name::parse("wren.sculpt").expect("valid name"),
            Node::File(upstream_blob),
        )])))
        .expect("write upstream exports tree");
    let upstream_root = store
        .write_tree(&Tree::new(BTreeMap::from([(
            Name::parse("exports").expect("valid name"),
            Node::Directory(exports_tree),
        )])))
        .expect("write upstream root");
    let upstream_digest_before = upstream_root.digest();

    let base_tree = store.write_tree(&Tree::empty()).expect("write requesting base tree");
    let mount = PinnedMount::tree(
        text!("mounts/character-a"),
        ProjectId::new(23),
        Some(text!("exports")),
        exports_tree.digest(),
    );
    let mounted_tree = mount_pinned_links_in_tree(&mut store, base_tree, &[mount]).expect("mount pinned tree");

    let read_path = TreePath::parse("mounts/character-a/wren.sculpt").expect("valid path");
    assert_eq!(lookup(&store, mounted_tree, &read_path).expect("lookup succeeds"), Some(Node::File(upstream_blob)));

    let rogue_blob = store.write_blob(&Blob(b"mutated-from-other-project".to_vec())).expect("write rogue blob");
    let write_attempt = write(&mut store, mounted_tree, &read_path, Node::File(rogue_blob));
    assert!(matches!(write_attempt, Err(TreeError::ReadOnlyLink { .. })));

    let (with_fulfilled, link) = mount_fulfilled_artifact_link(
        &mut store,
        mounted_tree,
        "mounts/bell-tower.bin",
        ProjectId::new(21),
        Some("exports/bell-tower.bin"),
        upstream_blob.digest(),
        PinnedMountKind::Blob,
    )
    .expect("mount fulfilled blob link");
    assert!(!link.follow, "pinned federated mounts must always keep follow = false");
    let blob_mount_path = TreePath::parse("mounts/bell-tower.bin").expect("valid blob mount path");
    assert!(matches!(
        write(&mut store, with_fulfilled, &blob_mount_path, Node::File(rogue_blob)),
        Err(TreeError::ReadOnlyLink { .. })
    ));
    assert_eq!(upstream_root.digest(), upstream_digest_before, "upstream project tree must never be mutated");
}

fn assert_request_artifact_fence_isolation() {
    assert!(expected_session_tool_names(InfoFence::ScopedWorker).contains(&"swarm_request_artifact"));
    assert!(!expected_session_tool_names(InfoFence::VisualOnly).contains(&"swarm_request_artifact"));
    assert!(!expected_session_tool_names(InfoFence::CodeReadOnly).contains(&"swarm_request_artifact"));
    assert!(!expected_session_tool_names(InfoFence::ReadOnlyWatcher).contains(&"swarm_request_artifact"));
    assert!(!expected_session_tool_names(InfoFence::CouncilSynthesizer).contains(&"swarm_request_artifact"));
}

fn verify_declined_federated_request(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    use super::DeclineSwarmArtifactRequest;
    use aethereal_bloomery_programs::{SwarmRequestArtifact, SwarmRequestArtifactAck};
    use aethereal_bloomery_stage::StageArtifactRequestStatus;

    let director = harness.root::<SwarmDirector>();
    let ack2: SwarmRequestArtifactAck = call_swarm_tool::<SwarmRequestArtifact>(
        harness,
        &SwarmRequestArtifact {
            run_id: SwarmRunId::new(11),
            node_id: NodeId::from_static("builder"),
            target_project: ProjectId::new(22),
            specification: text!("Church bell sound bank"),
            oracle_constraints: Vec::new(),
            mount_path: Some(text!("mounts/bell-audio")),
        },
    )?;
    let decline_asked = harness.ask(
        director,
        &DeclineSwarmArtifactRequest { request_id: ack2.request_id, reason: text!("Out of scope for milestone") },
    )?;
    settle_swarm(harness);
    assert!(matches!(harness.answer(decline_asked)?, Answered::Yes(SwarmCommandAck::Accepted { .. })));

    let stage_snap = read_stage_snapshot(harness)?;
    let req2 = stage_snap
        .swarm
        .artifact_requests
        .iter()
        .find(|r| r.request_id == ack2.request_id)
        .expect("declined request projected");
    assert_eq!(req2.status, StageArtifactRequestStatus::Declined);
    assert_eq!(stage_snap.swarm.inbound_pending_requests_for_stage(WorkspaceStageId::Project(ProjectId::new(22))), 0);
    Ok(())
}

#[test]
fn federated_artifact_request_full_cycle_parks_routes_fulfills_declines_and_pins_branch_link() -> Result<(), Unheard> {
    // Catches broken `swarm_request_artifact` tool fencing, missing cross-project inbox routing, failure to unpark
    // Project A upon Project B fulfillment, or missing read-only BranchLink pin recording.
    use super::{FederatedArtifactStatus, FulfillSwarmArtifactRequest, LaunchFulfillmentSwarm};
    use aethereal_bloomery_programs::{SwarmRequestArtifact, SwarmRequestArtifactAck};
    use aethereal_bloomery_swarm::SwarmBlueprint;

    assert_request_artifact_fence_isolation();

    let (mut harness, _dir) = build_swarm_harness("federation-cycle")?;
    seed_genesis_heads(&mut harness)?;

    let director = harness.root::<SwarmDirector>();
    let graph = foundry(text!("crates/world-scene"), vec![OracleRef::labeled(text!("tests pass"))]);
    let start_asked = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(11),
            stage: WorkspaceStageId::Project(ProjectId::new(20)),
            goal: text!("Assemble village square with bell tower"),
            graph,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(start_asked)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(11) }));

    let ack: SwarmRequestArtifactAck = call_swarm_tool::<SwarmRequestArtifact>(
        &mut harness,
        &SwarmRequestArtifact {
            run_id: SwarmRunId::new(11),
            node_id: NodeId::from_static("architect"),
            target_project: ProjectId::new(21),
            specification: text!("Stone bell tower kit"),
            oracle_constraints: vec![text!("max_triangles = 120000"), text!("pbr_materials = true")],
            mount_path: Some(text!("mounts/bell-tower")),
        },
    )?;
    assert!(ack.parked);

    let snap = query_director(&mut harness)?;
    let world_run = snap.runs.iter().find(|r| r.run_id == SwarmRunId::new(11)).expect("world run present");
    assert_eq!(
        world_run.status,
        RunStatus::Paused(PauseReason::AwaitingFederatedArtifact { request_id: ack.request_id })
    );
    assert_eq!(
        read_stage_snapshot(&mut harness)?
            .swarm
            .inbound_pending_requests_for_stage(WorkspaceStageId::Project(ProjectId::new(21))),
        1
    );

    let launch_asked = harness
        .ask(director, &LaunchFulfillmentSwarm { request_id: ack.request_id, blueprint: SwarmBlueprint::Foundry })?;
    settle_swarm(&mut harness);
    let Answered::Yes(SwarmCommandAck::Accepted { run_id: fulfillment_run_id }) = harness.answer(launch_asked)? else {
        panic!("expected fulfillment swarm Accepted");
    };
    let mid_snap = query_director(&mut harness)?;
    assert_eq!(
        mid_snap.federated_requests.iter().find(|r| r.request_id == ack.request_id).map(|r| &r.status),
        Some(&FederatedArtifactStatus::InProgress { fulfillment_run_id })
    );

    let artifact_digest = Digest::of(b"bell-tower-tree-v1");
    let fulfill_asked = harness.ask(
        director,
        &FulfillSwarmArtifactRequest {
            request_id: ack.request_id,
            digest: artifact_digest,
            source_head: Some(HeadRef::Project(ProjectId::new(21))),
        },
    )?;
    settle_swarm(&mut harness);
    assert!(matches!(harness.answer(fulfill_asked)?, Answered::Yes(SwarmCommandAck::Accepted { .. })));

    let final_snap = query_director(&mut harness)?;
    let unparked = final_snap.runs.iter().find(|r| r.run_id == SwarmRunId::new(11)).expect("world run");
    assert_eq!(unparked.status, RunStatus::Running, "fulfillment must unpark Project A's swarm");
    assert!(final_snap.pinned_branch_links.iter().any(|rec| {
        rec.run_id == SwarmRunId::new(11)
            && rec.mount_path.as_str() == "mounts/bell-tower"
            && !rec.link.follow
            && rec.link.target.tree().map(|r| r.digest()) == Some(artifact_digest)
    }));

    verify_declined_federated_request(&mut harness)
}

fn seed_bundled_programs_genesis(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    use crate::runtime::release::bundled_programs_wasm;

    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::empty()).expect("stage empty tree");
    let commit = batch
        .stage(&Commit { parents: Vec::new(), tree, message: Str::from_static("seed remote"), author: None })
        .expect("stage seed commit");
    let wasm = bundled_programs_wasm().expect("bundled programs wasm required for live AcpSessions test").to_vec();
    let programs_blob = batch.stage(&Blob(wasm)).expect("stage real programs bundle");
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
    batch.event(&HeadMoved { symbol: RELEASE_HEAD.symbol(), to: release.erase() }, Cause::Seed).expect("release");
    batch.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: commit.erase() }, Cause::Seed).expect("main");
    let handle = harness.put(to_bytes(&batch).expect("encode"))?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: handle })?;
    settle_swarm(harness);
    assert!(matches!(harness.answer(asked)?, Answered::Yes(Appended::Committed { .. })));
    Ok(())
}

fn build_remote_acp_harness(dir: &TempSwarmDir) -> Result<Harness<Headless>, Unheard> {
    use aethereal_acp::{LoopbackRemoteAcp, LoopbackRemoteAcpStack, LoopbackRemoteConfig};
    use aethereal_bloomery_acp::{AcpSessionsSettings, AcpStack};
    use aethereal_http::Http;
    use aethereal_secrets::Secrets;
    use aethereal_substrate::EngineSettings;
    use aethereal_tcp::Tcp;
    use aethereal_tls::Tls;

    let journal = JournalSettings { root: dir.0.join("journal").display().to_string(), ..JournalSettings::default() };
    let acp_sessions_settings = AcpSessionsSettings {
        working_dir: Str::from_owned(dir.0.display().to_string()),
        permission_policy: PermissionPolicy::OfferedToolsOnly,
        ..AcpSessionsSettings::default()
    };
    let loopback_cfg = LoopbackRemoteConfig {
        agent_name: text!("remote-worker-pool"),
        reply_text: text!("Implemented remote parity patch"),
        request_permission_tool: Some(text!("shell_exec")),
        expected_bearer: None,
    };
    let engine = EngineSettings { read_limit: 4 << 20, blob_bytes: 16 << 20, ..EngineSettings::default() };

    Harness::of(
        Headless::program()
            .with_engine(engine)
            .root::<Tools>()
            .root::<Tcp>()
            .root::<Tls>()
            .root::<Secrets>()
            .root::<Http>()
            .root::<Processes>()
            .root_by::<crate::host::NativeJournal>(journal)
            .root_by_default::<crate::host::NativeDriver>()
            .root::<Mcp>()
            .root_with::<Acp>(AcpSettings::default())
            .root_by::<crate::host::NativeAcpSessions>(acp_sessions_settings)
            .root::<AcpStack>()
            .root::<StageBus>()
            .root::<SwarmDirector>()
            .root_with::<LoopbackRemoteAcp>(loopback_cfg)
            .root::<LoopbackRemoteAcpStack>(),
    )
}

#[test]
fn remote_http_acp_loopback_achieves_full_parity_with_permission_fence_and_journal_replay() -> Result<(), Unheard> {
    // Catches broken SlotTransport::RemoteHttp wiring, missing BindSessionRemote, SSE framing defects, or bypassed
    // PermissionPolicy::OfferedToolsOnly enforcement over remote Streamable HTTP ACP endpoints.
    use aethereal_acp::{LoopbackRemoteAcp, LoopbackRemoteSnapshot, QueryLoopbackRemote};

    let dir = TempSwarmDir::new("remote-acp-parity");
    let mut harness = build_remote_acp_harness(&dir)?;
    settle_swarm(&mut harness);
    seed_bundled_programs_genesis(&mut harness)?;

    let loopback = harness.root::<LoopbackRemoteAcp>();
    let mut endpoint = Str::empty();
    waiting::until(BUDGET, || {
        harness.settle_blocking();
        if let Ok(asked) = harness.ask(loopback, &QueryLoopbackRemote) {
            harness.settle_blocking();
            if let Ok(Answered::Yes(snap)) = harness.answer(asked) {
                if !snap.endpoint_url.is_empty() {
                    endpoint = snap.endpoint_url;
                    return true;
                }
            }
        }
        false
    });
    assert!(endpoint.as_str().starts_with("http://127.0.0.1:"));

    let mut graph = foundry(text!("crates/remote-parity"), vec![OracleRef::labeled(text!("tests pass"))]);
    graph.apply_remote_transport(&endpoint, None);
    let director = harness.root::<SwarmDirector>();
    let start_asked = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(29),
            stage: WorkspaceStageId::Project(ProjectId::new(61)),
            goal: text!("Verify remote ACP transport parity"),
            graph,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(start_asked)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(29) }));

    let mut final_loopback = LoopbackRemoteSnapshot::default();
    waiting::until(BUDGET, || {
        harness.settle_blocking();
        if let Ok(asked) = harness.ask(loopback, &QueryLoopbackRemote) {
            harness.settle_blocking();
            if let Ok(Answered::Yes(snap)) = harness.answer(asked) {
                if snap.prompts_received >= 1 && !snap.permission_answers.is_empty() {
                    final_loopback = snap;
                    return true;
                }
            }
        }
        false
    });
    assert!(final_loopback.initialized_count >= 1);
    assert!(final_loopback.sessions_created >= 1);
    assert!(final_loopback.last_mcp_url.as_str().starts_with("http://127.0.0.1:"));
    assert!(final_loopback.permission_answers.iter().any(|ans| ans.as_str() == "selected:reject-once"));

    let mut director_snap = SwarmDirectorSnapshot::default();
    waiting::until(BUDGET, || {
        harness.settle_blocking();
        if let Ok(snap) = query_director(&mut harness) {
            if snap.slots.iter().any(|s| s.remote_endpoint.as_ref() == Some(&endpoint))
                && snap.runs.iter().any(|r| r.run_id == SwarmRunId::new(29) && r.total_turns >= 1)
            {
                director_snap = snap;
                return true;
            }
        }
        false
    });
    assert!(director_snap.slots.iter().any(|slot| slot.remote_endpoint.as_ref() == Some(&endpoint)));
    Ok(())
}

#[allow(clippy::disallowed_methods, reason = "test fixture writes temporary swarm.toml manifest")]
fn write_temp_manifest(path: &Path, content: &str) {
    fs::write(path, content).expect("write swarm.toml");
}

#[test]
fn headless_swarm_runner_validates_swarm_toml_and_executes_loopback_run() {
    // Catches broken `bloomery-swarm` CLI parsing, invalid pinned mount verification, or failing headless loopback run.
    use super::runner::{CliCommand, parse_cli_args, run_headless};

    let dir = TempSwarmDir::new("headless-runner");
    let manifest_path = dir.0.join("swarm.toml");
    let journal_dir = dir.0.join("journal");
    let pin_digest = Digest::of(b"canon-pack-headless");

    let toml_text = format!(
        r#"
blueprint = "foundry"
target = "crates/headless-demo"
oracle = ["tests pass"]

[remote]
endpoint = "https://acp.example.invalid/v1/rpc"
auth_secret = "remote_acp_key"

[[mounts]]
mount_path = "mounts/canon"
source_project = 23
digest = "{pin_digest}"
kind = "tree"
"#
    );
    write_temp_manifest(&manifest_path, &toml_text);

    let dry_cmd = parse_cli_args([
        "--manifest",
        manifest_path.to_str().expect("utf8 path"),
        "--journal",
        journal_dir.to_str().expect("utf8 path"),
        "--dry-run",
    ])
    .expect("parse dry-run args");
    let CliCommand::Run(dry_opts) = dry_cmd else {
        panic!("expected CliCommand::Run for --dry-run");
    };
    let dry_outcome = run_headless(&dry_opts).expect("dry-run succeeds");
    assert!(dry_outcome.report.contains("blueprint=Foundry"));
    assert!(dry_outcome.report.contains("mounts/canon"));
    assert!(dry_outcome.report.contains("secret:remote_acp_key"));
    assert!(dry_outcome.final_status.is_none());

    let live_cmd = parse_cli_args([
        "--manifest",
        manifest_path.to_str().expect("utf8 path"),
        "--journal",
        journal_dir.to_str().expect("utf8 path"),
        "--run-id",
        "42",
        "--loopback-acp",
        "--max-steps",
        "240",
    ])
    .expect("parse live args");
    let CliCommand::Run(live_opts) = live_cmd else {
        panic!("expected CliCommand::Run for --loopback-acp");
    };
    let live_outcome = run_headless(&live_opts).expect("headless loopback run succeeds");
    assert!(live_outcome.total_turns >= 1);
    assert!(live_outcome.loopback_prompts >= 1);
    assert!(journal_dir.exists());
}

fn append_journal_event<T: Kind + aethereal_data::Encode<aethereal_bloomery_journal::Journaled>>(
    harness: &mut Harness<Headless>,
    event: &T,
) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    loop {
        let head_ask = harness.ask(journal, &GetHead)?;
        settle_swarm(harness);
        let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
            return Err(Unheard::Program(String::from("GetHead failed")));
        };
        let mut batch = Batch::new();
        batch.event(event, Cause::Seed).expect("stage test journal event");
        let bytes = to_bytes(&batch).expect("encode test journal batch");
        let handle = harness.put(bytes)?;
        let ask = harness.ask(journal, &Append { expect_head: head, batch: handle })?;
        settle_swarm(harness);
        match harness.answer(ask)? {
            Answered::Yes(Appended::Committed { .. }) => {
                settle_swarm(harness);
                return Ok(());
            }
            Answered::Yes(Appended::HeadMoved { .. }) => {}
            other => return Err(Unheard::Program(format!("append test event failed: {other:?}"))),
        }
    }
}

fn append_settled_tool(
    harness: &mut Harness<Headless>,
    session: &SessionId,
    call_id: &'static str,
    tool: &'static str,
    content: &'static str,
) -> Result<(), Unheard> {
    append_journal_event(
        harness,
        &ToolCallSettled {
            session: session.clone(),
            tool_use_id: Str::from_static(call_id),
            tool_name: ToolName::parse(tool).expect("tool name"),
            input: ToolCallInput::Omitted,
            content: Str::from_static(content),
            attachments: Vec::new(),
            is_error: false,
            slot_updates: BTreeMap::new(),
        },
    )
}

#[test]
fn council_completes_two_stages_on_turn_completed_with_live_tool_activity_and_prompt_guidance() -> Result<(), Unheard> {
    // Catches Council deadlocking at Orthogonal Lenses, TurnCompleted dropping ExpertGate prose output, missing live
    // tool activity projection onto StageSwarmNode, and missing tool instructions in build_slot_system_prompt.
    use aethereal_bloomery_llm::{ToolCallDispatch, ToolWaveDispatched, TurnCompleted, TurnStopReason};
    use aethereal_bloomery_swarm::NodePhase;

    let (mut harness, _dir) = build_swarm_harness("council-e2e")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();
    let bus = harness.root::<StageBus>();

    let graph = council(vec![OracleRef::labeled(text!("ADR-0006"))]);
    let lenses_node = graph.node(&NodeId::from_static("read-only-lenses")).expect("lenses node");
    let synth_node = graph.node(&NodeId::from_static("synthesizer")).expect("synth node");
    let lenses_prompt =
        super::build_slot_system_prompt(SwarmRunId::new(30), &text!("Audit swarm"), lenses_node, &graph, None);
    let synth_prompt =
        super::build_slot_system_prompt(SwarmRunId::new(30), &text!("Audit swarm"), synth_node, &graph, None);
    assert!(lenses_prompt.as_str().contains("swarm_submit_verdict"));
    assert!(lenses_prompt.as_str().contains("30"));
    assert!(synth_prompt.as_str().contains("swarm_publish_report"));
    assert!(synth_prompt.as_str().contains("synthesizer"));

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(30),
            stage: WorkspaceStageId::Project(ProjectId::new(58)),
            goal: text!("Audit swarm stabilization"),
            graph,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(30) }));

    let lenses_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(30), NodeId::from_static("read-only-lenses")))
            .expect("lenses session");
    append_journal_event(
        &mut harness,
        &ToolWaveDispatched {
            session: lenses_session.clone(),
            turn_index: 0,
            wave_index: 0,
            calls: vec![ToolCallDispatch {
                tool_use_id: Str::from_static("call-1"),
                tool_name: ToolName::parse("read_file").expect("tool name"),
            }],
            immediate_errors: Vec::new(),
        },
    )?;
    append_settled_tool(&mut harness, &lenses_session, "call-1", "read_file", "fn main() {}")?;
    append_settled_tool(&mut harness, &lenses_session, "call-2", "search_tree", "3 matches")?;

    let mid_ask = harness.ask(bus, &ReadStageSnapshot)?;
    settle_swarm(&mut harness);
    let Answered::Yes(mid_snap) = harness.answer(mid_ask)? else {
        return Err(Unheard::Program(String::from("mid ReadStageSnapshot unanswered")));
    };
    let mid_run = mid_snap.swarm.runs.iter().find(|r| r.run_id == SwarmRunId::new(30)).expect("council stage run");
    assert_eq!(mid_run.stages[0].status.as_str(), "running");
    let mid_lenses = mid_run.nodes.iter().find(|n| n.id.as_str() == "read-only-lenses").expect("lenses stage node");
    assert_eq!(mid_lenses.tool_calls_count, 2);
    assert_eq!(mid_lenses.recent_activity, vec![text!("read_file · ok"), text!("search_tree · ok")]);

    append_journal_event(
        &mut harness,
        &TurnCompleted {
            session: lenses_session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: text!("Lens findings: two layout seams verified."),
            slots: BTreeMap::new(),
        },
    )?;

    let synth_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(30), NodeId::from_static("synthesizer")))
            .expect("synth session");
    let after_lenses_entries = read_all_journal_entries(&mut harness)?;
    let opened = decoded_events::<SessionOpened>(&after_lenses_entries);
    assert!(
        opened.iter().any(|ev| ev.session == synth_session),
        "DiagnosticAnalysisOnly TurnCompleted must advance Council to Synthesizer"
    );

    append_journal_event(
        &mut harness,
        &TurnCompleted {
            session: synth_session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: text!("Final Council Report: prioritize seam A and seam B."),
            slots: BTreeMap::new(),
        },
    )?;

    let final_snap = query_director(&mut harness)?;
    let run = final_snap.runs.iter().find(|r| r.run_id == SwarmRunId::new(30)).expect("council final run");
    assert_eq!(run.status, RunStatus::Completed);

    let stage_ask = harness.ask(bus, &ReadStageSnapshot)?;
    settle_swarm(&mut harness);
    let Answered::Yes(stage_snap) = harness.answer(stage_ask)? else {
        return Err(Unheard::Program(String::from("final ReadStageSnapshot unanswered")));
    };
    let stage_run = stage_snap.swarm.runs.iter().find(|r| r.run_id == SwarmRunId::new(30)).expect("stage run");
    assert!(stage_run.board.iter().any(|p| p.kind.as_str() == "analysis" && p.body.as_str().contains("Lens findings")));
    assert!(
        stage_run.board.iter().any(|p| p.kind.as_str() == "report" && p.body.as_str().contains("Final Council Report"))
    );
    let synth_node_view = stage_run.nodes.iter().find(|n| n.id.as_str() == "synthesizer").expect("synth node view");
    assert_eq!(synth_node_view.phase, NodePhase::Done);
    Ok(())
}

#[test]
fn turn_completed_posts_worker_handoff_raises_blocking_gate_taste_fork_and_completes_watcher() -> Result<(), Unheard> {
    // Catches Worker TurnCompleted dropping Board handoffs, blocking ExpertGate TurnCompleted hanging in Working
    // instead of raising a TasteFork, and Watcher TurnCompleted not transitioning cleanly to Done.
    use aethereal_bloomery_llm::{TurnCompleted, TurnStopReason};
    use aethereal_bloomery_swarm::NodePhase;

    let (mut harness, _dir) = build_swarm_harness("turn-completed-kinds")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();
    let bus = harness.root::<StageBus>();

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(31),
            stage: WorkspaceStageId::Project(ProjectId::new(60)),
            goal: text!("Ship stabilization fixes"),
            graph: foundry(text!("swarm"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(31) }));

    let arch_session = swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(31), NodeId::from_static("architect")))
        .expect("arch session");
    append_journal_event(
        &mut harness,
        &TurnCompleted {
            session: arch_session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: text!("Architecture plan ready for builder."),
            slots: BTreeMap::new(),
        },
    )?;

    let builder_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(31), NodeId::from_static("builder")))
            .expect("builder session");
    append_journal_event(
        &mut harness,
        &TurnCompleted {
            session: builder_session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: text!("Implemented fixes and verified build."),
            slots: BTreeMap::new(),
        },
    )?;

    let reviewer_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(31), NodeId::from_static("adversarial-reviewer")))
            .expect("reviewer session");
    append_journal_event(
        &mut harness,
        &TurnCompleted {
            session: reviewer_session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: text!("Found minor naming question without explicit verdict tool call."),
            slots: BTreeMap::new(),
        },
    )?;

    let ask = harness.ask(bus, &ReadStageSnapshot)?;
    settle_swarm(&mut harness);
    let Answered::Yes(snap) = harness.answer(ask)? else {
        return Err(Unheard::Program(String::from("ReadStageSnapshot unanswered")));
    };
    let run = snap.swarm.runs.iter().find(|r| r.run_id == SwarmRunId::new(31)).expect("foundry run");
    assert!(run.board.iter().any(|p| p.kind.as_str() == "handoff" && p.body.as_str().contains("Architecture plan")));
    assert!(
        run.board.iter().any(|p| p.kind.as_str() == "gate-note" && p.body.as_str().contains("minor naming question"))
    );
    let reviewer = run.nodes.iter().find(|n| n.id.as_str() == "adversarial-reviewer").expect("reviewer");
    assert_eq!(reviewer.phase, NodePhase::Waiting);
    assert_eq!(run.active_forks.len(), 1);
    assert_eq!(run.active_forks[0].options, vec![text!("Pass & Advance"), text!("Request Rework")]);

    let resume = harness.ask(director, &ResumeSwarmRun { run_id: SwarmRunId::new(31) })?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(resume)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(31) }));

    advance_main_head_cas(&mut harness)?;
    let watcher_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(31), NodeId::from_static("code-advisor")))
            .expect("watcher session");
    append_journal_event(
        &mut harness,
        &TurnCompleted {
            session: watcher_session,
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: text!("Hygiene check: zero redundant allocations."),
            slots: BTreeMap::new(),
        },
    )?;

    let final_ask = harness.ask(bus, &ReadStageSnapshot)?;
    settle_swarm(&mut harness);
    let Answered::Yes(final_snap) = harness.answer(final_ask)? else {
        return Err(Unheard::Program(String::from("final ReadStageSnapshot unanswered")));
    };
    let final_run = final_snap.swarm.runs.iter().find(|r| r.run_id == SwarmRunId::new(31)).expect("final run");
    let watcher = final_run.nodes.iter().find(|n| n.id.as_str() == "code-advisor").expect("watcher");
    assert_eq!(watcher.phase, NodePhase::Done);
    assert!(final_run.board.iter().any(|p| p.kind.as_str() == "watcher" && p.body.as_str().contains("Hygiene check")));
    Ok(())
}

#[test]
fn session_faulted_marks_node_failed_posts_board_fault_and_pauses_run() -> Result<(), Unheard> {
    // Catches SessionFaulted leaving crashed nodes stuck in green Working instead of flipping red Failed, posting to
    // the Board, and pausing the run.
    use aethereal_bloomery_llm::SessionFaulted;
    use aethereal_bloomery_swarm::NodePhase;

    let (mut harness, _dir) = build_swarm_harness("session-faulted")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();
    let bus = harness.root::<StageBus>();

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(32),
            stage: WorkspaceStageId::Project(ProjectId::new(60)),
            goal: text!("Verify fault recovery"),
            graph: foundry(text!("runtime"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(32) }));

    let arch_session = swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(32), NodeId::from_static("architect")))
        .expect("arch session");
    append_journal_event(
        &mut harness,
        &SessionFaulted { session: arch_session, detail: text!("ACP child exited with code 1") },
    )?;

    let dir_snap = query_director(&mut harness)?;
    let run = dir_snap.runs.iter().find(|r| r.run_id == SwarmRunId::new(32)).expect("fault run");
    assert_eq!(run.status, RunStatus::Paused(PauseReason::OwnerRequested));

    let ask = harness.ask(bus, &ReadStageSnapshot)?;
    settle_swarm(&mut harness);
    let Answered::Yes(stage_snap) = harness.answer(ask)? else {
        return Err(Unheard::Program(String::from("ReadStageSnapshot unanswered")));
    };
    let stage_run = stage_snap.swarm.runs.iter().find(|r| r.run_id == SwarmRunId::new(32)).expect("stage run");
    assert_eq!(stage_run.status, StageSwarmStatus::Paused);
    assert_eq!(stage_run.stages[0].status.as_str(), "failed");
    let arch = stage_run.nodes.iter().find(|n| n.id.as_str() == "architect").expect("architect node");
    assert_eq!(arch.phase, NodePhase::Failed);
    assert!(arch.last_summary.as_str().contains("ACP child exited with code 1"));
    assert!(arch.recent_activity.iter().any(|line| line.as_str().contains("fault · ACP child exited")));
    assert!(
        stage_run
            .board
            .iter()
            .any(|post| post.kind.as_str() == "fault" && post.body.as_str().contains("ACP child exited with code 1"))
    );
    Ok(())
}

#[test]
fn inject_gate_from_stage_uses_monotonic_ids_without_collision_after_removal() -> Result<(), Unheard> {
    // Catches `inject_gate_from_stage` computing `nodes.len() + 1` and colliding after a node removal shrinks the graph.
    let (mut harness, _dir) = build_swarm_harness("inject-gate-monotonic")?;
    let _ = seed_genesis_heads(&mut harness)?;
    let director = harness.root::<SwarmDirector>();
    let bus = harness.root::<StageBus>();

    let started = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(33),
            stage: WorkspaceStageId::Project(ProjectId::new(60)),
            goal: text!("Verify unique gate IDs"),
            graph: foundry(text!("ui"), Vec::new()),
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(started)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(33) }));

    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::InjectExpertGate {
            run_id: SwarmRunId::new(33),
            stage_id: StageId::from_static("stage-build"),
            after_node: NodeId::from_static("builder"),
            role: text!("Adversarial Code Reviewer"),
        }),
    )?;
    settle_swarm(&mut harness);

    let remove_ack = harness.ask(
        director,
        &MutateSwarmGraph {
            run_id: SwarmRunId::new(33),
            ops: vec![SwarmGraphOp::RemoveNode(NodeId::from_static("code-advisor"))],
            interrupt: false,
        },
    )?;
    settle_swarm(&mut harness);
    assert_eq!(harness.answer(remove_ack)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(33) }));

    harness.tell(
        bus,
        &StageBusCommand::Swarm(StageSwarmAction::InjectExpertGate {
            run_id: SwarmRunId::new(33),
            stage_id: StageId::from_static("stage-build"),
            after_node: NodeId::from_static("builder"),
            role: text!("Pixel-Parity Gate"),
        }),
    )?;
    settle_swarm(&mut harness);

    let ask = harness.ask(bus, &ReadStageSnapshot)?;
    settle_swarm(&mut harness);
    let Answered::Yes(snap) = harness.answer(ask)? else {
        return Err(Unheard::Program(String::from("ReadStageSnapshot unanswered")));
    };
    let run = snap.swarm.runs.iter().find(|r| r.run_id == SwarmRunId::new(33)).expect("run");
    let injected_ids: Vec<&str> =
        run.nodes.iter().map(|n| n.id.as_str()).filter(|id| id.starts_with("gate-injected-")).collect();
    assert_eq!(injected_ids.len(), 2, "both injected gates must coexist without ID collision: {injected_ids:?}");
    assert_ne!(injected_ids[0], injected_ids[1]);
    Ok(())
}

#[test]
fn bloomery_swarm_cli_help_exits_cleanly_and_default_max_steps_handles_loopback_load() {
    // Catches `--help` / `-h` returning an error exit code instead of CliCommand::Help and default max_steps being too
    // low for loopback ACP under CPU load.
    use super::runner::{CliCommand, RunnerOptions, USAGE_TEXT, parse_cli_args};

    assert_eq!(parse_cli_args(["--help"]), Ok(CliCommand::Help(USAGE_TEXT)));
    assert_eq!(parse_cli_args(["-h"]), Ok(CliCommand::Help(USAGE_TEXT)));
    assert!(RunnerOptions::default().max_steps >= 200);
}

fn verify_council_analysis_board_and_report_reap(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    use aethereal_bloomery_swarm::{MustFixItem, NodePhase};

    let director = harness.root::<SwarmDirector>();
    let council_start = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(34),
            stage: WorkspaceStageId::Project(ProjectId::new(58)),
            goal: text!("Audit Swarm Round 2 polish"),
            graph: council(vec![OracleRef::labeled(text!("ADR-0006"))]),
        },
    )?;
    settle_swarm(harness);
    assert_eq!(
        harness.answer(council_start)?,
        Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(34) })
    );

    let verdict_ack = call_swarm_tool::<SwarmSubmitVerdict>(
        harness,
        &SwarmSubmitVerdict {
            run_id: SwarmRunId::new(34),
            gate_id: NodeId::from_static("read-only-lenses"),
            judge_id: text!("lens-1"),
            kind: VerdictKind::Analysis,
            summary: text!("Stage 1 completed architectural pass."),
            must_fix: vec![MustFixItem {
                location: text!("machine/mod.rs"),
                observable_defect: text!("Stage 1 ACP process remained alive"),
                concrete_fix_target: text!("Emit HibernateSlot for Done slots on completion"),
            }],
            do_not_regress: vec![text!("Keep Done status badges green")],
        },
    )?;
    assert!(verdict_ack.quorum_reached);

    let board_slice = call_swarm_tool::<SwarmReadBoard>(
        harness,
        &SwarmReadBoard { run_id: SwarmRunId::new(34), since_seq: 0, limit: 16 },
    )?;
    assert_eq!(board_slice.posts.len(), 1, "settled single-panel Analysis verdict must post to Swarm Board");
    assert_eq!(board_slice.posts[0].kind.as_str(), "analysis");
    assert_eq!(board_slice.posts[0].author.as_str(), "read-only-lenses");
    assert!(board_slice.posts[0].body.as_str().contains("Stage 1 completed architectural pass."));
    assert!(board_slice.posts[0].body.as_str().contains("machine/mod.rs"));
    assert!(board_slice.posts[0].body.as_str().contains("Keep Done status badges green"));

    let report_ack = call_swarm_tool::<SwarmPublishReport>(
        harness,
        &SwarmPublishReport {
            run_id: SwarmRunId::new(34),
            node_id: NodeId::from_static("synthesizer"),
            title: text!("Round 2 Polish Report"),
            body: text!("All findings synthesized cleanly."),
        },
    )?;
    assert_eq!(report_ack.seq, 2);

    let lenses_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(34), NodeId::from_static("read-only-lenses")))
            .expect("lenses session");
    let synth_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(34), NodeId::from_static("synthesizer")))
            .expect("synth session");
    let dir_snap = query_director(harness)?;
    assert!(dir_snap.hibernated_sessions.contains(&lenses_session), "Stage 1 Done slot must be hibernated");
    assert!(dir_snap.hibernated_sessions.contains(&synth_session), "Stage 2 Done slot must be hibernated");

    let stage_snap = read_stage_snapshot(harness)?;
    let council_view =
        stage_snap.swarm.runs.iter().find(|run| run.run_id == SwarmRunId::new(34)).expect("council stage view");
    assert_eq!(council_view.stages[1].status.as_str(), "done", "Stage 2 must display done, never paused");
    let lenses_view = council_view.nodes.iter().find(|n| n.id.as_str() == "read-only-lenses").expect("lenses view");
    let synth_view = council_view.nodes.iter().find(|n| n.id.as_str() == "synthesizer").expect("synth view");
    assert_eq!(lenses_view.phase, NodePhase::Done);
    assert_eq!(synth_view.phase, NodePhase::Done);
    Ok(())
}

fn verify_atelier_blind_quorum_board_and_stop_reap(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    use aethereal_bloomery_swarm::MustFixItem;

    let director = harness.root::<SwarmDirector>();
    let bus = harness.root::<StageBus>();
    let atelier_start = harness.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(35),
            stage: WorkspaceStageId::Project(ProjectId::new(62)),
            goal: text!("Verify blind panel quorum board visibility"),
            graph: atelier(text!("assets/hero"), vec![OracleRef::labeled(text!("silhouette"))]),
        },
    )?;
    settle_swarm(harness);
    assert_eq!(
        harness.answer(atelier_start)?,
        Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(35) })
    );

    let _ = call_swarm_tool::<SwarmSubmitArtifact>(
        harness,
        &SwarmSubmitArtifact {
            run_id: SwarmRunId::new(35),
            node_id: NodeId::from_static("lookdev-lane"),
            branch: Some(HeadRef::Branch(Str::from_static("atelier-r2"))),
            summary: text!("Round 1 lookdev sheet"),
            artifact_digests: Vec::new(),
            metrics: Vec::new(),
        },
    )?;

    for (idx, judge_id) in [(1, "panel-1"), (2, "panel-2")] {
        let partial_ack = call_swarm_tool::<SwarmSubmitVerdict>(
            harness,
            &SwarmSubmitVerdict {
                run_id: SwarmRunId::new(35),
                gate_id: NodeId::from_static("blind-visual-panel"),
                judge_id: text!("{judge_id}"),
                kind: VerdictKind::Rework,
                summary: text!("Judge {idx} noticed flat shadow"),
                must_fix: vec![MustFixItem {
                    location: text!("view:front"),
                    observable_defect: text!("Shadow plane too bright"),
                    concrete_fix_target: text!("Darken AO by 15%"),
                }],
                do_not_regress: vec![text!("Silhouette contour")],
            },
        )?;
        assert!(!partial_ack.quorum_reached);
        let blind_slice = call_swarm_tool::<SwarmReadBoard>(
            harness,
            &SwarmReadBoard { run_id: SwarmRunId::new(35), since_seq: 0, limit: 16 },
        )?;
        assert!(
            blind_slice.posts.is_empty(),
            "3-panel VisualGate must keep Board empty after panelist {idx} to preserve panelist blindness"
        );
    }

    let final_panel_ack = call_swarm_tool::<SwarmSubmitVerdict>(
        harness,
        &SwarmSubmitVerdict {
            run_id: SwarmRunId::new(35),
            gate_id: NodeId::from_static("blind-visual-panel"),
            judge_id: text!("panel-3"),
            kind: VerdictKind::Rework,
            summary: text!("Judge 3 confirmed shadow issue"),
            must_fix: vec![MustFixItem {
                location: text!("view:front"),
                observable_defect: text!("Shadow plane too bright"),
                concrete_fix_target: text!("Darken AO by 15%"),
            }],
            do_not_regress: vec![text!("Silhouette contour")],
        },
    )?;
    assert!(final_panel_ack.quorum_reached);

    let settled_slice = call_swarm_tool::<SwarmReadBoard>(
        harness,
        &SwarmReadBoard { run_id: SwarmRunId::new(35), since_seq: 0, limit: 16 },
    )?;
    assert_eq!(settled_slice.posts.len(), 1, "settling 3-panel quorum must publish aggregated verdict to Board");
    assert_eq!(settled_slice.posts[0].kind.as_str(), "verdict");
    assert!(settled_slice.posts[0].body.as_str().contains("Rework verdict"));
    assert!(settled_slice.posts[0].body.as_str().contains("view:front"));
    assert!(settled_slice.posts[0].body.as_str().contains("Silhouette contour"));

    harness.tell(bus, &StageBusCommand::Swarm(StageSwarmAction::Stop { run_id: SwarmRunId::new(35) }))?;
    settle_swarm(harness);
    let after_stop = query_director(harness)?;
    let builder_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(35), NodeId::from_static("lookdev-lane")))
            .expect("builder session");
    let panel_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(35), NodeId::from_static("blind-visual-panel")))
            .expect("panel session");
    assert!(after_stop.hibernated_sessions.contains(&builder_session));
    assert!(after_stop.hibernated_sessions.contains(&panel_session));
    Ok(())
}

#[test]
fn submit_verdict_posts_to_board_after_quorum_and_publish_report_marks_done_and_reaps_slots() -> Result<(), Unheard> {
    // Catches single-panel Analysis verdicts missing from swarm_read_board, multi-panel blind leaks before quorum,
    // swarm_publish_report leaving Stage 2 paused/hibernated instead of Done, and orphan ACP slots surviving completion
    // or manual Stop.
    let (mut harness, _dir) = build_swarm_harness("r2-verdict-board-and-reap")?;
    let _ = seed_genesis_heads(&mut harness)?;
    verify_council_analysis_board_and_report_reap(&mut harness)?;
    verify_atelier_blind_quorum_board_and_stop_reap(&mut harness)?;
    Ok(())
}

fn build_swarm_harness_at(
    journal_root: &Path,
    acp_sessions: aethereal_bloomery_acp::AcpSessionsSettings,
) -> Result<Harness<Headless>, Unheard> {
    let journal = JournalSettings { root: journal_root.display().to_string(), ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Tools>()
            .root_by::<crate::host::NativeJournal>(journal)
            .root_by_default::<crate::host::NativeDriver>()
            .root::<Processes>()
            .root_with::<Acp>(AcpSettings::default())
            .root::<Mcp>()
            .root_by::<crate::host::NativeAcpSessions>(acp_sessions)
            .root::<StageBus>()
            .root::<SwarmDirector>(),
    )?;
    settle_swarm(&mut harness);
    Ok(harness)
}

fn seed_completed_council_and_paused_foundry(journal_root: &Path) -> Result<(), Unheard> {
    use aethereal_bloomery_acp::AcpSessionsSettings;
    use aethereal_bloomery_swarm::MustFixItem;

    let mut boot_one = build_swarm_harness_at(journal_root, AcpSessionsSettings::default())?;
    let _ = seed_genesis_heads(&mut boot_one)?;
    let director = boot_one.root::<SwarmDirector>();

    let start_council = boot_one.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(36),
            stage: WorkspaceStageId::Project(ProjectId::new(63)),
            goal: text!("Verify two-stage completed run replay reap"),
            graph: council(vec![OracleRef::labeled(text!("zero-leaked-acp"))]),
        },
    )?;
    settle_swarm(&mut boot_one);
    assert_eq!(
        boot_one.answer(start_council)?,
        Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(36) })
    );

    let verdict_ack = call_swarm_tool::<SwarmSubmitVerdict>(
        &mut boot_one,
        &SwarmSubmitVerdict {
            run_id: SwarmRunId::new(36),
            gate_id: NodeId::from_static("read-only-lenses"),
            judge_id: text!("lens-1"),
            kind: VerdictKind::Analysis,
            summary: text!("Stage 1 complete"),
            must_fix: vec![MustFixItem {
                location: text!("journal.rs"),
                observable_defect: text!("Historical slots not reaped on restart"),
                concrete_fix_target: text!("Hibernate inactive replayed slots on startup settle"),
            }],
            do_not_regress: vec![text!("Active running swarms stay live")],
        },
    )?;
    assert!(verdict_ack.quorum_reached);

    let _ = call_swarm_tool::<SwarmPublishReport>(
        &mut boot_one,
        &SwarmPublishReport {
            run_id: SwarmRunId::new(36),
            node_id: NodeId::from_static("synthesizer"),
            title: text!("Replay Reap Report"),
            body: text!("Completed cleanly before restart."),
        },
    )?;

    let start_paused = boot_one.ask(
        director,
        &StartSwarmRun {
            run_id: SwarmRunId::new(37),
            stage: WorkspaceStageId::Project(ProjectId::new(63)),
            goal: text!("Verify paused run replay reap"),
            graph: foundry(text!("src/"), vec![OracleRef::labeled(text!("pause-reap"))]),
        },
    )?;
    settle_swarm(&mut boot_one);
    assert_eq!(
        boot_one.answer(start_paused)?,
        Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(37) })
    );

    let pause_ask =
        boot_one.ask(director, &PauseSwarmRun { run_id: SwarmRunId::new(37), reason: PauseReason::OwnerRequested })?;
    settle_swarm(&mut boot_one);
    assert_eq!(boot_one.answer(pause_ask)?, Answered::Yes(SwarmCommandAck::Accepted { run_id: SwarmRunId::new(37) }));
    Ok(())
}

#[test]
fn startup_journal_replay_reaps_historical_completed_and_paused_swarm_slots() -> Result<(), Unheard> {
    // Catches Bloomery restart replaying historical Completed/Paused Swarm runs without binding Stage 2+ slots
    // or sending HibernateSession to AcpSessions once startup catch-up settles.
    use aethereal_bloomery_acp::AcpSessionsSettings;

    let dir = TempSwarmDir::new("r3-replay-reap");
    let journal_root = dir.0.join("journal");
    seed_completed_council_and_paused_foundry(&journal_root)?;

    let mut boot_two =
        build_swarm_harness_at(&journal_root, AcpSessionsSettings { prewarm: true, ..AcpSessionsSettings::default() })?;
    settle_swarm(&mut boot_two);

    let lenses_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(36), NodeId::from_static("read-only-lenses")))
            .expect("lenses session");
    let synth_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(36), NodeId::from_static("synthesizer")))
            .expect("synth session");
    let paused_worker_session =
        swarm_slot_session_id(&SwarmSlotKey::new(SwarmRunId::new(37), NodeId::from_static("architect")))
            .expect("architect session");

    let snap = query_director(&mut boot_two)?;
    let council_run = snap.runs.iter().find(|r| r.run_id == SwarmRunId::new(36)).expect("replayed council run");
    assert_eq!(council_run.status, RunStatus::Completed);
    let paused_run = snap.runs.iter().find(|r| r.run_id == SwarmRunId::new(37)).expect("replayed paused run");
    assert_eq!(paused_run.status, RunStatus::Paused(PauseReason::OwnerRequested));

    assert!(
        snap.slots.iter().any(|slot| slot.session == lenses_session),
        "startup replay must populate slot_sessions for Stage 1 slot"
    );
    assert!(
        snap.slots.iter().any(|slot| slot.session == synth_session),
        "startup replay must populate slot_sessions for Stage 2 slot"
    );
    assert!(
        snap.slots.iter().any(|slot| slot.session == paused_worker_session),
        "startup replay must populate slot_sessions for paused run slot"
    );
    assert!(
        snap.hibernated_sessions.contains(&lenses_session),
        "startup settle must send HibernateSession for historical Completed Stage 1 slot"
    );
    assert!(
        snap.hibernated_sessions.contains(&synth_session),
        "startup settle must send HibernateSession for historical Completed Stage 2 slot"
    );
    assert!(
        snap.hibernated_sessions.contains(&paused_worker_session),
        "startup settle must send HibernateSession for historical Paused run slot"
    );
    Ok(())
}
