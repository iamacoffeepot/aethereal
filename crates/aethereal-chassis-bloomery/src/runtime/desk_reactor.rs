//! [`DeskReactor`] reacting on its own, each read and query it suspends at answered by the test: the session a desk
//! request opens, with the tools it offers its agent, and the commit a finished turn makes, or does not make when the
//! agent committed its workspace itself (ADR-0065, ADR-0071).

use aethereal_bloomery_build::{BaseLayer, BuildGraph, BuildRecord, BuildRequested, BuildStatus, SabiToolchain};
use aethereal_bloomery_effects::tools::{CallToolRequest, ToolOutcome};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry, HeadMoved, Journaled, Ref, Seq, Symbol};
use aethereal_bloomery_llm::{SessionOpened, SlotName, ToolOffer, TurnCompleted, TurnStopReason};
use aethereal_bloomery_program::{EffectResult, Program, ResumeInput, Run, Step, decode};
use aethereal_bloomery_programs::{
    AgentAction, AgentOutput, AgentSnapshotList, AgentSpawned, AgentTranscript, BoardAction, BoardOutput,
    BuildPublished, BuildQueued, CloseEnvironmentInput, ClosedEnvironmentOutput, CommitWorkspace,
    ControlEnvironmentStage, CrateDeployed, DeployCrate, DeployCrateProgram, DeployPin, DeployTarget,
    DescribeSabiBaseProgram, DiagnosticsOutput, DiagnosticsQuery, DriveEnvironmentScreen, EnvironmentActorLogs,
    EnvironmentScreenInfo, EnvironmentStageCommand, GitLinkAction, GitLinkOutput, HistoryOutput, HistoryQuery,
    InspectScreenInput, InspectScreenProgram, InspectScreenReport, InspectTarget, ManageAgentsInput,
    ManageAgentsProgram, ManageBoardInput, ManageBoardProgram, ManageGitLinksInput, ManageGitLinksProgram,
    PlanCrateGraph, PointerTarget, PublishBuild, ReadAgentTranscript, ReadDiagnosticsInput, ReadDiagnosticsProgram,
    ReadHistoryInput, ReadHistoryProgram, RequestBuild, ScreenActorRef, ScreenTestStep, ScreenTestStepOutcome,
    ScreenTestTarget, SearchTreeProgram, TestScreenInput, TestScreenProgram, TestScreenReport, WaitForBuild,
    WorkspaceCommitted,
};
use aethereal_bloomery_reactor::{ReactorResume, ReactorRun, ReactorSet, ReactorStep, ViewQueryReply, to_bare};
use aethereal_bloomery_reactors::DeskReactor;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    ActiveAgentsHead, BranchHead, BranchSnapshot, BuildEntry, BuildSnapshot, DeskId, DeskLife, DeskRequested,
    DeskSession, DeskSessions, GenesisSnapshot, Release, ReleaseVersion, TREE_PROGRAMS_KEY, WORKSPACE_SLOT,
    desk_branch,
};
use aethereal_data::{
    ActorPath, Budget, Decode, Encode, FixedStr, Kind, KindId, KindName, Plain, Str, from_bytes, text, to_bytes,
};
use aethereal_environments::EnvironmentId;
use aethereal_math::Vec2;
use aethereal_tools::{Done, EngineFigures, Meter, ProcessMemory, RecentLog};
use aethereal_ui::{
    PinLayer, PinName, PinScreen, PinnedScreen, SandboxAction, SandboxInputApplied, ScreenInspected, ScreenList,
    Viewport,
};
use std::collections::BTreeMap;

/// The entry at `seq` of `event`, as the journal records it.
fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K) -> Entry {
    let mut batch = Batch::new();
    batch.event(event, Cause::Seed).unwrap_or_else(|error| panic!("the event stages: {error}"));
    let (_, mut events, _) = batch.into_parts();

    events.remove(0).into_entry(Seq::new(seq), 0)
}

/// A view's answer `answer`.
fn answer<K: Kind + Plain>(answer: &K) -> ViewQueryReply {
    let payload = to_bare(answer).unwrap_or_else(|error| panic!("the answer encodes: {error}"));

    ViewQueryReply::Answer { kind_key: K::KEY, kind_id: KindId::of::<K>(), payload }
}

/// The plain bytes of `artifact`, as the journal answers a read of it.
fn read<K: Plain>(artifact: &K) -> Vec<u8> {
    to_bytes(artifact).unwrap_or_else(|error| panic!("the artifact encodes: {error}"))
}

/// A reference to the artifact `value`.
fn staged<K: Kind + Encode<Journaled>>(value: &K) -> Ref<K> {
    Batch::new().stage(value).unwrap_or_else(|error| panic!("the artifact stages: {error}"))
}

/// The tree of one file holding `text`.
fn tree(text: &str) -> Ref<Tree> {
    let name = aethereal_bloomery_tree::Name::parse("file.rs").unwrap_or_else(|error| panic!("a name: {error:?}"));
    let file = aethereal_bloomery_tree::Node::File(staged(&Blob(text.as_bytes().to_vec())));

    staged(&Tree::new(BTreeMap::from([(name, file)])))
}

/// The desk's first session.
fn session() -> DeskSession {
    DeskSession::first(DeskId(text!("desk")))
}

/// The events of the batch a finished reaction staged, by kind.
fn emitted<K: Kind + Decode<Journaled>>(step: ReactorStep) -> Vec<K> {
    let ReactorStep::Done { batch } = step else {
        panic!("the reaction finishes: {step:?}");
    };
    let (_, events, _) = batch.into_parts();

    events
        .iter()
        .filter(|event| event.kind_key() == K::KEY)
        .filter_map(|event| decode::<K>(event.payload()).ok())
        .collect()
}

/// The offer of the tool `name` among `opened`'s.
fn offer<'a>(opened: &'a SessionOpened, name: &str) -> &'a ToolOffer {
    opened.tools.iter().find(|offer| offer.tool_name.as_str() == name).unwrap_or_else(|| panic!("{name} is offered"))
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end toolset verification test")]
fn a_desk_session_offers_the_consolidated_verb_first_toolset() {
    // Catches regressions in offered tool count, missing verb-first naming, reintroduction of fragmented legacy
    // micro-tools, or missing workspace input/output slot bindings on `submit_patch` and `manage_git_links`.
    let desk = session();
    let id = desk.id().unwrap_or_else(|error| panic!("a session id: {error:?}"));
    let requested = DeskRequested {
        session: desk,
        text: text!("pin a badge"),
        viewport: Vec2::new(800.0, 600.0),
        strokes: Vec::new(),
        pins: Vec::new(),
        media: Vec::new(),
        pin_sources: Vec::new(),
        pin_viewers: Vec::new(),
    };
    let programs = staged(&Blob(b"programs".to_vec()));
    let main = Commit { tree: tree("main"), parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").unwrap_or_else(|error| panic!("a version: {error:?}")),
        source: main_ref,
        programs: BTreeMap::from([(
            FixedStr::try_from(TREE_PROGRAMS_KEY).unwrap_or_else(|_| panic!("a key")),
            programs,
        )]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let genesis = GenesisSnapshot {
        release: Some(staged(&release)),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(1, &requested));
    assert!(matches!(step, ReactorStep::Query(_)), "it asks whether the session is open: {step:?}");
    step = run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no such session"))]));
    assert!(matches!(step, ReactorStep::Query(_)), "it asks which release is active: {step:?}");
    step = run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
    assert!(matches!(step, ReactorStep::Read(_)), "it reads the release: {step:?}");
    step = run.resume(ReactorResume::Artifacts(vec![Some(read(&release))]));
    assert!(matches!(step, ReactorStep::Read(_)), "it reads engine/main's commit: {step:?}");
    step = run.resume(ReactorResume::Artifacts(vec![Some(read(&main))]));
    assert!(matches!(step, ReactorStep::Query(_)), "it checks existing branches: {step:?}");
    step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
    let opened = emitted::<SessionOpened>(step);
    let [opened] = opened.as_slice() else {
        panic!("one session opens: {opened:?}");
    };
    assert_eq!(opened.session, id);

    let expected_main = [
        "list_tree",
        "search_tree",
        "read_file",
        "edit_file",
        "diff_trees",
        "sync_branch",
        "build",
        "inspect_screen",
        "test_screen",
        "read_diagnostics",
        "read_history",
        "describe_sabi_base",
        "manage_board",
        "manage_agents",
        "manage_git_links",
    ];
    let offered_names: Vec<&str> = opened.tools.iter().map(|t| t.tool_name.as_str()).collect();
    assert_eq!(offered_names, expected_main, "Main session must expose the exact 15 verb-first tools");

    let workspace = SlotName::parse(WORKSPACE_SLOT).unwrap_or_else(|error| panic!("a slot: {error:?}"));
    for (name, program) in [
        ("inspect_screen", InspectScreenProgram::NAME),
        ("test_screen", TestScreenProgram::NAME),
        ("read_diagnostics", ReadDiagnosticsProgram::NAME),
        ("read_history", ReadHistoryProgram::NAME),
        ("manage_board", ManageBoardProgram::NAME),
        ("manage_agents", ManageAgentsProgram::NAME),
    ] {
        let offered = offer(opened, name);
        assert_eq!((offered.program.bundle, offered.program.name), (programs, program));
        assert!(offered.input_bindings.is_empty() && offered.output_binding.is_none(), "{name} reads no slot");
    }

    for (name, program) in [
        ("search_tree", SearchTreeProgram::NAME),
        ("sync_branch", aethereal_bloomery_programs::SyncBranchProgram::NAME),
        ("build", aethereal_bloomery_programs::BuildProgram::NAME),
        ("manage_git_links", ManageGitLinksProgram::NAME),
        ("describe_sabi_base", DescribeSabiBaseProgram::NAME),
    ] {
        let bound = offer(opened, name);
        assert_eq!(bound.program.name, program);
        let tree_slot = bound.input_bindings.iter().find(|(field, _)| field.as_str() == "tree").map(|(_, slot)| slot);
        assert_eq!(tree_slot, Some(&workspace), "{name} reads the workspace");
    }
    assert!(offer(opened, "sync_branch").output_binding.is_some(), "sync_branch writes tree back to workspace");
    assert!(offer(opened, "build").output_binding.is_some(), "build writes new_tree back to workspace");
    assert!(!opened.tools.iter().any(|t| t.tool_name.as_str() == "submit_patch"), "submit_patch must be retired");

    let branch = desk_branch(&id).unwrap_or_else(|error| panic!("a branch: {error}"));
    let syncing = offer(opened, "sync_branch").description.clone().unwrap_or_default();
    assert!(syncing.contains(branch.symbol().as_str()), "sync_branch names the session branch: {syncing}");
    let building = offer(opened, "build").description.clone().unwrap_or_default();
    assert!(building.contains(branch.symbol().as_str()), "build names the session branch: {building}");
    let git_links = offer(opened, "manage_git_links").description.clone().unwrap_or_default();
    assert!(git_links.contains(branch.symbol().as_str()), "manage_git_links names the session branch: {git_links}");

    for forbidden in [
        "deploy_crate",
        "publish_build",
        "merge_branch",
        "edit_and_preview",
        "plan_crate_graph",
        "request_build",
        "wait_for_build",
        "build_status",
        "capture_frame",
        "open_environment",
        "open_screen_environment",
        "open_build_environment",
        "inspect_environment",
        "drive_environment",
        "drive_environment_screen",
        "capture_environment",
        "capture_environment_image",
        "close_environment",
        "list_environments",
        "read_recent",
        "actor_logs",
        "engine_stats",
        "render_stats",
        "recent_stalls",
        "commit_log",
        "show_commit",
        "read_file_at",
        "list_screens",
        "pin_screen",
        "unpin_screen",
        "reorder_screen",
        "spawn_agent",
        "list_agents",
        "read_agent_transcript",
        "list_branches",
        "create_branch",
        "commit_workspace",
        "list_links",
        "link_branch",
        "sync_link",
        "unlink_branch",
    ] {
        assert!(
            opened.tools.iter().all(|item| item.tool_name.as_str() != forbidden),
            "Desk session must not offer legacy/gated tool `{forbidden}`"
        );
    }
}

/// What [`DeskReactor`] emits finishing the turn of `workspace` when its feature branch points at `head`.
fn finished(workspace: Ref<Tree>, head: BranchHead) -> Vec<HeadMoved> {
    let desk = session();
    let id = desk.id().unwrap_or_else(|error| panic!("a session id: {error:?}"));
    let slot = SlotName::parse(WORKSPACE_SLOT).unwrap_or_else(|error| panic!("a slot: {error:?}"));
    let completed = TurnCompleted {
        session: id,
        stop_reason: TurnStopReason::EndTurn,
        assistant_text: Str::default(),
        slots: BTreeMap::from([(slot, workspace.erase())]),
    };
    let genesis = GenesisSnapshot {
        release: None,
        main_source: Some(head.commit),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: Some(DeskSessions { last: desk, life: DeskLife::Live }),
    };

    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(9, &completed));
    assert!(matches!(step, ReactorStep::Query(_)), "it checks AgentView for the session: {step:?}");
    step = run.resume(ReactorResume::Answers(vec![answer(&aethereal_bloomery_views::AgentAnswer::Summary(None))]));
    assert!(matches!(step, ReactorStep::Query(_)), "it asks which desk asked for the session: {step:?}");
    step = run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
    assert!(matches!(step, ReactorStep::Query(_)), "it asks where the branch points: {step:?}");
    step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: vec![head] })]));

    emitted::<HeadMoved>(step)
}

#[test]
fn a_turn_whose_workspace_the_agent_committed_mid_turn_is_not_committed_again() {
    // Catches a turn's end committing the workspace once more after `commit_workspace` committed it mid-turn, which
    // would leave the branch a commit past the one the agent built and deployed, with the same tree; and a turn that
    // changed the workspace since left uncommitted.
    let desk = session();
    let id = desk.id().unwrap_or_else(|error| panic!("a session id: {error:?}"));
    let branch = desk_branch(&id).unwrap_or_else(|error| panic!("a branch: {error}"));
    let committed = tree("committed");
    let commit = staged(&Commit { tree: committed, parents: Vec::new(), message: text!("mid-turn"), author: None });
    let head = BranchHead { head: branch.symbol(), commit, tree: committed };

    assert_eq!(finished(committed, head), [], "the branch holds the workspace already");
    let moved = finished(tree("edited after"), head);
    let [moved] = moved.as_slice() else {
        panic!("a workspace changed since is committed once: {moved:?}");
    };
    assert_eq!(moved.symbol, branch.symbol());
}

/// Drives `DeployCrateProgram` in-process, feeding `handler` each `CallToolRequest` effect until completion.
fn run_deploy_crate(input: &DeployCrate, mut handler: impl FnMut(&str, &[u8]) -> ToolOutcome) -> CrateDeployed {
    let input_ref = staged(input).erase();
    let input_bytes = to_bytes(input).unwrap_or_else(|error| panic!("deploy_crate input encodes: {error}"));
    let mut run = Run::new();
    let mut step = run.start::<DeployCrateProgram>(input_ref, &input_bytes);
    loop {
        match step {
            Step::Effect(effect) => {
                let request: CallToolRequest = from_bytes(&effect.payload, &mut Budget::new(1 << 20))
                    .unwrap_or_else(|error| panic!("CallToolRequest decodes: {error}"));
                let outcome = handler(request.tool.as_str(), &request.input);
                let payload = to_bytes(&outcome).unwrap_or_else(|error| panic!("ToolOutcome encodes: {error}"));
                step = run.resume(ResumeInput::EffectReply(EffectResult {
                    kind_key: ToolOutcome::KEY,
                    kind_id: KindId::of::<ToolOutcome>(),
                    payload,
                }));
            }
            Step::Done { result, batch } => {
                let bytes = batch
                    .artifacts()
                    .iter()
                    .find(|artifact| artifact.reference().digest() == result.digest())
                    .map_or_else(
                        || panic!("result artifact staged in batch"),
                        aethereal_bloomery_journal::StagedArtifact::payload,
                    );
                return decode::<CrateDeployed>(bytes).unwrap_or_else(|error| panic!("CrateDeployed decodes: {error}"));
            }
            other => panic!("unexpected deploy_crate step: {other:?}"),
        }
    }
}

/// Decodes a tool input payload in `deploy_crate` tests.
fn decode_input<T: Plain>(bytes: &[u8]) -> T {
    from_bytes(bytes, &mut Budget::new(1 << 20)).unwrap_or_else(|error| panic!("tool input decodes: {error}"))
}

/// Encodes a successful tool output into `ToolOutcome::Output`.
fn tool_ok<T: Plain>(value: &T) -> ToolOutcome {
    ToolOutcome::Output(to_bytes(value).unwrap_or_else(|error| panic!("tool output encodes: {error}")))
}

/// Builds a synthetic `BuildSnapshot` holding one entry for `build` with `status`.
fn snapshot_for(build: Seq, tree_ref: Ref<Tree>, status: BuildStatus) -> BuildSnapshot {
    let request = BuildRequested {
        target: text!("calc"),
        tree: tree_ref,
        toolchain: staged(&SabiToolchain {
            analyse: staged(&Blob(Vec::new())),
            emit: staged(&Blob(Vec::new())),
            link: staged(&Blob(Vec::new())),
        }),
        base: staged(&BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        }),
        graph: staged(&BuildGraph { target: text!("calc"), crates: Vec::new() }),
    };
    let is_running = matches!(status, BuildStatus::Running);
    let entry =
        BuildEntry { build, record: BuildRecord { request, completed_steps: 3, failed_steps: Vec::new(), status } };
    let mut snapshot = BuildSnapshot::default();
    if is_running {
        snapshot.active = Some(entry);
    } else {
        snapshot.ended.push(entry);
    }
    snapshot
}

#[test]
fn deploy_crate_commits_plans_builds_publishes_and_pins_in_one_call() {
    // Catches `deploy_crate` skipping any stage, failing to infer the sole published actor kind for `pin`, or
    // passing the wrong commit/build between stages.
    let ws = tree("fn main() {}");
    let commit = staged(&Commit { tree: ws, parents: Vec::new(), message: text!("deploy calc"), author: None });
    let kind = KindName::new("bloomery.calculator");
    let pin_name = PinName::new("calculator");
    let pinned_reply = PinnedScreen {
        name: pin_name.clone(),
        kind: kind.clone(),
        layer: PinLayer::Board,
        actor: ActorPath::new("aether.ui.board/bloomery.calculator:1"),
    };
    let mut calls = Vec::new();
    let input = DeployCrate {
        tree: ws,
        branch: text!("branch/desk-1"),
        crate_dir: text!("crates/aethereal-chassis-bloomery/guests/calc"),
        message: None,
        promote: None,
        pin: Some(DeployPin { name: pin_name.clone(), kind: None, layer: None, at: None }),
        timeout_millis: Some(30_000),
    };
    let outcome = run_deploy_crate(&input, |tool, bytes| {
        calls.push(tool.to_owned());
        match tool {
            "commit_workspace" => {
                let req: CommitWorkspace = decode_input(bytes);
                assert_eq!(req.branch.as_str(), "branch/desk-1");
                assert_eq!(req.message.as_str(), "deploy crates/aethereal-chassis-bloomery/guests/calc");
                tool_ok(&WorkspaceCommitted { head: Symbol::new("branch/desk-1"), commit, tree: ws, changed: true })
            }
            "plan_crate_graph" => {
                assert_eq!(decode_input::<PlanCrateGraph>(bytes).tree, ws);
                tool_ok(&BuildGraph { target: text!("calc"), crates: Vec::new() })
            }
            "request_build" => {
                assert_eq!(decode_input::<RequestBuild>(bytes).tree, ws);
                tool_ok(&BuildQueued { build: Seq::new(42) })
            }
            "wait_for_build" => {
                let req: WaitForBuild = decode_input(bytes);
                assert_eq!((req.build, req.timeout_millis), (Seq::new(42), Some(30_000)));
                let status = BuildStatus::Completed {
                    wasm: staged(&Blob(b"wasm".to_vec())),
                    cached_steps: 1,
                    ran_steps: 2,
                    diagnostics: text!(""),
                };
                tool_ok(&snapshot_for(Seq::new(42), ws, status))
            }
            "publish_build" => {
                let req: PublishBuild = decode_input(bytes);
                assert_eq!(
                    (req.target, req.builds, req.promote),
                    (DeployTarget::Commit(commit), vec![Seq::new(42)], false)
                );
                tool_ok(&BuildPublished {
                    commit,
                    tree: ws,
                    builds: vec![Seq::new(42)],
                    modules: vec![staged(&Blob(b"wasm".to_vec()))],
                    publish: 7,
                    kinds: vec![kind.clone()],
                    promoted: false,
                })
            }
            "list_screens" => tool_ok(&ScreenList {
                board: ActorPath::new("aether.ui.board"),
                viewport: Viewport::window(1280, 720, 1.0),
                screens: Vec::new(),
            }),
            "pin_screen" => {
                let req: PinScreen = decode_input(bytes);
                assert_eq!((req.name, req.kind), (pin_name.clone(), kind.clone()));
                tool_ok(&pinned_reply)
            }
            other => panic!("unexpected tool call: {other}"),
        }
    });

    assert_eq!(
        calls,
        [
            "commit_workspace",
            "plan_crate_graph",
            "request_build",
            "wait_for_build",
            "publish_build",
            "list_screens",
            "pin_screen"
        ]
    );
    match outcome {
        CrateDeployed::Published { build, cached_steps, ran_steps, pinned, .. } => {
            assert_eq!((build, cached_steps, ran_steps), (Seq::new(42), 1, 2));
            assert_eq!(pinned, Some(pinned_reply));
        }
        other => panic!("expected Published, got {other:?}"),
    }
}

#[test]
fn deploy_crate_skips_pin_when_same_screen_is_already_pinned() {
    // Catches re-deploying an already-pinned screen failing on a duplicate `pin_screen` call instead of returning the
    // existing pin that `publish_build` upgraded in place.
    let ws = tree("fn main() {}");
    let commit = staged(&Commit { tree: ws, parents: Vec::new(), message: text!("redeploy"), author: None });
    let kind = KindName::new("bloomery.calculator");
    let pin_name = PinName::new("calculator");
    let existing = PinnedScreen {
        name: pin_name.clone(),
        kind: kind.clone(),
        layer: PinLayer::Board,
        actor: ActorPath::new("aether.ui.board/bloomery.calculator:1"),
    };
    let mut calls = Vec::new();

    let input = DeployCrate {
        tree: ws,
        branch: text!("branch/desk-1"),
        crate_dir: text!("crates/aethereal-chassis-bloomery/guests/calc"),
        message: Some(text!("update colors")),
        promote: Some(false),
        pin: Some(DeployPin { name: pin_name, kind: None, layer: None, at: None }),
        timeout_millis: None,
    };
    let outcome = run_deploy_crate(&input, |tool, _| {
        calls.push(tool.to_owned());
        match tool {
            "commit_workspace" => {
                tool_ok(&WorkspaceCommitted { head: Symbol::new("branch/desk-1"), commit, tree: ws, changed: true })
            }
            "plan_crate_graph" => tool_ok(&BuildGraph { target: text!("calc"), crates: Vec::new() }),
            "request_build" => tool_ok(&BuildQueued { build: Seq::new(43) }),
            "wait_for_build" => tool_ok(&snapshot_for(
                Seq::new(43),
                ws,
                BuildStatus::Completed {
                    wasm: staged(&Blob(b"wasm".to_vec())),
                    cached_steps: 0,
                    ran_steps: 3,
                    diagnostics: text!(""),
                },
            )),
            "publish_build" => tool_ok(&BuildPublished {
                commit,
                tree: ws,
                builds: vec![Seq::new(43)],
                modules: vec![staged(&Blob(b"wasm".to_vec()))],
                publish: 8,
                kinds: vec![kind.clone()],
                promoted: false,
            }),
            "list_screens" => tool_ok(&ScreenList {
                board: ActorPath::new("aether.ui.board"),
                viewport: Viewport::window(1280, 720, 1.0),
                screens: vec![existing.clone()],
            }),
            other => panic!("unexpected tool call (pin_screen must be skipped): {other}"),
        }
    });

    assert!(!calls.iter().any(|tool| tool == "pin_screen"));
    assert!(matches!(outcome, CrateDeployed::Published { pinned: Some(pin), .. } if pin == existing));
}

#[test]
fn deploy_crate_returns_build_failed_with_diagnostics_without_publishing() {
    // Catches compile errors faulting or attempting to publish a failed build instead of returning structured
    // `BuildFailed` diagnostics directly to the agent.
    let ws = tree("broken rust");
    let commit = staged(&Commit { tree: ws, parents: Vec::new(), message: text!("try"), author: None });
    let mut calls = Vec::new();

    let input = DeployCrate {
        tree: ws,
        branch: text!("branch/desk-1"),
        crate_dir: text!("crates/aethereal-chassis-bloomery/guests/calc"),
        message: None,
        promote: None,
        pin: None,
        timeout_millis: None,
    };
    let outcome = run_deploy_crate(&input, |tool, _| {
        calls.push(tool.to_owned());
        match tool {
            "commit_workspace" => {
                tool_ok(&WorkspaceCommitted { head: Symbol::new("branch/desk-1"), commit, tree: ws, changed: true })
            }
            "plan_crate_graph" => tool_ok(&BuildGraph { target: text!("calc"), crates: Vec::new() }),
            "request_build" => tool_ok(&BuildQueued { build: Seq::new(44) }),
            "wait_for_build" => tool_ok(&snapshot_for(
                Seq::new(44),
                ws,
                BuildStatus::Failed {
                    failed_crate: text!("calc"),
                    detail: text!("analyse failed"),
                    diagnostics: text!("error[E0308]: mismatched types"),
                },
            )),
            other => panic!("must stop after build failure, saw: {other}"),
        }
    });

    assert_eq!(calls, ["commit_workspace", "plan_crate_graph", "request_build", "wait_for_build"]);
    assert_eq!(
        outcome,
        CrateDeployed::BuildFailed {
            commit,
            tree: ws,
            changed: true,
            build: Seq::new(44),
            failed_crate: text!("calc"),
            detail: text!("analyse failed"),
            diagnostics: text!("error[E0308]: mismatched types"),
        }
    );
}

#[test]
fn deploy_crate_returns_timed_out_when_build_is_still_running() {
    // Catches a build that exceeds `timeout_millis` being misreported as published or failing instead of returning
    // `TimedOut` with the queued `build` seq.
    let ws = tree("slow crate");
    let commit = staged(&Commit { tree: ws, parents: Vec::new(), message: text!("slow"), author: None });

    let input = DeployCrate {
        tree: ws,
        branch: text!("branch/desk-1"),
        crate_dir: text!("crates/aethereal-chassis-bloomery/guests/calc"),
        message: None,
        promote: None,
        pin: None,
        timeout_millis: Some(50),
    };
    let outcome = run_deploy_crate(&input, |tool, _| match tool {
        "commit_workspace" => {
            tool_ok(&WorkspaceCommitted { head: Symbol::new("branch/desk-1"), commit, tree: ws, changed: false })
        }
        "plan_crate_graph" => tool_ok(&BuildGraph { target: text!("calc"), crates: Vec::new() }),
        "request_build" => tool_ok(&BuildQueued { build: Seq::new(45) }),
        "wait_for_build" => tool_ok(&snapshot_for(Seq::new(45), ws, BuildStatus::Running)),
        other => panic!("must stop after timeout, saw: {other}"),
    });

    assert_eq!(outcome, CrateDeployed::TimedOut { commit, tree: ws, changed: false, build: Seq::new(45) });
}

#[test]
fn desk_system_prompt_documents_verified_screen_recipe_apis() {
    // Catches typos or missing essentials in `DESK_SYSTEM_PROMPT` (such as the old `Distribute::Between` typo or
    // omitted `Str::copy_str` / `#[on]` `Tick` / `Controls::HOTKEYS`) that previously forced 15+ read_file turns.
    let desk = session();
    let requested = DeskRequested {
        session: desk,
        text: text!("build a game"),
        viewport: Vec2::new(800.0, 600.0),
        strokes: Vec::new(),
        pins: Vec::new(),
        media: Vec::new(),
        pin_sources: Vec::new(),
        pin_viewers: Vec::new(),
    };
    let programs = staged(&Blob(b"programs".to_vec()));
    let main = Commit { tree: tree("main"), parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").unwrap_or_else(|error| panic!("a version: {error:?}")),
        source: main_ref,
        programs: BTreeMap::from([(
            FixedStr::try_from(TREE_PROGRAMS_KEY).unwrap_or_else(|_| panic!("a key")),
            programs,
        )]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let genesis = GenesisSnapshot {
        release: Some(staged(&release)),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    let mut run = ReactorRun::new();
    let _ = run.start::<DeskReactor>(entry(1, &requested));
    let _ = run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no such session"))]));
    let _ = run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
    let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&release))]));
    let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&main))]));
    let step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
    let opened = emitted::<SessionOpened>(step);
    let prompt = opened[0].system.as_str();

    assert!(!prompt.contains("Distribute::Between"), "old typo must not reappear");
    assert!(!prompt.contains("Align::Center"), "British spelling Align::Centre must be used");
    for required in [
        "Distribute::SpaceBetween",
        "Align::Centre",
        "Str::copy_str",
        "Font::Mono",
        "turn.subscribe::<Tick>()",
        "#[on] fn tick",
        "HOTKEYS",
        "show: <bool>",
        "Track::Fraction",
        "Placed::Span",
    ] {
        assert!(prompt.contains(required), "DESK_SYSTEM_PROMPT missing `{required}`");
    }
}

/// Drives any [`Program`] with `CallToolRequest` effects in-process, returning its decoded result and the list of
/// host tools invoked alongside all staged artifacts in its output batch.
fn drive_program<P>(
    input: &P::Input,
    artifacts: &BTreeMap<aethereal_data::Digest, Vec<u8>>,
    mut handler: impl FnMut(&str, &[u8]) -> ToolOutcome,
) -> (P::Result, Vec<String>, BTreeMap<aethereal_data::Digest, Vec<u8>>)
where
    P: Program<Mode = aethereal_bloomery_program::Sampled<(CallToolRequest,)>> + Default + 'static,
    P::Input: Kind + Plain + Encode<Journaled> + 'static,
    P::Result: Kind + Plain + Decode<Journaled> + 'static,
{
    let input_ref = staged(input).erase();
    let input_bytes = to_bytes(input).unwrap_or_else(|error| panic!("program input encodes: {error}"));
    let mut run = Run::new();
    let mut step = run.start::<P>(input_ref, &input_bytes);
    let mut seen_tools = Vec::new();
    loop {
        match step {
            Step::Done { result, batch } => {
                let mut staged_map = BTreeMap::new();
                for artifact in batch.artifacts() {
                    staged_map.insert(artifact.reference().digest(), artifact.payload().to_vec());
                }
                let bytes =
                    staged_map.get(&result.digest()).unwrap_or_else(|| panic!("result artifact staged in batch"));
                let decoded =
                    decode::<P::Result>(bytes).unwrap_or_else(|error| panic!("program result decodes: {error}"));
                return (decoded, seen_tools, staged_map);
            }
            Step::Read(refs) => {
                let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ResumeInput::Artifacts(found));
            }
            Step::Effect(effect) => {
                let req: CallToolRequest = from_bytes(&effect.payload, &mut Budget::new(1 << 20))
                    .unwrap_or_else(|error| panic!("CallToolRequest decodes: {error}"));
                seen_tools.push(String::from(req.tool.as_str()));
                let outcome = handler(req.tool.as_str(), &req.input);
                let payload = to_bytes(&outcome).unwrap_or_else(|error| panic!("ToolOutcome encodes: {error}"));
                step = run.resume(ResumeInput::EffectReply(EffectResult {
                    kind_key: ToolOutcome::KEY,
                    kind_id: KindId::of::<ToolOutcome>(),
                    payload,
                }));
            }
            other @ Step::Fault(_) => panic!("unexpected program step: {other:?}"),
        }
    }
}

fn stage_owned_branch(
    branch: &str,
    base: Symbol,
    artifacts: &mut BTreeMap<aethereal_data::Digest, Vec<u8>>,
) -> Ref<aethereal_bloomery_views::OwnedBranch> {
    let owned = aethereal_bloomery_views::OwnedBranch::new(
        Symbol::parse(branch).unwrap_or_else(|error| panic!("valid branch `{branch}`: {error}")),
        base,
    );
    let owned_ref = staged(&owned);
    artifacts.insert(owned_ref.digest(), read(&owned));
    owned_ref
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end toolset verification test")]
fn agent_created_opens_unified_workbench_for_agent_and_main() {
    use aethereal_bloomery_llm::AgentProfileName;
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel,
    };

    let programs = staged(&Blob(b"programs".to_vec()));
    let main_tree = tree("main");
    let main = Commit { tree: main_tree, parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").unwrap_or_else(|error| panic!("a version: {error:?}")),
        source: main_ref,
        programs: BTreeMap::from([(
            FixedStr::try_from(TREE_PROGRAMS_KEY).unwrap_or_else(|_| panic!("a key")),
            programs,
        )]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let genesis = GenesisSnapshot {
        release: Some(staged(&release)),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };
    let config = AgentConfig {
        profile: AgentProfileName::parse("agy").unwrap_or_else(|error| panic!("profile: {error:?}")),
        model: AgentModelChoice::ProviderDefault,
        thought_level: AgentThoughtLevel::ProviderDefault,
    };

    let agent_created = AgentCreated {
        agent_id: AgentId::new(1),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(1).session(1))
            .unwrap_or_else(|error| panic!("session: {error:?}")),
        generation: 1,
        branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(1)),
        role: AgentRole::Agent,
        scope: AgentScope::Project(aethereal_bloomery_journal::ProjectId::new(1)),
        title: Str::from_static("Polish review markdown"),
        config: config.clone(),
        initial_prompt: Some(Str::from_static("Render markdown in review screen.")),
        initial_media: Vec::new(),
        system_prompt: Str::empty(),
    };
    let open_session = |seq: u64, created: &AgentCreated| -> SessionOpened {
        let mut run = ReactorRun::new();
        let _ = run.start::<DeskReactor>(entry(seq, created));
        let _ = run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no such session"))]));
        let _ = run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
        let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&release))]));
        let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&main))]));
        let step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
        emitted::<SessionOpened>(step).remove(0)
    };

    let verb_prefixes = [
        "list_",
        "search_",
        "read_",
        "edit_",
        "diff_",
        "sync_",
        "build",
        "submit_",
        "inspect_",
        "test_",
        "manage_",
        "describe_",
    ];

    let opened = open_session(1, &agent_created);
    let names: Vec<&str> = opened.tools.iter().map(|t| t.tool_name.as_str()).collect();
    let expected_core = [
        "list_tree",
        "search_tree",
        "read_file",
        "edit_file",
        "diff_trees",
        "sync_branch",
        "build",
        "inspect_screen",
        "test_screen",
        "read_diagnostics",
        "read_history",
        "describe_sabi_base",
    ];
    assert_eq!(names.len(), 12, "isolated agent sessions must receive exactly 12 tools");
    assert_eq!(names, expected_core, "isolated project agents must receive the 12-tool verb-first core");
    for name in &names {
        assert!(verb_prefixes.iter().any(|p| name.starts_with(p)), "tool `{name}` must start with a verb");
    }
    assert!(opened.system.len() <= 4_500, "isolated agent prompt too large: {} bytes", opened.system.len());
    assert!(
        opened.system.contains("StageActor")
            && opened.system.contains("send_patch")
            && !opened.system.contains("submit_patch")
            && opened.system.contains("test_screen")
            && opened.system.contains("read_diagnostics")
            && opened.system.contains("read_history")
    );
    assert!(offer(&opened, "sync_branch").output_binding.is_some());
    assert!(offer(&opened, "build").output_binding.is_some());
    assert!(!opened.tools.iter().any(|t| t.tool_name.as_str() == "submit_patch"));

    let main_created = AgentCreated {
        agent_id: AgentId::MAIN,
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::MAIN.session(1))
            .unwrap_or_else(|error| panic!("session: {error:?}")),
        generation: 1,
        branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::MAIN),
        role: AgentRole::Main,
        scope: AgentScope::General,
        title: Str::from_static("Main"),
        config,
        initial_prompt: None,
        initial_media: Vec::new(),
        system_prompt: Str::empty(),
    };
    let main_opened = open_session(2, &main_created);
    let main_names: Vec<&str> = main_opened.tools.iter().map(|t| t.tool_name.as_str()).collect();
    let expected_main = [
        "list_tree",
        "search_tree",
        "read_file",
        "edit_file",
        "diff_trees",
        "sync_branch",
        "build",
        "inspect_screen",
        "test_screen",
        "read_diagnostics",
        "read_history",
        "describe_sabi_base",
        "manage_board",
        "manage_agents",
        "manage_git_links",
    ];
    assert_eq!(main_names.len(), 15, "Main sessions must receive exactly 15 tools");
    assert_eq!(main_names, expected_main, "Main session must expose the exact 12+3 verb-first toolset");
    for name in &main_names {
        assert!(verb_prefixes.iter().any(|p| name.starts_with(p)), "tool `{name}` must start with a verb");
    }
    assert!(main_opened.system.len() <= 5_000, "Main prompt too large: {} bytes", main_opened.system.len());
}

#[test]
fn agent_turn_completed_and_cancelled_checkpoint_workspace() {
    use aethereal_bloomery_journal::HeadRef;
    use aethereal_bloomery_llm::{AgentProfileName, SessionCancelled};
    use aethereal_bloomery_views::{
        AgentAnswer, AgentConfig, AgentId, AgentModelChoice, AgentPhase, AgentRole, AgentRosterState, AgentScope,
        AgentSummary, AgentThoughtLevel,
    };

    let main_tree = tree("main");
    let main = Commit { tree: main_tree, parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let genesis = GenesisSnapshot {
        release: None,
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };
    let agent_session = aethereal_bloomery_views::agent_wire_session_id(AgentId::new(1).session(1))
        .unwrap_or_else(|error| panic!("session: {error:?}"));

    let summary = AgentSummary {
        agent_id: AgentId::new(1),
        role: AgentRole::Agent,
        scope: AgentScope::General,
        system_prompt: Str::empty(),
        title: Str::from_static("Agent 1"),
        session: agent_session.clone(),
        generation: 1,
        branch: HeadRef::DeskAgent(AgentId::new(1)),
        base_commit: Some(main_ref),
        phase: AgentPhase::Running,
        pinned: false,
        sticky: false,
        roster_state: AgentRosterState::Active,
        effective_bucket: AgentRosterState::Active,
        config: AgentConfig {
            profile: AgentProfileName::parse("agy").unwrap_or_else(|error| panic!("profile: {error:?}")),
            model: AgentModelChoice::ProviderDefault,
            thought_level: AgentThoughtLevel::ProviderDefault,
        },
        behind_main: false,
        open_patch_count: 0,
        last_activity_seq: Seq::new(1),
        created_at_seq: Seq::new(1),
        updated_at_seq: Seq::new(1),
        detail: Str::empty(),
    };
    let edited_tree = tree("edited");
    let slot = SlotName::parse("workspace").unwrap_or_else(|error| panic!("slot: {error:?}"));
    let completed = TurnCompleted {
        session: agent_session.clone(),
        stop_reason: TurnStopReason::EndTurn,
        assistant_text: Str::from_static("Done."),
        slots: BTreeMap::from([(slot, edited_tree.erase())]),
    };
    let branch_head = BranchHead {
        head: HeadRef::DeskAgent(AgentId::new(1)).to_symbol().unwrap_or_else(|error| panic!("sym: {error:?}")),
        commit: main_ref,
        tree: main_tree,
    };
    let branches = BranchSnapshot { heads: vec![branch_head] };
    let mut turn_run = ReactorRun::new();
    let _ = turn_run.start::<DeskReactor>(entry(3, &completed));
    let _ = turn_run.resume(ReactorResume::Answers(vec![answer(&AgentAnswer::Summary(Some(summary)))]));
    let _ = turn_run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
    let done_step = turn_run.resume(ReactorResume::Answers(vec![answer(&branches)]));
    let moved = emitted::<HeadMoved>(done_step);
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].symbol.as_str(), "branch/desk-agent-1");

    let cancelled = SessionCancelled { session: agent_session, reason: Str::from_static("Stopped") };
    let mut cancel_run = ReactorRun::new();
    let _ = cancel_run.start::<DeskReactor>(entry(4, &cancelled));
    let cancel_step = cancel_run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no session"))]));
    assert!(emitted::<HeadMoved>(cancel_step).is_empty());
}

fn build_xray_fixture_artifacts() -> (Ref<Tree>, BTreeMap<aethereal_data::Digest, Vec<u8>>) {
    use aethereal_bloomery_tree::{Name, Node};

    let mut artifacts = BTreeMap::new();
    let style_src = concat!(
        "use aethereal_ui::Style;\n",
        "\n",
        "pub fn projects_new_btn() -> Style {\n",
        "    let mut style = Style::default();\n",
        "    style.radius = 6.0;\n",
        "    style\n",
        "}\n",
    );
    let view_src = concat!(
        "use aethereal_bloomery_desk_ui::styles::chrome::projects_new_btn;\n",
        "\n",
        "pub fn render_header() {\n",
        "    // line 4\n",
        "    // line 5: button marker\n",
        "    let _ = projects_new_btn();\n",
        "}\n",
    );

    let style_blob = Blob(style_src.as_bytes().to_vec());
    let view_blob = Blob(view_src.as_bytes().to_vec());
    let style_ref = staged(&style_blob);
    let view_ref = staged(&view_blob);

    let chrome_tree = Tree::new(BTreeMap::from([(Name::parse("chrome.rs").expect("name"), Node::File(style_ref))]));
    let chrome_ref = staged(&chrome_tree);
    let styles_tree = Tree::new(BTreeMap::from([(Name::parse("styles").expect("name"), Node::Directory(chrome_ref))]));
    let styles_dir_ref = staged(&styles_tree);
    let desk_ui_src_tree =
        Tree::new(BTreeMap::from([(Name::parse("src").expect("name"), Node::Directory(styles_dir_ref))]));
    let desk_ui_src_ref = staged(&desk_ui_src_tree);

    let view_dir_tree = Tree::new(BTreeMap::from([(Name::parse("sidebar.rs").expect("name"), Node::File(view_ref))]));
    let view_dir_ref = staged(&view_dir_tree);
    let desk_src_tree =
        Tree::new(BTreeMap::from([(Name::parse("view").expect("name"), Node::Directory(view_dir_ref))]));
    let desk_src_ref = staged(&desk_src_tree);
    let desk_tree = Tree::new(BTreeMap::from([(Name::parse("src").expect("name"), Node::Directory(desk_src_ref))]));
    let desk_ref = staged(&desk_tree);

    let guests_tree = Tree::new(BTreeMap::from([
        (Name::parse("desk").expect("name"), Node::Directory(desk_ref)),
        (Name::parse("desk-ui").expect("name"), Node::Directory(desk_ui_src_ref)),
    ]));
    let guests_ref = staged(&guests_tree);
    let chassis_tree = Tree::new(BTreeMap::from([(Name::parse("guests").expect("name"), Node::Directory(guests_ref))]));
    let chassis_ref = staged(&chassis_tree);
    let crates_tree = Tree::new(BTreeMap::from([(
        Name::parse("aethereal-chassis-bloomery").expect("name"),
        Node::Directory(chassis_ref),
    )]));
    let crates_ref = staged(&crates_tree);
    let root_tree = Tree::new(BTreeMap::from([(Name::parse("crates").expect("name"), Node::Directory(crates_ref))]));
    let root_ref = staged(&root_tree);

    for (digest, bytes) in [
        (style_ref.digest(), read(&style_blob)),
        (view_ref.digest(), read(&view_blob)),
        (chrome_ref.digest(), read(&chrome_tree)),
        (styles_dir_ref.digest(), read(&styles_tree)),
        (desk_ui_src_ref.digest(), read(&desk_ui_src_tree)),
        (view_dir_ref.digest(), read(&view_dir_tree)),
        (desk_src_ref.digest(), read(&desk_src_tree)),
        (desk_ref.digest(), read(&desk_tree)),
        (guests_ref.digest(), read(&guests_tree)),
        (chassis_ref.digest(), read(&chassis_tree)),
        (crates_ref.digest(), read(&crates_tree)),
        (root_ref.digest(), read(&root_tree)),
    ] {
        artifacts.insert(digest, bytes);
    }

    (root_ref, artifacts)
}

#[test]
fn desk_requested_with_xray_pin_source_inlines_view_and_imported_style_snippets_on_turn_one() {
    use aethereal_bloomery_llm::UserPrompted;
    use aethereal_bloomery_views::{ElementSource, InspectedElement, PickPin, PinSource, PinTarget, ScreenOf};
    use aethereal_math::Rect2;

    let (root_ref, mut artifacts) = build_xray_fixture_artifacts();
    let programs = staged(&Blob(b"programs".to_vec()));
    let main = Commit { tree: root_ref, parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").expect("version"),
        source: main_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let release_ref = staged(&release);
    artifacts.insert(release_ref.digest(), read(&release));
    artifacts.insert(main_ref.digest(), read(&main));
    let genesis = GenesisSnapshot {
        release: Some(release_ref),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    let requested = DeskRequested {
        session: session(),
        text: text!("Make the + New Project button blue"),
        viewport: Vec2::new(1280.0, 800.0),
        strokes: Vec::new(),
        pins: vec![PickPin {
            id: 1,
            label: text!(":desk/projects_new_btn:"),
            at: Vec2::new(40.0, 90.0),
            target: PinTarget::Element(InspectedElement {
                screen: ScreenOf {
                    name: Some(text!("desk")),
                    kind: KindName::new("bloomery.desk"),
                    actor: ActorPath::new("bloomery.desk"),
                },
                key: text!("projects_new_btn"),
                role: text!("button"),
                detail: text!("+ New Project"),
                bounds: Rect2::from_origin_size(Vec2::new(12.0, 80.0), Vec2::new(140.0, 32.0)),
            }),
        }],
        media: Vec::new(),
        pin_sources: vec![PinSource {
            pin_id: 1,
            source: ElementSource {
                file: text!("crates/aethereal-chassis-bloomery/guests/desk/src/view/sidebar.rs"),
                line: 5,
                style: Some(text!("projects_new_btn")),
            },
        }],
        pin_viewers: Vec::new(),
    };

    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(1, &requested));
    let mut query_step = 0u32;
    let done = loop {
        match step {
            ReactorStep::Query(_) => {
                query_step += 1;
                let reply = match query_step {
                    1 => ViewQueryReply::Fault(text!("no such session")),
                    2 => answer(&genesis),
                    3 => answer(&BranchSnapshot { heads: Vec::new() }),
                    other => panic!("unexpected query #{other}"),
                };
                step = run.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let payloads = refs.iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ReactorResume::Artifacts(payloads));
            }
            done @ ReactorStep::Done { .. } => break done,
            ReactorStep::ReadSchema(kind) => panic!("unexpected ReadSchema({kind:?})"),
            ReactorStep::Fault(detail) => panic!("desk_requested with xray pin faulted: {detail}"),
        }
    };

    let prompts = emitted::<UserPrompted>(done);
    let [prompted] = prompts.as_slice() else {
        panic!("expected 1 UserPrompted event: {prompts:?}");
    };
    let text_out = prompted.content.as_str();
    assert!(text_out.contains("crates/aethereal-chassis-bloomery/guests/desk/src/view/sidebar.rs:5"));
    assert!(text_out.contains("let _ = projects_new_btn();"));
    assert!(text_out.contains("crates/aethereal-chassis-bloomery/guests/desk-ui/src/styles/chrome.rs"));
    assert!(text_out.contains("style.radius = 6.0;"));
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end toolset verification test")]
fn test_screen_runs_declarative_steps_captures_png_collects_logs_and_auto_closes() {
    use aethereal_bloomery_llm::{MediaResult, MediaType};
    use aethereal_data::{Schema as _, SchemaNodes, from_json};

    let png_bytes = b"\x89PNG-sandbox-capture".to_vec();
    let actor = ActorPath::new("aether.ui.sandbox/aether.ui.sandbox_host:1/bloomery.pong:0");
    let sample_inspected = ScreenInspected {
        viewport_width: 1280.0,
        viewport_height: 720.0,
        ui_scale: 1.0,
        focused_path: None,
        node_count: 12,
        nodes: Vec::new(),
        findings: Vec::new(),
    };
    let sample_applied = SandboxInputApplied {
        hit_path: Some(text!("0/1")),
        hit_point: Some(Vec2::new(64.0, 32.0)),
        focused_path: None,
        applied: true,
        raised_events: 1,
    };

    let input = TestScreenInput {
        target: ScreenTestTarget::Build {
            build: Seq::new(55),
            kind: KindName::new("bloomery.pong"),
            width: Some(1280),
            height: Some(720),
            scale: None,
            name: None,
        },
        steps: vec![
            ScreenTestStep::Inspect { focus_path: None, include_non_interactive: Some(true) },
            ScreenTestStep::Click { target: PointerTarget::Label { text: text!("Play") } },
            ScreenTestStep::Hover { target: PointerTarget::Path { path: text!("0/2") } },
            ScreenTestStep::Drag { from_x: 10.0, from_y: 20.0, to_x: 100.0, to_y: 20.0, steps: Some(3) },
            ScreenTestStep::Scroll { x: 50.0, y: 50.0, delta_x: 0.0, delta_y: -120.0 },
            ScreenTestStep::Type { text: text!("hi") },
            ScreenTestStep::Key { code: text!("Space"), key: text!(" ") },
            ScreenTestStep::StageAction { action_id: text!("serve") },
            ScreenTestStep::StepFrames { count: 10 },
            ScreenTestStep::Capture { crop: None, longest: Some(1024) },
        ],
        keep_open: None,
    };

    let mut stage_cmds = Vec::new();
    let (media, seen_tools, staged_map): (MediaResult, _, _) =
        drive_program::<TestScreenProgram>(&input, &BTreeMap::new(), |tool, req| match tool {
            "open_build_environment" => tool_ok(&EnvironmentScreenInfo {
                id: EnvironmentId(42),
                name: PinName::new("env-42"),
                kind: KindName::new("bloomery.pong"),
                width_pixels: 1280,
                height_pixels: 720,
                scale: 1.0,
                locked_blob: true,
                actor: actor.clone(),
            }),
            "inspect_environment" => tool_ok(&sample_inspected),
            "drive_environment_screen" => {
                let drive: DriveEnvironmentScreen = decode_input(req);
                assert_eq!(drive.id, EnvironmentId(42));
                assert!(matches!(
                    drive.action,
                    SandboxAction::ClickLabel { .. }
                        | SandboxAction::HoverPath { .. }
                        | SandboxAction::Drag { .. }
                        | SandboxAction::WheelAt { .. }
                        | SandboxAction::TypeText { .. }
                        | SandboxAction::Key { .. }
                ));
                tool_ok(&sample_applied)
            }
            "control_environment_stage" => {
                let ctrl: ControlEnvironmentStage = decode_input(req);
                assert_eq!(ctrl.id, EnvironmentId(42));
                assert_eq!(ctrl.actor, actor);
                stage_cmds.push(ctrl.command);
                tool_ok(&Done {})
            }
            "capture_environment_image" => ToolOutcome::Image { png: png_bytes.clone(), text: text!("1280x720") },
            "read_environment_logs" => tool_ok(&EnvironmentActorLogs { lines: vec![text!("[Warn] paddle clamped")] }),
            "close_environment" => {
                let close: CloseEnvironmentInput = decode_input(req);
                assert_eq!(close.id, EnvironmentId(42));
                tool_ok(&ClosedEnvironmentOutput { id: EnvironmentId(42), written: Vec::new(), removed: Vec::new() })
            }
            other => panic!("unexpected tool in test_screen: {other}"),
        });

    assert_eq!(
        stage_cmds,
        vec![EnvironmentStageCommand::TriggerAction(text!("serve")), EnvironmentStageCommand::StepFrames(10)]
    );
    assert_eq!(
        seen_tools.last().map(String::as_str),
        Some("close_environment"),
        "environment must auto-close on return"
    );
    assert_eq!(media.attachments.len(), 1);
    assert_eq!(media.attachments[0].media_type, MediaType::ImagePng);
    let stored_png: Blob =
        decode(staged_map.get(&media.attachments[0].data.digest()).expect("png staged")).expect("decode staged png");
    assert_eq!(stored_png.0, png_bytes);

    let report_schema = SchemaNodes::of(&TestScreenReport::SHAPE);
    let report_bytes =
        from_json(&report_schema, media.text.as_str(), &mut Budget::new(1 << 20)).expect("parse report JSON");
    let report: TestScreenReport = decode(&report_bytes).expect("decode TestScreenReport");
    assert_eq!(report.environment_id, EnvironmentId(42));
    assert_eq!(report.actor, ScreenActorRef::Path(actor));
    assert!(report.closed);
    assert_eq!(report.steps.len(), 10);
    assert_eq!(report.actor_logs, vec![text!("[Warn] paddle clamped")]);
    assert!(matches!(report.steps[0], ScreenTestStepOutcome::Inspected(_)));
    assert!(matches!(report.steps[9], ScreenTestStepOutcome::Captured { attachment_index: 0, .. }));
}

#[test]
fn inspect_screen_build_target_preserves_multimodal_png_and_auto_closes() {
    use aethereal_bloomery_llm::{MediaResult, MediaType};
    use aethereal_data::{Schema as _, SchemaNodes, from_json};

    let png_bytes = b"\x89PNG-inspect-build".to_vec();
    let sample_inspected = ScreenInspected {
        viewport_width: 1280.0,
        viewport_height: 720.0,
        ui_scale: 1.0,
        focused_path: None,
        node_count: 3,
        nodes: Vec::new(),
        findings: Vec::new(),
    };
    let input = InspectScreenInput {
        target: InspectTarget::Build {
            build: Seq::new(12),
            kind: KindName::new("bloomery.pong"),
            width: Some(1280),
            height: Some(720),
            scale: None,
            name: None,
        },
        include_tree: Some(true),
        include_screenshot: Some(true),
        crop: None,
        longest: Some(1024),
        focus_path: None,
        include_non_interactive: Some(false),
    };
    let (media, seen_tools, staged_map): (MediaResult, _, _) =
        drive_program::<InspectScreenProgram>(&input, &BTreeMap::new(), |tool, _| match tool {
            "open_build_environment" => tool_ok(&EnvironmentScreenInfo {
                id: EnvironmentId(9),
                name: PinName::new("env-9"),
                kind: KindName::new("bloomery.pong"),
                width_pixels: 1280,
                height_pixels: 720,
                scale: 1.0,
                locked_blob: true,
                actor: ActorPath::new("aether.ui.screens/bloomery.pong:0"),
            }),
            "inspect_environment" => tool_ok(&sample_inspected),
            "capture_environment_image" => ToolOutcome::Image { png: png_bytes.clone(), text: text!("1024x576") },
            "close_environment" => {
                tool_ok(&ClosedEnvironmentOutput { id: EnvironmentId(9), written: Vec::new(), removed: Vec::new() })
            }
            other => panic!("unexpected tool in inspect_screen: {other}"),
        });

    assert_eq!(
        seen_tools,
        vec!["open_build_environment", "inspect_environment", "capture_environment_image", "close_environment"]
    );
    assert_eq!(media.attachments.len(), 1);
    assert_eq!(media.attachments[0].media_type, MediaType::ImagePng);
    let stored_png: Blob =
        decode(staged_map.get(&media.attachments[0].data.digest()).expect("png staged")).expect("decode png");
    assert_eq!(stored_png.0, png_bytes);

    let report_schema = SchemaNodes::of(&InspectScreenReport::SHAPE);
    let report_bytes =
        from_json(&report_schema, media.text.as_str(), &mut Budget::new(1 << 20)).expect("parse report JSON");
    let report: InspectScreenReport = decode(&report_bytes).expect("decode InspectScreenReport");
    assert_eq!(report.tree.as_ref().map(|t| t.node_count), Some(3));
    assert_eq!(report.screenshot.as_deref(), Some("1024x576"));
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end toolset verification test")]
fn consolidated_enum_programs_dispatch_diagnostics_history_board_agents_and_git_links() {
    let ws = tree("fn main() {}");
    let commit_val = Commit { tree: ws, parents: Vec::new(), message: text!("genesis"), author: None };
    let commit = staged(&commit_val);

    // 1. read_diagnostics
    let diag_in = ReadDiagnosticsInput { query: DiagnosticsQuery::EngineStats { most: Some(4) } };
    let (diag_out, diag_tools, _) = drive_program::<ReadDiagnosticsProgram>(&diag_in, &BTreeMap::new(), |tool, _| {
        assert_eq!(tool, "engine_stats");
        tool_ok(&EngineFigures {
            process: ProcessMemory::Resident { bytes: 1024 },
            blobs: Meter { bytes: 10, most: 100 },
            backlog: Meter { bytes: 0, most: 100 },
            guest_bytes: 512,
            largest_guests: Vec::new(),
            longest_backlogs: Vec::new(),
        })
    });
    assert_eq!(diag_tools, vec!["engine_stats"]);
    assert!(matches!(diag_out, DiagnosticsOutput::EngineStats(fig) if fig.guest_bytes == 512));

    let recent_in = ReadDiagnosticsInput {
        query: DiagnosticsQuery::RecentEvents { since: None, level: None, contains: None, most: Some(5) },
    };
    let (recent_out, _, _) = drive_program::<ReadDiagnosticsProgram>(&recent_in, &BTreeMap::new(), |tool, _| {
        assert_eq!(tool, "read_recent");
        tool_ok(&RecentLog { entries: Vec::new(), next: 1, left: 0, cut: 0 })
    });
    assert!(matches!(recent_out, DiagnosticsOutput::RecentEvents(r) if r.next == 1));

    // 2. read_history
    let mut artifacts = BTreeMap::new();
    artifacts.insert(commit.digest(), read(&commit_val));
    let hist_in = ReadHistoryInput { query: HistoryQuery::Log { revision: None, limit: Some(5), path: None } };
    let (hist_out, hist_tools, _) = drive_program::<ReadHistoryProgram>(&hist_in, &artifacts, |tool, _| {
        assert_eq!(tool, "list_branches");
        tool_ok(&BranchSnapshot { heads: vec![BranchHead { head: Symbol::new("engine/main"), commit, tree: ws }] })
    });
    assert_eq!(hist_tools, vec!["list_branches"]);
    assert!(matches!(hist_out, HistoryOutput::Log(log) if log.commits.len() == 1));

    // 3. manage_board
    let board_in = ManageBoardInput {
        action: BoardAction::Pin {
            name: PinName::new("pong"),
            kind: KindName::new("bloomery.pong"),
            layer: Some(PinLayer::Board),
            at: None,
        },
    };
    let (board_out, board_tools, _) = drive_program::<ManageBoardProgram>(&board_in, &BTreeMap::new(), |tool, req| {
        assert_eq!(tool, "pin_screen");
        let pin: PinScreen = decode_input(req);
        tool_ok(&PinnedScreen {
            name: pin.name,
            kind: pin.kind,
            layer: PinLayer::Board,
            actor: ActorPath::new("aether.ui.board/bloomery.pong:1"),
        })
    });
    assert_eq!(board_tools, vec!["pin_screen"]);
    assert!(matches!(board_out, BoardOutput::Pinned(p) if p.name.key().as_str() == "pong"));

    // 4. manage_agents
    let agent_in = ManageAgentsInput {
        action: AgentAction::Spawn {
            title: text!("Build clock"),
            prompt: text!("Build a clock stage"),
            scope: None,
            profile: None,
            model: None,
            thought_level: None,
        },
    };
    let (agent_out, agent_tools, _) = drive_program::<ManageAgentsProgram>(&agent_in, &BTreeMap::new(), |tool, _| {
        assert_eq!(tool, "spawn_agent");
        tool_ok(&AgentSpawned {
            agent_id: 3,
            session: text!("agent-3-g1"),
            generation: 1,
            branch: text!("branch/desk-agent-3"),
            scope: aethereal_bloomery_views::AgentScope::General,
            title: text!("Build clock"),
            profile: text!("agy"),
        })
    });
    assert_eq!(agent_tools, vec!["spawn_agent"]);
    assert!(matches!(agent_out, AgentOutput::Spawned(s) if s.agent_id == 3));

    let list_agents_in = ManageAgentsInput { action: AgentAction::List { include_archived: Some(false) } };
    let (list_agents_out, _, _) = drive_program::<ManageAgentsProgram>(&list_agents_in, &BTreeMap::new(), |tool, _| {
        assert_eq!(tool, "list_agents");
        tool_ok(&AgentSnapshotList { agents: Vec::new() })
    });
    assert!(matches!(list_agents_out, AgentOutput::Listed(_)));

    let tx_in =
        ManageAgentsInput { action: AgentAction::ReadTranscript { agent_id: 3, limit: Some(10), before: Some(7) } };
    let (tx_out, _, _) = drive_program::<ManageAgentsProgram>(&tx_in, &BTreeMap::new(), |tool, req| {
        assert_eq!(tool, "read_agent_transcript");
        // Catches a page that reads the newest entries again, its `before` or `limit` not passed on.
        assert_eq!(
            decode_input::<ReadAgentTranscript>(req),
            ReadAgentTranscript { agent_id: 3, limit: Some(10), before: Some(7) }
        );
        tool_ok(&AgentTranscript { agent_id: 3, ..Default::default() })
    });
    assert!(matches!(tx_out, AgentOutput::Transcript(t) if t.agent_id == 3));

    // 5. manage_git_links
    let mut links_artifacts = BTreeMap::new();
    let links_owned =
        stage_owned_branch("branch/desk-1", aethereal_bloomery_views::MAIN_SOURCE.symbol(), &mut links_artifacts);
    let links_in = ManageGitLinksInput {
        tree: ws,
        owned_branch: links_owned,
        action: GitLinkAction::CommitWorkspace { branch: text!("branch/desk-1"), message: text!("checkpoint") },
    };
    let (links_out, links_tools, _) =
        drive_program::<ManageGitLinksProgram>(&links_in, &links_artifacts, |tool, req| {
            assert_eq!(tool, "commit_workspace");
            let cw: CommitWorkspace = decode_input(req);
            assert_eq!(cw.tree, ws);
            tool_ok(&WorkspaceCommitted { head: Symbol::new("branch/desk-1"), commit, tree: ws, changed: true })
        });
    assert_eq!(links_tools, vec!["commit_workspace"]);
    assert!(matches!(links_out, GitLinkOutput::Committed(c) if c.changed));
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end toolset verification test")]
fn agent_created_and_agent_prompted_resolve_crate_relative_and_reexported_desk_style_xray_snippets() {
    use aethereal_bloomery_llm::{AgentProfileName, UserPrompted};
    use aethereal_bloomery_tree::{Name, Node};
    use aethereal_bloomery_views::{
        AgentAnswer, AgentConfig, AgentCreated, AgentDetail, AgentId, AgentModelChoice, AgentPhase, AgentPrompted,
        AgentRole, AgentRosterState, AgentScope, AgentSummary, AgentThoughtLevel, ElementSource,
    };

    // Build a workspace tree matching real Desk re-exports (`guests/desk/src/lib.rs` re-exporting
    // `aethereal_bloomery_desk_ui::styles`, `guests/desk-ui/src/styles/mod.rs` -> `chrome.rs`) AND a Sabi-compiled
    // guest stage (`guests/pong/src/lib.rs`) whose `file!()` is crate-relative `"src/lib.rs"`.
    let mut artifacts = BTreeMap::new();
    let chrome_src = Blob(
        concat!(
            "pub fn projects_new_btn() -> Style {\n",
            "    let mut style = Style::default();\n",
            "    style.radius = 6.0;\n",
            "    style\n",
            "}\n",
        )
        .as_bytes()
        .to_vec(),
    );
    let styles_mod_src = Blob(b"mod chrome;\npub use chrome::*;\n".to_vec());
    let desk_lib_src = Blob(b"pub use aethereal_bloomery_desk_ui::{code, styles};\n".to_vec());
    let sidebar_src = Blob(
        concat!(
            "use crate::styles::{\n",
            "    projects_new_btn,\n",
            "};\n",
            "pub fn render_sidebar() {\n",
            "    let _ = projects_new_btn();\n",
            "}\n",
        )
        .as_bytes()
        .to_vec(),
    );
    let pong_src = Blob(concat!("pub fn paddle_speed() -> f32 {\n", "    420.0\n", "}\n",).as_bytes().to_vec());

    let chrome_ref = staged(&chrome_src);
    let styles_mod_ref = staged(&styles_mod_src);
    let desk_lib_ref = staged(&desk_lib_src);
    let sidebar_ref = staged(&sidebar_src);
    let pong_ref = staged(&pong_src);

    let styles_dir = Tree::new(BTreeMap::from([
        (Name::parse("chrome.rs").expect("n"), Node::File(chrome_ref)),
        (Name::parse("mod.rs").expect("n"), Node::File(styles_mod_ref)),
    ]));
    let styles_dir_ref = staged(&styles_dir);
    let desk_ui_src = Tree::new(BTreeMap::from([(Name::parse("styles").expect("n"), Node::Directory(styles_dir_ref))]));
    let desk_ui_src_ref = staged(&desk_ui_src);
    let desk_ui_dir = Tree::new(BTreeMap::from([(Name::parse("src").expect("n"), Node::Directory(desk_ui_src_ref))]));
    let desk_ui_ref = staged(&desk_ui_dir);

    let view_dir = Tree::new(BTreeMap::from([(Name::parse("sidebar.rs").expect("n"), Node::File(sidebar_ref))]));
    let view_ref = staged(&view_dir);
    let desk_src = Tree::new(BTreeMap::from([
        (Name::parse("lib.rs").expect("n"), Node::File(desk_lib_ref)),
        (Name::parse("view").expect("n"), Node::Directory(view_ref)),
    ]));
    let desk_src_ref = staged(&desk_src);
    let desk_dir = Tree::new(BTreeMap::from([(Name::parse("src").expect("n"), Node::Directory(desk_src_ref))]));
    let desk_ref = staged(&desk_dir);

    let pong_src_dir = Tree::new(BTreeMap::from([(Name::parse("lib.rs").expect("n"), Node::File(pong_ref))]));
    let pong_src_ref = staged(&pong_src_dir);
    let pong_dir = Tree::new(BTreeMap::from([(Name::parse("src").expect("n"), Node::Directory(pong_src_ref))]));
    let pong_ref_dir = staged(&pong_dir);

    let guests_dir = Tree::new(BTreeMap::from([
        (Name::parse("desk").expect("n"), Node::Directory(desk_ref)),
        (Name::parse("desk-ui").expect("n"), Node::Directory(desk_ui_ref)),
        (Name::parse("pong").expect("n"), Node::Directory(pong_ref_dir)),
    ]));
    let guests_ref = staged(&guests_dir);
    let chassis_dir = Tree::new(BTreeMap::from([(Name::parse("guests").expect("n"), Node::Directory(guests_ref))]));
    let chassis_ref = staged(&chassis_dir);
    let crates_dir = Tree::new(BTreeMap::from([(
        Name::parse("aethereal-chassis-bloomery").expect("n"),
        Node::Directory(chassis_ref),
    )]));
    let crates_ref = staged(&crates_dir);
    let root_tree = Tree::new(BTreeMap::from([(Name::parse("crates").expect("n"), Node::Directory(crates_ref))]));
    let root_ref = staged(&root_tree);

    let programs = staged(&Blob(b"programs".to_vec()));
    let main_commit = Commit { tree: root_ref, parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main_commit);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").expect("version"),
        source: main_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let release_ref = staged(&release);
    let genesis = GenesisSnapshot {
        release: Some(release_ref),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    for (digest, bytes) in [
        (chrome_ref.digest(), read(&chrome_src)),
        (styles_mod_ref.digest(), read(&styles_mod_src)),
        (desk_lib_ref.digest(), read(&desk_lib_src)),
        (sidebar_ref.digest(), read(&sidebar_src)),
        (pong_ref.digest(), read(&pong_src)),
        (styles_dir_ref.digest(), read(&styles_dir)),
        (desk_ui_src_ref.digest(), read(&desk_ui_src)),
        (desk_ui_ref.digest(), read(&desk_ui_dir)),
        (view_ref.digest(), read(&view_dir)),
        (desk_src_ref.digest(), read(&desk_src)),
        (desk_ref.digest(), read(&desk_dir)),
        (pong_src_ref.digest(), read(&pong_src_dir)),
        (pong_ref_dir.digest(), read(&pong_dir)),
        (guests_ref.digest(), read(&guests_dir)),
        (chassis_ref.digest(), read(&chassis_dir)),
        (crates_ref.digest(), read(&crates_dir)),
        (root_ref.digest(), read(&root_tree)),
        (release_ref.digest(), read(&release)),
        (main_ref.digest(), read(&main_commit)),
    ] {
        artifacts.insert(digest, bytes);
    }

    let config = AgentConfig {
        profile: AgentProfileName::parse("agy").expect("profile"),
        model: AgentModelChoice::ProviderDefault,
        thought_level: AgentThoughtLevel::ProviderDefault,
    };

    // Case 1: Draft `AgentCreated.initial_prompt` carrying `[Viewport markup]` with multi-line `use crate::styles`
    // resolves through `guests/desk/src/lib.rs` -> `guests/desk-ui/src/styles/mod.rs` -> `chrome.rs` on Turn 1!
    let draft_prompt = concat!(
        "Make the + New Project button blue\n\n",
        "[Viewport markup] (logical pixels of a 1280x800 viewport)\n",
        "- Element :desk/projects_new_btn:\n",
        "  actor: bloomery.desk\n",
        "  screen: desk (bloomery.desk)\n",
        "  key: projects_new_btn\n",
        "  role: button\n",
        "  detail: + New Project\n",
        "  source: crates/aethereal-chassis-bloomery/guests/desk/src/view/sidebar.rs:5 (style: projects_new_btn)",
    );
    let created = AgentCreated {
        agent_id: AgentId::new(2),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(2).session(1)).expect("sid"),
        generation: 1,
        branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(2)),
        role: AgentRole::Agent,
        scope: AgentScope::General,
        title: Str::from_static("Button color"),
        config: config.clone(),
        initial_prompt: Some(Str::from_static(draft_prompt)),
        initial_media: Vec::new(),
        system_prompt: Str::empty(),
    };
    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(1, &created));
    let mut q = 0u32;
    let done = loop {
        match step {
            ReactorStep::Query(_) => {
                q += 1;
                let reply = match q {
                    1 => ViewQueryReply::Fault(text!("no such session")),
                    2 => answer(&genesis),
                    3 => answer(&BranchSnapshot { heads: Vec::new() }),
                    other => panic!("unexpected query #{other}"),
                };
                step = run.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let payloads = refs.iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ReactorResume::Artifacts(payloads));
            }
            done @ ReactorStep::Done { .. } => break done,
            other => panic!("unexpected step: {other:?}"),
        }
    };
    let prompts = emitted::<UserPrompted>(done);
    assert_eq!(prompts.len(), 1);
    let out = prompts[0].content.as_str();
    assert!(out.contains("let _ = projects_new_btn();"), "draft turn 1 must inline view snippet: {out}");
    assert!(
        out.contains("style.radius = 6.0;"),
        "draft turn 1 must resolve crate::styles re-export into chrome.rs: {out}"
    );

    // Case 2: `AgentPrompted` with Sabi crate-relative `file: "src/lib.rs"` + `screen: stage-1 (bloomery.pong)` hint
    // resolves `crates/aethereal-chassis-bloomery/guests/pong/src/lib.rs`!
    let summary = AgentSummary {
        agent_id: AgentId::new(3),
        role: AgentRole::Agent,
        scope: AgentScope::Project(aethereal_bloomery_journal::ProjectId::new(1)),
        system_prompt: Str::empty(),
        title: Str::from_static("Pong speed"),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(3).session(1)).expect("sid"),
        generation: 1,
        branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(3)),
        base_commit: Some(main_ref),
        phase: AgentPhase::Idle,
        pinned: false,
        sticky: false,
        roster_state: AgentRosterState::Active,
        effective_bucket: AgentRosterState::Active,
        config,
        behind_main: false,
        open_patch_count: 0,
        last_activity_seq: Seq::new(1),
        created_at_seq: Seq::new(1),
        updated_at_seq: Seq::new(1),
        detail: Str::empty(),
    };
    let prompted = AgentPrompted {
        agent_id: AgentId::new(3),
        content: Str::from_static(concat!(
            "Double paddle speed\n\n",
            "[Viewport markup] (logical pixels of a 1280x720 viewport)\n",
            "- Element :stage-1/paddle:\n",
            "  actor: aether.ui.board/bloomery.pong:1\n",
            "  screen: stage-1 (bloomery.pong)\n",
            "  source: src/lib.rs:2",
        )),
        media: Vec::new(),
        sources: vec![ElementSource { file: Str::from_static("src/lib.rs"), line: 2, style: None }],
    };
    let mut run2 = ReactorRun::new();
    let mut step2 = run2.start::<DeskReactor>(entry(2, &prompted));
    let mut q2 = 0u32;
    let done2 = loop {
        match step2 {
            ReactorStep::Query(_) => {
                q2 += 1;
                let reply = match q2 {
                    1 => answer(&AgentAnswer::Detail(Some(AgentDetail {
                        summary: summary.clone(),
                        timeline: Vec::new(),
                        generations: Vec::new(),
                        patches: Vec::new(),
                    }))),
                    2 => ViewQueryReply::Fault(text!("no such session")),
                    3 => answer(&genesis),
                    4 => answer(&BranchSnapshot { heads: Vec::new() }),
                    other => panic!("unexpected query #{other}"),
                };
                step2 = run2.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let payloads = refs.iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step2 = run2.resume(ReactorResume::Artifacts(payloads));
            }
            done @ ReactorStep::Done { .. } => break done,
            other => panic!("unexpected step: {other:?}"),
        }
    };
    let prompts2 = emitted::<UserPrompted>(done2);
    assert_eq!(prompts2.len(), 1);
    let out2 = prompts2[0].content.as_str();
    assert!(
        out2.contains("420.0"),
        "AgentPrompted must resolve crate-relative src/lib.rs via screen kind hint: {out2}"
    );
}

fn remote_stage_xray_fixture() -> (GenesisSnapshot, BTreeMap<aethereal_data::Digest, Vec<u8>>) {
    use aethereal_bloomery_tree::{Name, Node};

    let mut artifacts = BTreeMap::new();
    let desk_lines = (1..=55).map(|n| format!("// desk_lib_sentinel line {n}")).collect::<Vec<_>>().join("\n");
    let desk_lib_src = Blob(desk_lines.into_bytes());
    let mut bench_lines: Vec<String> = (1..=47).map(|n| format!("// bench_button line {n}")).collect();
    bench_lines.push(String::from("pub fn render_bench_button() {"));
    bench_lines.push(String::from("    let label = \"bench_button_cta_line_49\";"));
    bench_lines.push(String::from("    let _ = label;"));
    bench_lines.push(String::from("}"));
    let bench_lib_src = Blob(bench_lines.join("\n").into_bytes());

    let desk_lib_ref = staged(&desk_lib_src);
    let bench_lib_ref = staged(&bench_lib_src);
    let desk_src = Tree::new(BTreeMap::from([(Name::parse("lib.rs").expect("n"), Node::File(desk_lib_ref))]));
    let desk_src_ref = staged(&desk_src);
    let desk_dir = Tree::new(BTreeMap::from([(Name::parse("src").expect("n"), Node::Directory(desk_src_ref))]));
    let desk_ref = staged(&desk_dir);

    let bench_src = Tree::new(BTreeMap::from([(Name::parse("lib.rs").expect("n"), Node::File(bench_lib_ref))]));
    let bench_src_ref = staged(&bench_src);
    let bench_dir = Tree::new(BTreeMap::from([(Name::parse("src").expect("n"), Node::Directory(bench_src_ref))]));
    let bench_ref = staged(&bench_dir);

    let guests_dir = Tree::new(BTreeMap::from([
        (Name::parse("desk").expect("n"), Node::Directory(desk_ref)),
        (Name::parse("bench_button").expect("n"), Node::Directory(bench_ref)),
    ]));
    let guests_ref = staged(&guests_dir);
    let chassis_dir = Tree::new(BTreeMap::from([(Name::parse("guests").expect("n"), Node::Directory(guests_ref))]));
    let chassis_ref = staged(&chassis_dir);
    let crates_dir = Tree::new(BTreeMap::from([(
        Name::parse("aethereal-chassis-bloomery").expect("n"),
        Node::Directory(chassis_ref),
    )]));
    let crates_ref = staged(&crates_dir);
    let root_tree = Tree::new(BTreeMap::from([(Name::parse("crates").expect("n"), Node::Directory(crates_ref))]));
    let root_ref = staged(&root_tree);

    let programs = staged(&Blob(b"programs".to_vec()));
    let main = Commit { tree: root_ref, parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").expect("version"),
        source: main_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let release_ref = staged(&release);
    for (digest, bytes) in [
        (desk_lib_ref.digest(), read(&desk_lib_src)),
        (bench_lib_ref.digest(), read(&bench_lib_src)),
        (desk_src_ref.digest(), read(&desk_src)),
        (desk_ref.digest(), read(&desk_dir)),
        (bench_src_ref.digest(), read(&bench_src)),
        (bench_ref.digest(), read(&bench_dir)),
        (guests_ref.digest(), read(&guests_dir)),
        (chassis_ref.digest(), read(&chassis_dir)),
        (crates_ref.digest(), read(&crates_dir)),
        (root_ref.digest(), read(&root_tree)),
        (main_ref.digest(), read(&main)),
        (release_ref.digest(), read(&release)),
    ] {
        artifacts.insert(digest, bytes);
    }

    let genesis = GenesisSnapshot {
        release: Some(release_ref),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    (genesis, artifacts)
}

fn drive_fresh_desk_session(
    event_entry: Entry,
    genesis: &GenesisSnapshot,
    artifacts: &BTreeMap<aethereal_data::Digest, Vec<u8>>,
) -> ReactorStep {
    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(event_entry);
    let mut query_index = 0u32;
    loop {
        match step {
            ReactorStep::Query(_) => {
                query_index += 1;
                let reply = match query_index {
                    1 => ViewQueryReply::Fault(text!("no such session")),
                    2 => answer(genesis),
                    3 => answer(&BranchSnapshot { heads: Vec::new() }),
                    other => panic!("unexpected query #{other}"),
                };
                step = run.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let payloads = refs.iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ReactorResume::Artifacts(payloads));
            }
            done @ ReactorStep::Done { .. } => return done,
            other => panic!("unexpected step: {other:?}"),
        }
    }
}

#[test]
fn remote_user_stage_markup_enrichment_resolves_remote_guest_crate_rather_than_desk() {
    // Catches `enrich_agent_prompt` / `extract_markup_screen_hints` resolving a crate-relative `src/lib.rs:49` X-Ray
    // span on an instanced remote User Stage (`bloomery.bench_button:3`) against `desk` instead of `bench_button`.
    use aethereal_bloomery_llm::{AgentProfileName, UserPrompted};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel,
    };

    let (genesis, artifacts) = remote_stage_xray_fixture();
    let draft_prompt = concat!(
        "Restyle this button\n\n",
        "[Viewport markup] (logical pixels of a 1280x800 viewport)\n",
        "- Element :bench_cta:\n",
        "  actor: aether.ui.screens/bloomery.bench_button:3\n",
        "  screen: bench_button:3 (bloomery.bench_button)\n",
        "  key: bench_cta\n",
        "  role: button · aether.render.interface\n",
        "  detail: Run benchmark\n",
        "  source: src/lib.rs:49",
    );
    let created = AgentCreated {
        agent_id: AgentId::new(11),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(11).session(1)).expect("sid"),
        generation: 1,
        branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(11)),
        role: AgentRole::Agent,
        scope: AgentScope::General,
        title: Str::from_static("Bench button"),
        config: AgentConfig {
            profile: AgentProfileName::parse("agy").expect("p"),
            model: AgentModelChoice::default(),
            thought_level: AgentThoughtLevel::Medium,
        },
        initial_prompt: Some(Str::from_static(draft_prompt)),
        initial_media: Vec::new(),
        system_prompt: Str::empty(),
    };

    let done = drive_fresh_desk_session(entry(1, &created), &genesis, &artifacts);
    let prompts = emitted::<UserPrompted>(done);
    assert_eq!(prompts.len(), 1);
    let out = prompts[0].content.as_str();
    assert!(out.contains("bench_button/src/lib.rs"), "must resolve to bench_button crate: {out}");
    assert!(out.contains("bench_button_cta_line_49"), "must inline line 49 from bench_button: {out}");
    assert!(!out.contains("desk_lib_sentinel"), "must not fall back to desk crate: {out}");
}

#[test]
fn desk_requested_remote_user_stage_pin_resolves_remote_guest_crate_rather_than_desk() {
    // Catches `resolve_desk_pin_snippets` preferring the `:3`-suffixed `ScreenOf.name` over `ScreenOf.kind`, which
    // prevented crate-relative `src/lib.rs:49` X-Ray spans on instanced remote User Stages from resolving.
    use aethereal_bloomery_llm::UserPrompted;
    use aethereal_bloomery_views::{ElementSource, InspectedElement, PickPin, PinSource, PinTarget, ScreenOf};
    use aethereal_math::Rect2;

    let (genesis, artifacts) = remote_stage_xray_fixture();
    let requested = DeskRequested {
        session: session(),
        text: text!("Restyle :bench_cta:"),
        viewport: Vec2::new(1280.0, 800.0),
        strokes: Vec::new(),
        pins: vec![PickPin {
            id: 1,
            label: text!(":bench_cta:"),
            at: Vec2::new(100.0, 120.0),
            target: PinTarget::Element(InspectedElement {
                screen: ScreenOf {
                    name: Some(text!("bench_button:3")),
                    kind: KindName::new("bloomery.bench_button"),
                    actor: ActorPath::new("aether.ui.screens/bloomery.bench_button:3"),
                },
                key: text!("bench_cta"),
                role: text!("button · aether.render.interface"),
                detail: text!("Run benchmark"),
                bounds: Rect2::from_origin_size(Vec2::new(80.0, 100.0), Vec2::new(120.0, 36.0)),
            }),
        }],
        media: Vec::new(),
        pin_sources: vec![PinSource {
            pin_id: 1,
            source: ElementSource { file: text!("src/lib.rs"), line: 49, style: None },
        }],
        pin_viewers: Vec::new(),
    };

    let done = drive_fresh_desk_session(entry(2, &requested), &genesis, &artifacts);
    let prompts = emitted::<UserPrompted>(done);
    assert_eq!(prompts.len(), 1);
    let out = prompts[0].content.as_str();
    assert!(out.contains("bench_button/src/lib.rs"), "DeskRequested must resolve to bench_button crate: {out}");
    assert!(out.contains("bench_button_cta_line_49"), "DeskRequested must inline line 49 from bench_button: {out}");
    assert!(!out.contains("desk_lib_sentinel"), "DeskRequested must not fall back to desk crate: {out}");
}

#[test]
#[allow(clippy::too_many_lines, reason = "one agent session followed from its creation to the writes it is refused")]
fn agent_session_seeds_from_project_head_binds_hidden_owned_branch_and_blocks_foreign_writes() {
    use aethereal_bloomery_journal::ProjectId;
    use aethereal_bloomery_llm::{AgentProfileName, FieldName, SessionOpened, SlotDecl, SlotName};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, HeadRef,
        MAIN_SOURCE, OWNED_BRANCH_SLOT,
    };

    // Catches an agent session seeding from engine/main instead of project/2, omitting the hidden `owned_branch`
    // binding on `submit_patch`/`manage_git_links`, or allowing mutations to canonical/foreign branches (ADR-0008).
    let main_tree = tree("engine-main");
    let main_commit = Commit { tree: main_tree, parents: Vec::new(), message: text!("main"), author: None };
    let main_commit_ref = staged(&main_commit);
    let proj2_tree = tree("project-2-assets");
    let proj2_commit = Commit { tree: proj2_tree, parents: Vec::new(), message: text!("project 2"), author: None };
    let proj2_commit_ref = staged(&proj2_commit);
    let programs = staged(&Blob(b"programs".to_vec()));
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").expect("version"),
        source: main_commit_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let release_ref = staged(&release);
    let genesis = GenesisSnapshot {
        release: Some(release_ref),
        main_source: Some(main_commit_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    let mut artifacts = BTreeMap::new();
    artifacts.insert(release_ref.digest(), read(&release));
    artifacts.insert(main_commit_ref.digest(), read(&main_commit));
    artifacts.insert(proj2_commit_ref.digest(), read(&proj2_commit));

    let created = AgentCreated {
        agent_id: AgentId::new(9),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(9).session(1)).expect("sid"),
        generation: 1,
        branch: HeadRef::DeskAgent(AgentId::new(9)),
        role: AgentRole::Main,
        scope: AgentScope::Project(ProjectId::new(2)),
        title: text!("Character Atelier"),
        config: AgentConfig {
            profile: AgentProfileName::parse("agy").expect("profile"),
            model: AgentModelChoice::ProviderDefault,
            thought_level: AgentThoughtLevel::ProviderDefault,
        },
        initial_prompt: None,
        initial_media: Vec::new(),
        system_prompt: Str::empty(),
    };

    let main_head = BranchHead { head: MAIN_SOURCE.symbol(), commit: main_commit_ref, tree: main_tree };
    let proj2_head = BranchHead { head: Symbol::new("project/2"), commit: proj2_commit_ref, tree: proj2_tree };
    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(1, &created));
    let mut q = 0u32;
    let done = loop {
        match step {
            ReactorStep::Query(_) => {
                q += 1;
                let reply = match q {
                    1 => ViewQueryReply::Fault(text!("no such session")),
                    2 => answer(&genesis),
                    3 => answer(&BranchSnapshot { heads: vec![main_head, proj2_head] }),
                    other => panic!("unexpected query #{other}"),
                };
                step = run.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ReactorResume::Artifacts(found));
            }
            other => break other,
        }
    };

    let opened_list = emitted::<SessionOpened>(done);
    assert_eq!(opened_list.len(), 1, "expected SessionOpened");
    let opened = &opened_list[0];
    let ws_slot = SlotName::parse(WORKSPACE_SLOT).expect("ws slot");
    let owned_slot = SlotName::parse(OWNED_BRANCH_SLOT).expect("owned_branch slot");
    assert_eq!(
        opened.slots.get(&ws_slot).and_then(|decl| match decl {
            SlotDecl::Filled(r) => r.typed::<Tree>(),
            SlotDecl::Empty { .. } => None,
        }),
        Some(proj2_tree),
        "Project(2) agent must seed its workspace from project/2 rather than engine/main",
    );
    assert!(opened.slots.contains_key(&owned_slot), "SessionOpened must declare hidden owned_branch slot");
    let owned_field = FieldName::parse("owned_branch").expect("field");
    for tool_name in ["build", "manage_git_links"] {
        let offer = opened
            .tools
            .iter()
            .find(|item| item.tool_name.as_str() == tool_name)
            .unwrap_or_else(|| panic!("expected `{tool_name}` tool offer"));
        assert_eq!(
            offer.input_bindings.get(&owned_field),
            Some(&owned_slot),
            "`{tool_name}` must bind `owned_branch` to the hidden `owned_branch` slot",
        );
    }

    // Verify BuildProgram & ManageGitLinksProgram refuse any branch other than the agent's own branch.
    let owned_ref = stage_owned_branch("branch/desk-agent-9", Symbol::new("project/2"), &mut artifacts);
    for forbidden in ["project/2", "project/1", "engine/main", "branch/desk-agent-8"] {
        let bad_build = aethereal_bloomery_programs::BuildCrate {
            tree: proj2_tree,
            owned_branch: owned_ref,
            branch: aethereal_bloomery_programs::BuildBranch::Named(Str::from_static(forbidden)),
            crate_dir: aethereal_bloomery_programs::BuildCrateTarget::CrateDir(text!("crates/foo")),
            edits: Vec::new(),
            timeout: aethereal_bloomery_programs::BuildTimeout::Millis(5000),
        };
        let mut prun = Run::new();
        let input_bytes = to_bytes(&bad_build).expect("encode bad_build");
        let mut pstep =
            prun.start::<aethereal_bloomery_programs::BuildProgram>(staged(&bad_build).erase(), &input_bytes);
        while let Step::Read(refs) = pstep {
            let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
            pstep = prun.resume(ResumeInput::Artifacts(found));
        }
        let Step::Fault(fault) = pstep else {
            panic!("expected BuildCrate targeting `{forbidden}` to fault before calling tools, got {pstep:?}");
        };
        assert!(
            fault.as_str().contains("this agent owns only `branch/desk-agent-9`"),
            "unexpected refusal message for `{forbidden}`: {fault}"
        );
    }

    let bad_link = ManageGitLinksInput {
        tree: proj2_tree,
        owned_branch: owned_ref,
        action: GitLinkAction::CreateBranch { name: text!("scratch"), from: text!("project/2") },
    };
    let mut lrun = Run::new();
    let link_bytes = to_bytes(&bad_link).expect("encode bad_link");
    let mut lstep = lrun.start::<ManageGitLinksProgram>(staged(&bad_link).erase(), &link_bytes);
    while let Step::Read(refs) = lstep {
        let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
        lstep = lrun.resume(ResumeInput::Artifacts(found));
    }
    let Step::Fault(link_fault) = lstep else {
        panic!("expected CreateBranch from agent session to fault, got {lstep:?}");
    };
    assert!(
        link_fault.as_str().contains("spawn another agent for a separate branch"),
        "unexpected create_branch refusal: {link_fault}"
    );
}

#[test]
fn agent_system_prompt_comes_strictly_from_agent_card_not_project_folder() {
    use aethereal_bloomery_journal::ProjectId;
    use aethereal_bloomery_llm::{AgentProfileName, SessionOpened};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel, HeadRef,
        MAIN_SOURCE,
    };

    let main_tree = tree("engine-main");
    let main_commit = Commit { tree: main_tree, parents: Vec::new(), message: text!("main"), author: None };
    let main_commit_ref = staged(&main_commit);
    let proj4_tree = tree("project-4-assets");
    let proj4_commit = Commit { tree: proj4_tree, parents: Vec::new(), message: text!("project 4"), author: None };
    let proj4_commit_ref = staged(&proj4_commit);
    let programs = staged(&Blob(b"programs".to_vec()));
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").expect("version"),
        source: main_commit_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let release_ref = staged(&release);
    let agents_wasm = Blob(aethereal_bloomery_agents::wasm().to_vec());
    let agents_wasm_ref = staged(&agents_wasm);
    let agent_set = aethereal_bloomery_agent::AgentSet {
        bundles: BTreeMap::from([(FixedStr::try_from("starter_agents").expect("key"), agents_wasm_ref)]),
    };
    let agent_set_ref = staged(&agent_set);
    let genesis = GenesisSnapshot {
        release: Some(release_ref),
        main_source: Some(main_commit_ref),
        active_agents: ActiveAgentsHead::At(agent_set_ref),
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    let mut artifacts = BTreeMap::new();
    artifacts.insert(release_ref.digest(), read(&release));
    artifacts.insert(main_commit_ref.digest(), read(&main_commit));
    artifacts.insert(proj4_commit_ref.digest(), read(&proj4_commit));
    artifacts.insert(agent_set_ref.digest(), read(&agent_set));
    artifacts.insert(agents_wasm_ref.digest(), read(&agents_wasm));

    let created = AgentCreated {
        agent_id: AgentId::new(9),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(9).session(1)).expect("sid"),
        generation: 1,
        branch: HeadRef::DeskAgent(AgentId::new(9)),
        role: AgentRole::Agent,
        scope: AgentScope::Project(ProjectId::new(4)),
        title: Str::from_static("Watchdog"),
        config: AgentConfig {
            profile: AgentProfileName::parse("agy").expect("profile"),
            model: AgentModelChoice::ProviderDefault,
            thought_level: AgentThoughtLevel::ProviderDefault,
        },
        initial_prompt: Some(Str::from_static("Check build status.")),
        initial_media: Vec::new(),
        system_prompt: Str::from_static("CARD_ONLY_PROMPT: Monitor Sabi builds and report failures concisely."),
    };

    let main_head = BranchHead { head: MAIN_SOURCE.symbol(), commit: main_commit_ref, tree: main_tree };
    let proj4_head = BranchHead { head: Symbol::new("project/4"), commit: proj4_commit_ref, tree: proj4_tree };
    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(1, &created));
    let mut q = 0u32;
    let done = loop {
        match step {
            ReactorStep::Query(_) => {
                q += 1;
                let reply = match q {
                    1 => ViewQueryReply::Fault(text!("no such session")),
                    2 => answer(&genesis),
                    3 => answer(&BranchSnapshot { heads: vec![main_head, proj4_head] }),
                    other => panic!("unexpected query #{other}"),
                };
                step = run.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ReactorResume::Artifacts(found));
            }
            other => break other,
        }
    };

    let opened = emitted::<SessionOpened>(done);
    assert_eq!(opened.len(), 1, "expected SessionOpened");
    let sys = opened[0].system.as_str();
    assert!(
        sys.contains("CARD_ONLY_PROMPT: Monitor Sabi builds and report failures concisely."),
        "SessionOpened.system must carry the agent card's own system prompt: {sys}"
    );
    assert!(
        !sys.contains("project-4") && !sys.contains("stage-4") && !sys.contains("Active project"),
        "SessionOpened.system must NOT inject project folder names: {sys}"
    );
    for required in [
        "#[agent]",
        "on_mail",
        "on_turn_done",
        "on_timer",
        "on_build_event",
        "#[tool]",
        "build",
        "set_code_source",
        "list_agents",
        "describe_agent",
        "call_agent_tool",
        "send_mail",
        "spawn_child",
        "terminate_child",
        "Patch",
        concat!(
            "[Self: path=default_agent:9, parent=root, ",
            "crate=aethereal-bloomery-agents, ",
            "file=crates/aethereal-bloomery-agents/src/default_agent.rs, ",
            "code_source=Inherit, branch=branch/desk-agent-9]"
        ),
    ] {
        assert!(
            sys.contains(required),
            "SessionOpened.system must include self-editing & colony guidance `{required}`: {sys}"
        );
    }
}

#[test]
fn build_program_returns_cached_hit_for_unchanged_or_reverted_tree_without_recompiling() {
    // Catches `BuildProgram` missing `(tree_hash, crate)` Journal cache hits via `BuildQuery::CompletedForTree` or
    // emitting redundant `request_build` calls when building an unchanged or reverted tree.
    use aethereal_bloomery_build::{BuildGraph, BuildStatus as SabiBuildStatus};
    use aethereal_bloomery_effects::tools::{CallToolRequest, ToolOutcome};
    use aethereal_bloomery_programs::{
        BuildBranch, BuildCrate, BuildCrateOutcome, BuildCrateOutput, BuildCrateTarget, BuildProgram, BuildQueued,
        BuildStatus, BuildTimeout, CommitWorkspace, PlanCrateGraph, RequestBuild, WaitForBuild, WorkspaceCommitted,
    };
    use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, OwnedBranch};
    use std::cell::Cell;

    let tree_a = tree("agent-tree-a");
    let commit_a = Commit { tree: tree_a, parents: Vec::new(), message: text!("commit a"), author: None };
    let commit_a_ref = staged(&commit_a);
    let wasm_a = staged(&Blob(b"compiled-wasm-a".to_vec()));

    let mut artifacts: BTreeMap<aethereal_data::Digest, Vec<u8>> = BTreeMap::new();
    let owned = OwnedBranch::new(Symbol::new("branch/desk-agent-9"), Symbol::new("engine/main"));
    let owned_ref = staged(&owned);
    artifacts.insert(owned_ref.digest(), to_bytes(&owned).expect("encode owned"));

    let request_count = Cell::new(0u32);
    let cache_primed = Cell::new(false);

    let run_once = |branch: BuildBranch| -> BuildCrateOutput {
        let input = BuildCrate {
            tree: tree_a,
            owned_branch: owned_ref,
            branch,
            crate_dir: BuildCrateTarget::CrateDir(text!("{}", aethereal_bloomery_agents::STARTER_AGENTS_CRATE_DIR)),
            edits: Vec::new(),
            timeout: BuildTimeout::Millis(15_000),
        };
        let input_bytes = to_bytes(&input).expect("encode BuildCrate");
        let mut run = Run::new();
        let mut step = run.start::<BuildProgram>(staged(&input).erase(), &input_bytes);
        loop {
            match step {
                Step::Read(refs) => {
                    let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                    step = run.resume(ResumeInput::Artifacts(found));
                }
                Step::Effect(request) => {
                    let req: CallToolRequest =
                        from_bytes(&request.payload, &mut Budget::new(1 << 20)).expect("CallToolRequest");
                    let outcome: ToolOutcome = match req.tool.as_str() {
                        "commit_workspace" => {
                            let cw: CommitWorkspace = decode_input(&req.input);
                            assert_eq!(cw.branch.as_str(), "branch/desk-agent-9");
                            tool_ok(&WorkspaceCommitted {
                                head: Symbol::new("branch/desk-agent-9"),
                                commit: commit_a_ref,
                                tree: tree_a,
                                changed: !cache_primed.get(),
                            })
                        }
                        "plan_crate_graph" => {
                            let plan: PlanCrateGraph = decode_input(&req.input);
                            assert_eq!(plan.tree, tree_a);
                            tool_ok(&BuildGraph { target: text!("aethereal-bloomery-agents"), crates: Vec::new() })
                        }
                        "build_status" => {
                            let bs: BuildStatus = decode_input(&req.input);
                            assert_eq!(
                                bs.query,
                                BuildQuery::CompletedForTree {
                                    tree: tree_a,
                                    target: text!("aethereal-bloomery-agents"),
                                }
                            );
                            if cache_primed.get() {
                                let status = SabiBuildStatus::Completed {
                                    wasm: wasm_a,
                                    cached_steps: 1,
                                    ran_steps: 2,
                                    diagnostics: Str::empty(),
                                };
                                tool_ok(&snapshot_for(Seq::new(77), tree_a, status))
                            } else {
                                tool_ok(&BuildSnapshot::default())
                            }
                        }
                        "request_build" => {
                            let rb: RequestBuild = decode_input(&req.input);
                            assert_eq!(rb.tree, tree_a);
                            request_count.set(request_count.get() + 1);
                            tool_ok(&BuildQueued { build: Seq::new(77) })
                        }
                        "wait_for_build" => {
                            let wb: WaitForBuild = decode_input(&req.input);
                            assert_eq!(wb.build, Seq::new(77));
                            cache_primed.set(true);
                            let status = SabiBuildStatus::Completed {
                                wasm: wasm_a,
                                cached_steps: 0,
                                ran_steps: 3,
                                diagnostics: Str::empty(),
                            };
                            tool_ok(&snapshot_for(Seq::new(77), tree_a, status))
                        }
                        other => panic!("unexpected tool called by BuildProgram: {other}"),
                    };
                    let payload = to_bytes(&outcome).expect("encode ToolOutcome");
                    step = run.resume(ResumeInput::EffectReply(EffectResult {
                        kind_key: ToolOutcome::KEY,
                        kind_id: KindId::of::<ToolOutcome>(),
                        payload,
                    }));
                }
                Step::Done { result, batch } => {
                    let bytes = batch
                        .artifacts()
                        .iter()
                        .find(|artifact| artifact.reference().digest() == result.digest())
                        .expect("result artifact staged in batch")
                        .payload();
                    return decode::<BuildCrateOutput>(bytes).expect("decode BuildCrateOutput");
                }
                Step::Fault(fault) => panic!("BuildProgram faulted unexpectedly: {fault}"),
            }
        }
    };

    // 1. Cold build (branch omitted -> defaults to owned.branch): compiles once via request_build + wait_for_build.
    let first = run_once(BuildBranch::Owned);
    assert_eq!(request_count.get(), 1);
    match first.outcome {
        BuildCrateOutcome::Completed { build, tree, wasm, cached, .. } => {
            assert_eq!((build, tree, wasm, cached), (Seq::new(77), tree_a, wasm_a, false));
        }
        other => panic!("expected Completed on cold build, got {other:?}"),
    }

    // 2. Second build on the same (or reverted) tree: immediate cached hit without calling request_build again!
    let second = run_once(BuildBranch::Named(text!("branch/desk-agent-9")));
    assert_eq!(request_count.get(), 1, "cached hit must not emit another BuildRequested");
    match second.outcome {
        BuildCrateOutcome::Completed { build, tree, wasm, cached, .. } => {
            assert_eq!((build, tree, wasm, cached), (Seq::new(77), tree_a, wasm_a, true));
        }
        other => panic!("expected Completed cache hit, got {other:?}"),
    }
}

#[test]
fn agent_created_and_agent_prompted_forward_media_attachments_to_user_prompted() {
    // Catches `DeskReactor::agent_created` dropping `initial_media` (or `agent_prompted` dropping `media`) when
    // emitting `UserPrompted`, which would strip viewport and step-recording PNGs before they reach ACP.
    use aethereal_bloomery_journal::Blob;
    use aethereal_bloomery_llm::{AgentProfileName, MediaRef, MediaType, UserPrompted};
    use aethereal_bloomery_reactor::{ReactorResume, ReactorRun, ReactorStep, ViewQueryReply};
    use aethereal_bloomery_reactors::DeskReactor;
    use aethereal_bloomery_views::{
        ActiveAgentsHead, AgentAnswer, AgentConfig, AgentCreated, AgentDetail, AgentId, AgentModelChoice, AgentPhase,
        AgentPrompted, AgentRole, AgentRosterState, AgentScope, AgentSummary, AgentThoughtLevel, BranchSnapshot,
        GenesisSnapshot,
    };
    use aethereal_data::{Str, text};

    let programs = staged(&Blob(b"programs".to_vec()));
    let main_tree = tree("main");
    let main = Commit { tree: main_tree, parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").expect("version"),
        source: main_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let release_ref = staged(&release);
    let artifacts = BTreeMap::from([(release_ref.digest(), read(&release)), (main_ref.digest(), read(&main))]);
    let genesis = GenesisSnapshot {
        release: Some(release_ref),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };
    let config = AgentConfig {
        profile: AgentProfileName::parse("agy").expect("profile"),
        model: AgentModelChoice::ProviderDefault,
        thought_level: AgentThoughtLevel::Medium,
    };
    let media_a = MediaRef { media_type: MediaType::ImagePng, data: staged(&Blob(b"shot-a".to_vec())) };
    let media_b = MediaRef { media_type: MediaType::ImagePng, data: staged(&Blob(b"shot-b".to_vec())) };
    let media_c = MediaRef { media_type: MediaType::ImagePng, data: staged(&Blob(b"shot-c".to_vec())) };

    let created = AgentCreated {
        agent_id: AgentId::new(14),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(14).session(1)).expect("sid"),
        generation: 1,
        branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(14)),
        role: AgentRole::Agent,
        scope: AgentScope::General,
        title: Str::from_static("Screenshot reviewer"),
        config: config.clone(),
        initial_prompt: Some(Str::from_static("Inspect the highlighted area")),
        initial_media: vec![media_a, media_b],
        system_prompt: Str::empty(),
    };
    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(1, &created));
    let mut q = 0u32;
    let done = loop {
        match step {
            ReactorStep::Query(_) => {
                q += 1;
                let reply = match q {
                    1 => ViewQueryReply::Fault(text!("no such session")),
                    2 => answer(&genesis),
                    3 => answer(&BranchSnapshot { heads: Vec::new() }),
                    other => panic!("unexpected query #{other}"),
                };
                step = run.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let payloads = refs.iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ReactorResume::Artifacts(payloads));
            }
            done @ ReactorStep::Done { .. } => break done,
            other => panic!("unexpected step: {other:?}"),
        }
    };
    let created_prompts = emitted::<UserPrompted>(done);
    assert_eq!(created_prompts.len(), 1);
    assert_eq!(
        created_prompts[0].attachments,
        vec![media_a, media_b],
        "AgentCreated.initial_media must travel into emitted UserPrompted.attachments"
    );

    let summary = AgentSummary {
        agent_id: AgentId::new(14),
        role: AgentRole::Agent,
        scope: AgentScope::General,
        system_prompt: Str::empty(),
        title: Str::from_static("Screenshot reviewer"),
        session: aethereal_bloomery_views::agent_wire_session_id(AgentId::new(14).session(1)).expect("sid"),
        generation: 1,
        branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(14)),
        base_commit: Some(main_ref),
        phase: AgentPhase::Idle,
        pinned: false,
        sticky: false,
        roster_state: AgentRosterState::Active,
        effective_bucket: AgentRosterState::Active,
        config,
        behind_main: false,
        open_patch_count: 0,
        last_activity_seq: Seq::new(1),
        created_at_seq: Seq::new(1),
        updated_at_seq: Seq::new(1),
        detail: Str::empty(),
    };
    let prompted = AgentPrompted {
        agent_id: AgentId::new(14),
        content: Str::from_static("Check this second screenshot"),
        media: vec![media_c],
        sources: Vec::new(),
    };
    let mut run2 = ReactorRun::new();
    let mut step2 = run2.start::<DeskReactor>(entry(2, &prompted));
    let mut q2 = 0u32;
    let done2 = loop {
        match step2 {
            ReactorStep::Query(_) => {
                q2 += 1;
                let reply = match q2 {
                    1 => answer(&AgentAnswer::Detail(Some(AgentDetail {
                        summary: summary.clone(),
                        timeline: Vec::new(),
                        generations: Vec::new(),
                        patches: Vec::new(),
                    }))),
                    2 => ViewQueryReply::Fault(text!("no such session")),
                    3 => answer(&genesis),
                    4 => answer(&BranchSnapshot { heads: Vec::new() }),
                    other => panic!("unexpected query #{other}"),
                };
                step2 = run2.resume(ReactorResume::Answers(vec![reply]));
            }
            ReactorStep::Read(refs) => {
                let payloads = refs.iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step2 = run2.resume(ReactorResume::Artifacts(payloads));
            }
            done @ ReactorStep::Done { .. } => break done,
            other => panic!("unexpected step: {other:?}"),
        }
    };
    let prompted_out = emitted::<UserPrompted>(done2);
    assert_eq!(prompted_out.len(), 1);
    assert_eq!(
        prompted_out[0].attachments,
        vec![media_c],
        "AgentPrompted.media must travel into emitted UserPrompted.attachments"
    );
}

#[test]
fn agent_system_prompts_share_identical_static_prefix_across_different_agents() {
    // Catches prepending per-agent identity (`[Self: ...]`, branch, title, or card prompt) ahead of the shared static
    // Bloomery system prompt, which busts cross-agent prompt-cache prefixes on turn 1.
    use aethereal_bloomery_llm::AgentProfileName;
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel,
        agent_wire_session_id,
    };

    let programs = staged(&Blob(b"programs".to_vec()));
    let main = Commit { tree: tree("main"), parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").unwrap_or_else(|error| panic!("a version: {error:?}")),
        source: main_ref,
        programs: BTreeMap::from([(
            FixedStr::try_from(TREE_PROGRAMS_KEY).unwrap_or_else(|_| panic!("a key")),
            programs,
        )]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let genesis = GenesisSnapshot {
        release: Some(staged(&release)),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };
    let config = AgentConfig {
        profile: AgentProfileName::parse("claude").unwrap_or_else(|error| panic!("profile: {error:?}")),
        model: AgentModelChoice::ProviderDefault,
        thought_level: AgentThoughtLevel::ProviderDefault,
    };

    let open_agent = |seq: u64, id: u32, role: AgentRole, title: &'static str, card: &'static str| -> SessionOpened {
        let agent_id = AgentId::new(id);
        let created = AgentCreated {
            agent_id,
            session: agent_wire_session_id(agent_id.session(1)).expect("agent session id"),
            generation: 1,
            branch: aethereal_bloomery_journal::HeadRef::DeskAgent(agent_id),
            role,
            scope: AgentScope::General,
            title: Str::from_static(title),
            config: config.clone(),
            initial_prompt: None,
            initial_media: Vec::new(),
            system_prompt: Str::from_static(card),
        };
        let mut run = ReactorRun::new();
        let _ = run.start::<DeskReactor>(entry(seq, &created));
        let _ = run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no such session"))]));
        let _ = run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
        let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&release))]));
        let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&main))]));
        let step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
        emitted::<SessionOpened>(step).remove(0)
    };

    let worker_a = open_agent(1, 1, AgentRole::Agent, "Physics Tuner", "Focus on spring damping.");
    let worker_b = open_agent(2, 2, AgentRole::Agent, "Shader Artist", "Focus on bloom thresholds.");

    let (prefix_a, suffix_a) = worker_a
        .system
        .as_str()
        .split_once("\n[Self: path=")
        .expect("worker_a system prompt must contain dynamic [Self: ...] suffix");
    let (prefix_b, suffix_b) = worker_b
        .system
        .as_str()
        .split_once("\n[Self: path=")
        .expect("worker_b system prompt must contain dynamic [Self: ...] suffix");

    assert_eq!(
        prefix_a, prefix_b,
        "two isolated agents must share a byte-for-byte identical static prefix before [Self: ...]"
    );
    assert!(
        prefix_a.starts_with("You are a coding agent inside Bloomery (Aethereal)."),
        "shared static prompt must begin at byte 0: {prefix_a}"
    );
    assert!(prefix_a.len() > 2_000, "shared static prefix unexpectedly short: {} bytes", prefix_a.len());
    assert!(
        !prefix_a.contains("branch/desk-agent-")
            && !prefix_a.contains("Physics Tuner")
            && !prefix_a.contains("Focus on spring damping."),
        "shared static prefix must not contain per-agent identity or branch: {prefix_a}"
    );
    assert!(
        suffix_a.contains("branch=branch/desk-agent-1")
            && suffix_a.contains("Physics Tuner")
            && suffix_a.contains("Focus on spring damping.")
            && suffix_a.contains("Your feature branch is `branch/desk-agent-1`."),
        "worker_a dynamic suffix must appear after the shared prefix: {suffix_a}"
    );
    assert!(
        suffix_b.contains("branch=branch/desk-agent-2")
            && suffix_b.contains("Shader Artist")
            && suffix_b.contains("Focus on bloom thresholds.")
            && suffix_b.contains("Your feature branch is `branch/desk-agent-2`."),
        "worker_b dynamic suffix must appear after the shared prefix: {suffix_b}"
    );

    let main_a = open_agent(3, 3, AgentRole::Main, "Main Alpha", "");
    let main_b = open_agent(4, 4, AgentRole::Main, "Main Beta", "");
    let (main_prefix_a, main_suffix_a) = main_a
        .system
        .as_str()
        .split_once("\n[Self: path=")
        .expect("main_a system prompt must contain dynamic [Self: ...] suffix");
    let (main_prefix_b, main_suffix_b) = main_b
        .system
        .as_str()
        .split_once("\n[Self: path=")
        .expect("main_b system prompt must contain dynamic [Self: ...] suffix");
    assert_eq!(main_prefix_a, main_prefix_b, "Main sessions must share an identical static prefix before [Self: ...]");
    assert!(main_prefix_a.contains("Main orchestrator tools (+3):"));
    assert!(main_suffix_a.contains("branch=branch/desk-agent-3"));
    assert!(main_suffix_b.contains("branch=branch/desk-agent-4"));
}

#[test]
fn session_opened_system_prompt_lists_exact_offered_tools_without_duplicates() {
    // Catches drift or duplicate entries (such as the old `build, build` typo) between `SessionOpened.tools` and the
    // `Core tools (N): ...` summary line embedded in `SessionOpened.system`.
    use aethereal_bloomery_llm::AgentProfileName;
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel,
        agent_wire_session_id,
    };
    use std::collections::BTreeSet;

    let programs = staged(&Blob(b"programs".to_vec()));
    let main = Commit { tree: tree("main"), parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release = Release {
        version: ReleaseVersion::parse("0.1.0").unwrap_or_else(|error| panic!("a version: {error:?}")),
        source: main_ref,
        programs: BTreeMap::from([(
            FixedStr::try_from(TREE_PROGRAMS_KEY).unwrap_or_else(|_| panic!("a key")),
            programs,
        )]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let genesis = GenesisSnapshot {
        release: Some(staged(&release)),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };
    let config = AgentConfig {
        profile: AgentProfileName::parse("claude").unwrap_or_else(|error| panic!("profile: {error:?}")),
        model: AgentModelChoice::ProviderDefault,
        thought_level: AgentThoughtLevel::ProviderDefault,
    };

    let open_role = |seq: u64, id: u32, role: AgentRole| -> SessionOpened {
        let agent_id = AgentId::new(id);
        let created = AgentCreated {
            agent_id,
            session: agent_wire_session_id(agent_id.session(1)).expect("agent session id"),
            generation: 1,
            branch: aethereal_bloomery_journal::HeadRef::DeskAgent(agent_id),
            role,
            scope: AgentScope::General,
            title: Str::from_static("Tool Check"),
            config: config.clone(),
            initial_prompt: None,
            initial_media: Vec::new(),
            system_prompt: Str::empty(),
        };
        let mut run = ReactorRun::new();
        let _ = run.start::<DeskReactor>(entry(seq, &created));
        let _ = run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no such session"))]));
        let _ = run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
        let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&release))]));
        let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&main))]));
        let step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
        emitted::<SessionOpened>(step).remove(0)
    };

    for (label, opened) in [("Agent", open_role(1, 10, AgentRole::Agent)), ("Main", open_role(2, 11, AgentRole::Main))]
    {
        let sys = opened.system.as_str();
        let expected_names: Vec<&str> = opened.tools.iter().map(|offer| offer.tool_name.as_str()).collect();
        let expected_header = format!("Core tools ({}): ", expected_names.len());
        let line = sys
            .lines()
            .find(|line| line.starts_with("Core tools ("))
            .unwrap_or_else(|| panic!("{label} session missing `Core tools (...)` line: {sys}"));
        let rest = line.strip_prefix(&expected_header).and_then(|s| s.strip_suffix('.')).unwrap_or_else(|| {
            panic!("{label} session had mismatched tools header `{line}` (expected `{expected_header}...`)")
        });

        let listed: Vec<&str> = rest
            .split(", ")
            .map(|token| {
                token
                    .strip_prefix('`')
                    .and_then(|s| s.strip_suffix('`'))
                    .unwrap_or_else(|| panic!("{label} tool entry not backtick-quoted: `{token}`"))
            })
            .collect();

        let unique: BTreeSet<&str> = listed.iter().copied().collect();
        assert_eq!(unique.len(), listed.len(), "{label} Core tools line contains duplicate tool names: {line}");
        assert_eq!(listed, expected_names, "{label} Core tools line must match SessionOpened.tools 1-to-1");
        assert!(
            sys.find("Core tools (").expect("tools line") < sys.find("\n[Self: path=").expect("[Self: path= suffix"),
            "{label} Core tools line must sit inside the shared static prefix before [Self: ...]"
        );
    }
}

#[test]
fn sync_branch_program_binds_workspace_and_owned_branch_and_handles_sync_lifecycle() {
    // Catches `SyncBranchProgram` failing to commit dirty workspace edits first, mutating `engine/main`, losing
    // structured conflict metadata, or failing to return the merged tree for `workspace` slot rebinding.
    use aethereal_bloomery_effects::tools::{CallToolRequest, ToolOutcome};
    use aethereal_bloomery_journal::Symbol;
    use aethereal_bloomery_program::{EffectResult, ResumeInput, Run, Step};
    use aethereal_bloomery_programs::{
        BranchMerged, CommitWorkspace, MergeBranch, MergeConflictInfo, MergeConflictKind, MergeConflictPolicy,
        MergeHow, SyncBranchInput, SyncBranchOutput, SyncBranchProgram, SyncBranchStatus, SyncFrom, WorkspaceCommitted,
    };
    use aethereal_bloomery_tree::{ConflictAction, ConflictResolution, TreePath};
    use aethereal_bloomery_views::{BranchHead, MAIN_SOURCE, OwnedBranch};
    use aethereal_data::{Kind as _, KindId};
    use std::cell::RefCell;

    let agent_branch = Symbol::new("branch/desk-agent-15");
    let owned = OwnedBranch::new(agent_branch, MAIN_SOURCE.symbol());
    let owned_ref = staged(&owned);
    let main_owned_ref = staged(&OwnedBranch::new(MAIN_SOURCE.symbol(), MAIN_SOURCE.symbol()));

    let tree_base = tree("base");
    let tree_dirty = tree("dirty");
    let tree_main_v2 = tree("main-v2");
    let tree_merged = tree("merged");
    let commit_agent = staged(&Commit { tree: tree_dirty, parents: Vec::new(), message: text!("a"), author: None });
    let commit_main = staged(&Commit { tree: tree_main_v2, parents: Vec::new(), message: text!("m"), author: None });
    let commit_merged = staged(&Commit {
        tree: tree_merged,
        parents: vec![commit_agent, commit_main],
        message: text!("merge"),
        author: None,
    });

    let mut artifacts = BTreeMap::new();
    artifacts.insert(owned_ref.digest(), to_bytes(&owned).expect("owned bytes"));
    artifacts.insert(
        main_owned_ref.digest(),
        to_bytes(&OwnedBranch::new(MAIN_SOURCE.symbol(), MAIN_SOURCE.symbol())).expect("main owned bytes"),
    );

    // 1. Refuses non-writable engine/main owned_branch before calling any host tool.
    {
        let bad_input = SyncBranchInput {
            tree: tree_base,
            owned_branch: main_owned_ref,
            from: SyncFrom::EngineMain,
            resolutions: Vec::new(),
        };
        let bytes = to_bytes(&bad_input).expect("encode");
        let mut run = Run::new();
        let mut step = run.start::<SyncBranchProgram>(staged(&bad_input).erase(), &bytes);
        let Step::Read(refs) = step else {
            panic!("reads owned_branch: {step:?}")
        };
        let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
        step = run.resume(ResumeInput::Artifacts(found));
        let Step::Fault(fault) = step else {
            panic!("must refuse engine/main: {step:?}")
        };
        assert!(fault.contains("engine/main"), "{fault}");
    }

    let drive = |workspace: Ref<Tree>,
                 resolutions: Vec<ConflictResolution>,
                 commit_changed: bool,
                 merge_reply: BranchMerged|
     -> (SyncBranchOutput, Vec<String>) {
        let called = RefCell::new(Vec::new());
        let input = SyncBranchInput {
            tree: workspace,
            owned_branch: owned_ref,
            from: SyncFrom::EngineMain,
            resolutions: resolutions.clone(),
        };
        let input_bytes = to_bytes(&input).expect("encode input");
        let mut run = Run::new();
        let mut step = run.start::<SyncBranchProgram>(staged(&input).erase(), &input_bytes);
        loop {
            match step {
                Step::Read(refs) => {
                    let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                    step = run.resume(ResumeInput::Artifacts(found));
                }
                Step::Effect(request) => {
                    let req: CallToolRequest =
                        from_bytes(&request.payload, &mut Budget::new(1 << 20)).expect("CallToolRequest");
                    called.borrow_mut().push(req.tool.as_str().to_string());
                    let outcome = match req.tool.as_str() {
                        "commit_workspace" => {
                            let cw: CommitWorkspace =
                                from_bytes(&req.input, &mut Budget::new(1 << 20)).expect("CommitWorkspace");
                            assert_eq!(cw.branch.as_str(), agent_branch.as_str());
                            assert_eq!(cw.tree, workspace);
                            assert_eq!(cw.owned_branch, Some(owned));
                            ToolOutcome::Output(
                                to_bytes(&WorkspaceCommitted {
                                    head: agent_branch,
                                    commit: commit_agent,
                                    tree: workspace,
                                    changed: commit_changed,
                                })
                                .expect("encode"),
                            )
                        }
                        "merge_branch" => {
                            let mb: MergeBranch =
                                from_bytes(&req.input, &mut Budget::new(1 << 20)).expect("MergeBranch");
                            assert_eq!(mb.from.as_str(), "engine/main");
                            assert_eq!(mb.into.as_str(), agent_branch.as_str());
                            assert_eq!(mb.owned_branch, Some(owned));
                            assert_eq!(mb.resolutions, resolutions);
                            assert_eq!(mb.conflict_policy, MergeConflictPolicy::Report);
                            ToolOutcome::Output(to_bytes(&merge_reply).expect("encode"))
                        }
                        other => panic!("unexpected tool called: {other}"),
                    };
                    let payload = to_bytes(&outcome).expect("encode ToolOutcome");
                    step = run.resume(ResumeInput::EffectReply(EffectResult {
                        kind_key: ToolOutcome::KEY,
                        kind_id: KindId::of::<ToolOutcome>(),
                        payload,
                    }));
                }
                Step::Done { result, batch } => {
                    let bytes = batch
                        .artifacts()
                        .iter()
                        .find(|a| a.reference().digest() == result.digest())
                        .expect("result staged")
                        .payload();
                    let out = from_bytes::<SyncBranchOutput>(bytes, &mut Budget::new(1 << 20))
                        .expect("decode SyncBranchOutput");
                    return (out, called.into_inner());
                }
                Step::Fault(fault) => panic!("unexpected fault: {fault}"),
            }
        }
    };

    // 2. Fast-forward returns updated engine/main tree so output_binding rebinds workspace.
    let (ff, calls) = drive(
        tree_base,
        Vec::new(),
        false,
        BranchMerged {
            into: BranchHead { head: agent_branch, commit: commit_main, tree: tree_main_v2 },
            how: MergeHow::FastForward,
            from: commit_main,
            conflicts: Vec::new(),
        },
    );
    assert_eq!(calls, vec!["commit_workspace", "merge_branch"]);
    assert_eq!(ff.status, SyncBranchStatus::FastForward);
    assert_eq!(ff.tree, tree_main_v2);
    assert!(!ff.workspace_committed);

    // 3. Conflicted merge keeps workspace tree unchanged and surfaces structured conflicts + guidance.
    let conflict =
        MergeConflictInfo { path: TreePath::parse("src/lib.rs").expect("path"), kind: MergeConflictKind::BothModified };
    let (conflicted, _) = drive(
        tree_dirty,
        Vec::new(),
        true,
        BranchMerged {
            into: BranchHead { head: agent_branch, commit: commit_agent, tree: tree_dirty },
            how: MergeHow::Conflicted,
            from: commit_main,
            conflicts: vec![conflict.clone()],
        },
    );
    assert_eq!(conflicted.status, SyncBranchStatus::Conflicted);
    assert_eq!(conflicted.tree, tree_dirty);
    assert!(conflicted.workspace_committed);
    assert_eq!(conflicted.conflicts, vec![conflict]);
    assert!(conflicted.guidance.contains("ReadFileAt"));

    // 4. Re-invoking with resolutions lands merged tree and rebinds workspace to `tree_merged`.
    let (resolved, _) = drive(
        tree_dirty,
        vec![ConflictResolution {
            path: TreePath::parse("src/lib.rs").expect("path"),
            action: ConflictAction::WriteText { content: Str::from_static("merged") },
        }],
        false,
        BranchMerged {
            into: BranchHead { head: agent_branch, commit: commit_merged, tree: tree_merged },
            how: MergeHow::Merged,
            from: commit_main,
            conflicts: Vec::new(),
        },
    );
    assert_eq!(resolved.status, SyncBranchStatus::Merged);
    assert_eq!(resolved.tree, tree_merged);
    assert_eq!(resolved.commit, commit_merged);
    assert!(resolved.conflicts.is_empty());
    assert!(resolved.guidance.is_empty());
}

#[test]
#[allow(clippy::too_many_lines, reason = "verifies ProgramBundleUpgraded, Booted, and steady-state idempotency")]
fn desk_reactor_refreshes_existing_session_tools_on_bundle_upgrade_and_boot_idempotently() {
    // Catches existing Desk sessions staying frozen on stale pre-upgrade `SessionOpened.tools` (missing newly added
    // core tools like `sync_branch`), archived agents receiving spurious tool refreshes, or steady-state `Booted`
    // events emitting redundant `SessionToolsUpdated` records.
    use aethereal_bloomery_effects::lifecycle::Booted;
    use aethereal_bloomery_llm::{
        AcpDriver, AgentProfileName, OutputBinding, ProgramBundleUpgraded, SessionAnswer, SessionDriver, SessionId,
        SessionQuery, SessionState, SessionToolsUpdated, SlotDecl,
    };
    use aethereal_bloomery_programs::SyncBranchProgram;
    use aethereal_bloomery_views::{
        AgentAnswer, AgentConfig, AgentId, AgentModelChoice, AgentPhase, AgentRole, AgentRosterSnapshot,
        AgentRosterState, AgentScope, AgentSummary, AgentThoughtLevel, BASELINE_SLOT, HeadRef, OWNED_BRANCH_SLOT,
        OwnedBranch,
    };

    let old_programs = staged(&Blob(b"programs-v1".to_vec()));
    let new_programs = staged(&Blob(b"programs-v2".to_vec()));
    let main = Commit { tree: tree("main"), parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let release_v2 = Release {
        version: ReleaseVersion::parse("0.2.0").expect("version"),
        source: main_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), new_programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let genesis_v2 = GenesisSnapshot {
        release: Some(staged(&release_v2)),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };

    let ws_slot = SlotName::parse(WORKSPACE_SLOT).expect("workspace slot");
    let base_slot = SlotName::parse(BASELINE_SLOT).expect("baseline slot");
    let owned_slot = SlotName::parse(OWNED_BRANCH_SLOT).expect("owned_branch slot");
    let profile = AgentProfileName::parse("agy").expect("profile");

    let make_agent = |raw_id: u32, role: AgentRole, roster_state: AgentRosterState, branch_name: &str| {
        let sid = SessionId::parse(&format!("agent-{raw_id}-g1")).expect("session id");
        let branch = HeadRef::Branch(Str::copy_str(branch_name));
        let summary = AgentSummary {
            agent_id: AgentId::new(raw_id),
            role,
            scope: AgentScope::General,
            title: text!("Agent {raw_id}"),
            session: sid.clone(),
            generation: 1,
            branch: branch.clone(),
            base_commit: Some(main_ref),
            phase: AgentPhase::Idle,
            pinned: false,
            sticky: false,
            roster_state,
            effective_bucket: roster_state,
            config: AgentConfig {
                profile: profile.clone(),
                model: AgentModelChoice::ProviderDefault,
                thought_level: AgentThoughtLevel::Medium,
            },
            behind_main: false,
            open_patch_count: 0,
            last_activity_seq: Seq::new(1),
            created_at_seq: Seq::new(1),
            updated_at_seq: Seq::new(1),
            detail: Str::empty(),
            system_prompt: Str::empty(),
        };
        let owned_ref = staged(&OwnedBranch {
            branch: branch.to_symbol().expect("branch symbol"),
            base: Symbol::new("engine/main"),
        });
        let slots = BTreeMap::from([
            (ws_slot.clone(), SlotDecl::Filled(main.tree.erase())),
            (base_slot.clone(), SlotDecl::Filled(main.tree.erase())),
            (owned_slot.clone(), SlotDecl::Filled(owned_ref.erase())),
        ]);
        // Pre-upgrade session missing `sync_branch` (empty tool list).
        let opened = SessionOpened {
            session: sid.clone(),
            driver: SessionDriver::Acp(AcpDriver {
                agent: profile.clone(),
                model: None,
                mode: None,
                external_session_id: None,
            }),
            system: text!("stable system"),
            tools: Vec::new(),
            slots,
            max_tool_result_bytes: 8_192,
        };
        (summary, SessionState::opened(opened))
    };

    let (main_summary, main_state_old) = make_agent(1, AgentRole::Main, AgentRosterState::Active, "agent/main-1");
    let (worker_summary, worker_state_old) =
        make_agent(2, AgentRole::Agent, AgentRosterState::Active, "agent/worker-2");
    let (archived_summary, archived_state_old) =
        make_agent(3, AgentRole::Agent, AgentRosterState::Archived, "agent/archived-3");

    let roster = AgentAnswer::Roster(AgentRosterSnapshot {
        agents: vec![main_summary.clone(), worker_summary.clone(), archived_summary.clone()],
    });

    let drive_refresh = |trigger: Entry, states: &BTreeMap<SessionId, SessionState>| -> Vec<SessionToolsUpdated> {
        let mut run = ReactorRun::new();
        let mut step = run.start::<DeskReactor>(trigger);
        loop {
            match step {
                ReactorStep::Query(queries) => {
                    let mut replies = Vec::with_capacity(queries.len());
                    for query in queries {
                        if query.view.as_str() == "bloomery.agents" {
                            replies.push(answer(&roster));
                        } else if query.view.as_str() == "bloomery.genesis" {
                            replies.push(answer(&genesis_v2));
                        } else if query.view.as_str() == "bloomery.llm.session" {
                            let decoded: SessionQuery =
                                from_bytes(&query.payload, &mut Budget::new(1 << 20)).expect("SessionQuery");
                            let SessionQuery::BySession(sid) = decoded else {
                                panic!("unexpected SessionQuery: {decoded:?}");
                            };
                            let reply =
                                states.get(&sid).cloned().map_or(SessionAnswer::Unknown, SessionAnswer::Session);
                            replies.push(answer(&reply));
                        } else {
                            panic!("unexpected view query: {}", query.view);
                        }
                    }
                    step = run.resume(ReactorResume::Answers(replies));
                }
                ReactorStep::Read(refs) => {
                    let found = refs
                        .into_iter()
                        .map(|r| {
                            (r.digest() == genesis_v2.release.expect("release").digest()).then(|| read(&release_v2))
                        })
                        .collect();
                    step = run.resume(ReactorResume::Artifacts(found));
                }
                ReactorStep::Done { .. } => return emitted::<SessionToolsUpdated>(step),
                ReactorStep::ReadSchema(id) => panic!("unexpected schema read: {id:?}"),
                ReactorStep::Fault(fault) => panic!("unexpected DeskReactor fault: {fault}"),
            }
        }
    };

    let initial_states = BTreeMap::from([
        (main_summary.session.clone(), main_state_old),
        (worker_summary.session.clone(), worker_state_old),
        (archived_summary.session.clone(), archived_state_old),
    ]);

    // 1. ProgramBundleUpgraded upgrades both active sessions (Main=15 tools, Agent=12 tools) and skips Archived.
    let on_upgrade =
        drive_refresh(entry(10, &ProgramBundleUpgraded { from: old_programs, to: new_programs }), &initial_states);
    assert_eq!(on_upgrade.len(), 2, "only active (non-archived) agents receive SessionToolsUpdated");
    assert!(
        on_upgrade.iter().all(|u| u.session != archived_summary.session),
        "archived agent must not receive SessionToolsUpdated"
    );
    let main_updated = on_upgrade.iter().find(|u| u.session == main_summary.session).expect("main updated");
    let worker_updated = on_upgrade.iter().find(|u| u.session == worker_summary.session).expect("worker updated");
    assert_eq!(main_updated.tools.len(), 15, "Main receives 12 core + 3 orchestrator tools");
    assert_eq!(worker_updated.tools.len(), 12, "Agent receives 12 core tools");

    let sync_offer = worker_updated
        .tools
        .iter()
        .find(|t| t.tool_name.as_str() == "sync_branch")
        .expect("sync_branch offered after upgrade");
    assert_eq!(sync_offer.program.bundle, new_programs);
    assert_eq!(sync_offer.program.name, SyncBranchProgram::NAME);
    assert_eq!(sync_offer.input_bindings.iter().find(|(f, _)| f.as_str() == "tree").map(|(_, s)| s), Some(&ws_slot));
    assert_eq!(
        sync_offer.input_bindings.iter().find(|(f, _)| f.as_str() == "owned_branch").map(|(_, s)| s),
        Some(&owned_slot)
    );
    assert!(
        matches!(
            &sync_offer.output_binding,
            Some(OutputBinding::Fields(fields))
                if fields.iter().any(|(f, s)| f.as_str() == "tree" && s == &ws_slot)
        ),
        "sync_branch must bind output `tree` back to `workspace`: {:?}",
        sync_offer.output_binding
    );

    // 2. Separately, Booted against pre-upgrade sessions also emits the exact same SessionToolsUpdated events.
    let on_boot_stale = drive_refresh(entry(11, &Booted { started_millis: 1_000 }), &initial_states);
    assert_eq!(on_boot_stale, on_upgrade);

    // 3. After folding SessionToolsUpdated into SessionView, a second Booted emits ZERO SessionToolsUpdated events.
    let mut refreshed_states = initial_states;
    for update in on_boot_stale {
        refreshed_states.get_mut(&update.session).expect("state").update_tools(update.tools);
    }
    let on_boot_steady = drive_refresh(entry(12, &Booted { started_millis: 2_000 }), &refreshed_states);
    assert!(
        on_boot_steady.is_empty(),
        "steady-state Booted must emit zero SessionToolsUpdated events: {on_boot_steady:?}"
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "verifies slot backfill, stale program upgrade, partial fallback, and idempotency"
)]
fn desk_reactor_backfills_missing_owned_branch_slot_and_upgrades_stale_programs() {
    // Catches pre-#1365 sessions (opened without `owned_branch` and with deleted program names like
    // `bloomery.sandbox.test_screen`) being skipped by `refresh_active_session_tools` instead of having
    // `owned_branch` backfilled via `SessionSlotsAdded` and their tools upgraded via `SessionToolsUpdated`, and
    // catches an unbackfillable slot (like missing `baseline`) blocking upgrades of compatible tools.
    use aethereal_bloomery_effects::lifecycle::Booted;
    use aethereal_bloomery_journal::ProjectId;
    use aethereal_bloomery_llm::{
        AcpDriver, AgentProfileName, ProgramBundleUpgraded, SessionAnswer, SessionDriver, SessionId, SessionQuery,
        SessionSlotsAdded, SessionState, SessionToolsUpdated, SlotDecl, ToolName, ToolOffer,
    };
    use aethereal_bloomery_program::{ProgramName, ProgramRef};
    use aethereal_bloomery_programs::{SyncBranchProgram, TestScreenProgram};
    use aethereal_bloomery_views::{
        AgentAnswer, AgentConfig, AgentId, AgentModelChoice, AgentPhase, AgentRole, AgentRosterSnapshot,
        AgentRosterState, AgentScope, AgentSummary, AgentThoughtLevel, BASELINE_SLOT, BranchHead, BranchSnapshot,
        HeadRef, OWNED_BRANCH_SLOT, OwnedBranch,
    };

    let old_programs = staged(&Blob(b"programs-pre-1400".to_vec()));
    let new_programs = staged(&Blob(b"programs-post-1400".to_vec()));
    let main = Commit { tree: tree("main"), parents: Vec::new(), message: text!("genesis"), author: None };
    let main_ref = staged(&main);
    let project_commit =
        Commit { tree: tree("project-7"), parents: vec![main_ref], message: text!("p7"), author: None };
    let project_ref = staged(&project_commit);
    let release_v2 = Release {
        version: ReleaseVersion::parse("0.2.0").expect("version"),
        source: main_ref,
        programs: BTreeMap::from([(FixedStr::try_from(TREE_PROGRAMS_KEY).expect("key"), new_programs)]),
        screens: BTreeMap::new(),
        reactors: staged(&ReactorSet::default()),
    };
    let genesis_v2 = GenesisSnapshot {
        release: Some(staged(&release_v2)),
        main_source: Some(main_ref),
        active_agents: ActiveAgentsHead::Unset,
        active_stages: aethereal_bloomery_views::ActiveStagesHead::Unset,
        desk: None,
    };
    let branch_snapshot = BranchSnapshot {
        heads: vec![
            BranchHead { head: Symbol::new("engine/main"), commit: main_ref, tree: main.tree },
            BranchHead { head: Symbol::new("project/7"), commit: project_ref, tree: project_commit.tree },
        ],
    };

    let ws_slot = SlotName::parse(WORKSPACE_SLOT).expect("workspace slot");
    let base_slot = SlotName::parse(BASELINE_SLOT).expect("baseline slot");
    let owned_slot = SlotName::parse(OWNED_BRANCH_SLOT).expect("owned_branch slot");
    let profile = AgentProfileName::parse("agy").expect("profile");

    let stale_test_screen = ToolOffer {
        tool_name: ToolName::parse("test_screen").expect("tool name"),
        description: None,
        program: ProgramRef { bundle: old_programs, name: ProgramName::new("bloomery.sandbox.test_screen") },
        input_bindings: BTreeMap::new(),
        output_binding: None,
    };

    let make_legacy_agent = |raw_id: u32, scope: AgentScope, branch_name: &str, include_baseline: bool| {
        let sid = SessionId::parse(&format!("a{raw_id}-g1")).expect("session id");
        let branch = HeadRef::Branch(Str::copy_str(branch_name));
        let summary = AgentSummary {
            agent_id: AgentId::new(raw_id),
            role: AgentRole::Agent,
            scope,
            title: text!("Legacy {raw_id}"),
            session: sid.clone(),
            generation: 1,
            branch,
            base_commit: Some(main_ref),
            phase: AgentPhase::Idle,
            pinned: false,
            sticky: false,
            roster_state: AgentRosterState::Active,
            effective_bucket: AgentRosterState::Active,
            config: AgentConfig {
                profile: profile.clone(),
                model: AgentModelChoice::ProviderDefault,
                thought_level: AgentThoughtLevel::Medium,
            },
            behind_main: false,
            open_patch_count: 0,
            last_activity_seq: Seq::new(1),
            created_at_seq: Seq::new(1),
            updated_at_seq: Seq::new(1),
            detail: Str::empty(),
            system_prompt: Str::empty(),
        };
        let mut slots = BTreeMap::from([(ws_slot.clone(), SlotDecl::Filled(main.tree.erase()))]);
        if include_baseline {
            slots.insert(base_slot.clone(), SlotDecl::Filled(main.tree.erase()));
        }
        let opened = SessionOpened {
            session: sid.clone(),
            driver: SessionDriver::Acp(AcpDriver {
                agent: profile.clone(),
                model: None,
                mode: None,
                external_session_id: None,
            }),
            system: text!("stable system"),
            tools: vec![stale_test_screen.clone()],
            slots,
            max_tool_result_bytes: 8_192,
        };
        (summary, SessionState::opened(opened))
    };

    let (general_summary, general_state) = make_legacy_agent(32, AgentScope::General, "agent/legacy-32", true);
    let (project_summary, project_state) =
        make_legacy_agent(33, AgentScope::Project(ProjectId::new(7)), "agent/proj-33", true);
    let (partial_summary, partial_state) = make_legacy_agent(34, AgentScope::General, "agent/partial-34", false);

    let roster = AgentAnswer::Roster(AgentRosterSnapshot {
        agents: vec![general_summary.clone(), project_summary.clone(), partial_summary.clone()],
    });

    struct RefreshOutput {
        event_kinds: Vec<aethereal_data::KindKey>,
        slots_added: Vec<SessionSlotsAdded>,
        tools_updated: Vec<SessionToolsUpdated>,
        owned_branches: BTreeMap<aethereal_data::Digest, OwnedBranch>,
    }

    let drive_refresh = |trigger: Entry, states: &BTreeMap<SessionId, SessionState>| -> RefreshOutput {
        let mut run = ReactorRun::new();
        let mut step = run.start::<DeskReactor>(trigger);
        loop {
            match step {
                ReactorStep::Query(queries) => {
                    let mut replies = Vec::with_capacity(queries.len());
                    for query in queries {
                        if query.view.as_str() == "bloomery.agents" {
                            replies.push(answer(&roster));
                        } else if query.view.as_str() == "bloomery.genesis" {
                            replies.push(answer(&genesis_v2));
                        } else if query.view.as_str() == "bloomery.branches" {
                            replies.push(answer(&branch_snapshot));
                        } else if query.view.as_str() == "bloomery.llm.session" {
                            let decoded: SessionQuery =
                                from_bytes(&query.payload, &mut Budget::new(1 << 20)).expect("SessionQuery");
                            let SessionQuery::BySession(sid) = decoded else {
                                panic!("unexpected SessionQuery: {decoded:?}");
                            };
                            let reply =
                                states.get(&sid).cloned().map_or(SessionAnswer::Unknown, SessionAnswer::Session);
                            replies.push(answer(&reply));
                        } else {
                            panic!("unexpected view query: {}", query.view);
                        }
                    }
                    step = run.resume(ReactorResume::Answers(replies));
                }
                ReactorStep::Read(refs) => {
                    let found = refs
                        .into_iter()
                        .map(|r| {
                            (r.digest() == genesis_v2.release.expect("release").digest()).then(|| read(&release_v2))
                        })
                        .collect();
                    step = run.resume(ReactorResume::Artifacts(found));
                }
                ReactorStep::Done { batch } => {
                    let (artifacts, events, _) = batch.into_parts();
                    let event_kinds = events.iter().map(aethereal_bloomery_journal::StagedEvent::kind_key).collect();
                    let slots_added = events
                        .iter()
                        .filter(|event| event.kind_key() == SessionSlotsAdded::KEY)
                        .map(|event| decode::<SessionSlotsAdded>(event.payload()).expect("SessionSlotsAdded"))
                        .collect();
                    let tools_updated = events
                        .iter()
                        .filter(|event| event.kind_key() == SessionToolsUpdated::KEY)
                        .map(|event| decode::<SessionToolsUpdated>(event.payload()).expect("SessionToolsUpdated"))
                        .collect();
                    let owned_branches = artifacts
                        .iter()
                        .filter(|artifact| artifact.reference().kind_key() == OwnedBranch::KEY)
                        .map(|artifact| {
                            (
                                artifact.reference().digest(),
                                decode::<OwnedBranch>(artifact.payload()).expect("staged OwnedBranch"),
                            )
                        })
                        .collect();
                    return RefreshOutput { event_kinds, slots_added, tools_updated, owned_branches };
                }
                ReactorStep::ReadSchema(id) => panic!("unexpected schema read: {id:?}"),
                ReactorStep::Fault(fault) => panic!("unexpected DeskReactor fault: {fault}"),
            }
        }
    };

    let initial_states = BTreeMap::from([
        (general_summary.session.clone(), general_state),
        (project_summary.session.clone(), project_state),
        (partial_summary.session.clone(), partial_state),
    ]);

    let on_upgrade =
        drive_refresh(entry(10, &ProgramBundleUpgraded { from: old_programs, to: new_programs }), &initial_states);
    assert_eq!(on_upgrade.slots_added.len(), 3, "all three legacy sessions backfill owned_branch");
    assert_eq!(on_upgrade.tools_updated.len(), 3, "all three legacy sessions receive upgraded compatible tools");
    assert_eq!(
        on_upgrade.event_kinds,
        vec![
            SessionSlotsAdded::KEY,
            SessionToolsUpdated::KEY,
            SessionSlotsAdded::KEY,
            SessionToolsUpdated::KEY,
            SessionSlotsAdded::KEY,
            SessionToolsUpdated::KEY,
        ],
        "SessionSlotsAdded must precede SessionToolsUpdated for each upgraded session"
    );

    let check_owned = |sid: &SessionId, expected_branch: &'static str, expected_base: &'static str| {
        let added = on_upgrade.slots_added.iter().find(|s| &s.session == sid).expect("SessionSlotsAdded");
        let SlotDecl::Filled(erased) = added.slots.get(&owned_slot).expect("owned_branch slot") else {
            panic!("owned_branch slot must be filled");
        };
        let owned = on_upgrade.owned_branches.get(&erased.digest()).expect("staged OwnedBranch");
        assert_eq!(owned.branch, Symbol::new(expected_branch));
        assert_eq!(owned.base, Symbol::new(expected_base));
    };
    check_owned(&general_summary.session, "branch/agent/legacy-32", "engine/main");
    check_owned(&project_summary.session, "branch/agent/proj-33", "project/7");
    check_owned(&partial_summary.session, "branch/agent/partial-34", "engine/main");

    let general_tools =
        on_upgrade.tools_updated.iter().find(|u| u.session == general_summary.session).expect("general tools updated");
    assert_eq!(general_tools.tools.len(), 12, "general legacy session upgrades to full 12-tool core");
    let test_screen_offer = general_tools
        .tools
        .iter()
        .find(|offer| offer.tool_name.as_str() == "test_screen")
        .expect("test_screen upgraded");
    assert_eq!(test_screen_offer.program.name, TestScreenProgram::NAME);
    assert_eq!(test_screen_offer.program.bundle, new_programs);
    let sync_offer = general_tools
        .tools
        .iter()
        .find(|offer| offer.tool_name.as_str() == "sync_branch")
        .expect("sync_branch added after owned_branch backfill");
    assert_eq!(sync_offer.program.name, SyncBranchProgram::NAME);

    let partial_tools = on_upgrade
        .tools_updated
        .iter()
        .find(|u| u.session == partial_summary.session)
        .expect("partial-slot session updated");
    assert_eq!(
        partial_tools.tools.len(),
        11,
        "partial-slot session skips diff_trees but upgrades all 11 compatible tools"
    );
    assert!(
        partial_tools.tools.iter().all(|offer| offer.tool_name.as_str() != "diff_trees"),
        "diff_trees requires unbackfillable baseline slot and must be filtered out"
    );
    assert!(
        partial_tools
            .tools
            .iter()
            .any(|offer| offer.tool_name.as_str() == "test_screen" && offer.program.name == TestScreenProgram::NAME),
        "stale bloomery.sandbox.test_screen must still upgrade to bloomery.env.test_screen"
    );
    assert!(
        partial_tools.tools.iter().any(|offer| offer.tool_name.as_str() == "sync_branch"),
        "sync_branch must still be added once owned_branch is backfilled"
    );

    // Booted produces identical slot backfills and tool upgrades.
    let on_boot = drive_refresh(entry(11, &Booted { started_millis: 1_000 }), &initial_states);
    assert_eq!(on_boot.slots_added, on_upgrade.slots_added);
    assert_eq!(on_boot.tools_updated, on_upgrade.tools_updated);

    // Steady state after folding SessionSlotsAdded and SessionToolsUpdated emits zero events.
    let mut refreshed_states = initial_states;
    for added in on_boot.slots_added {
        assert!(refreshed_states.get_mut(&added.session).expect("state").add_slots(added.slots));
    }
    for updated in on_boot.tools_updated {
        refreshed_states.get_mut(&updated.session).expect("state").update_tools(updated.tools);
    }
    let on_boot_steady = drive_refresh(entry(12, &Booted { started_millis: 2_000 }), &refreshed_states);
    assert!(
        on_boot_steady.slots_added.is_empty() && on_boot_steady.tools_updated.is_empty(),
        "steady-state Booted must emit zero slot or tool updates"
    );
}
