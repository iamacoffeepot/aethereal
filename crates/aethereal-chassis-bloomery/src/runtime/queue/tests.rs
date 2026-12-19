//! Tests for [`QueueBridge`]: live worker progression from journal build/turn events, real `enqueue_patch`
//! cleanliness checking against `engine/main`, and `StageBus` queue action synchronization.

use super::QueueBridge;
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Turn, actor, path};
use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildFailed, BuildGraph, BuildRequested, SabiToolchain};
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, HeadMoved, Journal, JournalSettings, Ref, Seq};
use aethereal_bloomery_programs::{EnqueuePatch, PatchEnqueued};
use aethereal_bloomery_reactor::{ReactorSettings, Reactors};
use aethereal_bloomery_stage::{
    MergeStatus, StageBus, StageBusCommand, StageHubSnapshot, SubscribeObserver, WorkerPhase,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::MAIN_SOURCE;
use aethereal_chassis_headless::Headless;
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Toolbox, Tools};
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
