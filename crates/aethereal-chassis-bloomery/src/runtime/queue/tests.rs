//! Tests for [`QueueBridge`]: live worker progression from journal build/turn events, real `enqueue_patch`
//! cleanliness checking against `engine/main`, and `StageBus` queue action synchronization.

use super::QueueBridge;
use crate::host::{NativeAcpSessions, NativeDriver, NativeJournal, NativeReactors};
use crate::runtime::BuildTools;
use crate::runtime::colony::tests::{ReplayedColonyReactors, ensure_colony_views_deployed};
use crate::runtime::colony::{ColonyRuntime, ColonyRuntimeConfig};
use crate::runtime::release::{ACTIVE_REACTORS, bundled_views_wasm};
use aethereal_acp::Acp;
use aethereal_actor::Reply;
use aethereal_actor::{ActorRef, Answered, Anywhere, Beginning, Fault, Turn, actor, path};
use aethereal_bloomery_agent::{AgentBus, Colony};
use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildFailed, BuildGraph, BuildRequested, SabiToolchain};
use aethereal_bloomery_build::{SabiDischarge, SabiEvaluation, SabiEvaluator, SabiPatchInput};
use aethereal_bloomery_journal::{
    AgentId, Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, HeadMoved, Journal,
    JournalSettings, ProjectId, ReadEntries, Ref, Seq, StageId,
};
use aethereal_bloomery_programs::{
    BranchMerged, BuildPublished, DeployTarget, MergeBranch, MergeHow, PublishBuild, ReadAgentTranscript,
};
use aethereal_bloomery_reactor::{
    QueryView, ReactorFault, ReactorFaultReason, ReactorName, ReactorSet, ReactorSettings, Reactors, View, ViewFault,
    ViewFaultReason, ViewName, ViewQueried, ViewRef, to_bare,
};
use aethereal_bloomery_stage::{
    AttentionResolution, AttentionSummary, AttentionVerdict, CostSummary, MergeStatus, PatchCommitRef, PatchPinKind,
    PatchPinLayer, PatchTreeRef, StageAgentSummary, StageBus, StageBusCommand, StageHubSnapshot, StageRuntimeFault,
    SteeringCadence, SubscribeObserver, TrajectoryPhase, VerifiedPatchPin, VerifiedPatchRegistration, WorkerPhase,
};
use aethereal_bloomery_tree::{Commit, Name, Node, Tree};
use aethereal_bloomery_views::{
    BranchHead, BuildDeployed, BuildQuery, BuildView, DEPLOYED_SOURCE, MAIN_SOURCE, UPSTREAM_SOURCE,
};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::Kind;
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_files::Files;
use aethereal_library::Library;
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tools::{
    Call, CallTool, Called, Caller, ListTools, Offer, Offered, Sheets, ToolSheet, ToolSpec, Toolbox, Tools,
};
use sabi_attention::verdicts::{VerdictKind, parse_verdicts_jsonl};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.queue_test.observer_config")]
struct ObserverConfig;

#[derive(Bound)]
#[kind(name = "bloomery.queue_test.observer")]
struct Observer {
    latest: StageHubSnapshot,
    faults: Vec<StageRuntimeFault>,
}

#[actor(parent = Anywhere, depends(StageBus))]
impl Observer {
    fn begin(_: ObserverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(())).send(&SubscribeObserver)?;
        Ok(Self { latest: StageHubSnapshot::default(), faults: Vec::new() })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result<(), Fault>")]
    fn on_runtime_fault(&mut self, fault: StageRuntimeFault, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.faults.push(fault);
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result<(), Fault>")]
    fn on_stage_upgrade(
        &mut self,
        _: aethereal_bloomery_stage::StageUpgradeNotice,
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[tell]
    fn on_snapshot(&mut self, snapshot: StageHubSnapshot, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.latest = snapshot;
        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for Observer {
    const SECTION: &'static str = "queue_test_observer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ObserverConfig)?;
        Ok(())
    }
}

fn harness_with_queue(name: &str) -> Result<(Harness<Headless>, Scratch), Unheard> {
    let dir = Scratch::new(name);
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Tools>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by::<NativeReactors>(ReactorSettings::default())
            .root::<Processes>()
            .root::<Acp>()
            .root::<Mcp>()
            .root_by_default::<NativeAcpSessions>()
            .root::<StageBus>()
            .root::<Toolbox<(BuildTools, QueueBridge), Tools>>()
            .root::<Observer>(),
    )?;
    harness.settle();
    Ok((harness, dir))
}

fn harness_with_queue_and_colony(name: &str) -> Result<(Harness<Headless>, Scratch), Unheard> {
    let dir = Scratch::new(name);
    let journal = JournalSettings { root: dir.named("journal"), ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Files>()
            .root::<Library>()
            .root::<Tools>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by::<ReplayedColonyReactors>(ReactorSettings::default())
            .root::<Processes>()
            .root::<Acp>()
            .root::<Mcp>()
            .root_by_default::<NativeAcpSessions>()
            .root::<StageBus>()
            .root::<AgentBus>()
            .root::<Colony>()
            .root::<Toolbox<(BuildTools, QueueBridge), Tools>>()
            .root::<Observer>(),
    )?;
    ensure_colony_views_deployed(&mut harness)?;
    harness.add_root::<ColonyRuntime>(&(), ColonyRuntimeConfig::default())?;
    harness.settle();
    Ok((harness, dir))
}

fn journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    harness.settle();
    match harness.answer(asked)? {
        Answered::Yes(HeadIs { head }) => Ok(head),
        other @ Answered::No(_) => Err(Unheard::Program(format!("GetHead failed: {other:?}"))),
    }
}

fn append_batch(harness: &mut Harness<Headless>, expect_head: Seq, batch: &Batch) -> Result<Seq, Unheard> {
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

fn dummy_build_request(batch: &mut Batch, target: &'static str) -> Result<(BuildRequested, Ref<Tree>), Unheard> {
    let tree = batch.stage(&Tree::new(BTreeMap::new())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let wasm = batch.stage(&Blob(b"wasm".to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    let toolchain = batch
        .stage(&SabiToolchain { analyse: wasm, emit: wasm, link: wasm })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let base = batch
        .stage(&BaseLayer {
            triple: Str::from_static("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let graph = batch
        .stage(&BuildGraph { target: Str::from_static(target), crates: Vec::new() })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    Ok((BuildRequested { target: Str::from_static(target), tree, toolchain, base, graph }, tree))
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end build, enqueue, and discard queue test")]
fn queue_bridge_tracks_real_builds_enqueues_clean_patch_and_handles_discard() -> Result<(), Unheard> {
    // Catches broken journal scanning in `QueueBridge`, missing worker phase transitions (`Compiling` -> `Verifying` ->
    // graduated on `enqueue_patch`), wrong `Clean` detection against `engine/main`, or unsynced `Discard`.
    let (mut harness, _dir) = harness_with_queue("clean_and_discard")?;
    let observer = harness.root::<Observer>();
    let tools = harness.root::<Tools>();
    let bus = harness.root::<StageBus>();

    let mut seed = Batch::new();
    let (request, tree_ref) = dummy_build_request(&mut seed, "aethereal-bloomery-pong")?;
    let main_commit = seed
        .stage(&Commit { tree: tree_ref, parents: Vec::new(), message: text!("main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_commit = seed
        .stage(&Commit { tree: tree_ref, parents: vec![main_commit], message: text!("pong fix"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let pinned_wasm = seed.stage(&Blob(b"stub-wasm".to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(
        &aethereal_bloomery_views::StagePinned {
            stage: ProjectId::new(7),
            kind: aethereal_data::KindName::new("bloomery.pong"),
            layer: aethereal_bloomery_views::StagePinLayer::Board,
            at: None,
            modules: vec![pinned_wasm],
        },
        Cause::Seed,
    )
    .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&request, Cause::Seed).map_err(|why| Unheard::Program(format!("{why}")))?;
    let build_seq = append_batch(&mut harness, Seq::ZERO, &seed)?;
    harness.settle();

    let snap = &harness.state(observer)?.latest;
    assert_eq!(snap.workers.len(), 1);
    assert_eq!(snap.workers[0].stage, StageId::Project(ProjectId::new(7)));
    assert_eq!(snap.workers[0].phase, WorkerPhase::Compiling);

    let mut done = Batch::new();
    let wasm = done.stage(&Blob(b"wasm".to_vec())).map_err(|why| Unheard::Program(format!("{why}")))?;
    done.event(
        &BuildCompleted {
            build: build_seq,
            target: Str::from_static("aethereal-bloomery-pong"),
            wasm,
            diagnostics: Str::empty(),
            cached_steps: 3,
            ran_steps: 1,
        },
        Cause::Seed,
    )
    .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, build_seq, &done)?;
    harness.settle();
    assert_eq!(harness.state(observer)?.latest.workers[0].phase, WorkerPhase::Verifying);

    // Verify legacy sender-side `enqueue_patch` tool is retired from `Tools`.
    let listed = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { tools: offered_tools, .. }) = harness.answer(listed)? else {
        panic!("ListTools must answer Sheets");
    };
    assert!(
        !offered_tools.iter().any(|sheet| sheet.name.as_str() == "enqueue_patch"),
        "legacy sender-side enqueue_patch tool must be retired from QueueBridge"
    );

    let reg = VerifiedPatchRegistration {
        patch_id: 0,
        stage: StageId::Project(ProjectId::new(1)),
        title: Str::from_static("Tune paddle speed"),
        summary: Str::from_static("Increases return speed slightly."),
        branch: aethereal_bloomery_journal::HeadRef::Branch(Str::from_static("branch/desk-1")),
        crate_dir: Str::from_static("crates/aethereal-chassis-bloomery/guests/calc"),
        commit: PatchCommitRef::At(patch_commit),
        base_commit: PatchCommitRef::At(main_commit),
        base_tree: PatchTreeRef::At(tree_ref),
        tree: tree_ref,
        build: build_seq,
        pin: VerifiedPatchPin::Absent,
        files_touched: Str::from_static("1 file"),
        files_changed: 0,
        added_lines: 0,
        removed_lines: 0,
        diff_lines: vec![
            Str::from_static("diff --git a/lib.rs b/lib.rs"),
            Str::from_static("@@ -1,1 +1,1 @@"),
            Str::from_static("-old"),
            Str::from_static("+new"),
        ],
        merge_status: MergeStatus::Clean,
        cost: CostSummary::default(),
        attention: AttentionSummary::default(),
        attention_report_json: Str::empty(),
    };
    harness.tell(bus, &reg)?;
    harness.settle();
    let patch_id = harness.state(observer)?.latest.patches[0].id;

    let snap = &harness.state(observer)?.latest;
    assert!(snap.workers.is_empty());
    assert_eq!(snap.patches.len(), 1);
    assert_eq!(snap.patches[0].id, patch_id);
    assert_eq!(snap.patches[0].merge_status, MergeStatus::Clean);

    harness.tell(bus, &StageBusCommand::DiscardPatch(patch_id))?;
    harness.settle();
    assert!(harness.state(observer)?.latest.patches.is_empty());
    Ok(())
}

#[test]
fn queue_bridge_surfaces_failed_build_until_cancelled() -> Result<(), Unheard> {
    // Catches failed Sabi builds silently disappearing from `Workers` instead of staying visible with diagnostics.
    let (mut harness, _dir) = harness_with_queue("failed_build")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();

    let mut req_batch = Batch::new();
    let (request, _) = dummy_build_request(&mut req_batch, "aethereal-bloomery-sandbox")?;
    req_batch.event(&request, Cause::Seed).map_err(|why| Unheard::Program(format!("{why}")))?;
    let build_seq = append_batch(&mut harness, Seq::ZERO, &req_batch)?;

    let mut fail_batch = Batch::new();
    fail_batch
        .event(
            &BuildFailed {
                build: build_seq,
                target: Str::from_static("aethereal-bloomery-sandbox"),
                failed_crate: Str::from_static("sandbox"),
                detail: Str::from_static("type mismatch"),
                diagnostics: Str::from_static("error[E0308]: mismatched types"),
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, build_seq, &fail_batch)?;
    harness.settle();

    let snap = &harness.state(observer)?.latest;
    assert_eq!(snap.workers.len(), 1);
    assert_eq!(snap.workers[0].phase, WorkerPhase::Failed);
    assert!(snap.workers[0].stream_preview.as_str().contains("E0308"));

    let worker_id = snap.workers[0].id;
    harness.tell(bus, &StageBusCommand::CancelWorker(worker_id))?;
    harness.settle();
    assert!(harness.state(observer)?.latest.workers.is_empty());
    Ok(())
}

#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.queue_test.review_host_config")]
struct ReviewToolHostConfig;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_test.recorded_call")]
enum RecordedCall {
    Merge { from: Str, into: Str },
    Publish { target: DeployTarget, builds: Vec<Seq>, promote: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_test.set_merge_outcome")]
struct SetMergeOutcome {
    refuse: bool,
    commit: Ref<Commit>,
    tree: Ref<Tree>,
}

/// Configured reply returned by [`ReviewToolHost`] when `QueueBridge` calls `merge_branch` or `publish_build`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_test.merge_reply")]
enum MergeReply {
    Unset,
    Succeed { commit: Ref<Commit>, tree: Ref<Tree> },
    Refuse { commit: Ref<Commit>, tree: Ref<Tree> },
}

/// Typed fake host tool worker recording `merge_branch` and `publish_build` calls sent by [`QueueBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_test.set_pin_refusal")]
struct SetPinRefusal {
    reason: Option<Str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_test.pin_reply")]
enum PinReply {
    Accept,
    Refuse(Str),
}

#[derive(Bound)]
#[kind(name = "bloomery.queue_test.review_host")]
struct ReviewToolHost {
    calls: Vec<RecordedCall>,
    merge_reply: MergeReply,
    pin_reply: PinReply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue_test.offering")]
struct OfferingTools;

#[actor(parent = Anywhere, depends(Tools))]
impl ReviewToolHost {
    fn begin(_: ReviewToolHostConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let worker = turn.me().protocol();
        turn.to(path::<Tools>(())).ask(
            &Offer {
                tools: vec![
                    ToolSheet::json_spec::<MergeBranch>(),
                    ToolSheet::json_spec::<PublishBuild>(),
                    ToolSheet::json_spec::<aethereal_ui::ListScreens>(),
                    ToolSheet::json_spec::<aethereal_ui::PinScreen>(),
                ],
                worker,
            },
            &OfferingTools,
        )?;
        Ok(Self { calls: Vec::new(), merge_reply: MergeReply::Unset, pin_reply: PinReply::Accept })
    }

    #[answer]
    fn offered(
        &mut self,
        (_answered, _): (Answered<Offered>, OfferingTools),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[tell]
    fn set_pin_refusal(&mut self, cfg: SetPinRefusal, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pin_reply = cfg.reason.map_or(PinReply::Accept, PinReply::Refuse);
        Ok(())
    }

    #[tell]
    fn configure(&mut self, cfg: SetMergeOutcome, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.merge_reply = if cfg.refuse {
            MergeReply::Refuse { commit: cfg.commit, tree: cfg.tree }
        } else {
            MergeReply::Succeed { commit: cfg.commit, tree: cfg.tree }
        };
        Ok(())
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let bytes = turn.read(&call.input);
        match call.tool.as_str() {
            name if name == <MergeBranch as ToolSpec>::NAME => {
                let req = from_bytes::<MergeBranch>(bytes, &mut Budget::new(1 << 16))?;
                self.calls.push(RecordedCall::Merge { from: req.from, into: req.into });
                let MergeReply::Succeed { commit, tree } = self.merge_reply else {
                    return Ok(Reply::Now(Called::Refused(Str::from_static("conflict in lib.rs"))));
                };
                let out = BranchMerged {
                    into: BranchHead { head: MAIN_SOURCE.symbol(), commit, tree },
                    how: MergeHow::FastForward,
                    from: commit,
                    conflicts: Vec::new(),
                };
                let encoded = to_bytes(&out)?;
                Ok(Reply::Now(Called::output(turn, encoded)))
            }
            name if name == <PublishBuild as ToolSpec>::NAME => {
                let req = from_bytes::<PublishBuild>(bytes, &mut Budget::new(1 << 16))?;
                let target_commit = match req.target {
                    DeployTarget::Commit(c) => c,
                    DeployTarget::Head(_) => match self.merge_reply {
                        MergeReply::Succeed { commit, .. } | MergeReply::Refuse { commit, .. } => commit,
                        MergeReply::Unset => panic!("commit configured"),
                    },
                };
                self.calls.push(RecordedCall::Publish {
                    target: req.target,
                    builds: req.builds.clone(),
                    promote: req.promote,
                });
                let out = BuildPublished {
                    commit: target_commit,
                    tree: match self.merge_reply {
                        MergeReply::Succeed { tree, .. } | MergeReply::Refuse { tree, .. } => tree,
                        MergeReply::Unset => panic!("tree configured"),
                    },
                    builds: req.builds,
                    modules: Vec::new(),
                    publish: 1,
                    kinds: Vec::new(),
                    promoted: req.promote,
                };
                let encoded = to_bytes(&out)?;
                Ok(Reply::Now(Called::output(turn, encoded)))
            }
            name if name == <aethereal_ui::ListScreens as ToolSpec>::NAME => {
                let out = aethereal_ui::ScreenList {
                    board: aethereal_data::ActorPath::new("aether.ui.board"),
                    viewport: aethereal_ui::Viewport::window(1280, 720, 1.0),
                    screens: Vec::new(),
                };
                Ok(Reply::Now(Called::output(turn, to_bytes(&out)?)))
            }
            name if name == <aethereal_ui::PinScreen as ToolSpec>::NAME => {
                let req = from_bytes::<aethereal_ui::PinScreen>(bytes, &mut Budget::new(1 << 16))?;
                if let PinReply::Refuse(reason) = &self.pin_reply {
                    return Ok(Reply::Now(Called::Refused(reason.clone())));
                }
                let out = aethereal_ui::PinnedScreen {
                    name: req.name,
                    kind: req.kind,
                    layer: req.layer.unwrap_or(aethereal_ui::PinLayer::Board),
                    actor: aethereal_data::ActorPath::new("aether.ui.board/bloomery.stage:1"),
                };
                Ok(Reply::Now(Called::output(turn, to_bytes(&out)?)))
            }
            other => Ok(Reply::Now(Called::Refused(text!("unknown fake tool `{other}`")))),
        }
    }
}

impl<H: Host> Bootstrap<H> for ReviewToolHost {
    const SECTION: &'static str = "queue_test_review_host";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ReviewToolHostConfig)?;
        Ok(())
    }
}

fn harness_with_review_tools(name: &str) -> Result<(Harness<Headless>, Scratch), Unheard> {
    let dir = Scratch::new(name);
    let journal =
        JournalSettings { root: dir.named("journal"), most_artifact_bytes: 1 << 26, ..JournalSettings::default() };
    let reactors = ReactorSettings { view_snapshot_dir: dir.named("snapshots"), ..ReactorSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .with_guests(Arc::new(Runtime::default()))
            .root::<Tools>()
            .root_by::<NativeJournal>(journal)
            .root_by_default::<NativeDriver>()
            .root_by::<NativeReactors>(reactors)
            .root::<Processes>()
            .root::<Acp>()
            .root::<Mcp>()
            .root_by_default::<NativeAcpSessions>()
            .root::<StageBus>()
            .root::<ReviewToolHost>()
            .root::<Toolbox<(QueueBridge,), Tools>>()
            .root::<Observer>(),
    )?;
    harness.settle();
    Ok((harness, dir))
}

fn register_sample_patch(
    harness: &mut Harness<Headless>,
    branch: &'static str,
    title: &'static str,
    commit: Ref<Commit>,
    tree: Ref<Tree>,
    build: Seq,
) -> Result<u64, Unheard> {
    let bus = harness.root::<StageBus>();
    let observer = harness.root::<Observer>();
    let reg = VerifiedPatchRegistration {
        patch_id: 0,
        stage: StageId::Project(ProjectId::new(1)),
        title: Str::from_static(title),
        summary: Str::from_static("Summary"),
        branch: aethereal_bloomery_journal::HeadRef::Branch(Str::from_static(branch)),
        crate_dir: Str::from_static("crates/aethereal-chassis-bloomery/guests/calc"),
        commit: PatchCommitRef::At(commit),
        base_commit: PatchCommitRef::Absent,
        base_tree: PatchTreeRef::At(tree),
        tree,
        build,
        pin: VerifiedPatchPin::Absent,
        files_touched: Str::from_static("1 file"),
        files_changed: 0,
        added_lines: 0,
        removed_lines: 0,
        diff_lines: vec![Str::from_static("diff --git a/lib.rs b/lib.rs"), Str::from_static("+x")],
        merge_status: MergeStatus::Clean,
        cost: CostSummary::default(),
        attention: AttentionSummary::default(),
        attention_report_json: Str::empty(),
    };
    harness.tell(bus, &reg)?;
    harness.settle();
    let patch_id = harness
        .state(observer)?
        .latest
        .patches
        .last()
        .map(|p| p.id)
        .ok_or_else(|| Unheard::Program(String::from("verified patch not registered")))?;
    Ok(patch_id)
}

/// Stages the bundled `BuildView` as the one view of the live set.
fn deploy_build_view(batch: &mut Batch, views_wasm: &[u8]) -> Result<(), Unheard> {
    let bundle = batch.stage(&Blob(views_wasm.to_vec()))?;
    let mut set = ReactorSet::default();
    set.views.insert(BuildView::NAME, ViewRef { bundle, name: BuildView::NAME });
    let set = batch.stage(&set)?;
    batch.event(&ACTIVE_REACTORS.move_to(set).into_event(), Cause::Seed)?;

    Ok(())
}

/// Waits until `BuildView` answers.
fn wait_for_build_view(harness: &mut Harness<Headless>) -> Result<(), Unheard> {
    let reactors = harness.root::<Reactors>();
    harness.wait_until(|harness| {
        let query = harness.put(to_bare(&BuildQuery::Overview { recent: 0 })?)?;
        let asked = harness.ask(reactors, &QueryView { view: BuildView::NAME, query })?;
        let is_answered = matches!(harness.answer(asked)?, Answered::Yes(ViewQueried::Answer { .. }));

        Ok(is_answered.then_some(()))
    })
}

/// Enters or leaves the preview of the one patch queued, and waits until the stage shows it did.
fn toggle_preview(harness: &mut Harness<Headless>, patch_id: u64) -> Result<(), Unheard> {
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let was_previewing = harness.state(observer)?.latest.patches[0].previewing;
    harness.tell(bus, &StageBusCommand::TogglePreviewPatch(patch_id))?;
    wait_for_snapshot(harness, observer, |snapshot| {
        snapshot.patches.first().is_some_and(|patch| patch.previewing != was_previewing)
    })?;
    assert_ne!(harness.state(observer)?.latest.patches[0].previewing, was_previewing, "the preview toggles");

    Ok(())
}

/// A patch queued for preview: its id, and its commit.
struct Previewable {
    patch_id: u64,
    patch: Ref<Commit>,
}

/// Commits `seed` with a patch made on `engine/main`, and queues the patch as build 7.
fn queue_previewable(harness: &mut Harness<Headless>, mut seed: Batch) -> Result<Previewable, Unheard> {
    let host = harness.root::<ReviewToolHost>();
    let tree = seed.stage(&Tree::empty())?;
    let main = seed.stage(&Commit { tree, parents: Vec::new(), message: text!("main"), author: None })?;
    let patch = seed.stage(&Commit { tree, parents: vec![main], message: text!("p1"), author: None })?;
    seed.event(&MAIN_SOURCE.move_to(main).into_event(), Cause::Seed)?;
    let _ = append_batch(harness, Seq::ZERO, &seed)?;
    harness.tell(host, &SetMergeOutcome { refuse: false, commit: patch, tree })?;
    harness.settle();
    let patch_id = register_sample_patch(harness, "branch/desk-1", "Preview me", patch, tree, Seq::new(7))?;

    Ok(Previewable { patch_id, patch })
}

#[test]
fn queue_bridge_live_preview_deploys_rolls_back_and_discard_rolls_back() -> Result<(), Unheard> {
    // Catches `TogglePreviewPatch` failing to call `publish_build` with `promote: false`, failing to roll back to
    // baseline on exit, or `DiscardPatch` removing a previewing patch without rolling back first.
    let Some(views_wasm) = bundled_views_wasm() else {
        return Ok(());
    };
    let (mut harness, _dir) = harness_with_review_tools("live_preview")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let host = harness.root::<ReviewToolHost>();

    let mut seed = Batch::new();
    deploy_build_view(&mut seed, views_wasm)?;
    let Previewable { patch_id, patch } = queue_previewable(&mut harness, seed)?;
    wait_for_build_view(&mut harness)?;

    // Enter Live Preview -> publishes candidate commit/build with promote: false.
    toggle_preview(&mut harness, patch_id)?;
    assert_eq!(
        harness.state(host)?.calls,
        vec![RecordedCall::Publish { target: DeployTarget::Commit(patch), builds: vec![Seq::new(7)], promote: false }]
    );

    // Exit Live Preview -> rolls back to upstream release baseline, as the view says nothing was deployed.
    toggle_preview(&mut harness, patch_id)?;
    assert_eq!(
        harness.state(host)?.calls.last(),
        Some(&RecordedCall::Publish {
            target: DeployTarget::Head(Str::copy_str(UPSTREAM_SOURCE.symbol().as_str())),
            builds: Vec::new(),
            promote: false,
        })
    );

    // Re-enter Live Preview then Discard -> rolls back AND removes patch.
    toggle_preview(&mut harness, patch_id)?;
    harness.tell(bus, &StageBusCommand::DiscardPatch(patch_id))?;
    harness.settle();
    assert!(harness.state(observer)?.latest.patches.is_empty());
    assert_eq!(harness.state(host)?.calls.len(), 4, "enter + exit + re-enter + discard-rollback");
    Ok(())
}

#[test]
fn leaving_a_preview_publishes_what_was_deployed_before_it() -> Result<(), Unheard> {
    // Catches a deployment the view tells of read as none, or its builds lost, so leaving the preview puts back the
    // shipped release or the commit without its code.
    let Some(views_wasm) = bundled_views_wasm() else {
        return Ok(());
    };
    let (mut harness, _dir) = harness_with_review_tools("preview_over_a_deployment")?;
    let host = harness.root::<ReviewToolHost>();

    let mut seed = Batch::new();
    deploy_build_view(&mut seed, views_wasm)?;
    let tree = seed.stage(&Tree::empty())?;
    let deployed = seed.stage(&Commit { tree, parents: Vec::new(), message: text!("deployed"), author: None })?;
    let deploy = BuildDeployed {
        commit: deployed,
        tree,
        builds: vec![Seq::new(3)],
        modules: Vec::new(),
        publish: 1,
        kinds: Vec::new(),
        promoted: false,
    };
    seed.event(&deploy, Cause::Seed)?;
    seed.event(&DEPLOYED_SOURCE.move_to(deployed).into_event(), Cause::Seed)?;
    let Previewable { patch_id, .. } = queue_previewable(&mut harness, seed)?;
    wait_for_build_view(&mut harness)?;

    toggle_preview(&mut harness, patch_id)?;
    toggle_preview(&mut harness, patch_id)?;
    assert_eq!(
        harness.state(host)?.calls.last(),
        Some(&RecordedCall::Publish {
            target: DeployTarget::Commit(deployed),
            builds: vec![Seq::new(3)],
            promote: false,
        })
    );

    Ok(())
}

#[test]
fn a_preview_is_refused_when_what_is_deployed_does_not_read() -> Result<(), Unheard> {
    // Catches a deployment that could not be read taken for none, whose preview publishes the shipped release over the
    // deployed code as it is left, and a refusal the person is told nothing of.
    let (mut harness, _dir) = harness_with_review_tools("preview_unread_deployment")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let host = harness.root::<ReviewToolHost>();
    let Previewable { patch_id, .. } = queue_previewable(&mut harness, Batch::new())?;

    harness.tell(bus, &StageBusCommand::TogglePreviewPatch(patch_id))?;
    harness.wait_until(|harness| {
        let is_told = !harness.state(observer)?.faults.is_empty();
        let is_published = !harness.state(host)?.calls.is_empty();

        Ok((is_told || is_published).then_some(()))
    })?;
    assert_eq!(harness.state(host)?.calls, Vec::new(), "nothing is published over what is deployed");
    let told = harness.state(observer)?;
    assert!(!told.latest.patches[0].previewing);
    let reason = text!("{} is not deployed", BuildView::NAME);
    assert!(told.faults[0].detail.contains(reason.as_str()), "the person is told why: {:?}", told.faults);

    Ok(())
}

/// Commits the two files `a.rs` and `b.rs`, of the contents given, on `parents`.
fn stage_files(
    batch: &mut Batch,
    parents: &[Ref<Commit>],
    (a, b): (&str, &str),
) -> Result<(Ref<Commit>, Ref<Tree>), Unheard> {
    let mut tree = Tree::empty();
    for (name, contents) in [("a.rs", a), ("b.rs", b)] {
        let file = batch.stage(&Blob(contents.as_bytes().to_vec()))?;
        let name = Name::parse(name).map_err(|why| Unheard::Program(format!("{why:?}")))?;
        tree.entries.insert(name, Node::File(file));
    }
    let tree = batch.stage(&tree)?;
    let commit = batch.stage(&Commit { tree, parents: parents.to_vec(), message: text!("{a} {b}"), author: None })?;

    Ok((commit, tree))
}

/// Moves `engine/main` to `commit`, as a merge into it does.
fn move_main(harness: &mut Harness<Headless>, commit: Ref<Commit>) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("the journal did not answer its head")));
    };
    let mut batch = Batch::new();
    batch.event(&MAIN_SOURCE.move_to(commit).into_event(), Cause::Seed)?;
    let _ = append_batch(harness, head, &batch)?;

    Ok(())
}

/// Waits until the queued patches are told to merge as `expected` says, in the order queued: the log is read, and the
/// merges are made, on threads of the host's.
fn assert_merges(harness: &mut Harness<Headless>, expected: &[MergeStatus]) -> Result<(), Unheard> {
    let observer = harness.root::<Observer>();
    let told = |snapshot: &StageHubSnapshot| -> Vec<MergeStatus> {
        snapshot.patches.iter().map(|patch| patch.merge_status).collect()
    };
    wait_for_snapshot(harness, observer, |snapshot| told(snapshot) == expected)?;
    assert_eq!(told(&harness.state(observer)?.latest), expected);

    Ok(())
}

#[test]
fn a_merge_publishes_its_patch_and_each_patch_left_is_merged_anew_to_tell_whether_it_overlaps() -> Result<(), Unheard> {
    // Catches `CompletePatch` skipping `merge_branch` or `publish_build`; every patch left told as overlapping once
    // `engine/main` moved on without it, or still told as it was; and a conflicted patch dropped from the queue.
    let (mut harness, _dir) = harness_with_review_tools("deterministic_merge")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let host = harness.root::<ReviewToolHost>();

    let mut seed = Batch::new();
    let (main, _) = stage_files(&mut seed, &[], ("one", "one"))?;
    let (merged, merged_tree) = stage_files(&mut seed, &[main], ("two", "one"))?;
    let (beside, beside_tree) = stage_files(&mut seed, &[main], ("one", "two"))?;
    let (across, across_tree) = stage_files(&mut seed, &[main], ("three", "one"))?;
    seed.event(&MAIN_SOURCE.move_to(main).into_event(), Cause::Seed)?;
    let _ = append_batch(&mut harness, Seq::ZERO, &seed)?;
    harness.tell(host, &SetMergeOutcome { refuse: false, commit: merged, tree: merged_tree })?;
    harness.settle();

    let first = register_sample_patch(&mut harness, "branch/desk-1", "Patch 1", merged, merged_tree, Seq::new(11))?;
    let second = register_sample_patch(&mut harness, "branch/desk-2", "Patch 2", beside, beside_tree, Seq::new(12))?;
    let third = register_sample_patch(&mut harness, "branch/desk-3", "Patch 3", across, across_tree, Seq::new(13))?;
    assert_merges(&mut harness, &[MergeStatus::Clean; 3])?;

    harness.tell(bus, &StageBusCommand::CompletePatch(first))?;
    harness.settle();
    move_main(&mut harness, merged)?;
    assert_merges(&mut harness, &[MergeStatus::Clean, MergeStatus::Overlaps])?;
    let left: Vec<u64> = harness.state(observer)?.latest.patches.iter().map(|patch| patch.id).collect();
    assert_eq!(left, [second, third]);
    assert_eq!(
        harness.state(host)?.calls,
        vec![
            RecordedCall::Merge {
                from: Str::from_static("branch/desk-1"),
                into: Str::copy_str(MAIN_SOURCE.symbol().as_str()),
            },
            RecordedCall::Publish { target: DeployTarget::Commit(merged), builds: vec![Seq::new(11)], promote: false },
        ]
    );

    // A merge refused for its conflicts leaves the patch queued, with the reason, and publishes nothing.
    harness.tell(host, &SetMergeOutcome { refuse: true, commit: across, tree: across_tree })?;
    harness.tell(bus, &StageBusCommand::CompletePatch(third))?;
    harness.settle();
    let patches = &harness.state(observer)?.latest.patches;
    assert_eq!(patches.len(), 2);
    assert_eq!(
        (patches[1].merge_status, patches[1].merge_error.as_str()),
        (MergeStatus::Overlaps, "conflict in lib.rs")
    );
    assert_eq!(harness.state(host)?.calls.len(), 3, "only the refused merge_branch was attempted, no publish");

    Ok(())
}

fn sample_defect_attention_json(frame_id: &str, feature: &str, fingerprint: &str) -> Str {
    use sabi_attention::json::report_to_json;
    use sabi_attention::model::{
        AttentionFrame, AttentionReport, ImpactCone, Obligation, ObligationKind, ObligationMode, Region, SourceSpan,
    };
    use std::collections::BTreeMap;

    let mut features = BTreeMap::new();
    features.insert(feature.to_owned(), 1);

    let report = AttentionReport {
        crate_name: String::from("pong"),
        analyzed_adts: 1,
        analyzed_bodies: 2,
        frames: vec![AttentionFrame {
            frame_id: frame_id.to_owned(),
            axis: String::from("perf"),
            kind: ObligationKind::Concern,
            salience: 85,
            summary: format!("Flagged {feature} in {frame_id}"),
            regions: vec![Region {
                symbol: String::from("pong::step"),
                ty: String::from("fn()"),
                span: SourceSpan {
                    file: String::from("guests/pong/src/lib.rs"),
                    start_line: 42,
                    start_column: 5,
                    end_line: 48,
                    end_column: 6,
                },
            }],
            compiler_facts: Vec::new(),
            impact_cone: ImpactCone::default(),
            obligation: Obligation {
                mode: ObligationMode::FixRequired,
                questions: vec![String::from("Eliminate quadratic scan or prove linear bound.")],
            },
            features,
            fingerprint: fingerprint.to_owned(),
        }],
    };
    Str::from_owned(report_to_json(&report))
}

#[test]
fn sabi_cost_closed_proof_auto_discharges_defect() {
    let evaluator = SabiEvaluator::default();
    let attention_json = sample_defect_attention_json("perf:pong::step", "quadratic_loop_op", "fp-quad-1");
    let cost_ledger = Str::from_static(
        "sabi-cost-ledger v1\ncrate\tpong\nfn\tpong::step\ttime=O(len(xs))\tspace=O(1)\tallocs=O(0)\talloc_bytes=O(0)\tstack=O(1)\tqualifier=worst_case\tproof=static_mir:abcdef0123456789\n",
    );

    let input = SabiPatchInput {
        cost_ledger_text: Some(&cost_ledger),
        attention_report_json: Some(&attention_json),
        ..SabiPatchInput::default()
    };
    let outcome = evaluator.evaluate_patch(&input, StageId::Project(ProjectId::new(1)), "abc");
    let SabiEvaluation::Ready { cost, attention, .. } = outcome else {
        panic!("closed static_mir cost proof should auto-discharge quadratic defect: {outcome:?}");
    };
    assert_eq!(cost.proved_closed_count, 1);
    assert_eq!(attention.open_defects, 0);
    assert_eq!(attention.addressed_count, 1);
    assert_eq!(attention.discharged_count, 0);
    assert!(!attention.has_overrides());
}

#[test]
fn queue_bridge_sabi_attention_blocks_defect_until_explicit_discharge_and_records_verdict() -> Result<(), Unheard> {
    let (mut harness, _dir) = harness_with_queue("sabi-attention-override-verdict")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let journal = harness.root::<Journal>();

    let mut seed = Batch::new();
    let tree_ref = seed.stage(&Tree::empty()).map_err(|why| Unheard::Program(format!("{why}")))?;
    let main_commit = seed
        .stage(&Commit { tree: tree_ref, parents: Vec::new(), message: text!("main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_commit = seed
        .stage(&Commit { tree: tree_ref, parents: vec![main_commit], message: text!("feat"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, Seq::ZERO, &seed)?;

    harness.tell(bus, &StageBusCommand::SetSteeringCadence(SteeringCadence::PerEdit))?;
    harness.settle();
    assert_eq!(harness.state(observer)?.latest.steering_cadence, SteeringCadence::PerEdit);

    let attention_json = sample_defect_attention_json("disk:pong::save_replay", "unsynced_disk_mutation", "fp-disk-1");
    let mut evaluator = SabiEvaluator::default();
    evaluator.set_steering_cadence(SteeringCadence::PerEdit);

    // Unacknowledged Defect must block evaluation and return an AttentionCard for in-flight steering.
    let blocked = evaluator.evaluate_patch(
        &SabiPatchInput { attention_report_json: Some(&attention_json), ..SabiPatchInput::default() },
        StageId::Project(ProjectId::new(1)),
        "commit-1",
    );
    let SabiEvaluation::NeedsAttention { open_defects, findings_card, .. } = blocked else {
        panic!("expected open Defect to block evaluation: {blocked:?}");
    };
    assert_eq!(open_defects, 1);
    assert!(findings_card.as_str().contains("pong::save_replay"), "card should name flagged symbol: {findings_card}");

    // Explicit semantic-fingerprint discharge passes evaluation with visible override flag and registers cleanly!
    let discharges = vec![SabiDischarge {
        frame_id: "disk:pong::save_replay",
        fingerprint: "fp-disk-1",
        reason: "ephemeral debug replay dump",
    }];
    let ready = evaluator.evaluate_patch(
        &SabiPatchInput {
            attention_report_json: Some(&attention_json),
            discharges: &discharges,
            ..SabiPatchInput::default()
        },
        StageId::Project(ProjectId::new(1)),
        "commit-1",
    );
    let SabiEvaluation::Ready { cost, attention, .. } = ready else {
        panic!("expected discharged defect to pass: {ready:?}");
    };
    assert_eq!(attention.cadence, SteeringCadence::PerEdit);
    assert!(attention.has_overrides());
    assert_eq!(
        attention.items[0].resolution,
        AttentionResolution::Discharged { reason: Str::from_static("ephemeral debug replay dump") }
    );

    let reg = VerifiedPatchRegistration {
        patch_id: 0,
        stage: StageId::Project(ProjectId::new(1)),
        title: Str::from_static("Save replay helper"),
        summary: Str::from_static("Writes debug replay file."),
        branch: aethereal_bloomery_journal::HeadRef::Branch(Str::from_static("branch/desk-override")),
        crate_dir: Str::from_static("crates/aethereal-chassis-bloomery/guests/calc"),
        commit: PatchCommitRef::At(patch_commit),
        base_commit: PatchCommitRef::At(main_commit),
        base_tree: PatchTreeRef::At(tree_ref),
        tree: tree_ref,
        build: Seq::new(4),
        pin: VerifiedPatchPin::Absent,
        files_touched: Str::from_static("1 file"),
        files_changed: 1,
        added_lines: 1,
        removed_lines: 0,
        diff_lines: vec![Str::from_static("+fn save_replay() {}")],
        merge_status: MergeStatus::Clean,
        cost,
        attention,
        attention_report_json: attention_json,
    };
    harness.tell(bus, &reg)?;
    harness.settle();

    let patch_id = harness.state(observer)?.latest.patches[0].id;
    harness.tell(
        bus,
        &StageBusCommand::RecordAttentionVerdict {
            patch_id,
            frame_id: aethereal_bloomery_stage::AttentionFrameId::from_external("disk:pong::save_replay"),
            fingerprint: Str::from_static("fp-disk-1"),
            verdict: AttentionVerdict::RealCatch,
        },
    )?;
    harness.settle();

    assert_eq!(harness.state(observer)?.latest.patches[0].attention.items[0].verdict, AttentionVerdict::RealCatch);
    let recorded = read_recorded_verdict(&mut harness, journal)?;
    assert_eq!(recorded.verdict, AttentionVerdict::RealCatch);
    let parsed_jsonl = parse_verdicts_jsonl(recorded.verdict_jsonl.as_str())
        .expect("journaled verdict_jsonl parses as canonical verdicts.jsonl");
    assert_eq!(parsed_jsonl.len(), 1);
    assert_eq!(parsed_jsonl[0].kind, VerdictKind::RealCatch);
    Ok(())
}

#[test]
fn sabi_attention_tracks_addressed_frames_across_baseline_delta() {
    let evaluator = SabiEvaluator::default();
    let before_json = sample_defect_attention_json("disk:pong::save_replay", "unsynced_disk_mutation", "fp-disk-1");
    let clean_after = Str::from_static(r#"{"crate_name":"pong","analyzed_adts":1,"analyzed_bodies":2,"frames":[]}"#);

    let outcome = evaluator.evaluate_patch(
        &SabiPatchInput {
            attention_report_json: Some(&clean_after),
            baseline_attention_json: Some(&before_json),
            ..SabiPatchInput::default()
        },
        StageId::Project(ProjectId::new(1)),
        "commit-2",
    );
    let SabiEvaluation::Ready { attention, .. } = outcome else {
        panic!("expected Ready: {outcome:?}");
    };
    assert_eq!(attention.phase, TrajectoryPhase::Clean);
    assert_eq!(attention.addressed_count, 1);
    assert!(!attention.has_overrides());
    assert_eq!(attention.items.len(), 1);
    assert_eq!(attention.items[0].resolution, AttentionResolution::Addressed);
}

fn read_recorded_verdict(
    harness: &mut Harness<Headless>,
    journal: ActorRef<Journal>,
) -> Result<super::AttentionVerdictRecorded, Unheard> {
    wait_for_journal_head(harness, journal, 3)?;
    let entries = read_journal_entries_since(harness, journal, Seq::ZERO)?;
    let recorded_entry = entries
        .iter()
        .find(|entry| entry.kind_key == <super::AttentionVerdictRecorded as Kind>::KEY)
        .expect("AttentionVerdictRecorded appended to Journal");
    Ok(from_bytes::<super::AttentionVerdictRecorded>(&recorded_entry.payload, &mut Budget::new(16_384))?)
}

fn append_analyse_step_with_sabi_outputs(
    harness: &mut Harness<Headless>,
    expect_head: Seq,
    target: &'static str,
    ledger_text: Option<&str>,
    attention_json: Option<&str>,
) -> Result<(Seq, Seq), Unheard> {
    use aethereal_bloomery_build::sabi::from_sabi;
    use aethereal_bloomery_build::{BuildStage, SabiBlob, StepCompleted};
    use aethereal_data::Digest;
    use sabi_contracts::{
        AnalyseOutcome, AnalyseResult, Blob as SabiBlobKind, CrateMetadata, Diagnostics, LinkDirectives, OutputFile,
        frame, reference,
    };

    let mut batch = Batch::new();
    let (req, _tree) = dummy_build_request(&mut batch, target)?;
    let empty_sabi = frame(&SabiBlobKind(Vec::new())).expect("frame empty blob");
    let empty_ref = reference::<SabiBlobKind>(&empty_sabi);
    let empty_journal = stage_sabi_blob(&mut batch, &empty_sabi)?;

    let diag_bytes = frame(&Diagnostics { items: Vec::new() }).expect("frame diagnostics");
    let diag_ref = reference::<Diagnostics>(&diag_bytes);
    let diag_journal = stage_sabi_blob(&mut batch, &diag_bytes)?;

    let meta_bytes = frame(&CrateMetadata(Vec::new())).expect("frame metadata");
    let meta_ref = reference::<CrateMetadata>(&meta_bytes);
    let meta_journal = stage_sabi_blob(&mut batch, &meta_bytes)?;

    let mut outputs = Vec::new();
    let mut staged = vec![
        SabiBlob { sabi_digest: from_sabi(empty_ref.digest()), blob: empty_journal },
        SabiBlob { sabi_digest: from_sabi(diag_ref.digest()), blob: diag_journal },
        SabiBlob { sabi_digest: from_sabi(meta_ref.digest()), blob: meta_journal },
    ];

    if let Some(ledger) = ledger_text {
        let framed = frame(&SabiBlobKind(ledger.as_bytes().to_vec())).expect("frame cost ledger");
        let sabi_ref = reference::<SabiBlobKind>(&framed);
        let journal_ref = stage_sabi_blob(&mut batch, &framed)?;
        staged.push(SabiBlob { sabi_digest: from_sabi(sabi_ref.digest()), blob: journal_ref });
        outputs.push(OutputFile { name: format!("{target}.cost.ledger"), bytes: sabi_ref });
    }

    if let Some(json) = attention_json {
        let framed = frame(&SabiBlobKind(json.as_bytes().to_vec())).expect("frame attention json");
        let sabi_ref = reference::<SabiBlobKind>(&framed);
        let journal_ref = stage_sabi_blob(&mut batch, &framed)?;
        staged.push(SabiBlob { sabi_digest: from_sabi(sabi_ref.digest()), blob: journal_ref });
        outputs.push(OutputFile { name: String::from("sabi-attention.json"), bytes: sabi_ref });
    }

    outputs.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));

    let analyse_result = AnalyseResult {
        diagnostics: diag_ref,
        outcome: AnalyseOutcome::Compiled {
            metadata: meta_ref,
            crate_types: Vec::new(),
            units: Vec::new(),
            link: LinkDirectives::default(),
            linked_libraries: Vec::new(),
        },
        standard_output: empty_ref,
        standard_error: empty_ref,
        outputs,
    };
    let framed_result = frame(&analyse_result).expect("frame AnalyseResult");
    let result_blob = stage_sabi_blob(&mut batch, &framed_result)?;

    let build_seq = Seq::new(expect_head.value().saturating_add(1));
    batch.event(&req, Cause::Seed).map_err(|why| Unheard::Program(format!("{why}")))?;
    let step = StepCompleted {
        build: build_seq,
        stage: BuildStage::Analyse,
        crate_name: Str::from_static(target),
        unit_name: Str::from_static(target),
        module_digest: Digest::of(b"analyse-wasm"),
        input_digest: Digest::of(b"analyse-input"),
        result: result_blob,
        staged,
    };
    batch.event(&step, Cause::Seed).map_err(|why| Unheard::Program(format!("{why}")))?;
    let new_head = append_batch(harness, expect_head, &batch)?;

    Ok((build_seq, new_head))
}

fn stage_sabi_blob(batch: &mut Batch, bytes: &[u8]) -> Result<Ref<Blob>, Unheard> {
    batch.stage(&Blob(bytes.to_vec())).map_err(|why| Unheard::Program(format!("{why}")))
}

fn call_tool_typed<T>(harness: &mut Harness<Headless>, req: &T) -> Result<T::Output, Unheard>
where
    T: ToolSpec<Input = T> + Plain,
    T::Output: Plain,
{
    let tools = harness.root::<Tools>();
    let input_blob = harness.put(to_bytes(req).map_err(|why| Unheard::Program(format!("{why}")))?)?;
    let listed = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed)? else {
        panic!("ListTools must answer Sheets");
    };
    let asked = harness.ask(
        tools,
        &CallTool { tool: Str::from_static(T::NAME), revision, input: input_blob, caller: Caller::Owner },
    )?;
    harness.settle();
    let Answered::Yes(Called::Output(out_blob)) = harness.answer(asked)? else {
        panic!("tool `{}` must answer Called::Output", T::NAME);
    };
    let out_bytes = harness.read(&out_blob).map(<[u8]>::to_vec).unwrap_or_default();
    Ok(from_bytes::<T::Output>(&out_bytes, &mut Budget::new(65_536))?)
}

#[test]
fn queue_bridge_auto_extracts_sabi_outputs_from_step_completed_and_evaluates_per_edit_steering() -> Result<(), Unheard>
{
    // Catches broken automatic AnalyseResult.outputs extraction from Journal StepCompleted entries, broken
    // CheckSteeringCadence / EvaluateBuildSteering Per-Edit steering without queuing a patch, or lost Cost/Attention
    // summaries when enqueue_patch passes None for all optional Sabi text fields.
    use aethereal_bloomery_programs::{CheckSteeringCadence, EvaluateBuildSteering};
    use aethereal_bloomery_stage::{StageBusCommand, SteeringCadence};

    let (mut harness, _dir) = harness_with_queue("sabi-auto-extract-and-steer")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();

    let mut seed = Batch::new();
    let tree_ref = seed.stage(&Tree::empty()).map_err(|why| Unheard::Program(format!("{why}")))?;
    let main_commit = seed
        .stage(&Commit { tree: tree_ref, parents: Vec::new(), message: text!("main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _patch_commit = seed
        .stage(&Commit { tree: tree_ref, parents: vec![main_commit], message: text!("auto-sabi"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let head = append_batch(&mut harness, Seq::ZERO, &seed)?;

    let ledger = "sabi-cost-ledger v1\ncrate\tpong\nfn\tpong::step\ttime=O(n)\tspace=O(1)\tallocs=0\talloc_bytes=0\tstack=32\tqualifier=worst_case\tproof=static_mir:ab12cd34ef56\n";
    let defect_json = sample_defect_attention_json("disk:pong::save_replay", "unsynced_disk_mutation", "fp-auto-1");
    let defect_arg = Some(defect_json.as_str());
    let (build_seq, after_build) =
        append_analyse_step_with_sabi_outputs(&mut harness, head, "pong", Some(ledger), defect_arg)?;
    let journal = harness.root::<Journal>();

    // 1. Default cadence is PerCompile; toggling to PerEdit updates CheckSteeringCadence live via Journal -> BuildTools.
    let initial_cadence = call_tool_typed(&mut harness, &CheckSteeringCadence)?;
    assert!(!initial_cadence.per_edit);
    assert_eq!(initial_cadence.cadence.as_str(), "per-compile");

    harness.tell(bus, &StageBusCommand::SetSteeringCadence(SteeringCadence::PerEdit))?;
    wait_for_journal_head(&mut harness, journal, after_build.value() + 1)?;
    harness.settle();
    let per_edit_cadence = call_tool_typed(&mut harness, &CheckSteeringCadence)?;
    assert!(per_edit_cadence.per_edit);
    assert_eq!(per_edit_cadence.cadence.as_str(), "per-edit");

    // 2. EvaluateBuildSteering automatically reads StepCompleted -> AnalyseResult.outputs and returns a steering card
    //    without queuing any patch into StageBus.
    let steering = call_tool_typed(
        &mut harness,
        &EvaluateBuildSteering { build: build_seq, stage: Some(StageId::Project(ProjectId::new(1))) },
    )?;
    assert_eq!(steering.open_defects, 1);
    assert!(steering.findings_card.as_ref().is_some_and(|card| card.as_str().contains("unsynced_disk_mutation")));
    assert!(harness.state(observer)?.latest.patches.is_empty(), "Per-Edit steering must not queue a patch");

    Ok(())
}

#[test]
fn sabi_evaluator_blocks_objective_block_hotspot_and_emits_discharge_keys() {
    use sabi_attention::json::report_to_json;
    use sabi_attention::model::{
        AttentionFrame, AttentionReport, CompilerFact, FactCategory, ImpactCone, Obligation, ObligationKind,
        ObligationMode, Region, SourceSpan,
    };
    use std::collections::BTreeMap;

    let evaluator = SabiEvaluator::default();
    let span =
        SourceSpan { file: String::from("src/lib.rs"), start_line: 12, start_column: 5, end_line: 12, end_column: 30 };
    let mut features = BTreeMap::new();
    features.insert(String::from("unsafe_boundary"), 1);

    let report = AttentionReport {
        crate_name: String::from("calc"),
        analyzed_adts: 0,
        analyzed_bodies: 1,
        frames: vec![AttentionFrame {
            frame_id: String::from("unsafe:read_raw_head"),
            axis: String::from("safety.unsafe_boundary"),
            kind: ObligationKind::Concern,
            salience: 88,
            summary: String::from("`read_raw_head` relies on 1 `unsafe` invariant."),
            regions: vec![Region {
                symbol: String::from("read_raw_head"),
                ty: String::from("unsafe"),
                span: span.clone(),
            }],
            compiler_facts: vec![CompilerFact {
                category: FactCategory::UnsafeBoundary,
                detail: String::from("`read_raw_head` contains a user-written `unsafe` block."),
                span: Some(span),
            }],
            impact_cone: ImpactCone::default(),
            obligation: Obligation {
                mode: ObligationMode::JustifyOrRedesign,
                questions: vec![String::from("State the SAFETY proof.")],
            },
            features,
            fingerprint: String::from("fp-unsafe-1"),
        }],
    };

    let report_json = Str::from_owned(report_to_json(&report));
    let blocked = evaluator.evaluate_patch(
        &SabiPatchInput { attention_report_json: Some(&report_json), ..SabiPatchInput::default() },
        StageId::Project(ProjectId::new(1)),
        "abc123",
    );
    let SabiEvaluation::NeedsAttention { open_defects, open_hotspots, findings_card } = blocked else {
        panic!("expected NeedsAttention for objective [BLOCK] unsafe_boundary hotspot");
    };
    assert_eq!(open_defects, 1);
    assert_eq!(open_hotspots, 1);
    assert!(
        findings_card.as_str().contains("frame_id=unsafe:read_raw_head fingerprint=fp-unsafe-1"),
        "expected discharge key in findings_card, got: {findings_card}"
    );

    let discharges = vec![SabiDischarge {
        frame_id: "unsafe:read_raw_head",
        fingerprint: "fp-unsafe-1",
        reason: "Non-empty slice invariant checked above.",
    }];
    let ready = evaluator.evaluate_patch(
        &SabiPatchInput {
            attention_report_json: Some(&report_json),
            discharges: &discharges,
            ..SabiPatchInput::default()
        },
        StageId::Project(ProjectId::new(1)),
        "abc123",
    );
    let SabiEvaluation::Ready { attention, .. } = ready else {
        panic!("expected Ready once blocking hotspot is discharged");
    };
    assert_eq!(attention.discharged_count, 1);
    assert_eq!(attention.open_defects, 0);
}

fn call_spawn_agent(
    harness: &mut Harness<Headless>,
    tools: ActorRef<Tools>,
    revision: u64,
    req: &aethereal_bloomery_programs::SpawnAgent,
) -> Result<aethereal_bloomery_programs::AgentSpawned, Unheard> {
    use aethereal_bloomery_programs::SpawnAgent;

    let input = harness.put(to_bytes(req).map_err(|why| Unheard::Program(format!("{why}")))?)?;
    let asked = harness.ask(
        tools,
        &CallTool { tool: Str::from_static(<SpawnAgent as ToolSpec>::NAME), revision, input, caller: Caller::Owner },
    )?;
    harness.settle();
    let Answered::Yes(Called::Output(out)) = harness.answer(asked)? else {
        panic!("expected spawn_agent output");
    };
    let bytes = harness.read(&out).map(<[u8]>::to_vec).unwrap_or_default();
    let spawned: aethereal_bloomery_programs::AgentSpawned =
        from_bytes(&bytes, &mut Budget::new(1 << 16)).map_err(|why| Unheard::Program(format!("{why}")))?;
    let observer = harness.root::<Observer>();
    wait_for_snapshot(harness, observer, |snapshot| {
        snapshot.agents.iter().any(|agent| u64::from(agent.id.0) == spawned.agent_id)
    })?;
    Ok(spawned)
}

#[test]
fn spawn_agent_tracks_steps_and_reads_durable_transcript() -> Result<(), Unheard> {
    use aethereal_bloomery_llm::{ToolCallInput, ToolCallSettled, ToolName};
    use aethereal_bloomery_programs::{AgentSnapshotList, AgentTranscript, ListAgents, SpawnAgent};

    let (mut harness, _dir) = harness_with_queue_and_colony("spawn_agent_transcript")?;
    let tools = harness.root::<Tools>();
    let observer = harness.root::<Observer>();

    let listed_tools = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed_tools)? else {
        panic!("ListTools must answer Sheets");
    };

    let req = SpawnAgent {
        title: Str::from_static("Audit review screen"),
        prompt: Str::from_static("Inspect the review screen layout and report issues."),
        scope: Some(aethereal_bloomery_views::AgentScope::Project(ProjectId::new(1))),
        profile: None,
        model: None,
        thought_level: Some(Str::from_static("high")),
    };
    let spawned = call_spawn_agent(&mut harness, tools, revision, &req)?;
    let expected_session = aethereal_bloomery_views::agent_wire_session_id(AgentId::new(1).session(1))
        .map_err(|why| Unheard::Program(format!("{why:?}")))?;
    assert_eq!(spawned.session.as_str(), expected_session.as_str());
    assert_eq!(spawned.branch.as_str(), "branch/desk-agent-1");
    assert_eq!(spawned.scope, aethereal_bloomery_views::AgentScope::Project(ProjectId::new(1)));
    assert_eq!(harness.state(observer)?.latest.workers.len(), 1);
    assert_eq!(harness.state(observer)?.latest.agents.len(), 1);

    let session = expected_session;
    let mut step_batch = Batch::new();
    step_batch
        .event(
            &ToolCallSettled {
                session,
                tool_use_id: Str::from_static("call-1"),
                tool_name: ToolName::parse("open_screen_environment")
                    .map_err(|why| Unheard::Program(format!("{why:?}")))?,
                input: ToolCallInput::Omitted,
                content: Str::from_static("sandbox opened"),
                attachments: Vec::new(),
                is_error: false,
                slot_updates: BTreeMap::new(),
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let current = journal_head(&mut harness)?;
    let _ = append_batch(&mut harness, current, &step_batch)?;
    harness.settle();

    let list_input = harness
        .put(to_bytes(&ListAgents { include_archived: None }).map_err(|why| Unheard::Program(format!("{why}")))?)?;
    let list_asked = harness.ask(
        tools,
        &CallTool {
            tool: Str::from_static(<ListAgents as ToolSpec>::NAME),
            revision,
            input: list_input,
            caller: Caller::Owner,
        },
    )?;
    harness.settle();
    let Answered::Yes(Called::Output(list_out)) = harness.answer(list_asked)? else {
        panic!("expected list_agents output");
    };
    let list_bytes = harness.read(&list_out).map(<[u8]>::to_vec).unwrap_or_default();
    let listed: AgentSnapshotList =
        from_bytes(&list_bytes, &mut Budget::new(1 << 16)).map_err(|why| Unheard::Program(format!("{why}")))?;
    assert_eq!(listed.agents.len(), 1);
    assert!(listed.agents[0].recent_steps.iter().any(|s| s.as_str().contains("open_screen_environment")));

    let tx_input = harness.put(
        to_bytes(&ReadAgentTranscript { agent_id: spawned.agent_id, limit: Some(10), before: None })
            .map_err(|why| Unheard::Program(format!("{why}")))?,
    )?;
    let tx_asked = harness.ask(
        tools,
        &CallTool {
            tool: Str::from_static(<ReadAgentTranscript as ToolSpec>::NAME),
            revision,
            input: tx_input,
            caller: Caller::Owner,
        },
    )?;
    harness.settle();
    let Answered::Yes(Called::Output(tx_out)) = harness.answer(tx_asked)? else {
        panic!("expected read_agent_transcript output");
    };
    let tx_bytes = harness.read(&tx_out).map(<[u8]>::to_vec).unwrap_or_default();
    let transcript: AgentTranscript =
        from_bytes(&tx_bytes, &mut Budget::new(1 << 16)).map_err(|why| Unheard::Program(format!("{why}")))?;
    assert_eq!(transcript.agent_id, spawned.agent_id);
    assert!(transcript.items.iter().any(|item| item.text.as_str().contains("open_screen_environment")));
    Ok(())
}

#[test]
fn a_transcript_cut_short_says_how_many_older_entries_it_leaves_out_and_reads_back_to_them() -> Result<(), Unheard> {
    // Catches a transcript of more entries than its limit answered as if it were whole, and a page back that skips or
    // repeats an entry.
    use aethereal_bloomery_llm::UserPrompted;
    use aethereal_bloomery_programs::SpawnAgent;

    let (mut harness, _dir) = harness_with_queue_and_colony("transcript_pages")?;
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed)? else {
        panic!("ListTools must answer Sheets");
    };
    let spawn = SpawnAgent {
        title: text!("Audit review screen"),
        prompt: text!("Report issues."),
        scope: None,
        profile: None,
        model: None,
        thought_level: None,
    };
    let agent_id = call_spawn_agent(&mut harness, tools, revision, &spawn)?.agent_id;
    let session = aethereal_bloomery_views::agent_wire_session_id(AgentId::new(1).session(1))
        .map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let mut prompts = Batch::new();
    for content in [text!("first"), text!("second"), text!("third")] {
        prompts
            .event(&UserPrompted { session: session.clone(), content, attachments: Vec::new() }, Cause::Seed)
            .map_err(|why| Unheard::Program(format!("{why}")))?;
    }
    let current = journal_head(&mut harness)?;
    append_batch(&mut harness, current, &prompts)?;
    harness.settle();

    let everything = ReadAgentTranscript { agent_id, limit: None, before: None };
    let whole = read_transcript_for(&mut harness, tools, revision, &everything)?;
    assert_eq!(whole.omitted, 0);
    let older = whole.items.len() - 2;

    let newest = ReadAgentTranscript { limit: Some(2), ..everything };
    let cut = read_transcript_for(&mut harness, tools, revision, &newest)?;
    assert_eq!(cut.items, whole.items[older..]);
    assert_eq!(usize::try_from(cut.omitted), Ok(older));

    let before = ReadAgentTranscript { before: cut.items.first().map(|item| item.seq), ..everything };
    let rest = read_transcript_for(&mut harness, tools, revision, &before)?;
    assert_eq!(rest.items, whole.items[..older]);
    assert_eq!(rest.omitted, 0);

    Ok(())
}

#[test]
fn stage_agent_actions_rename_archive_and_cancel_cleanly() -> Result<(), Unheard> {
    use aethereal_bloomery_llm::SessionCancelled;
    use aethereal_bloomery_programs::SpawnAgent;
    use aethereal_bloomery_stage::{StageAgentAction, StageAgentRoster};

    let (mut harness, _dir) = harness_with_queue_and_colony("stage_agent_actions")?;
    let tools = harness.root::<Tools>();
    let bus = harness.root::<StageBus>();
    let observer = harness.root::<Observer>();
    let journal = harness.root::<Journal>();

    let listed_tools = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed_tools)? else {
        panic!("ListTools must answer Sheets");
    };

    let req = SpawnAgent {
        title: Str::from_static("Audit review screen"),
        prompt: Str::from_static("Inspect the review screen layout."),
        scope: Some(aethereal_bloomery_views::AgentScope::General),
        profile: None,
        model: None,
        thought_level: None,
    };
    let spawned = call_spawn_agent(&mut harness, tools, revision, &req)?;

    let spawned_agent = AgentId::new(u32::try_from(spawned.agent_id).expect("u32 agent id"));
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::Rename {
            agent_id: spawned_agent,
            title: Str::from_static("Review Markdown Audit"),
        }),
    )?;
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::SetRoster {
            agent_id: spawned_agent,
            roster: StageAgentRoster::Archived,
        }),
    )?;
    wait_for_first_agent(&mut harness, observer, |agent| {
        agent.title.as_str() == "Review Markdown Audit" && agent.roster == StageAgentRoster::Archived
    })?;
    let snap = &harness.state(observer)?.latest;
    assert_eq!(snap.agents[0].title.as_str(), "Review Markdown Audit");
    assert_eq!(snap.agents[0].roster, StageAgentRoster::Archived);

    let head_ask = harness.ask(journal, &GetHead)?;
    harness.settle();
    let Answered::Yes(HeadIs { head: before_cancel }) = harness.answer(head_ask)? else {
        panic!("expected journal head");
    };

    harness.tell(bus, &StageBusCommand::CancelWorker(spawned.agent_id))?;
    wait_for_journal_head(&mut harness, journal, before_cancel.value() + 1)?;
    wait_for_snapshot(&mut harness, observer, |snapshot| snapshot.workers.is_empty())?;
    assert!(harness.state(observer)?.latest.workers.is_empty());

    let decoded = read_journal_entries_since(&mut harness, journal, before_cancel)?;
    assert!(decoded.iter().any(|entry| entry.kind_key == SessionCancelled::KEY));
    Ok(())
}

#[test]
fn background_agent_turn_completed_keeps_done_summary_visible() -> Result<(), Unheard> {
    use aethereal_bloomery_llm::{SessionId, TurnCompleted, TurnStopReason};
    use aethereal_bloomery_programs::SpawnAgent;

    let (mut harness, _dir) = harness_with_queue_and_colony("background_agent_done_summary")?;
    let tools = harness.root::<Tools>();
    let observer = harness.root::<Observer>();
    let journal = harness.root::<Journal>();

    let listed_tools = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed_tools)? else {
        panic!("ListTools must answer Sheets");
    };

    let req = SpawnAgent {
        title: Str::from_static("Audit palette contrast"),
        prompt: Str::from_static("Check contrast ratios."),
        scope: Some(aethereal_bloomery_views::AgentScope::General),
        profile: None,
        model: None,
        thought_level: None,
    };
    let spawned = call_spawn_agent(&mut harness, tools, revision, &req)?;
    let session = SessionId::parse(spawned.session.as_str()).map_err(|why| Unheard::Program(format!("{why:?}")))?;

    let head_ask = harness.ask(journal, &GetHead)?;
    harness.settle();
    let Answered::Yes(HeadIs { head: current_head }) = harness.answer(head_ask)? else {
        panic!("expected journal head");
    };

    let mut done_batch = Batch::new();
    done_batch
        .event(
            &TurnCompleted {
                session,
                stop_reason: TurnStopReason::EndTurn,
                assistant_text: Str::from_static("Found 2 low-contrast labels in Review drawer."),
                slots: BTreeMap::new(),
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, current_head, &done_batch)?;
    harness.settle();

    let snap = &harness.state(observer)?.latest;
    assert_eq!(snap.workers.len(), 1);
    assert_eq!(snap.workers[0].phase, WorkerPhase::Done);
    assert!(snap.workers[0].stream_preview.as_str().contains("low-contrast labels"));
    assert_eq!(snap.agents.len(), 1);
    assert!(snap.agents[0].detail.as_str().contains("low-contrast labels"));
    Ok(())
}

/// Waits until the journal holds `target` entries. It writes them on a thread of the host's, which an idle engine says
/// nothing about, so settling is no wait for one.
fn wait_for_journal_head(
    harness: &mut Harness<Headless>,
    journal: ActorRef<Journal>,
    target: u64,
) -> Result<(), Unheard> {
    let mut reached = 0;
    let waited = harness.wait_until(|harness| {
        let asked = harness.ask(journal, &GetHead)?;
        if let Answered::Yes(HeadIs { head }) = harness.answer(asked)? {
            reached = head.value();
        }

        Ok((reached >= target).then_some(()))
    });
    assert!(!is_spent(&waited), "the journal's head reaches {target}, not {reached}");

    waited
}

/// Waits until what the stage last told its observer `shows` what the test then asserts, or the harness's budget is
/// spent: the assertion then fails naming where the stage stood. What the journal holds reaches the stage only after.
fn wait_for_snapshot(
    harness: &mut Harness<Headless>,
    observer: ActorRef<Observer>,
    shows: impl Fn(&StageHubSnapshot) -> bool,
) -> Result<(), Unheard> {
    let waited = harness.wait_until(|harness| Ok(shows(&harness.state(observer)?.latest).then_some(())));
    if is_spent(&waited) {
        return Ok(());
    }

    waited
}

/// As [`wait_for_snapshot`], for the first agent the stage lists.
fn wait_for_first_agent(
    harness: &mut Harness<Headless>,
    observer: ActorRef<Observer>,
    shows: impl Fn(&StageAgentSummary) -> bool,
) -> Result<(), Unheard> {
    wait_for_snapshot(harness, observer, |snapshot| snapshot.agents.first().is_some_and(&shows))
}

const fn is_spent(waited: &Result<(), Unheard>) -> bool {
    matches!(waited, Err(Unheard::Spent { .. }))
}

#[test]
fn queue_bridge_handles_switch_config_compact_and_runtime_lru_cap() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{
        StageAgentAction, StageAgentRuntimeSettings, StageAgentScope, StageBus, StageBusCommand,
        StageHibernationPolicy, StageThoughtLevel,
    };

    let (mut harness, _dir) = harness_with_queue("queue_pr4_config_compact_lru")?;
    let bus = harness.root::<StageBus>();
    let observer = harness.root::<Observer>();
    let journal = harness.root::<Journal>();

    // Configure runtime settings (LRU cap 4, hibernation 15m, auto-compact off).
    let settings = StageAgentRuntimeSettings {
        idle_hibernation: StageHibernationPolicy::AfterSeconds(900),
        auto_compact_on_hibernate: false,
        active_lru_cap: 4,
    };
    harness.tell(bus, &StageBusCommand::Agent(StageAgentAction::ConfigureRuntime(settings)))?;
    harness.settle();
    assert_eq!(harness.state(observer)?.latest.runtime_settings, settings);

    // Create an agent via StageBus.
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::Create {
            title: Str::from_static("Polish Drawer"),
            scope: StageAgentScope::General,
            profile: Str::from_static("agy"),
            model: Str::empty(),
            thought_level: StageThoughtLevel::High,
            initial_prompt: None,
            initial_media: Vec::new(),
            system_prompt: Str::empty(),
        }),
    )?;
    wait_for_journal_head(&mut harness, journal, 1)?;
    wait_for_first_agent(&mut harness, observer, |_| true)?;
    assert_eq!(harness.state(observer)?.latest.agents.len(), 1);
    let agent_id = harness.state(observer)?.latest.agents[0].id;
    assert_eq!(harness.state(observer)?.latest.agents[0].session.generation, 1);

    // Same-provider SwitchConfig updates model & effort without bumping generation.
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::SwitchConfig {
            agent_id,
            profile: Str::from_static("agy"),
            model: Str::from_static("gemini-2.5-flash"),
            thought_level: StageThoughtLevel::Low,
        }),
    )?;
    wait_for_journal_head(&mut harness, journal, 2)?;
    wait_for_first_agent(&mut harness, observer, |agent| agent.model.as_str() == "gemini-2.5-flash")?;
    let after_same = &harness.state(observer)?.latest.agents[0];
    assert_eq!(after_same.session.generation, 1);
    assert_eq!(after_same.model.as_str(), "gemini-2.5-flash");
    assert_eq!(after_same.thought_level, StageThoughtLevel::Low);

    // Cross-provider SwitchConfig journals AgentConfigChanged + AgentGenerationOpened (gen 2).
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::SwitchConfig {
            agent_id,
            profile: Str::from_static("claude"),
            model: Str::from_static("claude-sonnet-4"),
            thought_level: StageThoughtLevel::Medium,
        }),
    )?;
    wait_for_journal_head(&mut harness, journal, 4)?;
    wait_for_first_agent(&mut harness, observer, |agent| agent.session.generation == 2)?;
    let after_cross = &harness.state(observer)?.latest.agents[0];
    assert_eq!(after_cross.session.generation, 2);
    assert_eq!(after_cross.profile.as_str(), "claude");
    assert_eq!(after_cross.model.as_str(), "claude-sonnet-4");

    // Explicit Compact opens gen 3 while preserving agent identity.
    harness.tell(bus, &StageBusCommand::Agent(StageAgentAction::Compact { agent_id }))?;
    wait_for_journal_head(&mut harness, journal, 5)?;
    wait_for_first_agent(&mut harness, observer, |agent| agent.session.generation == 3)?;
    assert_eq!(harness.state(observer)?.latest.agents[0].session.generation, 3);
    Ok(())
}

#[test]
fn live_reactor_and_view_faults_forward_to_observers() -> Result<(), Unheard> {
    // Catches silent journal `ViewFault` / `ReactorFault` entries that leave `Desk` stuck waiting without notice.
    let (mut harness, _dir) = harness_with_queue("runtime_faults")?;
    let observer = harness.root::<Observer>();
    assert!(harness.state(observer)?.faults.is_empty());

    let mut batch = Batch::new();
    batch
        .event(
            &ViewFault {
                view: ViewName::new("bloomery.llm.session"),
                entry: Seq::new(87),
                reason: ViewFaultReason::Failed,
                detail: Str::from_static("entry layout mismatch"),
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    batch
        .event(
            &ReactorFault {
                reactor: ReactorName::new("bloomery.desk"),
                entry: Seq::new(88),
                reason: ReactorFaultReason::BundleInvalid,
                detail: Str::from_static("session view faulted"),
            },
            Cause::Seed,
        )
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _head = append_batch(&mut harness, Seq::ZERO, &batch)?;
    harness.settle();

    let faults = &harness.state(observer)?.faults;
    assert_eq!(faults.len(), 2, "both live view and reactor faults must reach StageBus observers");
    assert_eq!(faults[0].source.as_str(), "view bloomery.llm.session");
    assert_eq!(faults[0].detail.as_str(), "entry layout mismatch");
    assert_eq!(faults[1].source.as_str(), "reactor bloomery.desk");
    assert_eq!(faults[1].detail.as_str(), "session view faulted");
    Ok(())
}

fn read_journal_entries_since(
    harness: &mut Harness<Headless>,
    journal: ActorRef<Journal>,
    since: Seq,
) -> Result<Vec<Entry>, Unheard> {
    let req = harness.ask(journal, &ReadEntries { since, limit: 16 })?;
    harness.settle();
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(req)? else {
        panic!("expected journal entries");
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();
    from_bytes(&bytes, &mut Budget::new(1 << 18)).map_err(|why| Unheard::Program(format!("{why}")))
}

fn read_transcript_for(
    harness: &mut Harness<Headless>,
    tools: ActorRef<Tools>,
    revision: u64,
    request: &ReadAgentTranscript,
) -> Result<aethereal_bloomery_programs::AgentTranscript, Unheard> {
    let read_input = harness.put(to_bytes(request).map_err(|why| Unheard::Program(format!("{why}")))?)?;
    let read_call = harness.ask(
        tools,
        &CallTool {
            tool: Str::from_static(<ReadAgentTranscript as ToolSpec>::NAME),
            revision,
            input: read_input,
            caller: Caller::Owner,
        },
    )?;
    harness.settle();
    let Answered::Yes(Called::Output(handle)) = harness.answer(read_call)? else {
        panic!("read_agent_transcript must return Output");
    };
    let bytes = harness.read(&handle).map(<[u8]>::to_vec).unwrap_or_default();
    from_bytes(&bytes, &mut Budget::new(1 << 18)).map_err(|why| Unheard::Program(format!("{why}")))
}

fn seed_gen1_history_before_stop(harness: &mut Harness<Headless>, head: Seq) -> Result<Seq, Unheard> {
    use aethereal_bloomery_llm::{TurnCompleted, TurnStopReason, UserPrompted};

    let g1 = aethereal_bloomery_views::agent_wire_session_id(AgentId::new(1).session(1)).expect("valid g1 session");
    let mut seed = Batch::new();
    seed.event(
        &UserPrompted {
            session: g1.clone(),
            content: Str::from_static("Build piano score inspector"),
            attachments: Vec::new(),
        },
        Cause::Seed,
    )
    .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(
        &TurnCompleted {
            session: g1.clone(),
            stop_reason: TurnStopReason::EndTurn,
            assistant_text: Str::from_static("Built the grand staff strip."),
            slots: BTreeMap::new(),
        },
        Cause::Seed,
    )
    .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(
        &UserPrompted { session: g1, content: Str::from_static("Add chord symbols"), attachments: Vec::new() },
        Cause::Seed,
    )
    .map_err(|why| Unheard::Program(format!("{why}")))?;
    append_batch(harness, head, &seed)
}

#[test]
fn stopped_agent_followup_opens_next_generation_preserving_transcript_and_interrupt_recovers() -> Result<(), Unheard> {
    // Catches `StageAgentAction::Prompt` on a stopped peer agent appending `AgentPrompted` against the dead
    // cancelled session (which `DeskReactor` silently drops), and catches immediate `Stop` + `Prompt` (queued
    // interrupt) failing to open the next generation while `SessionCancelled` is still pending in `QueueBridge`.
    use aethereal_bloomery_llm::SessionCancelled;
    use aethereal_bloomery_stage::{
        StageAgentAction, StageAgentPhase, StageAgentScope, StageBusCommand, StageThoughtLevel,
    };
    use aethereal_bloomery_views::{AgentGenerationOpened, AgentPrompted};

    let (mut harness, _dir) = harness_with_queue_and_colony("queue_stop_followup_recovery")?;
    let bus = harness.root::<StageBus>();
    let observer = harness.root::<Observer>();
    let journal = harness.root::<Journal>();
    let tools = harness.root::<Tools>();

    let listed_tools = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed_tools)? else {
        panic!("ListTools must answer Sheets");
    };

    let before_create = journal_head(&mut harness)?;
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::Create {
            title: Str::from_static("Piano Inspector"),
            scope: StageAgentScope::Project(ProjectId::new(1)),
            profile: Str::from_static("agy"),
            model: Str::from_static("gemini-2.5-pro"),
            thought_level: StageThoughtLevel::High,
            initial_prompt: Some(Str::from_static("Build piano score inspector")),
            initial_media: Vec::new(),
            system_prompt: Str::empty(),
        }),
    )?;
    wait_for_journal_head(&mut harness, journal, before_create.value() + 1)?;
    wait_for_first_agent(&mut harness, observer, |_| true)?;
    let created = harness.state(observer)?.latest.agents[0].clone();
    let agent_id = created.id;
    assert_eq!(created.session.generation, 1);

    let after_create = journal_head(&mut harness)?;
    let after_seed = seed_gen1_history_before_stop(&mut harness, after_create)?;
    harness.settle();

    harness.tell(bus, &StageBusCommand::Agent(StageAgentAction::Stop { agent_id }))?;
    wait_for_journal_head(&mut harness, journal, after_seed.value() + 1)?;
    wait_for_first_agent(&mut harness, observer, |agent| agent.phase == StageAgentPhase::Stopped)?;
    assert_eq!(harness.state(observer)?.latest.agents[0].phase, StageAgentPhase::Stopped);

    let before_followup = Seq::new(after_seed.value() + 1);
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::Prompt {
            agent_id,
            content: Str::from_static("Continue after stop"),
            media: Vec::new(),
            sources: Vec::new(),
        }),
    )?;
    wait_for_journal_head(&mut harness, journal, before_followup.value() + 2)?;
    wait_for_first_agent(&mut harness, observer, |agent| agent.session.generation == 2)?;

    let recovered = harness.state(observer)?.latest.agents[0].clone();
    assert_eq!(recovered.session.generation, 2, "follow-up on stopped agent bumps generation");
    assert_eq!(recovered.session, AgentId::new(1).session(2));
    assert_eq!(recovered.branch, created.branch, "same branch preserved across stop recovery");
    assert_eq!(recovered.model.as_str(), "gemini-2.5-pro");
    assert_eq!(recovered.thought_level, StageThoughtLevel::High);

    let decoded = read_journal_entries_since(&mut harness, journal, before_followup)?;
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].kind_key, AgentGenerationOpened::KEY, "generation handoff precedes AgentPrompted");
    assert_eq!(decoded[1].kind_key, AgentPrompted::KEY);

    let whole = ReadAgentTranscript { agent_id: u64::from(agent_id.0), limit: Some(20), before: None };
    let transcript = read_transcript_for(&mut harness, tools, revision, &whole)?;
    assert!(transcript.items.iter().any(|item| item.text.as_str() == "Built the grand staff strip."));
    assert!(transcript.items.iter().any(|item| item.kind.as_str() == "status"));
    assert!(transcript.items.iter().any(|item| item.kind.as_str() == "handoff" && item.generation == 2));

    let before_interrupt = Seq::new(before_followup.value() + 2);
    harness.tell(bus, &StageBusCommand::Agent(StageAgentAction::Stop { agent_id }))?;
    harness.tell(
        bus,
        &StageBusCommand::Agent(StageAgentAction::Prompt {
            agent_id,
            content: Str::from_static("Urgent queued follow-up"),
            media: Vec::new(),
            sources: Vec::new(),
        }),
    )?;
    wait_for_journal_head(&mut harness, journal, before_interrupt.value() + 3)?;
    wait_for_first_agent(&mut harness, observer, |agent| agent.session.generation == 3)?;

    let after_interrupt = harness.state(observer)?.latest.agents[0].clone();
    assert_eq!(after_interrupt.session.generation, 3, "back-to-back Stop + Prompt bumps cleanly to gen 3");
    assert_eq!(after_interrupt.session, AgentId::new(1).session(3));

    let interrupt_decoded = read_journal_entries_since(&mut harness, journal, before_interrupt)?;
    assert_eq!(interrupt_decoded.len(), 3);
    assert_eq!(interrupt_decoded[0].kind_key, SessionCancelled::KEY);
    assert_eq!(interrupt_decoded[1].kind_key, AgentGenerationOpened::KEY);
    assert_eq!(interrupt_decoded[2].kind_key, AgentPrompted::KEY);
    Ok(())
}

#[test]
fn stage_bus_activates_board_pin_when_blank_stage_reports_live_state() -> Result<(), Unheard> {
    // Catches `StageBus::report_state` failing to emit `StageFrameUpdate::SetActivePin(Some("stage-1"))` when a
    // freshly built `PinLayer::Board` stage replaces a blank stage, which would leave the pinned stage invisible.
    use aethereal_bloomery_stage::{StageFrameUpdate, StageState, SubscribeFrameBridge};

    #[derive(Debug, Default, Plain)]
    #[kind(name = "bloomery.test.frame_bridge_probe_config")]
    struct FrameProbeConfig;

    #[derive(Debug, Default, Plain)]
    #[kind(name = "bloomery.test.frame_bridge_probe")]
    struct FrameProbe {
        updates: Vec<StageFrameUpdate>,
    }

    #[actor(depends(StageBus))]
    impl FrameProbe {
        fn begin(_: FrameProbeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<StageBus>(())).send(&SubscribeFrameBridge)?;
            Ok(Self::default())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor handler returns Result")]
        fn update(&mut self, msg: StageFrameUpdate) -> Result<(), Fault> {
            self.updates.push(msg);
            Ok(())
        }
    }

    impl<H: Host> Bootstrap<H> for FrameProbe {
        const SECTION: &'static str = "frame_probe";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), FrameProbeConfig)?;
            Ok(())
        }
    }

    let mut harness = Harness::of(Headless::program().root::<StageBus>().root::<FrameProbe>())?;
    let bus = harness.root::<StageBus>();
    let probe = harness.root::<FrameProbe>();
    harness.settle();

    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Piano") })?;
    harness.settle();
    assert_eq!(
        harness.state(probe)?.updates.iter().rev().find(|u| matches!(u, StageFrameUpdate::SetActivePin(_))),
        Some(&StageFrameUpdate::SetActivePin(StageId::Void))
    );

    harness.tell(
        bus,
        &StageBusCommand::UpsertStageState(StageState {
            id: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("Piano"),
            summary: Str::from_static("Live"),
            actions: Vec::new(),
            paused: false,
            active: true,
            tick: 1,
            is_blank: false,
            supports_playback: true,
        }),
    )?;
    harness.settle();
    assert_eq!(
        harness.state(probe)?.updates.iter().rev().find(|u| matches!(u, StageFrameUpdate::SetActivePin(_))),
        Some(&StageFrameUpdate::SetActivePin(StageId::Project(ProjectId::new(1))))
    );
    Ok(())
}

#[test]
fn resolve_stage_pin_layer_coerces_non_void_back_pins_to_board() {
    // Catches an agent submitting a stage patch with `layer: Some(PinLayer::Back)` pinning the stage beneath `Desk`
    // chrome instead of on `PinLayer::Board` where `Screens` applies `SetBoardViewport`.
    use super::actions::resolve_stage_pin_layer;
    use aethereal_ui::{PinLayer, PinName};

    assert_eq!(resolve_stage_pin_layer(&PinName::new("stage-1"), Some(PinLayer::Back)), Some(PinLayer::Board));
    assert_eq!(resolve_stage_pin_layer(&PinName::new("stage-1"), Some(PinLayer::Board)), Some(PinLayer::Board));
    assert_eq!(resolve_stage_pin_layer(&PinName::new("stage-1"), None), None);
    assert_eq!(resolve_stage_pin_layer(&PinName::new("void"), Some(PinLayer::Back)), Some(PinLayer::Back));
    assert_eq!(resolve_stage_pin_layer(&PinName::new("desk"), Some(PinLayer::Top)), Some(PinLayer::Top));
}

#[test]
fn merge_pin_screen_refusal_emits_runtime_fault_and_keeps_patch_in_queue() -> Result<(), Unheard> {
    // Catches `after_pin_for_merge` ignoring a refused `PinScreen` call, falsely persisting `StagePinned`, and
    // clearing the Review Queue even though the merged stage trapped on startup.
    use aethereal_data::KindName;
    use aethereal_ui::{PinLayer, PinName};

    let (mut harness, _dir) = harness_with_review_tools("merge_pin_refusal")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let host = harness.root::<ReviewToolHost>();

    let mut seed = Batch::new();
    let (_, tree_ref) = dummy_build_request(&mut seed, "aethereal-bloomery-pong")?;
    let main_commit = seed
        .stage(&Commit { tree: tree_ref, parents: Vec::new(), message: text!("main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_commit = seed
        .stage(&Commit { tree: tree_ref, parents: vec![main_commit], message: text!("stage"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, Seq::ZERO, &seed)?;
    harness.tell(host, &SetMergeOutcome { refuse: false, commit: patch_commit, tree: tree_ref })?;
    harness.tell(
        host,
        &SetPinRefusal { reason: Some(Str::from_static("guest wasm trap: wasm trap: call stack exhausted")) },
    )?;
    harness.settle();

    let reg = VerifiedPatchRegistration {
        patch_id: 0,
        stage: StageId::Project(ProjectId::new(1)),
        title: Str::from_static("LLM Deck Stage"),
        summary: Str::from_static("Add stage"),
        branch: aethereal_bloomery_journal::HeadRef::Branch(Str::from_static("branch/desk-agent-1")),
        crate_dir: Str::from_static("crates/demo"),
        commit: PatchCommitRef::At(patch_commit),
        base_commit: PatchCommitRef::At(main_commit),
        base_tree: PatchTreeRef::At(tree_ref),
        tree: tree_ref,
        build: Seq::new(17),
        pin: VerifiedPatchPin::Pin {
            name: PinName::new("stage-1"),
            kind: PatchPinKind::Kind(KindName::new("bloomery.llm_deck")),
            layer: PatchPinLayer::Layer(PinLayer::Board),
        },
        files_touched: Str::from_static("1 file"),
        files_changed: 1,
        added_lines: 10,
        removed_lines: 0,
        diff_lines: vec![Str::from_static("+pub struct LlmDeck;")],
        merge_status: MergeStatus::Clean,
        cost: CostSummary::default(),
        attention: AttentionSummary::default(),
        attention_report_json: Str::empty(),
    };
    harness.tell(bus, &reg)?;
    harness.settle();
    let patch_id = harness.state(observer)?.latest.patches[0].id;

    harness.tell(bus, &StageBusCommand::CompletePatch(patch_id))?;
    harness.settle();

    let obs = harness.state(observer)?;
    assert_eq!(obs.latest.patches.len(), 1, "refused PinScreen must keep patch in Review Queue");
    assert_eq!(obs.latest.patches[0].id, patch_id);
    assert!(
        obs.latest.patches[0].merge_error.as_str().contains("call stack exhausted"),
        "merge_error must surface PinScreen refusal reason, got: {:?}",
        obs.latest.patches[0].merge_error
    );
    assert!(
        obs.faults.iter().any(|fault| fault.detail.as_str().contains("project-1")
            && fault.detail.as_str().contains("call stack exhausted")),
        "refused PinScreen must emit visible StageRuntimeFault, got: {:?}",
        obs.faults
    );
    Ok(())
}

#[test]
fn a_project_moved_on_the_roster_is_journaled_for_the_next_launch() -> Result<(), Unheard> {
    // Catches archiving kept only in Desk's memory, which left boot rebuilding projects their owner had put away.
    use aethereal_bloomery_journal::ProjectId;
    use aethereal_bloomery_program::decode;
    use aethereal_bloomery_stage::{ProjectRosterChanged, ProjectRosterState};

    let (mut harness, _dir) = harness_with_queue("project_roster_journaled")?;
    let bus = harness.root::<StageBus>();
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    harness.settle();
    let Answered::Yes(HeadIs { head: before }) = harness.answer(asked)? else {
        panic!("expected journal head");
    };

    let changed = ProjectRosterChanged { project: ProjectId::new(3), state: ProjectRosterState::Archived };
    harness.tell(bus, &StageBusCommand::SetProjectRoster(changed))?;
    wait_for_journal_head(&mut harness, journal, before.value() + 1)?;

    let entries = read_journal_entries_since(&mut harness, journal, before)?;
    let recorded: Vec<ProjectRosterChanged> = entries
        .iter()
        .filter(|entry| entry.kind_key == ProjectRosterChanged::KEY)
        .filter_map(|entry| decode::<ProjectRosterChanged>(&entry.payload).ok())
        .collect();
    assert_eq!(recorded, vec![changed]);

    Ok(())
}

#[test]
fn a_prompt_cancelled_before_it_is_recorded_gets_no_worker_card() -> Result<(), Unheard> {
    // Catches a card made for a prompt its session never runs, which then shows as working for good.
    use aethereal_bloomery_llm::{SessionCancelled, SessionId, UserPrompted};
    use aethereal_bloomery_stage::{ProjectRosterChanged, ProjectRosterState};

    let (mut harness, _dir) = harness_with_queue("cancelled_before_prompt")?;
    let observer = harness.root::<Observer>();
    let prompt = |name: &str| UserPrompted {
        session: SessionId::parse(name).expect("a session's identifier"),
        content: Str::from_static("go"),
        attachments: Vec::new(),
    };
    let cancelled = SessionCancelled { session: prompt("stopped").session, reason: Str::empty() };
    let request = ProjectRosterChanged { project: ProjectId::new(3), state: ProjectRosterState::Active };

    let mut asked = Batch::new();
    asked.event(&request, Cause::Seed).expect("stage an entry for the prompts to answer");
    let asked = append_batch(&mut harness, Seq::ZERO, &asked)?;
    let mut stopped = Batch::new();
    stopped.event(&cancelled, Cause::Seed).expect("stage the cancel");
    let head = append_batch(&mut harness, asked, &stopped)?;
    let mut prompted = Batch::new();
    prompted.event(&prompt("stopped"), Cause::Entry(asked)).expect("stage the cancelled prompt");
    prompted.event(&prompt("running"), Cause::Entry(asked)).expect("stage the other prompt");
    append_batch(&mut harness, head, &prompted)?;
    wait_for_snapshot(&mut harness, observer, |snapshot| !snapshot.workers.is_empty())?;

    assert_eq!(harness.state(observer)?.latest.workers.len(), 1, "only the session still running has a card");

    Ok(())
}
