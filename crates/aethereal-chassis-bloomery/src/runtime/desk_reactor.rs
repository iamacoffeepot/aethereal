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
    EngineStatsProgram, EnqueuePatch, PatchEnqueued, PatchSubmitted, PinScreenProgram, PlanCrateGraph,
    PlanCrateGraphProgram, PublishBuild, ReadFileAtProgram, ReadRecentProgram, RecentStallsProgram, RenderStatsProgram,
    ReorderScreenProgram, RequestBuild, ShowCommitProgram, SubmitPatch, SubmitPatchProgram, UnpinScreenProgram,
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
use aethereal_tools::{ReadEngineStats, ReadLog, ReadRecent, ReadRecentStalls, ToolSpec};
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
    assert!(matches!(step, ReactorStep::Query(_)), "it checks existing branches: {step:?}");
    step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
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
        ("recent_stalls", RecentStallsProgram::NAME),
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
    assert!(forwards::<RecentStallsProgram, ReadRecentStalls>());
    assert_eq!(CaptureFrameProgram::DOC, Capture::DOC);

    for (name, program) in [
        ("commit_workspace", CommitWorkspaceProgram::NAME),
        ("plan_crate_graph", PlanCrateGraphProgram::NAME),
        ("submit_patch", SubmitPatchProgram::NAME),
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
    let submitting = offer(opened, "submit_patch").description.clone().unwrap_or_default();
    assert!(submitting.contains(branch.symbol().as_str()), "submit_patch names the session branch: {submitting}");
    for gated in ["deploy_crate", "publish_build", "merge_branch"] {
        assert!(
            opened.tools.iter().all(|item| item.tool_name.as_str() != gated),
            "Desk session must not offer unrestricted `{gated}`"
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
        "submit_patch",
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

/// Drives [`SubmitPatchProgram`] through a fake tool + artifact handler, returning its [`PatchSubmitted`] result.
fn run_submit_patch(
    input: &SubmitPatch,
    artifacts: &BTreeMap<aethereal_data::Digest, Vec<u8>>,
    mut handler: impl FnMut(&str, &[u8]) -> ToolOutcome,
) -> PatchSubmitted {
    let input_ref = staged(input).erase();
    let input_bytes = to_bytes(input).unwrap_or_else(|error| panic!("submit_patch input encodes: {error}"));
    let mut run = Run::new();
    let mut step = run.start::<SubmitPatchProgram>(input_ref, &input_bytes);
    loop {
        match step {
            Step::Done { result, batch } => {
                let bytes = batch
                    .artifacts()
                    .iter()
                    .find(|artifact| artifact.reference().digest() == result.digest())
                    .map_or_else(
                        || panic!("result artifact staged in batch"),
                        aethereal_bloomery_journal::StagedArtifact::payload,
                    );
                return decode::<PatchSubmitted>(bytes)
                    .unwrap_or_else(|error| panic!("PatchSubmitted decodes: {error}"));
            }
            Step::Read(refs) => {
                let found = refs.into_iter().map(|r| artifacts.get(&r.digest()).cloned()).collect();
                step = run.resume(ResumeInput::Artifacts(found));
            }
            Step::Effect(effect) => {
                let req: CallToolRequest = from_bytes(&effect.payload, &mut Budget::new(1 << 20))
                    .unwrap_or_else(|error| panic!("CallToolRequest decodes: {error}"));
                let outcome = handler(req.tool.as_str(), &req.input);
                let payload = to_bytes(&outcome).unwrap_or_else(|error| panic!("ToolOutcome encodes: {error}"));
                step = run.resume(ResumeInput::EffectReply(EffectResult {
                    kind_key: ToolOutcome::KEY,
                    kind_id: KindId::of::<ToolOutcome>(),
                    payload,
                }));
            }
            other @ Step::Fault(_) => panic!("unexpected submit_patch step: {other:?}"),
        }
    }
}

#[test]
fn submit_patch_commits_builds_diffs_against_main_and_enqueues_patch() {
    // Catches `submit_patch` skipping commit/plan/build/diff, failing to format real unified hunks from
    // `diff_trees_in`, or omitting `enqueue_patch`.
    let base_blob = Blob(b"fn speed() -> f32 { 1.0 }\n".to_vec());
    let next_blob = Blob(b"fn speed() -> f32 { 2.0 }\n".to_vec());
    let base_blob_ref = staged(&base_blob);
    let next_blob_ref = staged(&next_blob);
    let name = aethereal_bloomery_tree::Name::parse("lib.rs").unwrap_or_else(|error| panic!("name: {error:?}"));
    let base_tree_val = Tree::new(BTreeMap::from([(name.clone(), aethereal_bloomery_tree::Node::File(base_blob_ref))]));
    let next_tree_val = Tree::new(BTreeMap::from([(name, aethereal_bloomery_tree::Node::File(next_blob_ref))]));
    let base_tree = staged(&base_tree_val);
    let next_tree = staged(&next_tree_val);

    let mut artifacts = BTreeMap::new();
    artifacts.insert(base_blob_ref.digest(), read(&base_blob));
    artifacts.insert(next_blob_ref.digest(), read(&next_blob));
    artifacts.insert(base_tree.digest(), read(&base_tree_val));
    artifacts.insert(next_tree.digest(), read(&next_tree_val));

    let main_commit = staged(&Commit { tree: base_tree, parents: Vec::new(), message: text!("main"), author: None });
    let patch_commit =
        staged(&Commit { tree: next_tree, parents: vec![main_commit], message: text!("bump"), author: None });
    let build_seq = Seq::new(42);
    let wasm = staged(&Blob(b"wasm".to_vec()));
    let graph = BuildGraph { target: text!("calc"), crates: Vec::new() };

    let input = SubmitPatch {
        tree: next_tree,
        branch: text!("branch/desk-1"),
        crate_dir: text!("crates/aethereal-chassis-bloomery/guests/calc"),
        title: text!("Double paddle speed"),
        summary: Some(text!("Updates speed() from 1.0 to 2.0.")),
        stage: None,
        pin: None,
        timeout_millis: Some(5000),
        build: None,
        attention_discharges: None,
    };

    let mut seen_tools = Vec::new();
    let mut captured_enqueue: Option<EnqueuePatch> = None;
    let outcome = run_submit_patch(&input, &artifacts, |tool, bytes| {
        seen_tools.push(String::from(tool));
        match tool {
            "commit_workspace" => tool_ok(&WorkspaceCommitted {
                head: Symbol::new("branch/desk-1"),
                commit: patch_commit,
                tree: next_tree,
                changed: true,
            }),
            "plan_crate_graph" => tool_ok(&graph),
            "request_build" => tool_ok(&BuildQueued { build: build_seq }),
            "wait_for_build" => tool_ok(&snapshot_for(
                build_seq,
                next_tree,
                BuildStatus::Completed { wasm, diagnostics: Str::empty(), cached_steps: 2, ran_steps: 1 },
            )),
            "list_branches" => tool_ok(&BranchSnapshot {
                heads: vec![BranchHead { head: Symbol::new("engine/main"), commit: main_commit, tree: base_tree }],
            }),
            "enqueue_patch" => {
                let req: EnqueuePatch = decode_input(bytes);
                captured_enqueue = Some(req.clone());
                tool_ok(&PatchEnqueued::Queued {
                    patch_id: 7,
                    stage: req.stage.unwrap_or(aethereal_bloomery_journal::StageId::Void),
                    files_touched: req.files_touched,
                    clean: true,
                    open_hotspots: 0,
                    discharged_count: 0,
                })
            }
            other => panic!("unexpected tool in submit_patch: {other}"),
        }
    });

    assert_eq!(
        seen_tools,
        vec![
            "commit_workspace",
            "plan_crate_graph",
            "request_build",
            "wait_for_build",
            "list_branches",
            "enqueue_patch"
        ]
    );
    let enqueued = captured_enqueue.expect("enqueue_patch was called");
    assert_eq!(enqueued.stage, None);
    assert_eq!(enqueued.files_touched.as_str(), "1 file");
    assert!(enqueued.diff_lines.iter().any(|l| l.as_str() == "diff --git a/lib.rs b/lib.rs"));
    assert!(enqueued.diff_lines.iter().any(|l| l.as_str().contains("-fn speed() -> f32 { 1.0 }")));
    assert!(enqueued.diff_lines.iter().any(|l| l.as_str().contains("+fn speed() -> f32 { 2.0 }")));
    assert!(matches!(outcome, PatchSubmitted::Queued { patch_id: 7, clean: true, .. }));
}

#[test]
fn submit_patch_returns_build_failed_without_enqueueing() {
    let next_tree = tree("broken");
    let patch_commit = staged(&Commit { tree: next_tree, parents: Vec::new(), message: text!("broken"), author: None });
    let build_seq = Seq::new(9);
    let graph = BuildGraph { target: text!("calc"), crates: Vec::new() };
    let input = SubmitPatch {
        tree: next_tree,
        branch: text!("branch/desk-1"),
        crate_dir: text!("crates/aethereal-chassis-bloomery/guests/calc"),
        title: text!("Broken edit"),
        summary: None,
        stage: None,
        pin: None,
        timeout_millis: Some(5000),
        build: None,
        attention_discharges: None,
    };
    let outcome = run_submit_patch(&input, &BTreeMap::new(), |tool, _| match tool {
        "commit_workspace" => tool_ok(&WorkspaceCommitted {
            head: Symbol::new("branch/desk-1"),
            commit: patch_commit,
            tree: next_tree,
            changed: true,
        }),
        "plan_crate_graph" => tool_ok(&graph),
        "request_build" => tool_ok(&BuildQueued { build: build_seq }),
        "wait_for_build" => tool_ok(&snapshot_for(
            build_seq,
            next_tree,
            BuildStatus::Failed {
                failed_crate: text!("calc"),
                detail: text!("type error"),
                diagnostics: text!("error[E0308]: mismatched types"),
            },
        )),
        "enqueue_patch" => panic!("failed build must never enqueue a patch"),
        other => panic!("unexpected tool: {other}"),
    });
    assert!(matches!(outcome, PatchSubmitted::BuildFailed { build, .. } if build == build_seq));
}

/// Compile-check guard verifying every `aethereal_ui` / `aethereal_actor` API shown in `DESK_SYSTEM_PROMPT`.
mod recipe_compile_check {
    use aethereal_actor::{
        Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor,
    };
    use aethereal_data::Bound;
    use aethereal_math::{Rect2, Vec2};
    use aethereal_render::pass::Interface;
    use aethereal_render::text::{Align, Colour, Font};
    use aethereal_ui::prelude::*;
    use aethereal_ui::{Arrange, Draws, Laid, Quad, Sample, Stateless, Widget};

    #[derive(Bound, Portability)]
    #[kind(name = "bloomery.test.recipe_screen")]
    pub struct RecipeScreen {
        ui: Screen,
        label: Str,
        x: f32,
        visible: bool,
    }

    aethereal_ui::style! {
        pub root { width: Length::Share(1.0), height: Length::Share(1.0) }
        pub header {
            justify_content: Distribute::SpaceBetween,
            align_items: Alignment::Center,
            padding: 8,
            gap: 6,
            background: rgb(24, 30, 44),
            border: Border { width: 1.0, colour: rgb(80, 120, 190) },
            radius: 8.0,
        }
        pub keypad { columns: vec![Track::Fraction(1.0); 4], gap: 6 }
        pub wide_btn { column: Placed::Span(2), padding: 8, background: rgb(40, 56, 84), radius: 6.0 }
        pub mono { font: Font::Mono, font_size: 18, colour: Colour::WHITE, text_align: Align::Centre }
    }

    fn sprite_style(x: f32) -> Style {
        Style {
            margin: Edges {
                left: Length::Pixels(x),
                top: Length::Pixels(40.0),
                right: Length::Pixels(0.0),
                bottom: Length::Pixels(0.0),
            },
            width: Length::Pixels(16.0),
            height: Length::Pixels(16.0),
            background: rgb(255, 220, 80),
            radius: 8.0,
            font_size: 16.0,
            text_align: Align::Centre,
            ..Style::default()
        }
    }

    aethereal_ui::view! { RecipeScreen, ui,
        Stack { style: root,
            Column { style: header, show: self.visible,
                Text { style: mono, text: self.label.clone() }
                Grid { style: keypad,
                    Button { style: wide_btn, click => self.press(1), Text { style: mono, "1" } }
                }
            }
            Column { style: sprite_style(self.x) }
        }
    }

    impl Controls for RecipeScreen {
        const HOTKEYS: &'static [&'static str] = &["KeyW", "KeyS", "Space"];

        fn key(&mut self, _: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
            if key.code.as_str() == "Space" {
                self.visible = !self.visible;
            }
            Ok(())
        }
    }

    #[aethereal_ui::events]
    impl RecipeScreen {
        #[allow(clippy::unnecessary_wraps, reason = "ui event handler returns Result")]
        fn press(&mut self, _: &mut Turn<'_, Self>, digit: u32) -> Result<(), Fault> {
            self.label = Str::copy_str(&format!("{digit}"));
            Ok(())
        }
    }

    #[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]
    impl RecipeScreen {
        fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.subscribe::<Tick>();
            let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
            Ok(Self { ui, label: Str::from_static("0"), x: 0.0, visible: true })
        }

        #[on]
        #[allow(clippy::unnecessary_wraps, reason = "actor handler returns Result")]
        fn tick(&mut self, tick: Tick, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.x += f32::from(u16::try_from(tick.delta_nanos / 1_000_000).unwrap_or(0));
            Ok(())
        }

        #[tell]
        fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            turn.close();
            Ok(())
        }
    }

    impl Upgrades for RecipeScreen {
        fn upgrade(&self) -> Upgrade {
            Upgrade::Now
        }

        fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
            Ok(Self {
                ui: old.form.ui?.ok_or_else(|| TakeOverError::missing("ui"))?,
                label: old.form.label.ok().flatten().unwrap_or_else(|| Str::from_static("0")),
                x: old.form.x.ok().flatten().unwrap_or(0.0),
                visible: old.form.visible.ok().flatten().unwrap_or(true),
            })
        }
    }

    #[derive(Debug, PartialEq)]
    #[allow(dead_code, reason = "compile-check guard for custom Widget + Draws::quad recipe")]
    struct CanvasBox;

    impl Widget for CanvasBox {
        type State = Stateless;

        fn arrange(&self) -> Arrange {
            Arrange::Leaf
        }

        fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
            draws.quad(Quad {
                rect: Rect2 { min: laid.content.min, max: laid.content.min + Vec2::new(10.0, 10.0) },
                clip: laid.clip,
                colour: Colour::WHITE,
                border_width: 0.0,
                border_colour: Colour::CLEAR,
                radius: 0.0,
                sample: Sample::Solid,
            });
        }
    }
}

#[test]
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
    let genesis = GenesisSnapshot { release: Some(staged(&release)), main_source: Some(main_ref), desk: None };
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
    };
    let mut run = ReactorRun::new();
    let _ = run.start::<DeskReactor>(entry(1, &agent_created));
    let _ = run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no such session"))]));
    let _ = run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
    let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&release))]));
    let _ = run.resume(ReactorResume::Artifacts(vec![Some(read(&main))]));
    let step = run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
    let opened = emitted::<SessionOpened>(step);
    let names: Vec<&str> = opened[0].tools.iter().map(|t| t.tool_name.as_str()).collect();
    assert!(names.contains(&"edit_file"));
    assert!(names.contains(&"submit_patch"));
    assert!(names.contains(&"open_ui_sandbox"));
    assert!(!names.contains(&"spawn_agent"));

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
    };
    let mut main_run = ReactorRun::new();
    let _ = main_run.start::<DeskReactor>(entry(2, &main_created));
    let _ = main_run.resume(ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("no such session"))]));
    let _ = main_run.resume(ReactorResume::Answers(vec![answer(&genesis)]));
    let _ = main_run.resume(ReactorResume::Artifacts(vec![Some(read(&release))]));
    let _ = main_run.resume(ReactorResume::Artifacts(vec![Some(read(&main))]));
    let main_step = main_run.resume(ReactorResume::Answers(vec![answer(&BranchSnapshot { heads: Vec::new() })]));
    let main_opened = emitted::<SessionOpened>(main_step);
    let main_names: Vec<&str> = main_opened[0].tools.iter().map(|t| t.tool_name.as_str()).collect();
    assert!(main_names.contains(&"edit_file"));
    assert!(main_names.contains(&"submit_patch"));
    assert!(main_names.contains(&"spawn_agent"));
    assert!(main_names.contains(&"list_agents"));
    assert!(main_names.contains(&"read_agent_transcript"));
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
    let genesis = GenesisSnapshot { release: None, main_source: Some(main_ref), desk: None };
    let agent_session = aethereal_bloomery_views::agent_wire_session_id(AgentId::new(1).session(1))
        .unwrap_or_else(|error| panic!("session: {error:?}"));

    let summary = AgentSummary {
        agent_id: AgentId::new(1),
        role: AgentRole::Agent,
        scope: AgentScope::General,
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

#[test]
fn submit_patch_counts_all_seven_files_and_lines_even_when_unified_diff_is_truncated() {
    // Catches multi-file patches (including nested directories and large files exceeding `DEFAULT_MAX_PATCH_BYTES` and
    // `MAX_QUEUED_DIFF_LINES`) misreporting `files_touched` or total `+added / -removed` counts.
    use aethereal_bloomery_tree::{Name, Node};
    use std::fmt::Write as _;

    let base_tree_val = Tree::new(BTreeMap::new());
    let base_tree = staged(&base_tree_val);

    let mut artifacts = BTreeMap::new();
    artifacts.insert(base_tree.digest(), read(&base_tree_val));

    let line_counts: [(&str, u32); 7] = [
        ("Cargo.toml", 19),
        ("audio.rs", 900),
        ("lib.rs", 1100),
        ("midi.rs", 600),
        ("render.rs", 750),
        ("score.rs", 800),
        ("theme.rs", 331),
    ];
    let mut src_entries = BTreeMap::new();
    let mut root_entries = BTreeMap::new();
    for (filename, count) in line_counts {
        let mut body = String::new();
        for line in 0..count {
            let _ = writeln!(body, "pub fn entry_{line}() -> u32 {{ {line} }}");
        }
        let blob = Blob(body.into_bytes());
        let blob_ref = staged(&blob);
        artifacts.insert(blob_ref.digest(), read(&blob));
        let name = Name::parse(filename).expect("valid filename");
        if filename == "Cargo.toml" {
            root_entries.insert(name, Node::File(blob_ref));
        } else {
            src_entries.insert(name, Node::File(blob_ref));
        }
    }
    let src_tree_val = Tree::new(src_entries);
    let src_tree = staged(&src_tree_val);
    artifacts.insert(src_tree.digest(), read(&src_tree_val));
    let src_name = Name::parse("src").expect("valid dir name");
    root_entries.insert(src_name, Node::Directory(src_tree));

    let next_tree_val = Tree::new(root_entries);
    let next_tree = staged(&next_tree_val);
    artifacts.insert(next_tree.digest(), read(&next_tree_val));

    let main_commit = staged(&Commit { tree: base_tree, parents: Vec::new(), message: text!("main"), author: None });
    let patch_commit =
        staged(&Commit { tree: next_tree, parents: vec![main_commit], message: text!("piano"), author: None });
    let build_seq = Seq::new(77);
    let wasm = staged(&Blob(b"wasm".to_vec()));
    let graph = BuildGraph { target: text!("piano"), crates: Vec::new() };

    let input = SubmitPatch {
        tree: next_tree,
        branch: text!("branch/piano"),
        crate_dir: text!("crates/piano"),
        title: text!("Add Piano Inspector"),
        summary: Some(text!("7-file piano inspector crate.")),
        stage: Some(aethereal_bloomery_journal::StageId::Project(aethereal_bloomery_journal::ProjectId::new(1))),
        pin: None,
        timeout_millis: Some(5000),
        build: None,
        attention_discharges: None,
    };

    let mut captured_enqueue: Option<EnqueuePatch> = None;
    let outcome = run_submit_patch(&input, &artifacts, |tool, bytes| match tool {
        "commit_workspace" => tool_ok(&WorkspaceCommitted {
            head: Symbol::new("branch/piano"),
            commit: patch_commit,
            tree: next_tree,
            changed: true,
        }),
        "plan_crate_graph" => tool_ok(&graph),
        "request_build" => tool_ok(&BuildQueued { build: build_seq }),
        "wait_for_build" => tool_ok(&snapshot_for(
            build_seq,
            next_tree,
            BuildStatus::Completed { wasm, diagnostics: Str::empty(), cached_steps: 0, ran_steps: 1 },
        )),
        "list_branches" => tool_ok(&BranchSnapshot {
            heads: vec![BranchHead { head: Symbol::new("engine/main"), commit: main_commit, tree: base_tree }],
        }),
        "enqueue_patch" => {
            let req: EnqueuePatch = decode_input(bytes);
            captured_enqueue = Some(req.clone());
            tool_ok(&PatchEnqueued::Queued {
                patch_id: 9,
                stage: req.stage.unwrap_or(aethereal_bloomery_journal::StageId::Void),
                files_touched: req.files_touched,
                clean: true,
                open_hotspots: 0,
                discharged_count: 0,
            })
        }
        other => panic!("unexpected tool in submit_patch: {other}"),
    });

    assert!(matches!(outcome, PatchSubmitted::Queued { patch_id: 9, stage, .. } if Some(stage) == input.stage));
    let enqueued = captured_enqueue.expect("enqueue_patch was called");
    assert_eq!(enqueued.stage, input.stage);
    let expected_added: u32 = line_counts.iter().map(|(_, count)| *count).sum();
    assert_eq!(enqueued.files_touched.as_str(), "7 files", "directory entry `src` must not inflate file count");
    assert_eq!(enqueued.files_changed, 7);
    assert_eq!(enqueued.added_lines, expected_added);
    assert_eq!(enqueued.removed_lines, 0);
    let diff_headers = enqueued.diff_lines.iter().filter(|line| line.as_str().starts_with("diff --git ")).count();
    assert_eq!(diff_headers, 7, "all 7 files stay present in diff_lines even when truncated");
}
