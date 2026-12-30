//! End-to-end deterministic tests for `inspect_reactors` and `deploy_reactors` via [`ReactorTools`].

#![allow(clippy::disallowed_methods, reason = "test fixture creates isolated temp journal and snapshot directories")]

use super::{DeployReactors, InspectReactorsTool, ReactorTools, ReactorsDeployed};
use crate::runtime::release::{
    ACTIVE_REACTORS, RELEASE_HEAD, Release, ReleaseVersion, TREE_PROGRAMS_KEY, bundled_programs_wasm,
    bundled_reactors_wasm, bundled_views_wasm,
};
use aethereal_actor::Answered;
use aethereal_bloomery_build::{
    BaseLayer, BuildCompleted, BuildGraph, BuildRequested, CrateNode, CrateType, SabiToolchain,
};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, JournalSettings, Ref, Seq,
};
use aethereal_bloomery_reactor::{
    ReactorRootPhase, ReactorSet, ReactorSettings, ReactorsSnapshot, View, ViewDeploymentStatus, ViewRef,
};
use aethereal_bloomery_tree::{Commit, Tree, TreePath};
use aethereal_bloomery_views::{BuildView, GenesisView};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{FixedStr, Str, text, to_bytes};
use aethereal_substrate::harness::{Harness, Steps as _, Unheard};
use aethereal_substrate::{EngineSettings, Host as _};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolOutput, ToolSpec, Toolbox, Tools};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("bloomery-reactor-tools-{label}-{}-{id}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_harness(dir: &TempDir) -> Result<Harness<Headless>, Unheard> {
    let journal = JournalSettings {
        root: dir.0.join("journal").display().to_string(),
        most_artifact_bytes: 1 << 26,
        ..JournalSettings::default()
    };
    let reactors = ReactorSettings {
        view_snapshot_dir: dir.0.join("snapshots").display().to_string(),
        ..ReactorSettings::default()
    };
    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .with_guests(Arc::new(Runtime::default()))
            .root_by::<crate::host::NativeJournal>(journal)
            .root_by::<crate::host::NativeReactors>(reactors)
            .root::<Tools>()
            .root::<Toolbox<(ReactorTools,), Tools>>(),
    )
}

fn journal_head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("journal answers GetHead");
    };
    Ok(head)
}

fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = journal_head(harness)?;
    let bytes = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch: bytes })?;
    let Answered::Yes(Appended::Committed { first, .. }) = harness.answer(asked)? else {
        panic!("batch commits");
    };
    Ok(first)
}

fn call_tool<S: ToolSpec>(
    harness: &mut Harness<Headless>,
    input: &S::Input,
) -> Result<Result<S::Output, Str>, Unheard> {
    let tools = harness.root::<Tools>();
    let revision = harness.wait_until(|harness| {
        let listed = harness.ask(tools, &ListTools)?;
        let Answered::Yes(Sheets { tools: sheets, revision }) = harness.answer(listed)? else {
            panic!("Tools answers ListTools");
        };
        Ok(sheets.iter().any(|sheet| sheet.name.as_str() == S::NAME).then_some(revision))
    })?;
    let blob = harness.put(to_bytes(input)?)?;
    let asked = harness
        .ask(tools, &CallTool { tool: Str::from_static(S::NAME), input: blob, caller: Caller::Owner, revision })?;
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("Tools answers {}", S::NAME);
    };
    match called {
        Called::Output(out) => {
            let Some(bytes) = harness.read(&out) else {
                panic!("output blob is readable");
            };
            let decoded =
                S::Output::from_value_bytes(bytes).unwrap_or_else(|error| panic!("decode {} output: {error}", S::NAME));
            Ok(Ok(decoded))
        }
        Called::Refused(why) => Ok(Err(why)),
        Called::Image { .. } => panic!("unexpected image reply"),
    }
}

fn dummy_graph(name: &str) -> BuildGraph {
    let Ok(root_file) = TreePath::parse("src/lib.rs") else {
        panic!("valid path");
    };
    BuildGraph {
        target: Str::copy_str(name),
        crates: vec![CrateNode {
            name: Str::copy_str(name),
            crate_type: CrateType::Cdylib,
            edition: text!("2024"),
            source_root: None,
            root_file,
            cfgs: Vec::new(),
            env: Vec::new(),
            deps: Vec::new(),
            extra_args: Vec::new(),
        }],
    }
}

fn stage_completed_build(
    harness: &mut Harness<Headless>,
    tree: Ref<Tree>,
    toolchain: Ref<SabiToolchain>,
    base: Ref<BaseLayer>,
    name: &str,
    wasm: Vec<u8>,
) -> Result<(Seq, Ref<Blob>), Unheard> {
    let target = Str::copy_str(name);
    let mut batch = Batch::new();
    let graph = batch.stage(&dummy_graph(name))?;
    let request = BuildRequested { target: target.clone(), tree, toolchain, base, graph };
    batch.event(&request, Cause::Seed)?;
    let build_seq = commit(harness, &batch)?;

    let mut done_batch = Batch::new();
    let module = done_batch.stage(&Blob(wasm))?;
    let completed = BuildCompleted {
        build: build_seq,
        target,
        wasm: module,
        diagnostics: Str::default(),
        cached_steps: 0,
        ran_steps: 1,
    };
    done_batch.event(&completed, Cause::Entry(build_seq))?;
    commit(harness, &done_batch)?;

    Ok((build_seq, module))
}

/// Polls `inspect_reactors` until `predicate` holds, bounding idle parks so work that finishes during the tool
/// round-trip return hops cannot stall on a full 30-second budget before re-polling.
fn wait_snapshot(
    harness: &mut Harness<Headless>,
    mut predicate: impl FnMut(&ReactorsSnapshot) -> bool,
) -> Result<ReactorsSnapshot, Unheard> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        harness.settle();
        if let Ok(snapshot) = call_tool::<InspectReactorsTool>(harness, &InspectReactorsTool {})?
            && predicate(&snapshot)
        {
            return Ok(snapshot);
        }
        if !harness.host().engine().is_idle() {
            continue;
        }
        assert!(Instant::now() < deadline, "timed out waiting for ReactorsSnapshot condition");
        harness.host().park_idle(Some(Duration::from_millis(10)));
        harness.host().run_step();
    }
}

fn wait_views_caught_up(harness: &mut Harness<Headless>) -> Result<ReactorsSnapshot, Unheard> {
    let head = journal_head(harness)?;
    wait_snapshot(harness, |snapshot| {
        snapshot.phase == ReactorRootPhase::Feeding
            && snapshot.barrier_seq >= head
            && snapshot
                .views
                .iter()
                .all(|view| view.serving.is_some() && view.reached_seq >= head && view.lag_entries == 0)
    })
}

#[test]
fn inspect_and_deploy_reactors_validates_and_updates_live_set_and_release() -> Result<(), Unheard> {
    let Some(views_wasm) = bundled_views_wasm() else {
        return Ok(());
    };
    let Some(reactors_wasm) = bundled_reactors_wasm() else {
        return Ok(());
    };
    let Some(programs_wasm) = bundled_programs_wasm() else {
        return Ok(());
    };

    let dir = TempDir::new("deploy");
    let mut harness = build_harness(&dir)?;

    // Seed initial BuildView + GenesisView + Release + old programs blob so BuildView and GenesisView are live.
    let mut init = Batch::new();
    let tree = init.stage(&Tree::default())?;
    let commit_ref =
        init.stage(&Commit { tree, parents: Vec::new(), message: text!("seed"), author: Some(text!("test")) })?;
    let dummy_blob = init.stage(&Blob(Vec::new()))?;
    let toolchain = init.stage(&SabiToolchain { analyse: dummy_blob, emit: dummy_blob, link: dummy_blob })?;
    let base = init.stage(&BaseLayer {
        triple: text!("wasm32-unknown-unknown"),
        sysroot_libraries: Vec::new(),
        libraries: Vec::new(),
        artifacts: Vec::new(),
    })?;
    let views_ref = init.stage(&Blob(views_wasm.to_vec()))?;
    let old_programs_ref = init.stage(&Blob(b"old-programs".to_vec()))?;
    let mut initial_set = ReactorSet::default();
    for name in [BuildView::NAME, GenesisView::NAME] {
        initial_set.views.insert(name, ViewRef { bundle: views_ref, name });
    }
    let set_ref = init.stage(&initial_set)?;
    let Ok(programs_key) = FixedStr::try_from(TREE_PROGRAMS_KEY) else {
        panic!("valid key");
    };
    let mut programs_map = BTreeMap::new();
    programs_map.insert(programs_key, old_programs_ref);
    let release = Release {
        version: ReleaseVersion::new(0, 1, 0),
        source: commit_ref,
        programs: programs_map,
        screens: BTreeMap::new(),
        reactors: set_ref,
    };
    let release_ref = init.stage(&release)?;
    init.event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed)?;
    init.event(&RELEASE_HEAD.move_to(release_ref).into_event(), Cause::Seed)?;
    commit(&mut harness, &init)?;

    // Wait until inspect_reactors reports both views serving with zero lag.
    let initial = wait_snapshot(&mut harness, |snapshot| {
        snapshot.phase == ReactorRootPhase::Feeding
            && snapshot.reactor_set == Some(set_ref)
            && snapshot.views.len() == 2
            && snapshot.views.iter().all(|view| view.serving.is_some() && view.lag_entries == 0)
    })?;
    assert!(initial.reactors.is_empty());

    // Refuses empty deploy_reactors call.
    let empty_err = call_tool::<DeployReactors>(&mut harness, &DeployReactors::default())?;
    assert!(empty_err.is_err(), "empty deploy_reactors must be refused");

    // Stage an invalid (non-WASM) build and wait for BuildView to fold BuildCompleted before deploying.
    let (bad_build, _) =
        stage_completed_build(&mut harness, tree, toolchain, base, "bad-views", b"not wasm bytes".to_vec())?;
    wait_views_caught_up(&mut harness)?;
    let bad_res = call_tool::<DeployReactors>(
        &mut harness,
        &DeployReactors { views_build: Some(bad_build.value()), reactors_build: None, programs_build: None },
    )?;
    let Err(bad_why) = bad_res else {
        panic!("invalid views wasm must be refused");
    };
    assert!(bad_why.as_str().contains("invalid views bundle"), "unexpected error: {bad_why}");

    // Stage valid views, reactors, and programs builds, wait for BuildView to catch up, and deploy all three atomically!
    let (views_build, new_views_blob) =
        stage_completed_build(&mut harness, tree, toolchain, base, "views", views_wasm.to_vec())?;
    let (reactors_build, new_reactors_blob) =
        stage_completed_build(&mut harness, tree, toolchain, base, "reactors", reactors_wasm.to_vec())?;
    let (programs_build, new_programs_blob) =
        stage_completed_build(&mut harness, tree, toolchain, base, "programs", programs_wasm.to_vec())?;
    wait_views_caught_up(&mut harness)?;

    let deployed: ReactorsDeployed = match call_tool::<DeployReactors>(
        &mut harness,
        &DeployReactors {
            views_build: Some(views_build.value()),
            reactors_build: Some(reactors_build.value()),
            programs_build: Some(programs_build.value()),
        },
    )? {
        Ok(outcome) => outcome,
        Err(why) => panic!("unexpected deploy_reactors refusal: {why}"),
    };

    assert!(deployed.views_updated.contains(&BuildView::NAME));
    assert!(deployed.views_updated.contains(&GenesisView::NAME));
    assert!(!deployed.reactors_updated.is_empty());
    assert!(deployed.programs_updated);
    let Some(new_set_ref) = deployed.reactors_set else {
        panic!("expected updated ReactorSet ref");
    };
    assert!(deployed.release.is_some());
    assert_eq!(new_views_blob, views_ref);
    assert_ne!(new_programs_blob, old_programs_ref);

    // Wait until Reactors applies the new ReactorSet and inspect_reactors reports all updated views and reactors!
    let updated = wait_snapshot(&mut harness, |snapshot| {
        snapshot.reactor_set == Some(new_set_ref)
            && !snapshot.reactors.is_empty()
            && snapshot.reactors.iter().all(|reactor| reactor.ready && reactor.live.bundle == new_reactors_blob)
            && snapshot
                .views
                .iter()
                .all(|view| matches!(view.deployed, ViewDeploymentStatus::Active(_)) && view.serving.is_some())
    })?;
    assert_eq!(updated.reactors.len(), deployed.reactors_updated.len());

    Ok(())
}
