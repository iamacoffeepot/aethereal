//! [`DeskReactor`] reacting on its own, each read and query it suspends at answered by the test: the session a desk
//! request opens, with the tools it offers its agent, and the commit a finished turn makes, or does not make when the
//! agent committed its workspace itself (ADR-0065, ADR-0071).

use aethereal_bloomery_build::{BaseLayer, BuildGraph, BuildRecord, BuildRequested, BuildStatus, SabiToolchain};
use aethereal_bloomery_effects::tools::{CallToolRequest, ToolOutcome};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry, HeadMoved, Journaled, Ref, Seq, Symbol};
use aethereal_bloomery_llm::{SessionOpened, SlotName, ToolOffer, TurnCompleted, TurnStopReason};
use aethereal_bloomery_program::{EffectResult, Program, ResumeInput, Run, Step, decode};
use aethereal_bloomery_programs::{
    ActorLogsProgram, BuildPublished, BuildQueued, CaptureFrameProgram, CommitLogProgram, CommitWorkspace,
    CommitWorkspaceProgram, CrateDeployed, DeployCrate, DeployCrateProgram, DeployPin, DeployTarget,
    EngineStatsProgram, PinScreenProgram, PlanCrateGraph, PlanCrateGraphProgram, PublishBuild, ReadFileAtProgram,
    ReadRecentProgram, RenderStatsProgram, ReorderScreenProgram, RequestBuild, ShowCommitProgram, UnpinScreenProgram,
    WaitForBuild, WaitForBuildProgram, WorkspaceCommitted,
};
use aethereal_bloomery_reactor::{ReactorResume, ReactorRun, ReactorSet, ReactorStep, ViewQueryReply, to_bare};
use aethereal_bloomery_reactors::DeskReactor;
use aethereal_bloomery_tree::programs::SearchTree;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    BranchHead, BranchSnapshot, BuildEntry, BuildSnapshot, DeskId, DeskLife, DeskRequested, DeskSession, DeskSessions,
    GenesisSnapshot, Release, ReleaseVersion, TREE_PROGRAMS_KEY, WORKSPACE_SLOT, desk_branch,
};
use aethereal_data::{
    ActorPath, Budget, Decode, Encode, FixedStr, Kind, KindId, KindName, Plain, Str, from_bytes, text, to_bytes,
};
use aethereal_math::Vec2;
use aethereal_render::{Capture, ReadRenderStats};
use aethereal_tools::{ReadEngineStats, ReadLog, ReadRecent, ToolSpec};
use aethereal_ui::{PinLayer, PinName, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen, Viewport};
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

/// Whether the program `P` takes the engine's tool `T`'s input and answers its output, which it forwards them as.
fn forwards<P: Program, T: ToolSpec>() -> bool
where
    T::Input: Kind,
    T::Output: Kind,
{
    let takes = KindId::of::<P::Input>() == KindId::of::<T::Input>();
    let answers = KindId::of::<P::Result>() == KindId::of::<T::Output>();

    takes && answers
}

#[test]
fn a_desk_session_offers_the_board_s_placement_and_the_single_turn_build_tools() {
    // Catches the gaps the live desk hit: the board's `pin_screen`, `unpin_screen`, and `reorder_screen` left out of
    // the session, so a screen it built could be neither placed nor taken away; `commit_workspace` and
    // `plan_crate_graph` offered unbound, reading a tree the model makes up rather than its workspace; a placement
    // program whose input or output strays from the board's own tool; and the session's branch left unnamed.
    let desk = session();
    let id = desk.id().unwrap_or_else(|error| panic!("a session id: {error:?}"));
    let requested = DeskRequested {
        session: desk,
        text: text!("pin a badge"),
        viewport: Vec2::new(800.0, 600.0),
        strokes: Vec::new(),
        pins: Vec::new(),
        media: Vec::new(),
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
    let genesis = GenesisSnapshot { release: Some(staged(&release)), main_source: Some(main_ref), desk: None };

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
    let opened = emitted::<SessionOpened>(step);
    let [opened] = opened.as_slice() else {
        panic!("one session opens: {opened:?}");
    };
    assert_eq!(opened.session, id);

    let workspace = SlotName::parse(WORKSPACE_SLOT).unwrap_or_else(|error| panic!("a slot: {error:?}"));
    for (name, program) in [
        ("pin_screen", PinScreenProgram::NAME),
        ("unpin_screen", UnpinScreenProgram::NAME),
        ("reorder_screen", ReorderScreenProgram::NAME),
        ("commit_log", CommitLogProgram::NAME),
        ("show_commit", ShowCommitProgram::NAME),
        ("read_file_at", ReadFileAtProgram::NAME),
        ("wait_for_build", WaitForBuildProgram::NAME),
        ("read_recent", ReadRecentProgram::NAME),
        ("actor_logs", ActorLogsProgram::NAME),
        ("capture_frame", CaptureFrameProgram::NAME),
        ("engine_stats", EngineStatsProgram::NAME),
        ("render_stats", RenderStatsProgram::NAME),
    ] {
        let placing = offer(opened, name);
        assert_eq!((placing.program.bundle, placing.program.name), (programs, program));
        assert!(placing.input_bindings.is_empty() && placing.output_binding.is_none(), "{name} reads no slot");
    }
    assert!(forwards::<PinScreenProgram, PinScreen>());
    assert!(forwards::<UnpinScreenProgram, UnpinScreen>());
    assert!(forwards::<ReorderScreenProgram, ReorderScreen>());
    assert!(forwards::<ReadRecentProgram, ReadRecent>());
    assert!(forwards::<ActorLogsProgram, ReadLog>());
    assert!(forwards::<EngineStatsProgram, ReadEngineStats>());
    assert!(forwards::<RenderStatsProgram, ReadRenderStats>());
    assert_eq!(CaptureFrameProgram::DOC, Capture::DOC);

    for (name, program) in [
        ("commit_workspace", CommitWorkspaceProgram::NAME),
        ("plan_crate_graph", PlanCrateGraphProgram::NAME),
        ("deploy_crate", DeployCrateProgram::NAME),
        ("search_tree", SearchTree::NAME),
    ] {
        let bound = offer(opened, name);
        assert_eq!(bound.program.name, program);
        let tree_slot = bound.input_bindings.iter().find(|(field, _)| field.as_str() == "tree").map(|(_, slot)| slot);
        assert_eq!(tree_slot, Some(&workspace), "{name} reads the workspace");
    }
    let branch = desk_branch(&id).unwrap_or_else(|error| panic!("a branch: {error}"));
    let committing = offer(opened, "commit_workspace").description.clone().unwrap_or_default();
    assert!(committing.contains(branch.symbol().as_str()), "the agent is told its branch: {committing}");
    let deploying = offer(opened, "deploy_crate").description.clone().unwrap_or_default();
    assert!(deploying.contains(branch.symbol().as_str()), "deploy_crate names the session branch: {deploying}");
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
        desk: Some(DeskSessions { last: desk, life: DeskLife::Live }),
    };

    let mut run = ReactorRun::new();
    let mut step = run.start::<DeskReactor>(entry(9, &completed));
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
