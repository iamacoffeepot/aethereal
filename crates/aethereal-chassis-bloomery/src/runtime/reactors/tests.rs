//! End-to-end deterministic tests for `inspect_reactors` and `deploy_reactors` via [`ReactorTools`].

#![allow(clippy::disallowed_methods, reason = "test fixture creates isolated temp journal and snapshot directories")]

use super::{DeployReactors, InspectReactorsTool, ReactorTools, ReactorsDeployed};
use crate::host::{NativeJournal, NativeReactors};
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
    ViewRuntimeStatus,
};
use aethereal_bloomery_tree::{Commit, Tree, TreePath};
use aethereal_bloomery_views::{BuildView, GenesisView};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{FixedStr, Str, text, to_bytes};
use aethereal_substrate::harness::{Asked, Harness, Steps as _, Unheard};
use aethereal_substrate::{EngineSettings, Host as _};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolOutput, ToolSpec, Toolbox, Tools};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn build_harness(dir: &Scratch) -> Result<Harness<Headless>, Unheard> {
    let journal =
        JournalSettings { root: dir.named("journal"), most_artifact_bytes: 1 << 26, ..JournalSettings::default() };
    let reactors = ReactorSettings { view_snapshot_dir: dir.named("snapshots"), ..ReactorSettings::default() };
    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .with_guests(Arc::new(Runtime::default()))
            .root_by::<NativeJournal>(journal)
            .root_by::<NativeReactors>(reactors)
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
    let asked = ask_tool::<S>(harness, input)?;

    told::<S>(harness, asked)
}

/// Asks the tool `S` with `input`, and waits for nothing.
fn ask_tool<S: ToolSpec>(harness: &mut Harness<Headless>, input: &S::Input) -> Result<Asked<Called>, Unheard> {
    let tools = harness.root::<Tools>();
    let revision = harness.wait_until(|harness| {
        let listed = harness.ask(tools, &ListTools)?;
        let Answered::Yes(Sheets { tools: sheets, revision }) = harness.answer(listed)? else {
            panic!("Tools answers ListTools");
        };
        Ok(sheets.iter().any(|sheet| sheet.name.as_str() == S::NAME).then_some(revision))
    })?;
    let blob = harness.put(to_bytes(input)?)?;

    harness.ask(tools, &CallTool { tool: Str::from_static(S::NAME), input: blob, caller: Caller::Owner, revision })
}

/// What the call `asked` of the tool `S` is answered.
fn told<S: ToolSpec>(harness: &mut Harness<Headless>, asked: Asked<Called>) -> Result<Result<S::Output, Str>, Unheard> {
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
        let inspected = call_tool::<InspectReactorsTool>(harness, &InspectReactorsTool {})?;
        if let Some(snapshot) = inspected.ok().filter(|snapshot| predicate(snapshot)) {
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

/// A journal whose live set is `BuildView` and `GenesisView`, named by a release, and what a build requested over it
/// cites.
struct Seeded {
    tree: Ref<Tree>,
    toolchain: Ref<SabiToolchain>,
    base: Ref<BaseLayer>,
    views: Ref<Blob>,
    programs: Ref<Blob>,
}

/// Seeds `BuildView`, `GenesisView`, and a release naming them, and waits until both views serve.
fn seed(harness: &mut Harness<Headless>, views_wasm: &[u8]) -> Result<Seeded, Unheard> {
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
        test_harness: aethereal_bloomery_build::TestHarness::Absent,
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
    commit(harness, &init)?;

    // Wait until inspect_reactors reports both views serving with zero lag.
    let initial = wait_snapshot(harness, |snapshot| {
        snapshot.phase == ReactorRootPhase::Feeding
            && snapshot.reactor_set == Some(set_ref)
            && snapshot.views.len() == 2
            && snapshot.views.iter().all(|view| view.serving.is_some() && view.lag_entries == 0)
    })?;
    assert!(initial.reactors.is_empty());

    Ok(Seeded { tree, toolchain, base, views: views_ref, programs: old_programs_ref })
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one live set followed through its deployments, each step on the state the last left"
)]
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

    let dir = Scratch::new("deploy");
    let mut harness = build_harness(&dir)?;
    let Seeded { tree, toolchain, base, views: views_ref, programs: old_programs_ref } =
        seed(&mut harness, views_wasm)?;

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

/// `module` with an empty custom section after it: the same code under another digest.
fn rebuilt(module: &[u8]) -> Vec<u8> {
    [module, &[0, 2, 1, b'x']].concat()
}

#[test]
fn two_deploys_asked_together_both_stay_in_the_live_set() -> Result<(), Unheard> {
    // Catches a deploy appended over one that landed after it read the live set, whose bundle the set then lacks though
    // its deploy was answered as done.
    let (Some(views_wasm), Some(reactors_wasm)) = (bundled_views_wasm(), bundled_reactors_wasm()) else {
        return Ok(());
    };
    let dir = Scratch::new("deploys-together");
    let mut harness = build_harness(&dir)?;
    let Seeded { tree, toolchain, base, .. } = seed(&mut harness, views_wasm)?;
    let (views_build, views) =
        stage_completed_build(&mut harness, tree, toolchain, base, "views", rebuilt(views_wasm))?;
    let (reactors_build, reactors) =
        stage_completed_build(&mut harness, tree, toolchain, base, "reactors", reactors_wasm.to_vec())?;
    wait_views_caught_up(&mut harness)?;

    let of_views = DeployReactors { views_build: Some(views_build.value()), ..DeployReactors::default() };
    let of_reactors = DeployReactors { reactors_build: Some(reactors_build.value()), ..DeployReactors::default() };
    let first = ask_tool::<DeployReactors>(&mut harness, &of_views)?;
    let second = ask_tool::<DeployReactors>(&mut harness, &of_reactors)?;
    for asked in [first, second] {
        told::<DeployReactors>(&mut harness, asked)?.unwrap_or_else(|why| panic!("each deploy lands: {why}"));
    }

    let live = wait_views_caught_up(&mut harness)?;
    assert!(!live.reactors.is_empty(), "the reactors deployed are live");
    assert!(live.reactors.iter().all(|reactor| reactor.live.bundle == reactors));
    let is_deployed = |view: &ViewRuntimeStatus| matches!(view.deployed, ViewDeploymentStatus::Active(ViewRef { bundle, .. }) if bundle == views);
    assert!(live.views.iter().all(is_deployed), "the views deployed beside them are live: {:?}", live.views);

    Ok(())
}
