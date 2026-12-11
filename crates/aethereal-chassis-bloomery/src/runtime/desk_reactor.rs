//! [`DeskReactor`] reacting on its own, each read and query it suspends at answered by the test: the session a desk
//! request opens, with the tools it offers its agent, and the commit a finished turn makes, or does not make when the
//! agent committed its workspace itself (ADR-0065, ADR-0071).

use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry, HeadMoved, Journaled, Ref, Seq};
use aethereal_bloomery_llm::{SessionOpened, SlotName, ToolOffer, TurnCompleted, TurnStopReason};
use aethereal_bloomery_program::{Program, decode};
use aethereal_bloomery_programs::{
    ActorLogsProgram, CaptureFrameProgram, CommitLogProgram, CommitWorkspaceProgram, EngineStatsProgram,
    PinScreenProgram, PlanCrateGraphProgram, ReadFileAtProgram, ReadRecentProgram, RenderStatsProgram,
    ReorderScreenProgram, ShowCommitProgram, UnpinScreenProgram, WaitForBuildProgram,
};
use aethereal_bloomery_reactor::{ReactorResume, ReactorRun, ReactorSet, ReactorStep, ViewQueryReply, to_bare};
use aethereal_bloomery_reactors::DeskReactor;
use aethereal_bloomery_tree::programs::SearchTree;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    BranchHead, BranchSnapshot, DeskId, DeskLife, DeskRequested, DeskSession, DeskSessions, GenesisSnapshot, Release,
    ReleaseVersion, TREE_PROGRAMS_KEY, WORKSPACE_SLOT, desk_branch,
};
use aethereal_data::{Decode, Encode, FixedStr, Kind, KindId, Plain, Str, text, to_bytes};
use aethereal_math::Vec2;
use aethereal_render::{Capture, ReadRenderStats};
use aethereal_tools::{ReadEngineStats, ReadLog, ReadRecent, ToolSpec};
use aethereal_ui::{PinScreen, ReorderScreen, UnpinScreen};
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
