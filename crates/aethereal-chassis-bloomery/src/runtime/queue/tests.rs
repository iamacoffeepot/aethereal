//! Tests for [`QueueBridge`]: live worker progression from journal build/turn events, real `enqueue_patch`
//! cleanliness checking against `engine/main`, and `StageBus` queue action synchronization.

use super::QueueBridge;
use aethereal_actor::Reply;
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Turn, actor, path};
use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildFailed, BuildGraph, BuildRequested, SabiToolchain};
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, HeadMoved, Journal, JournalSettings, Ref, Seq};
use aethereal_bloomery_programs::{
    BranchMerged, BuildPublished, DeployTarget, EnqueuePatch, MergeBranch, MergeHow, PatchEnqueued, PublishBuild,
};
use aethereal_bloomery_reactor::{ReactorSettings, Reactors};
use aethereal_bloomery_stage::{
    MergeStatus, StageBus, StageBusCommand, StageHubSnapshot, SubscribeObserver, WorkerPhase,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BranchHead, MAIN_SOURCE, UPSTREAM_SOURCE};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{
    Call, CallTool, Called, Caller, ListTools, Offer, Offered, Sheets, ToolSheet, ToolSpec, Toolbox, Tools,
};
use std::collections::BTreeMap;
use std::env::temp_dir;
use std::fs;
use std::path::PathBuf;
use std::process;

#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.queue_test.observer_config")]
struct ObserverConfig;

#[derive(Bound)]
#[kind(name = "bloomery.queue_test.observer")]
struct Observer {
    latest: StageHubSnapshot,
}

#[actor(parent = Anywhere, depends(StageBus))]
impl Observer {
    fn begin(_: ObserverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<StageBus>(())).send(&SubscribeObserver)?;
        Ok(Self { latest: StageHubSnapshot::default() })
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

struct TempJournalDir(PathBuf);

impl TempJournalDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture creates an isolated temp journal directory")]
    fn new(name: &str) -> Self {
        let dir = temp_dir().join(format!("bloomery-queue-test-{name}-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for TempJournalDir {
    #[allow(clippy::disallowed_methods, reason = "test fixture removes its isolated temp journal directory")]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn harness_with_queue(name: &str) -> Result<(Harness<Headless>, TempJournalDir), Unheard> {
    let dir = TempJournalDir::new(name);
    let journal = JournalSettings { root: dir.0.join("journal").display().to_string(), ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Tools>()
            .root_with::<Journal>(journal)
            .root_with::<Reactors>(ReactorSettings::default())
            .root::<StageBus>()
            .root::<Toolbox<(QueueBridge,), Tools>>()
            .root::<Observer>(),
    )?;
    harness.settle();
    Ok((harness, dir))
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
            artifacts: Vec::new(),
        })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let graph = batch
        .stage(&BuildGraph { target: Str::from_static(target), crates: Vec::new() })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    Ok((BuildRequested { target: Str::from_static(target), tree, toolchain, base, graph }, tree))
}

#[test]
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
    seed.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&request, Cause::Seed).map_err(|why| Unheard::Program(format!("{why}")))?;
    let build_seq = append_batch(&mut harness, Seq::ZERO, &seed)?;
    harness.settle();

    let snap = &harness.state(observer)?.latest;
    assert_eq!(snap.workers.len(), 1);
    assert_eq!(snap.workers[0].stage.as_str(), "pong");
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

    let req = EnqueuePatch {
        stage: Str::from_static("pong"),
        title: Str::from_static("Tune paddle speed"),
        summary: Str::from_static("Increases return speed slightly."),
        branch: Str::from_static("branch/desk-1"),
        crate_dir: Str::from_static("crates/aethereal-chassis-bloomery/guests/calc"),
        commit: patch_commit,
        tree: tree_ref,
        build: build_seq,
        pin: None,
        files_touched: Str::from_static("1 file"),
        diff_lines: vec![
            Str::from_static("diff --git a/lib.rs b/lib.rs"),
            Str::from_static("@@ -1,1 +1,1 @@"),
            Str::from_static("-old"),
            Str::from_static("+new"),
        ],
    };
    let input_blob = harness.put(to_bytes(&req).map_err(|why| Unheard::Program(format!("{why}")))?)?;
    let listed = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed)? else {
        panic!("ListTools must answer Sheets");
    };
    let asked = harness.ask(
        tools,
        &CallTool {
            tool: Str::from_static(<EnqueuePatch as ToolSpec>::NAME),
            revision,
            input: input_blob,
            caller: Caller::Owner,
        },
    )?;
    harness.settle();
    let Answered::Yes(Called::Output(out_blob)) = harness.answer(asked)? else {
        panic!("enqueue_patch must succeed");
    };
    let out_bytes = harness.read(&out_blob).map(<[u8]>::to_vec).unwrap_or_default();
    let enqueued = from_bytes::<PatchEnqueued>(&out_bytes, &mut Budget::new(4096))?;
    assert!(enqueued.clean);

    let snap = &harness.state(observer)?.latest;
    assert!(snap.workers.is_empty());
    assert_eq!(snap.patches.len(), 1);
    assert_eq!(snap.patches[0].id, enqueued.patch_id);
    assert_eq!(snap.patches[0].merge_status, MergeStatus::Clean);

    harness.tell(bus, &StageBusCommand::DiscardPatch(enqueued.patch_id))?;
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
#[derive(Bound)]
#[kind(name = "bloomery.queue_test.review_host")]
struct ReviewToolHost {
    calls: Vec<RecordedCall>,
    merge_reply: MergeReply,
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
                tools: vec![ToolSheet::json_spec::<MergeBranch>(), ToolSheet::json_spec::<PublishBuild>()],
                worker,
            },
            &OfferingTools,
        )?;
        Ok(Self { calls: Vec::new(), merge_reply: MergeReply::Unset })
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

fn harness_with_review_tools(name: &str) -> Result<(Harness<Headless>, TempJournalDir), Unheard> {
    let dir = TempJournalDir::new(name);
    let journal = JournalSettings { root: dir.0.join("journal").display().to_string(), ..JournalSettings::default() };
    let mut harness = Harness::of(
        Headless::program()
            .root::<Tools>()
            .root_with::<Journal>(journal)
            .root_with::<Reactors>(ReactorSettings::default())
            .root::<StageBus>()
            .root::<ReviewToolHost>()
            .root::<Toolbox<(QueueBridge,), Tools>>()
            .root::<Observer>(),
    )?;
    harness.settle();
    Ok((harness, dir))
}

fn enqueue_sample_patch(
    harness: &mut Harness<Headless>,
    branch: &'static str,
    title: &'static str,
    commit: Ref<Commit>,
    tree: Ref<Tree>,
    build: Seq,
) -> Result<PatchEnqueued, Unheard> {
    let tools = harness.root::<Tools>();
    let req = EnqueuePatch {
        stage: Str::from_static("pong"),
        title: Str::from_static(title),
        summary: Str::from_static("Summary"),
        branch: Str::from_static(branch),
        crate_dir: Str::from_static("crates/aethereal-chassis-bloomery/guests/calc"),
        commit,
        tree,
        build,
        pin: None,
        files_touched: Str::from_static("1 file"),
        diff_lines: vec![Str::from_static("diff --git a/lib.rs b/lib.rs"), Str::from_static("+x")],
    };
    let input_blob = harness.put(to_bytes(&req).map_err(|why| Unheard::Program(format!("{why}")))?)?;
    let listed = harness.ask(tools, &ListTools)?;
    harness.settle();
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed)? else {
        panic!("ListTools must answer Sheets");
    };
    let asked = harness.ask(
        tools,
        &CallTool {
            tool: Str::from_static(<EnqueuePatch as ToolSpec>::NAME),
            revision,
            input: input_blob,
            caller: Caller::Owner,
        },
    )?;
    harness.settle();
    let Answered::Yes(Called::Output(out_blob)) = harness.answer(asked)? else {
        panic!("enqueue_patch must succeed");
    };
    let out_bytes = harness.read(&out_blob).map(<[u8]>::to_vec).unwrap_or_default();
    Ok(from_bytes::<PatchEnqueued>(&out_bytes, &mut Budget::new(4096))?)
}

#[test]
fn queue_bridge_live_preview_deploys_rolls_back_and_discard_rolls_back() -> Result<(), Unheard> {
    // Catches `TogglePreviewPatch` failing to call `publish_build` with `promote: false`, failing to roll back to
    // baseline on exit, or `DiscardPatch` removing a previewing patch without rolling back first.
    let (mut harness, _dir) = harness_with_review_tools("live_preview")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let host = harness.root::<ReviewToolHost>();

    let mut seed = Batch::new();
    let (_, tree_ref) = dummy_build_request(&mut seed, "aethereal-bloomery-pong")?;
    let main_commit = seed
        .stage(&Commit { tree: tree_ref, parents: Vec::new(), message: text!("main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let patch_commit = seed
        .stage(&Commit { tree: tree_ref, parents: vec![main_commit], message: text!("p1"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, Seq::ZERO, &seed)?;
    harness.tell(host, &SetMergeOutcome { refuse: false, commit: patch_commit, tree: tree_ref })?;
    harness.settle();

    let enqueued =
        enqueue_sample_patch(&mut harness, "branch/desk-1", "Preview me", patch_commit, tree_ref, Seq::new(7))?;

    // Enter Live Preview -> publishes candidate commit/build with promote: false.
    harness.tell(bus, &StageBusCommand::TogglePreviewPatch(enqueued.patch_id))?;
    harness.settle();
    assert!(harness.state(observer)?.latest.patches[0].previewing);
    assert_eq!(
        harness.state(host)?.calls,
        vec![RecordedCall::Publish {
            target: DeployTarget::Commit(patch_commit),
            builds: vec![Seq::new(7)],
            promote: false,
        }]
    );

    // Exit Live Preview -> rolls back to upstream release baseline (no custom builds were deployed prior).
    harness.tell(bus, &StageBusCommand::TogglePreviewPatch(enqueued.patch_id))?;
    harness.settle();
    assert!(!harness.state(observer)?.latest.patches[0].previewing);
    assert_eq!(
        harness.state(host)?.calls.last(),
        Some(&RecordedCall::Publish {
            target: DeployTarget::Head(Str::copy_str(UPSTREAM_SOURCE.symbol().as_str())),
            builds: Vec::new(),
            promote: false,
        })
    );

    // Re-enter Live Preview then Discard -> rolls back AND removes patch.
    harness.tell(bus, &StageBusCommand::TogglePreviewPatch(enqueued.patch_id))?;
    harness.settle();
    assert!(harness.state(observer)?.latest.patches[0].previewing);
    harness.tell(bus, &StageBusCommand::DiscardPatch(enqueued.patch_id))?;
    harness.settle();
    assert!(harness.state(observer)?.latest.patches.is_empty());
    assert_eq!(harness.state(host)?.calls.len(), 4, "enter + exit + re-enter + discard-rollback");
    Ok(())
}

#[test]
fn queue_bridge_deterministic_merge_deploys_and_flips_diverged_patches_to_overlaps() -> Result<(), Unheard> {
    // Catches `CompletePatch` skipping `merge_branch` or `publish_build`, failing to re-check remaining queued patches
    // when `engine/main` moves, or dropping a conflicted patch instead of marking it `Overlaps`.
    let (mut harness, _dir) = harness_with_review_tools("deterministic_merge")?;
    let observer = harness.root::<Observer>();
    let bus = harness.root::<StageBus>();
    let host = harness.root::<ReviewToolHost>();

    let mut seed = Batch::new();
    let (_, tree_ref) = dummy_build_request(&mut seed, "aethereal-bloomery-pong")?;
    let main_commit = seed
        .stage(&Commit { tree: tree_ref, parents: Vec::new(), message: text!("main"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let commit_1 = seed
        .stage(&Commit { tree: tree_ref, parents: vec![main_commit], message: text!("p1"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let commit_2 = seed
        .stage(&Commit { tree: tree_ref, parents: vec![main_commit], message: text!("p2"), author: None })
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    seed.event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit.erase() }, Cause::Seed)
        .map_err(|why| Unheard::Program(format!("{why}")))?;
    let _ = append_batch(&mut harness, Seq::ZERO, &seed)?;
    harness.tell(host, &SetMergeOutcome { refuse: false, commit: commit_1, tree: tree_ref })?;
    harness.settle();

    let p1 = enqueue_sample_patch(&mut harness, "branch/desk-1", "Patch 1", commit_1, tree_ref, Seq::new(11))?;
    let p2 = enqueue_sample_patch(&mut harness, "branch/desk-2", "Patch 2", commit_2, tree_ref, Seq::new(12))?;
    assert!(p1.clean && p2.clean);

    // Merge patch 1 -> calls merge_branch + publish_build, removes p1, and flips p2 to Overlaps!
    harness.tell(bus, &StageBusCommand::CompletePatch(p1.patch_id))?;
    harness.settle();
    let snap = &harness.state(observer)?.latest;
    assert_eq!(snap.patches.len(), 1);
    assert_eq!(snap.patches[0].id, p2.patch_id);
    assert_eq!(snap.patches[0].merge_status, MergeStatus::Overlaps);
    assert_eq!(
        harness.state(host)?.calls,
        vec![
            RecordedCall::Merge {
                from: Str::from_static("branch/desk-1"),
                into: Str::copy_str(MAIN_SOURCE.symbol().as_str()),
            },
            RecordedCall::Publish {
                target: DeployTarget::Commit(commit_1),
                builds: vec![Seq::new(11)],
                promote: false,
            },
        ]
    );

    // If merge_branch refuses p2 due to conflicts, p2 stays in the queue as Overlaps without publishing.
    harness.tell(host, &SetMergeOutcome { refuse: true, commit: commit_2, tree: tree_ref })?;
    harness.settle();
    harness.tell(bus, &StageBusCommand::CompletePatch(p2.patch_id))?;
    harness.settle();
    assert_eq!(harness.state(observer)?.latest.patches.len(), 1);
    assert_eq!(harness.state(observer)?.latest.patches[0].merge_status, MergeStatus::Overlaps);
    assert_eq!(harness.state(host)?.calls.len(), 3, "only the refused merge_branch was attempted, no publish");
    Ok(())
}
