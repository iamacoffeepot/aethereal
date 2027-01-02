//! Bloomery's Sabi build: `BuildView` over a build's events, and the runtime's build live, its seed, the build driver,
//! the WASI root, and the build tools over the journal, the reactors, and the library on the headless host, with
//! stand-in `analyse` and `link` programs, written here as text, that answer every input as Sabi would a crate of no
//! code. A stand-in `link` leaves the module it is written with, so a test that hot-reloads a build's module links
//! each version of a guest by moving a toolchain whose `link` leaves it into place.

#![allow(
    clippy::disallowed_methods,
    reason = "the tests lay out a seed's files and their journal's directory on the disk"
)]

use super::seed::tests::{bundle, gzip, prebuilt, sysroot};
use super::{BuildTools, SabiSeed, SabiSeedSettings, SeedOutcome, SeedStage};
use crate::host::{NativeJournal, NativeReactors};
use crate::runtime::SourceTools;
use crate::runtime::release::bundled_views_wasm;
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_build::{
    BaseLayer, BuildCompleted, BuildDriver, BuildDriverSettings, BuildFailed, BuildGraph, BuildRequested, BuildStage,
    BuildStatus, CrateNode, CrateType, SabiToolchain, StepCompleted,
};
use aethereal_bloomery_journal::harness::{commit, head};
use aethereal_bloomery_journal::{
    Batch, Blob, Cause, EntriesRead, Entry, Head, HeadBinding, Heads as LogHeads, Journal, JournalSettings,
    ReadEntries, Ref, Seq, Symbol,
};
use aethereal_bloomery_programs::{
    BranchMerged, BuildPublished, BuildQueued, BuildStatus as ReadBuilds, CommitWorkspace, CreateBranch, DeployTarget,
    ListBranches, MergeBranch, MergeConflictInfo, MergeConflictKind, MergeConflictPolicy, MergeHow, PlanCrateGraph,
    PlanMode, PublishBuild, RequestBuild, SyncBranchInput, SyncBranchOutput, SyncBranchProgram, SyncBranchStatus,
    SyncFrom, WaitForBuild, WorkspaceCommitted,
};
use aethereal_bloomery_reactor::to_bare;
use aethereal_bloomery_reactor::{ReactorSet, ReactorSettings, View, ViewFoldStep, ViewQueryReply, ViewRef, ViewRun};
use aethereal_bloomery_reload::{AskVersion, Greeter, GreeterConfig, Version};
use aethereal_bloomery_tree::{Commit, Name, Node, Tree, TreePath};
use aethereal_bloomery_views::{
    ACTIVE_REACTORS, BranchSnapshot, BranchView, BuildEntry, BuildQuery, BuildSnapshot, BuildView, DEPLOYED_SOURCE,
    Deployment, GenesisView, MAIN_SOURCE, RELEASE_HEAD, Release, ReleaseVersion, SABI_TOOLCHAIN, UPSTREAM_SOURCE,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_data::{Bare, Budget, Decode, Digest, Kind as _, Plain, Reader, Str, from_bytes, text, to_bytes};
use aethereal_files::Files;
use aethereal_library::Library;
use aethereal_substrate::harness::{Asked, Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Toolbox, Tools};
use aethereal_wasi::{Wasi, WasiSettings};
use sabi_contracts::{
    AnalyseOutcome, AnalyseResult, Blob as SabiBytes, CrateMetadata, Diagnostics, LinkDirectives, LinkOutcome,
    LinkResult, Module, frame, reference,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::sync::Arc;

/// The smallest module there is, which the stand-in `link` answers with.
const LINKED: &[u8] = b"\0asm\x01\0\0\0";

/// The warning the stand-in `analyse` renders for every crate.
const WARNING: &str = "warning: stand-in\n";

/// The entries of `batch`'s events, the first at `first`.
fn entries(batch: Batch, first: u64) -> Vec<Entry> {
    let (_, events, _) = batch.into_parts();
    events.into_iter().zip(first..).map(|(event, seq)| event.into_entry(Seq::new(seq), 0)).collect()
}

/// A request of `target` over nothing: the view reads only its events, never what they cite.
fn request(target: &'static str) -> BuildRequested {
    let mut batch = Batch::new();
    let staged = (
        batch.stage(&Tree::empty()),
        batch.stage(&SabiToolchain { analyse: blob(b"analyse"), emit: blob(b"emit"), link: blob(b"link") }),
        batch.stage(&BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        }),
        batch.stage(&BuildGraph { target: Str::from_static(target), crates: Vec::new() }),
    );
    let (Ok(tree), Ok(toolchain), Ok(base), Ok(graph)) = staged else {
        panic!("a request's artifacts stage");
    };

    BuildRequested { target: Str::from_static(target), tree, toolchain, base, graph }
}

/// A reference to the journal's blob of `bytes`.
fn blob(bytes: &[u8]) -> Ref<Blob> {
    Batch::new().stage(&Blob(bytes.to_vec())).unwrap_or_else(|error| panic!("a blob stages: {error}"))
}

/// What `run` answers `query`.
fn ask(run: &ViewRun, query: &BuildQuery) -> BuildSnapshot {
    let query = to_bare(query).unwrap_or_else(|error| panic!("the query encodes: {error}"));
    let ViewQueryReply::Answer { payload, .. } = run.query(&query) else {
        panic!("a view at rest answers");
    };
    let mut budget = Budget::new(1 << 20);
    BuildSnapshot::decode(&mut Reader::<Bare>::new(&payload, &mut budget, ()))
        .unwrap_or_else(|error| panic!("the snapshot reads: {error}"))
}

/// The positions of `entries`' builds.
fn builds(entries: &[BuildEntry]) -> Vec<Seq> {
    entries.iter().map(|entry| entry.build).collect()
}

#[test]
fn build_view_tells_the_active_build_from_those_queued_behind_it_and_those_ended() {
    // Catches every unfinished build reported active, though the driver works on one at a time, an ended build kept
    // among the queued, the latest ended not first, a step counted for the wrong build, and the seeded heads lost.
    let mut batch = Batch::new();
    for target in ["first", "second", "third"] {
        assert_eq!(batch.event(&request(target), Cause::Seed), Ok(()));
    }
    let toolchain = request("first").toolchain;
    assert_eq!(batch.event(&SABI_TOOLCHAIN.move_to(toolchain).into_event(), Cause::Seed), Ok(()));
    let mut run = ViewRun::new::<BuildView>();
    assert_eq!(run.fold_batch(entries(batch, 1)), ViewFoldStep::Done);

    let snapshot = ask(&run, &BuildQuery::Overview { recent: 8 });
    assert_eq!(snapshot.toolchain, Some(toolchain));
    assert_eq!(snapshot.base, None);
    assert_eq!(snapshot.active.as_ref().map(|entry| entry.build), Some(Seq::new(1)));
    assert_eq!(builds(&snapshot.queued), [Seq::new(2), Seq::new(3)]);
    assert!(snapshot.ended.is_empty());

    let mut batch = Batch::new();
    let step = StepCompleted {
        build: Seq::new(1),
        stage: BuildStage::Link,
        crate_name: text!("first"),
        unit_name: text!("first"),
        module_digest: Digest::of(b"link"),
        input_digest: Digest::of(b"input"),
        result: blob(b"result"),
        staged: Vec::new(),
    };
    let completed = BuildCompleted {
        build: Seq::new(1),
        target: text!("first"),
        wasm: blob(LINKED),
        diagnostics: text!("warning: first\n"),
        cached_steps: 0,
        ran_steps: 1,
    };
    let failed = BuildFailed {
        build: Seq::new(2),
        target: text!("second"),
        failed_crate: text!("second"),
        detail: text!("broken"),
        diagnostics: text!("error: second\n"),
    };
    assert_eq!(batch.event(&step, Cause::Entry(Seq::new(1))), Ok(()));
    assert_eq!(batch.event(&completed, Cause::Entry(Seq::new(1))), Ok(()));
    assert_eq!(batch.event(&failed, Cause::Entry(Seq::new(2))), Ok(()));
    assert_eq!(run.fold_batch(entries(batch, 5)), ViewFoldStep::Done);

    let snapshot = ask(&run, &BuildQuery::Overview { recent: 8 });
    assert_eq!(snapshot.active.as_ref().map(|entry| entry.build), Some(Seq::new(3)));
    assert!(snapshot.queued.is_empty());
    assert_eq!(builds(&snapshot.ended), [Seq::new(2), Seq::new(1)], "latest first");
    let first = &snapshot.ended[1].record;
    assert_eq!(first.completed_steps, 1);
    let BuildStatus::Completed { wasm, diagnostics, .. } = &first.status else {
        panic!("the first build completed: {:?}", first.status);
    };
    assert_eq!((*wasm, diagnostics.as_str()), (blob(LINKED), "warning: first\n"));
    assert_eq!(builds(&ask(&run, &BuildQuery::Overview { recent: 1 }).ended), [Seq::new(2)]);

    let one = ask(&run, &BuildQuery::Build(Seq::new(1)));
    assert_eq!((one.active, one.queued.len(), builds(&one.ended)), (None, 0, vec![Seq::new(1)]));
    let unknown = ask(&run, &BuildQuery::Build(Seq::new(4)));
    assert_eq!((unknown.active, unknown.queued.len(), unknown.ended.len()), (None, 0, 0), "a head move is no build");
}

/// A program that writes each of `files`, a path beneath `/` and its bytes, and returns: a stand-in for one of Sabi's,
/// which answers every input alike.
fn program(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut data = String::new();
    let mut calls = String::new();
    let mut at = 64_usize;
    let mut place = |bytes: &[u8]| {
        let _ = write!(data, "  (data (i32.const {at}) \"");
        for byte in bytes {
            let _ = write!(data, "\\{byte:02x}");
        }
        data.push_str("\")\n");
        let placed = (at, bytes.len());
        at += bytes.len().next_multiple_of(8);
        placed
    };
    for (path, bytes) in files {
        let (path, length) = place(path.as_bytes());
        let (data, size) = place(bytes);
        let _ = writeln!(
            calls,
            "    (call $write (i32.const {path}) (i32.const {length}) (i32.const {data}) (i32.const {size}))"
        );
    }
    let pages = at.div_ceil(1 << 16) + 1;
    let text = format!(
        r#"(module
  (import "wasi_snapshot_preview1" "path_open"
    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") {pages})
{data}
  ;; Creates the file of `len` bytes of path at `path` beneath `/`, descriptor 3, and writes `size` bytes at `bytes`.
  (func $write (param $path i32) (param $len i32) (param $bytes i32) (param $size i32)
    (if (call $path_open (i32.const 3) (i32.const 0) (local.get $path) (local.get $len) (i32.const 1)
          (i64.const 64) (i64.const 0) (i32.const 0) (i32.const 16))
      (then unreachable))
    (i32.store (i32.const 0) (local.get $bytes))
    (i32.store (i32.const 4) (local.get $size))
    (if (call $fd_write (i32.load (i32.const 16)) (i32.const 0) (i32.const 1) (i32.const 8)) (then unreachable)))
  (func (export "_start")
{calls}  ))"#
    );

    wat::parse_str(&text).unwrap_or_else(|error| panic!("a stand-in program's text parses: {error}"))
}

/// The files a stand-in program leaves for `result`, framing each of `staged` beside it.
fn answering<K: sabi_contracts::Kind>(result: &K, staged: Vec<Vec<u8>>) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> =
        staged.into_iter().map(|framed| (format!("out/staged/{}", Digest::of(&framed)), framed)).collect();
    files.push((String::from("out/result"), frame(result).unwrap_or_else(|error| panic!("frames: {error:?}"))));
    files
}

/// Frames `value`, adding its bytes to `staged`, and answers its reference.
fn stage<K: sabi_contracts::Kind>(staged: &mut Vec<Vec<u8>>, value: &K) -> sabi_contracts::Ref<K> {
    let framed = frame(value).unwrap_or_else(|error| panic!("frames: {error:?}"));
    let reference = reference::<K>(&framed);
    staged.push(framed);
    reference
}

/// The stand-in `analyse`: every crate compiles to no unit, warned of [`WARNING`].
fn analyse() -> Vec<u8> {
    let mut staged = Vec::new();
    let empty = stage(&mut staged, &SabiBytes(Vec::new()));
    let result = AnalyseResult {
        diagnostics: stage(
            &mut staged,
            &Diagnostics { items: vec![String::from(r#"{"rendered":"warning: stand-in\n"}"#)] },
        ),
        outcome: AnalyseOutcome::Compiled {
            metadata: stage(&mut staged, &CrateMetadata(b"app".to_vec())),
            units: Vec::new(),
            link: LinkDirectives {
                exported_symbols: Vec::new(),
                link_args: Vec::new(),
                native_libraries: Vec::new(),
                linker_lints: Vec::new(),
            },
            crate_types: vec![String::from("cdylib")],
            linked_libraries: Vec::new(),
        },
        standard_output: empty,
        standard_error: empty,
        outputs: Vec::new(),
    };

    program(&answering(&result, staged))
}

/// The stand-in `link`: every link leaves [`LINKED`].
fn link() -> Vec<u8> {
    link_leaving(LINKED)
}

/// A stand-in `link` whose every link leaves `module`.
fn link_leaving(module: &[u8]) -> Vec<u8> {
    let mut staged = Vec::new();
    let result = LinkResult {
        diagnostics: stage(&mut staged, &Diagnostics { items: Vec::new() }),
        outcome: LinkOutcome::Linked { module: stage(&mut staged, &Module(module.to_vec())) },
        standard_output: stage(&mut staged, &SabiBytes(Vec::new())),
    };

    program(&answering(&result, staged))
}

/// A directory for one test, named for it, removed when dropped: the seed's files beneath `seed/`, and the journal
/// and the view snapshots beside them.
struct Dir(Scratch);

impl Dir {
    fn new(test: &str) -> Self {
        Self(Scratch::new(test))
    }

    /// Writes the stand-in programs and the sysroot bundle, and answers the settings that seed them.
    fn seed(&self) -> SabiSeedSettings {
        let programs = self.0.path("seed").join("programs");
        fs::create_dir_all(&programs).unwrap_or_else(|error| panic!("the seed's directory is made: {error}"));
        // `emit` runs on no unit of a crate of none, so any program stands in for it.
        for (name, wasm) in [("analyse.wasm", analyse()), ("emit.wasm", link()), ("link.wasm", link())] {
            fs::write(programs.join(name), wasm).unwrap_or_else(|error| panic!("{name} is written: {error}"));
        }
        let (set, artifacts) = sysroot();
        let bundle_path = self.0.path("seed").join("sysroot.bundle");
        fs::write(&bundle_path, bundle(set, &artifacts))
            .unwrap_or_else(|error| panic!("the bundle is written: {error}"));

        SabiSeedSettings {
            programs_dir: programs.display().to_string(),
            sysroot_bundle: bundle_path.display().to_string(),
            ..SabiSeedSettings::default()
        }
    }
}

impl Dir {
    /// Writes the stand-in programs and the sysroot bundle each gzipped, as Sabi releases them, and answers the settings
    /// that seed them.
    fn seed_gzipped(&self) -> SabiSeedSettings {
        let programs = self.0.path("seed").join("packed");
        fs::create_dir_all(&programs).unwrap_or_else(|error| panic!("the seed's directory is made: {error}"));
        for (name, wasm) in [("analyse.wasm.gz", analyse()), ("emit.wasm.gz", link()), ("link.wasm.gz", link())] {
            fs::write(programs.join(name), gzip(&wasm)).unwrap_or_else(|error| panic!("{name} is written: {error}"));
        }
        let (set, artifacts) = sysroot();
        let bundle_path = self.0.path("seed").join("sysroot.bundle.gz");
        fs::write(&bundle_path, gzip(&bundle(set, &artifacts)))
            .unwrap_or_else(|error| panic!("the bundle is written: {error}"));

        SabiSeedSettings {
            programs_dir: programs.display().to_string(),
            sysroot_bundle: bundle_path.display().to_string(),
            ..SabiSeedSettings::default()
        }
    }

    /// Writes the stand-in programs, the sysroot bundle, and a gzipped bundle of prebuilt libraries, as `cargo xtask
    /// pack-sabi-base` packs one, and answers the settings that seed them.
    fn seed_with_libraries(&self) -> SabiSeedSettings {
        let (set, artifacts) = prebuilt();
        let libraries_path = self.0.path("seed").join("libraries.bundle.gz");
        let settings = self.seed();
        fs::write(&libraries_path, gzip(&bundle(set, &artifacts)))
            .unwrap_or_else(|error| panic!("the libraries bundle is written: {error}"));

        SabiSeedSettings { libraries_bundle: libraries_path.display().to_string(), ..settings }
    }

    /// Where the file capability finds each mount: `Code` holds nothing, as every module is published from a
    /// build's.
    fn roots(&self) -> FileRoots {
        let at = |name: &str| self.0.named(name);

        FileRoots { assets: at("assets"), save: at("save"), code: at("code"), cache: at("cache"), readers: 2 }
    }
}

/// Bloomery's build over a journal kept in `dir`, seeded as `seed` says, with the reactors, the library and the guests
/// it publishes, and the build tools.
fn engine(dir: &Dir, seed: SabiSeedSettings) -> Result<Harness<Headless>, Unheard> {
    let journal =
        JournalSettings { root: dir.0.named("journal"), most_artifact_bytes: 1 << 26, ..JournalSettings::default() };
    let reactors = ReactorSettings { view_snapshot_dir: dir.0.named("snapshots"), ..ReactorSettings::default() };
    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 26, blob_bytes: 1 << 28, ..EngineSettings::default() })
            .with_guests(Arc::new(Runtime::default()))
            .root_with::<Files>(dir.roots())
            .root::<Library>()
            .root_by::<NativeJournal>(journal)
            .root_with::<Wasi>(WasiSettings::default())
            .root_with::<BuildDriver>(BuildDriverSettings::default())
            .root_with::<SabiSeed>(seed)
            .root_by::<NativeReactors>(reactors)
            .root::<Tools>()
            .root::<Toolbox<(BuildTools, SourceTools), Tools>>(),
    )
}

/// How the launch's seeding ended, once it has.
fn seeding(harness: &mut Harness<Headless>) -> Result<SeedOutcome, Unheard> {
    let seed = harness.root::<SabiSeed>();
    harness.wait_until(|harness| match harness.state(seed)?.stage() {
        SeedStage::Done(outcome) => Ok(Some(outcome.clone())),
        _ => Ok(None),
    })
}

fn name(text: &str) -> Name {
    Name::parse(text).unwrap_or_else(|error| panic!("{text:?} is a name: {error:?}"))
}

/// Stages into `batch` the tree of the crate `app`, a cdylib rooted at `app/src/lib.rs`, with `files` in `app/src`
/// beside its root. Answers the tree.
fn stage_app(batch: &mut Batch, files: &[(&str, &[u8])]) -> Result<Ref<Tree>, Unheard> {
    let mut sources = BTreeMap::from([(name("lib.rs"), Node::File(batch.stage(&Blob(b"#![no_std]\n".to_vec()))?))]);
    for (file, bytes) in files {
        sources.insert(name(file), Node::File(batch.stage(&Blob(bytes.to_vec()))?));
    }
    let src = batch.stage(&Tree::new(sources))?;
    let app = batch.stage(&Tree::new(BTreeMap::from([(name("src"), Node::Directory(src))])))?;

    Ok(batch.stage(&Tree::new(BTreeMap::from([(name("app"), Node::Directory(app))])))?)
}

/// Stages into `batch` a commit of `tree` after `parents`, and moves each of `heads` to it. Answers the commit.
fn stage_commit(
    batch: &mut Batch,
    tree: Ref<Tree>,
    parents: &[Ref<Commit>],
    heads: &[Head<Commit>],
) -> Result<Ref<Commit>, Unheard> {
    let message = text!("commit of {}", tree.digest());
    let commit = batch.stage(&Commit { tree, parents: parents.to_vec(), message, author: None })?;
    for head in heads {
        batch.event(&head.move_to(commit).into_event(), Cause::Seed)?;
    }

    Ok(commit)
}

/// The source the tests start from: the tree of `app`, and the commit of it `engine/main` and `engine/deployed` point
/// at, as genesis leaves them.
struct Source {
    tree: Ref<Tree>,
    main: Ref<Commit>,
}

/// Deploys `BuildView`, `BranchView`, and `GenesisView` from Bloomery's bundled views, and stages the tree of `app` and a commit of it
/// that `engine/main` and `engine/deployed` point at, as genesis does.
fn deploy_and_stage_app(harness: &mut Harness<Headless>) -> Result<Source, Unheard> {
    let Some(views) = bundled_views_wasm() else {
        panic!("the views bundle is built in");
    };
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(views.to_vec()))?;
    let mut set = ReactorSet::default();
    for name in [BuildView::NAME, BranchView::NAME, GenesisView::NAME] {
        set.views.insert(name, ViewRef { bundle, name });
    }
    let set = batch.stage(&set)?;
    batch.event(&ACTIVE_REACTORS.move_to(set).into_event(), Cause::Seed)?;
    let tree = stage_app(&mut batch, &[])?;
    let main = stage_commit(&mut batch, tree, &[], &[MAIN_SOURCE, DEPLOYED_SOURCE])?;
    commit(harness, &batch)?;

    Ok(Source { tree, main })
}

/// What `build_status` answers of an overview, once `BuildView` is deployed and has folded the log up to `ready`'s
/// liking.
fn overview(harness: &mut Harness<Headless>, ready: impl Fn(&BuildSnapshot) -> bool) -> Result<BuildSnapshot, Unheard> {
    let query = ReadBuilds { query: BuildQuery::Overview { recent: 8 } };
    harness.wait_until(|harness| Ok(call(harness, &query)?.ok().filter(|snapshot| ready(snapshot))))
}

/// The crate graph of `app`, alone.
fn app_graph() -> BuildGraph {
    let path = |text: &str| TreePath::parse(text).unwrap_or_else(|error| panic!("{text} is a path: {error:?}"));
    let app = CrateNode {
        name: text!("app"),
        crate_type: CrateType::Cdylib,
        edition: text!("2024"),
        source_root: Some(path("app")),
        root_file: path("src/lib.rs"),
        cfgs: Vec::new(),
        env: Vec::new(),
        deps: Vec::new(),
        extra_args: Vec::new(),
    };

    BuildGraph { target: text!("app"), crates: vec![app] }
}

/// Calls the engine's tool `T` with `input`, and answers what it answered.
fn call<T: ToolSpec<Input = T> + Plain>(
    harness: &mut Harness<Headless>,
    input: &T,
) -> Result<Result<T::Output, Str>, Unheard>
where
    T::Output: Plain,
{
    let asked = ask_tool(harness, input)?;

    told::<T>(harness, asked)
}

/// Asks the engine's tool `T` with `input`, and waits for nothing.
fn ask_tool<T: ToolSpec<Input = T> + Plain>(
    harness: &mut Harness<Headless>,
    input: &T,
) -> Result<Asked<Called>, Unheard> {
    let tools = harness.root::<Tools>();
    let asked = harness.ask(tools, &ListTools)?;
    let Answered::Yes(Sheets { revision, .. }) = harness.answer(asked)? else {
        panic!("the tools list");
    };
    let input = harness.put(to_bytes(input)?)?;

    harness.ask(tools, &CallTool { tool: Str::from_static(T::NAME), revision, input, caller: Caller::Owner })
}

/// What the call `asked` of the engine's tool `T` is answered.
fn told<T: ToolSpec<Input = T> + Plain>(
    harness: &mut Harness<Headless>,
    asked: Asked<Called>,
) -> Result<Result<T::Output, Str>, Unheard>
where
    T::Output: Plain,
{
    match harness.answer(asked)? {
        Answered::Yes(Called::Output(output)) => {
            let bytes = harness.read(&output).map(<[u8]>::to_vec).unwrap_or_default();
            Ok(Ok(from_bytes::<T::Output>(&bytes, &mut Budget::new(1 << 20))?))
        }
        Answered::Yes(Called::Refused(why)) => Ok(Err(why)),
        other => panic!("the tool answers a value or a refusal, not {other:?}"),
    }
}

#[test]
#[cfg(feature = "bundled")]
fn an_agent_requests_a_build_of_the_seeded_toolchain_and_reads_it_complete_through_build_view() -> Result<(), Unheard> {
    // Catches the seed's toolchain or base layer not laid down whole, so a build cannot gather it; `request_build`
    // appending a request the driver does not follow, or with the wrong heads; `BuildView` not folding the build's
    // end; and `build_status` answering something other than the view's snapshot.
    let dir = Dir::new("requests");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { tree, .. } = deploy_and_stage_app(&mut harness)?;
    let seeded = overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;
    assert!(seeded.active.is_none(), "nothing is built yet");
    // Tripwire: the fixture's sysroot packs `alloc` and `core`, and no third-party crate.
    assert_eq!(seeded.sysroot_crates, [text!("alloc"), text!("core")], "the base layer's crates are named");
    assert!(seeded.prebuilt_crates.is_empty());

    let queued = call(&mut harness, &RequestBuild { tree, graph: app_graph() })?;
    let BuildQueued { build } = queued.unwrap_or_else(|why| panic!("the build is requested: {why}"));
    let query = ReadBuilds { query: BuildQuery::Build(build) };
    let ended = harness
        .wait_until(|harness| Ok(call(harness, &query)?.ok().and_then(|snapshot| snapshot.ended.into_iter().next())))?;

    assert_eq!(ended.build, build);
    assert_eq!(ended.tree(), tree);
    let BuildStatus::Completed { wasm, diagnostics, ran_steps, .. } = ended.record.status else {
        panic!("the build completes: {:?}", ended.record.status);
    };
    assert_eq!(wasm, blob(LINKED));
    assert_eq!(diagnostics.as_str(), WARNING);
    assert_eq!(ran_steps, 2, "the crate's analysis and its link");

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn a_second_launch_finds_its_seed_in_place_and_a_request_with_nothing_seeded_is_refused() -> Result<(), Unheard> {
    // Catches a seed appended again on every launch, which would move the heads and grow the log each start, and a
    // build requested with no toolchain, which the driver could only fail.
    let dir = Dir::new("reseeds");
    let seed = dir.seed();
    {
        let mut harness = engine(&dir, seed.clone())?;
        assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    }
    let mut harness = engine(&dir, seed)?;
    let before = head(&mut harness)?;
    assert_eq!(seeding(&mut harness)?, SeedOutcome::InPlace);
    assert_eq!(head(&mut harness)?, before, "nothing is appended");

    let bare = Dir::new("unseeded");
    let mut harness = engine(&bare, SabiSeedSettings::default())?;
    assert_eq!(seeding(&mut harness)?, SeedOutcome::Unconfigured);
    let Source { tree, .. } = deploy_and_stage_app(&mut harness)?;
    let unseeded = overview(&mut harness, |_| true)?;
    assert_eq!((unseeded.toolchain, unseeded.base), (None, None));
    let refused = call(&mut harness, &RequestBuild { tree, graph: app_graph() })?;
    assert!(refused.is_err_and(|why| why.contains("toolchain")), "nothing is seeded to build with");

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn a_launch_seeded_from_gzipped_releases_lays_down_what_the_raw_files_do() -> Result<(), Unheard> {
    // Catches a gzipped program or bundle read as raw, which no layout reads, a seed of the gzipped files that comes to
    // other bytes than the raw ones, which would name another toolchain and base layer, and `.gz` names not looked for
    // beside the raw ones.
    let dir = Dir::new("gzipped");
    let packed = dir.seed_gzipped();
    {
        let mut harness = engine(&dir, packed)?;
        assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    }

    let mut harness = engine(&dir, dir.seed())?;
    assert_eq!(seeding(&mut harness)?, SeedOutcome::InPlace, "the raw files lay down what the gzipped ones did");

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn a_launch_seeded_with_prebuilt_libraries_names_them_in_build_status_and_finds_them_in_place_next_launch()
-> Result<(), Unheard> {
    // Catches a libraries bundle not laid over the sysroot, so `build_status` names no crate an agent may name as
    // `DepTarget::Prebuilt`; two versions of one crate reported as one; and a seed with prebuilt libraries appended
    // again on the next launch, which would move the base layer's head every start.
    let dir = Dir::new("libraries");
    let seed = dir.seed_with_libraries();
    {
        let mut harness = engine(&dir, seed.clone())?;
        assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
        deploy_and_stage_app(&mut harness)?;
        let seeded = overview(&mut harness, |snapshot| snapshot.base.is_some())?;
        assert_eq!(seeded.sysroot_crates, [text!("alloc"), text!("core")]);
        // Tripwire: the fixture packs two versions of `miniz_oxide` and the procedural macro `derive_it`.
        assert_eq!(seeded.prebuilt_crates, [text!("derive_it"), text!("miniz_oxide"), text!("miniz_oxide")]);
    }

    let mut harness = engine(&dir, seed)?;
    let before = head(&mut harness)?;
    assert_eq!(seeding(&mut harness)?, SeedOutcome::InPlace);
    assert_eq!(head(&mut harness)?, before, "nothing is appended");

    Ok(())
}

/// The guest's first version, which a stand-in `link` leaves.
#[cfg(feature = "bundled")]
const RELOAD: &[u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_RELOAD_WASM"));

/// The guest's second version, built with its `reload_v2` cfg.
#[cfg(feature = "bundled")]
const RELOAD_V2: &[u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_RELOAD_V2_WASM"));

/// Moves the toolchain to one whose `link` leaves `module`, the seed's `analyse` and `emit` kept, and waits until
/// `BuildView` has folded the move, so a build requested next links `module`.
fn link_into_place(harness: &mut Harness<Headless>, module: &[u8]) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    let leaving = batch.stage(&Blob(link_leaving(module)))?;
    let toolchain = batch.stage(&SabiToolchain { analyse: blob(&analyse()), emit: blob(&link()), link: leaving })?;
    batch.event(&SABI_TOOLCHAIN.move_to(toolchain).into_event(), Cause::Seed)?;
    commit(harness, &batch)?;
    overview(harness, |snapshot| snapshot.toolchain == Some(toolchain))?;

    Ok(())
}

/// Requests a build of `graph` over `tree`, and answers it and how it ended, once it has.
fn built(harness: &mut Harness<Headless>, tree: Ref<Tree>, graph: BuildGraph) -> Result<(Seq, BuildStatus), Unheard> {
    let queued = call(harness, &RequestBuild { tree, graph })?;
    let BuildQueued { build } = queued.unwrap_or_else(|why| panic!("the build is requested: {why}"));
    let query = ReadBuilds { query: BuildQuery::Build(build) };
    let ended = harness
        .wait_until(|harness| Ok(call(harness, &query)?.ok().and_then(|snapshot| snapshot.ended.into_iter().next())))?;

    Ok((build, ended.record.status))
}

/// Deploys `builds` at `target`, promoting `engine/main` with it when `promote`, then lets the engine run until the
/// live actors have moved onto what was published.
fn deploy(
    harness: &mut Harness<Headless>,
    target: DeployTarget,
    builds: &[Seq],
    promote: bool,
) -> Result<Result<BuildPublished, Str>, Unheard> {
    let published = call(harness, &PublishBuild { target, builds: builds.to_vec(), promote })?;
    harness.settle();

    Ok(published)
}

/// What `greeter` answers which code it runs.
fn version(harness: &mut Harness<Headless>, greeter: ActorRef<Greeter>) -> Result<(u64, u64), Unheard> {
    let asked = harness.ask(greeter, &AskVersion)?;
    let Answered::Yes(Version { version, asked }) = harness.answer(asked)? else {
        panic!("the greeter answers");
    };

    Ok((version, asked))
}

/// The source head `head`, as a deploy's target.
fn at(head: Head<Commit>) -> DeployTarget {
    DeployTarget::Head(Str::copy_str(head.symbol().as_str()))
}

/// The commits `engine/deployed` and `engine/main` point at, in that order, each when set.
type Heads = (Option<Ref<Commit>>, Option<Ref<Commit>>);

/// The commits `engine/deployed` and `engine/main` point at, as `list_branches` answers them.
fn heads(harness: &mut Harness<Headless>) -> Result<Heads, Unheard> {
    let listed = call(harness, &ListBranches)?.unwrap_or_else(|why| panic!("the branches list: {why}"));
    let commit = |head: Head<Commit>| listed.get(head.symbol()).map(|head| head.commit);

    Ok((commit(DEPLOYED_SOURCE), commit(MAIN_SOURCE)))
}

/// What `build_status` says is deployed, once `BuildView` has folded `engine/deployed`'s move to `commit`.
fn deployed_at(harness: &mut Harness<Headless>, commit: Ref<Commit>) -> Result<Deployment, Unheard> {
    let snapshot =
        overview(harness, |snapshot| snapshot.deployed.as_ref().is_some_and(|deployed| deployed.commit == commit))?;
    let Some(deployed) = snapshot.deployed else {
        panic!("the overview waited for a deployment");
    };

    Ok(deployed)
}

#[test]
#[cfg(feature = "bundled")]
fn a_feature_branch_is_previewed_live_snapped_back_from_and_promoted_with_both_heads_moved_only_after_the_library()
-> Result<(), Unheard> {
    // Catches a deploy that moves `engine/deployed` or `engine/main` before, or despite, the library's refusal; builds
    // of two trees published together, which no commit holds; a build of another tree published as a commit's code; a
    // preview that moves `engine/main`; a snap back or a rollback that leaves the live actors on the feature's code;
    // and a promotion that leaves `engine/main` behind what is live.
    let dir = Dir::new("deploys");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { tree: main_tree, main } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;
    let genesis = deployed_at(&mut harness, main)?;
    assert!(genesis.is_main && genesis.builds.is_empty(), "genesis deploys engine/main's release: {genesis:?}");

    // The feature branch, made from engine/main, and one commit of a changed tree on it, as a desk turn makes it.
    let feature_name = Str::from_static("feature");
    let created =
        call(&mut harness, &CreateBranch { name: feature_name, from: text!("engine/main"), owned_branch: None })?;
    let created = created.unwrap_or_else(|why| panic!("the branch is created: {why}"));
    assert_eq!((created.commit, created.tree), (main, main_tree));
    let feature_head: Head<Commit> = Head::new(created.head);
    let mut batch = Batch::new();
    let feature_tree = stage_app(&mut batch, &[("feature.rs", b"// feature\n")])?;
    let feature = stage_commit(&mut batch, feature_tree, &[main], &[feature_head])?;
    commit(&mut harness, &batch)?;

    let (failed, status) = {
        let mut graph = app_graph();
        for node in &mut graph.crates {
            node.source_root = Some(TreePath::parse("missing").unwrap_or_else(|error| panic!("a path: {error:?}")));
        }
        built(&mut harness, feature_tree, graph)?
    };
    assert!(matches!(status, BuildStatus::Failed { .. }), "{status:?}");
    let (empty, _) = built(&mut harness, feature_tree, app_graph())?;
    link_into_place(&mut harness, RELOAD)?;
    let (first, _) = built(&mut harness, main_tree, app_graph())?;
    link_into_place(&mut harness, RELOAD_V2)?;
    let (second, _) = built(&mut harness, feature_tree, app_graph())?;

    let refusals = [
        (at(feature_head), vec![failed], "failed on `app`"),
        (at(feature_head), vec![Seq::new(second.value() + 1_000)], "no build was requested"),
        (at(feature_head), vec![first, second], "different trees"),
        (at(feature_head), vec![first], "holds the tree"),
        (at(feature_head), vec![empty], "library refused"),
    ];
    for (target, builds, why) in refusals {
        let refused = deploy(&mut harness, target, &builds, false)?;
        assert!(refused.as_ref().is_err_and(|refused| refused.contains(why)), "{why}: {refused:?}");
        assert_eq!(heads(&mut harness)?, (Some(main), Some(main)), "a refused deploy moves no head ({why})");
    }

    let published = deploy(&mut harness, at(MAIN_SOURCE), &[first], false)?
        .unwrap_or_else(|why| panic!("engine/main's build deploys: {why}"));
    assert_eq!((published.commit, published.modules.as_slice()), (main, [blob(RELOAD)].as_slice()));
    let Some(code) = harness.host().engine().head(&Greeter::NAME).map(|head| head.blob().clone()) else {
        panic!("the build's module made the greeter's head");
    };
    harness.host().engine_mut().add_root_from::<Greeter>(&code, &(), &GreeterConfig)?;
    let greeter = harness.root::<Greeter>();
    assert_eq!(version(&mut harness, greeter)?, (1, 1), "engine/main's code runs");

    let preview = deploy(&mut harness, at(feature_head), &[second], false)?
        .unwrap_or_else(|why| panic!("the feature branch previews: {why}"));
    assert!(!preview.promoted);
    assert_eq!(heads(&mut harness)?, (Some(feature), Some(main)), "a preview leaves engine/main where it was");
    assert_eq!(version(&mut harness, greeter)?, (2, 2), "the live greeter moved onto the feature's code");
    let previewing = deployed_at(&mut harness, feature)?;
    assert_eq!(
        (previewing.tree, previewing.builds.as_slice(), previewing.is_main),
        (feature_tree, [second].as_slice(), false)
    );
    assert!(previewing.kinds.contains(&Greeter::NAME), "{:?}", previewing.kinds);

    deploy(&mut harness, at(MAIN_SOURCE), &[first], false)?.unwrap_or_else(|why| panic!("snaps back: {why}"));
    assert_eq!(heads(&mut harness)?, (Some(main), Some(main)));
    assert_eq!(version(&mut harness, greeter)?, (1, 3), "the live greeter snapped back to engine/main's code");
    assert!(deployed_at(&mut harness, main)?.is_main);

    let promoted = deploy(&mut harness, at(feature_head), &[second], true)?
        .unwrap_or_else(|why| panic!("the feature branch is promoted: {why}"));
    assert!(promoted.promoted);
    assert_eq!(heads(&mut harness)?, (Some(feature), Some(feature)), "a promotion moves both heads together");
    assert_eq!(version(&mut harness, greeter)?, (2, 4));
    assert!(deployed_at(&mut harness, feature)?.is_main);

    let rolled_back = deploy(&mut harness, DeployTarget::Commit(main), &[first], false)?
        .unwrap_or_else(|why| panic!("the earlier commit deploys again: {why}"));
    assert!(rolled_back.publish > promoted.publish);
    assert_eq!(heads(&mut harness)?, (Some(main), Some(feature)));
    assert_eq!(version(&mut harness, greeter)?, (1, 5), "the live greeter rolled back to the first build's code");

    let refused = deploy(&mut harness, DeployTarget::Commit(main), &[first], true)?;
    assert!(
        refused.is_err_and(|why| why.contains("history does not hold")),
        "a promotion never drops engine/main's commits"
    );
    assert_eq!(heads(&mut harness)?, (Some(main), Some(feature)));

    Ok(())
}

/// Moves `head` to a new commit after `parent` of the tree of `app` with `files`, and waits until `list_branches` shows
/// it there. Answers the commit and its tree.
fn advance(
    harness: &mut Harness<Headless>,
    head: Head<Commit>,
    files: &[(&str, &[u8])],
    parent: Ref<Commit>,
) -> Result<(Ref<Commit>, Ref<Tree>), Unheard> {
    let mut batch = Batch::new();
    let tree = stage_app(&mut batch, files)?;
    let moved = stage_commit(&mut batch, tree, &[parent], &[head])?;
    commit(harness, &batch)?;
    listed(harness, |listed| listed.get(head.symbol()).is_some_and(|branch| branch.commit == moved))?;

    Ok((moved, tree))
}

/// What `list_branches` answers, once `BranchView` has folded the log up to `ready`'s liking.
fn listed(harness: &mut Harness<Headless>, ready: impl Fn(&BranchSnapshot) -> bool) -> Result<BranchSnapshot, Unheard> {
    harness.wait_until(|harness| Ok(call(harness, &ListBranches)?.ok().filter(|listed| ready(listed))))
}

/// A branch head of `name`.
fn branch(name: &str) -> Head<Commit> {
    Head::new(Symbol::parse(&format!("branch/{name}")).unwrap_or_else(|error| panic!("a symbol: {error}")))
}

/// Merges `from` into `into`.
fn merge(
    harness: &mut Harness<Headless>,
    from: Head<Commit>,
    into: Head<Commit>,
) -> Result<Result<BranchMerged, Str>, Unheard> {
    let from = Str::copy_str(from.symbol().as_str());
    let into = Str::copy_str(into.symbol().as_str());

    call(
        harness,
        &MergeBranch {
            from,
            into,
            owned_branch: None,
            resolutions: Vec::new(),
            conflict_policy: MergeConflictPolicy::Refuse,
        },
    )
}

#[test]
#[cfg(feature = "bundled")]
fn branches_fast_forward_merge_three_ways_and_refuse_naming_every_conflict() -> Result<(), Unheard> {
    // Catches a merge that reads only the heads, not their histories, so a branch whose history holds the other is
    // merged three ways rather than fast-forwarded; a three-way merge that lands another tree than both sides'
    // changes; a merge commit whose parents lose either side; a conflicting merge that moves its head or names only
    // its first conflict; and a merge into `engine/deployed`, which only a deploy moves.
    let dir = Dir::new("merges");
    let mut harness = engine(&dir, SabiSeedSettings::default())?;
    let Source { main: genesis, .. } = deploy_and_stage_app(&mut harness)?;
    let (main, _) = advance(&mut harness, MAIN_SOURCE, &[("a.rs", b"a"), ("b.rs", b"b")], genesis)?;
    for side in ["left", "right", "clash"] {
        let created = call(
            &mut harness,
            &CreateBranch { name: Str::copy_str(side), from: text!("engine/main"), owned_branch: None },
        )?;
        assert!(created.is_ok_and(|created| created.commit == main), "{side} is created at engine/main");
    }
    let refused =
        call(&mut harness, &CreateBranch { name: text!("left"), from: text!("engine/main"), owned_branch: None })?;
    assert!(refused.is_err_and(|why| why.contains("exists already")));

    let (left, left_tree) = advance(&mut harness, branch("left"), &[("a.rs", b"a, left"), ("b.rs", b"b")], main)?;
    let (right, _) = advance(&mut harness, branch("right"), &[("a.rs", b"a"), ("b.rs", b"b, right")], main)?;
    let clash = [("a.rs", &b"a, clash"[..]), ("b.rs", b"b, clash"), ("c.rs", b"c")];
    advance(&mut harness, branch("clash"), &clash, main)?;

    let forwarded =
        merge(&mut harness, branch("left"), MAIN_SOURCE)?.unwrap_or_else(|why| panic!("fast-forwards: {why}"));
    assert_eq!((forwarded.how, forwarded.into.commit, forwarded.into.tree), (MergeHow::FastForward, left, left_tree));

    listed(&mut harness, |listed| listed.get(MAIN_SOURCE.symbol()).is_some_and(|main| main.commit == left))?;
    let merged = merge(&mut harness, branch("right"), MAIN_SOURCE)?.unwrap_or_else(|why| panic!("merges: {why}"));
    assert_eq!(merged.how, MergeHow::Merged);
    let mut expected = Batch::new();
    let both = stage_app(&mut expected, &[("a.rs", b"a, left"), ("b.rs", b"b, right")])?;
    assert_eq!(merged.into.tree, both, "the merge holds both sides' changes");
    let merge_commit = merged.into.commit;
    let listed_main = listed(&mut harness, |listed| {
        listed.get(MAIN_SOURCE.symbol()).is_some_and(|main| main.commit == merge_commit)
    })?;
    assert_eq!(listed_main.get(MAIN_SOURCE.symbol()).map(|main| main.tree), Some(both));

    let again = merge(&mut harness, branch("right"), MAIN_SOURCE)?.unwrap_or_else(|why| panic!("is up to date: {why}"));
    assert_eq!((again.how, again.from, again.into.commit), (MergeHow::UpToDate, right, merge_commit));

    let refused = merge(&mut harness, branch("clash"), MAIN_SOURCE)?;
    let Err(why) = refused else {
        panic!("both sides changed a.rs and b.rs differently: {refused:?}");
    };
    assert!(why.contains("app/src/a.rs (both modified)") && why.contains("app/src/b.rs (both modified)"), "{why}");
    assert!(!why.contains("c.rs"), "an addition on one side alone is no conflict: {why}");
    let still = call(&mut harness, &ListBranches)?.unwrap_or_else(|why| panic!("lists: {why}"));
    assert_eq!(still.get(MAIN_SOURCE.symbol()).map(|main| main.commit), Some(merge_commit), "a conflict moves nothing");

    let refused = merge(&mut harness, branch("left"), DEPLOYED_SOURCE)?;
    assert!(refused.is_err_and(|why| why.contains("only as `publish_build`")));

    Ok(())
}

/// Two branches of `engine/main`, `left` and `right`, each of a commit that changes a file of its own: the two commits.
fn forked(harness: &mut Harness<Headless>, genesis: Ref<Commit>) -> Result<[Ref<Commit>; 2], Unheard> {
    let (main, _) = advance(harness, MAIN_SOURCE, &[("a.rs", b"a"), ("b.rs", b"b")], genesis)?;
    let (left, _) = advance(harness, branch("left"), &[("a.rs", b"a, left"), ("b.rs", b"b")], main)?;
    let (right, _) = advance(harness, branch("right"), &[("a.rs", b"a"), ("b.rs", b"b, right")], main)?;

    Ok([left, right])
}

/// The commit `engine/main` points at, by the journal's own log.
fn main_by_log(harness: &mut Harness<Headless>) -> Result<Ref<Commit>, Unheard> {
    let journal = harness.root::<Journal>();
    let mut heads = LogHeads::new();
    loop {
        let asked = harness.ask(journal, &ReadEntries { since: heads.cursor(), limit: 256 })?;
        let Answered::Yes(EntriesRead::Read { entries, head }) = harness.answer(asked)? else {
            panic!("the journal reads its log");
        };
        let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();
        for entry in from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 24))? {
            heads.apply(&entry).unwrap_or_else(|error| panic!("the log folds: {error}"));
        }
        if heads.cursor() >= head {
            break;
        }
    }
    let HeadBinding::Current(main) = heads.get(&MAIN_SOURCE) else {
        panic!("`engine/main` is set");
    };

    Ok(main)
}

/// Every commit `engine/main` reaches by the journal's own log, the one it points at among them.
fn main_history(harness: &mut Harness<Headless>) -> Result<BTreeSet<Ref<Commit>>, Unheard> {
    let mut history = BTreeSet::new();
    let mut unread = vec![main_by_log(harness)?];
    while let Some(next) = unread.pop() {
        if history.insert(next) {
            unread.extend(read_commit(harness, next)?.parents);
        }
    }

    Ok(history)
}

#[test]
#[cfg(feature = "bundled")]
fn two_merges_asked_together_both_stay_in_main() -> Result<(), Unheard> {
    // Catches a merge appended over one that landed after it read the heads, dropping the first from main's history.
    let dir = Dir::new("merges_together");
    let mut harness = engine(&dir, SabiSeedSettings::default())?;
    let Source { main: genesis, .. } = deploy_and_stage_app(&mut harness)?;
    let sides = forked(&mut harness, genesis)?;

    let into_main = |from: &str| MergeBranch {
        from: text!("branch/{from}"),
        into: text!("engine/main"),
        owned_branch: None,
        resolutions: Vec::new(),
        conflict_policy: MergeConflictPolicy::Refuse,
    };
    let left = ask_tool(&mut harness, &into_main("left"))?;
    let right = ask_tool(&mut harness, &into_main("right"))?;
    for asked in [left, right] {
        told::<MergeBranch>(&mut harness, asked)?.unwrap_or_else(|why| panic!("each merge lands: {why}"));
    }

    let history = main_history(&mut harness)?;
    assert!(sides.iter().all(|side| history.contains(side)), "`engine/main` holds both merges");

    Ok(())
}

/// A head of trees no view follows, which holds a tree a test stages and commits nothing of, as an agent's workspace
/// slot holds the tree an edit wrote: a batch appends only with an event.
fn scratch() -> Head<Tree> {
    Head::new(Symbol::new("test/workspace"))
}

/// Commits `tree` onto `branch` through the engine's `commit_workspace`, as a desk session's agent does mid-turn.
fn commit_workspace(
    harness: &mut Harness<Headless>,
    branch: Head<Commit>,
    tree: Ref<Tree>,
) -> Result<Result<WorkspaceCommitted, Str>, Unheard> {
    let branch = Str::copy_str(branch.symbol().as_str());

    call(harness, &CommitWorkspace { branch, tree, message: text!("edit the app"), owned_branch: None })
}

#[test]
#[cfg(feature = "bundled")]
fn a_workspace_committed_mid_turn_builds_and_deploys_in_the_same_turn() -> Result<(), Unheard> {
    // Catches the two-turn deploy the live desk hit: a workspace edited but not yet on its branch, so `publish_build`
    // of the branch refuses its build as compiled from another tree. Also a commit parented elsewhere than the
    // branch's commit, a second commit of a tree the branch already holds, and a commit onto one of the engine's own
    // heads, which only a merge or a deploy moves.
    let dir = Dir::new("commits");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { main, .. } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;
    let created =
        call(&mut harness, &CreateBranch { name: text!("desk-turn"), from: text!("engine/main"), owned_branch: None })?;
    let desk: Head<Commit> = Head::new(created.unwrap_or_else(|why| panic!("the branch is created: {why}")).head);

    // The workspace after `edit_file`: a tree the journal holds, on no commit yet.
    let mut batch = Batch::new();
    let workspace = stage_app(&mut batch, &[("edited.rs", b"// edited\n")])?;
    batch.event(&scratch().move_to(workspace).into_event(), Cause::Seed)?;
    commit(&mut harness, &batch)?;

    for engine_head in [MAIN_SOURCE, DEPLOYED_SOURCE, UPSTREAM_SOURCE] {
        let refused = commit_workspace(&mut harness, engine_head, workspace)?;
        assert!(refused.is_err_and(|why| why.contains("is not committed onto")), "{engine_head:?} is refused");
    }
    let unset = commit_workspace(&mut harness, branch("nowhere"), workspace)?;
    assert!(unset.is_err_and(|why| why.contains("is not set")), "an unset branch is refused");

    let committed = commit_workspace(&mut harness, desk, workspace)?.unwrap_or_else(|why| panic!("commits: {why}"));
    assert!(committed.changed);
    assert_eq!((committed.head, committed.tree), (desk.symbol(), workspace));
    assert_eq!(read_commit(&mut harness, committed.commit)?.parents, [main], "parented on the branch's commit");
    listed(&mut harness, |listed| listed.get(desk.symbol()).is_some_and(|head| head.commit == committed.commit))?;
    let again = commit_workspace(&mut harness, desk, workspace)?.unwrap_or_else(|why| panic!("answers: {why}"));
    assert_eq!((again.changed, again.commit), (false, committed.commit), "a tree held already is not committed again");

    link_into_place(&mut harness, RELOAD)?;
    let (build, status) = built(&mut harness, workspace, app_graph())?;
    assert!(matches!(status, BuildStatus::Completed { .. }), "{status:?}");
    let published = deploy(&mut harness, at(desk), &[build], false)?
        .unwrap_or_else(|why| panic!("the branch deploys in the same turn: {why}"));
    assert_eq!((published.commit, published.tree), (committed.commit, workspace));
    assert_eq!(heads(&mut harness)?, (Some(committed.commit), Some(main)));

    Ok(())
}

/// The commit `commit`, read from the journal.
fn read_commit(harness: &mut Harness<Headless>, commit: Ref<Commit>) -> Result<Commit, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &aethereal_bloomery_journal::ReadArtifact { digest: commit.digest() })?;
    let Answered::Yes(aethereal_bloomery_journal::ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
        panic!("the journal holds the commit");
    };
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(aethereal_bloomery_program::unpack::<Commit>(&bytes)?)
}

#[test]
#[cfg(feature = "bundled")]
fn a_planned_graph_is_built_as_request_build_takes_it() -> Result<(), Unheard> {
    // Catches `plan_crate_graph` reading the tree other than the journal holds it (a directory or a manifest never
    // asked for, so the call hangs or refuses), resolving against other than `BuildView`'s prebuilt crates, or
    // answering a graph `request_build` refuses or the driver cannot build.
    let dir = Dir::new("plans");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;
    let manifest = b"[package]\nname = \"app\"\nedition = \"2024\"\n[lib]\ncrate-type = [\"cdylib\"]\n";
    let mut batch = Batch::new();
    let lib = batch.stage(&Blob(b"#![no_std]\n".to_vec()))?;
    let src = batch.stage(&Tree::new(BTreeMap::from([(name("lib.rs"), Node::File(lib))])))?;
    let manifest = batch.stage(&Blob(manifest.to_vec()))?;
    let crate_dir = batch.stage(&Tree::new(BTreeMap::from([
        (name("Cargo.toml"), Node::File(manifest)),
        (name("src"), Node::Directory(src)),
    ])))?;
    let tree = batch.stage(&Tree::new(BTreeMap::from([(name("app"), Node::Directory(crate_dir))])))?;
    batch.event(&scratch().move_to(tree).into_event(), Cause::Seed)?;
    commit(&mut harness, &batch)?;

    let graph = call(&mut harness, &PlanCrateGraph { tree, crate_dir: text!("app"), mode: PlanMode::Guest })?
        .unwrap_or_else(|why| panic!("the app plans: {why}"));
    let target = graph.node("app").unwrap_or_else(|| panic!("the app is the target: {graph:?}"));
    assert_eq!(
        (target.crate_type, target.source_root.as_ref().map(TreePath::as_str)),
        (CrateType::Cdylib, Some("app"))
    );
    let refused = call(&mut harness, &PlanCrateGraph { tree, crate_dir: text!("missing"), mode: PlanMode::Guest })?;
    assert!(refused.is_err_and(|why| why.contains("holds no `missing/Cargo.toml`")));

    let (_, status) = built(&mut harness, tree, graph)?;
    assert!(matches!(status, BuildStatus::Completed { .. }), "the planned graph builds: {status:?}");

    Ok(())
}

/// Lays down a release shipping `screen` as its one screen module, built from the source `source`, which
/// `engine/upstream` points at, as genesis does, and waits until `GenesisView` has folded it.
fn ship(harness: &mut Harness<Headless>, source: Ref<Commit>, screen: &[u8]) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    let module = batch.stage(&Blob(screen.to_vec()))?;
    let reactors = batch.stage(&ReactorSet::default())?;
    let version = ReleaseVersion::parse("0.1.0").unwrap_or_else(|error| panic!("a version: {error:?}"));
    let screens = BTreeMap::from([(
        aethereal_data::FixedStr::<64>::try_from("bloomery").unwrap_or_else(|_| panic!("a screen's key")),
        module,
    )]);
    let release = batch.stage(&Release { version, source, programs: BTreeMap::new(), screens, reactors })?;
    batch.event(&RELEASE_HEAD.move_to(release).into_event(), Cause::Seed)?;
    batch.event(&UPSTREAM_SOURCE.move_to(source).into_event(), Cause::Seed)?;
    commit(harness, &batch)?;
    listed(harness, |listed| listed.get(UPSTREAM_SOURCE.symbol()).is_some())?;

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn a_deploy_naming_no_build_rolls_back_to_the_release_s_own_modules_with_nothing_built() -> Result<(), Unheard> {
    // Catches the rollback the live desk could only make by rebuilding what shipped: `publish_build` of
    // `engine/upstream` with no builds refused, or publishing anything but the release's own modules, or building
    // anything. Also a deploy naming no build of a tree the release did not ship, whose code no module of the release
    // is, and a rollback that leaves `engine/deployed` behind or moves `engine/main`.
    let dir = Dir::new("rollbacks");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { main, .. } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;
    ship(&mut harness, main, RELOAD)?;

    let shipped = deploy(&mut harness, at(UPSTREAM_SOURCE), &[], false)?
        .unwrap_or_else(|why| panic!("the release's modules deploy: {why}"));
    assert_eq!((shipped.commit, shipped.builds.as_slice()), (main, [].as_slice()));
    assert_eq!(shipped.modules, [blob(RELOAD)]);
    assert!(shipped.kinds.contains(&Greeter::NAME), "{:?}", shipped.kinds);
    let Some(code) = harness.host().engine().head(&Greeter::NAME).map(|head| head.blob().clone()) else {
        panic!("the release's module made the greeter's head");
    };
    harness.host().engine_mut().add_root_from::<Greeter>(&code, &(), &GreeterConfig)?;
    let greeter = harness.root::<Greeter>();
    assert_eq!(version(&mut harness, greeter)?, (1, 1), "the release's code runs");

    let created =
        call(&mut harness, &CreateBranch { name: text!("newer"), from: text!("engine/main"), owned_branch: None })?;
    let newer: Head<Commit> = Head::new(created.unwrap_or_else(|why| panic!("the branch is created: {why}")).head);
    let (_, newer_tree) = advance(&mut harness, newer, &[("newer.rs", b"// newer\n")], main)?;
    link_into_place(&mut harness, RELOAD_V2)?;
    let (build, _) = built(&mut harness, newer_tree, app_graph())?;
    deploy(&mut harness, at(newer), &[build], false)?.unwrap_or_else(|why| panic!("the newer build deploys: {why}"));
    assert_eq!(version(&mut harness, greeter)?, (2, 2), "the newer build runs");

    let refused = deploy(&mut harness, at(newer), &[], false)?;
    assert!(refused.is_err_and(|why| why.contains("source the release shipped")), "only the release's tree rolls back");
    let ended = overview(&mut harness, |_| true)?.ended.len();

    let rolled_back = deploy(&mut harness, at(UPSTREAM_SOURCE), &[], false)?
        .unwrap_or_else(|why| panic!("rolls back to the release: {why}"));
    assert!(!rolled_back.promoted && rolled_back.builds.is_empty());
    assert_eq!(version(&mut harness, greeter)?, (1, 3), "the live greeter is back on the release's code");
    assert_eq!(heads(&mut harness)?, (Some(main), Some(main)));
    let deployed = deployed_at(&mut harness, main)?;
    assert!(deployed.builds.is_empty() && deployed.is_main, "{deployed:?}");
    let after = overview(&mut harness, |_| true)?;
    assert_eq!((after.ended.len(), after.active, after.queued.len()), (ended, None, 0), "nothing was built");

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn wait_for_build_blocks_until_the_build_completes_without_polling() -> Result<(), Unheard> {
    let dir = Dir::new("wait-for-build");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { tree, .. } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;

    let queued = call(&mut harness, &RequestBuild { tree, graph: app_graph() })?
        .unwrap_or_else(|why| panic!("request_build queues: {why}"));
    let snapshot = call(&mut harness, &WaitForBuild { build: queued.build, timeout_millis: Some(10_000) })?
        .unwrap_or_else(|why| panic!("wait_for_build settles: {why}"));
    assert_eq!(snapshot.ended.len(), 1, "wait_for_build returns the completed build: {snapshot:?}");
    assert_eq!(snapshot.ended[0].build, queued.build);
    assert!(
        matches!(snapshot.ended[0].record.status, BuildStatus::Completed { .. }),
        "build completed: {:?}",
        snapshot.ended[0].record.status
    );

    Ok(())
}

/// Stages a flat set of `(path, bytes)` files bottom-up into `Journal` and moves `target_head` to a new commit.
#[cfg(feature = "bundled")]
fn commit_project_files(
    harness: &mut Harness<Headless>,
    target_head: Head<Commit>,
    parent: Option<Ref<Commit>>,
    files: &[(&str, &[u8])],
) -> Result<(Ref<Commit>, Ref<Tree>), Unheard> {
    use aethereal_bloomery_tree::{MemoryStore, TreePath, TreeRead, TreeWrite, write};
    use std::collections::BTreeSet;

    let mut store = MemoryStore::new();
    let mut root = store.write_tree(&Tree::empty()).expect("empty tree");
    let mut batch = Batch::new();
    for (raw_path, bytes) in files {
        let blob_ref = batch.stage(&Blob(bytes.to_vec()))?;
        let parsed = TreePath::parse(raw_path).unwrap_or_else(|error| panic!("valid path {raw_path}: {error}"));
        root = write(&mut store, root, &parsed, Node::File(blob_ref)).expect("write file");
    }
    let mut stack = vec![(root, false)];
    let mut seen = BTreeSet::new();
    while let Some((tree_ref, ready)) = stack.pop() {
        if ready {
            let tree = store.read_tree(tree_ref).expect("tree in memory store");
            batch.stage(&tree)?;
            continue;
        }
        if !seen.insert(tree_ref) {
            continue;
        }
        stack.push((tree_ref, true));
        let tree = store.read_tree(tree_ref).expect("tree in memory store");
        for node in tree.entries.values() {
            if let Some(sub) = node.directory() {
                stack.push((sub, false));
            }
        }
    }
    let parents: Vec<Ref<Commit>> = parent.into_iter().collect();
    let commit_ref = stage_commit(&mut batch, root, &parents, &[target_head])?;
    commit(harness, &batch)?;
    listed(harness, |snap| snap.get(target_head.symbol()).is_some_and(|head| head.commit == commit_ref))?;

    Ok((commit_ref, root))
}

/// Reads `root` and every tree reachable through directories or tree links from `Journal` into a [`MemoryStore`].
#[cfg(feature = "bundled")]
fn read_tree_into_memory(
    harness: &mut Harness<Headless>,
    root: Ref<Tree>,
) -> Result<aethereal_bloomery_tree::MemoryStore, Unheard> {
    use aethereal_bloomery_journal::{ArtifactRead, ReadArtifact};
    use aethereal_bloomery_tree::{MemoryStore, TreeWrite};
    use std::collections::BTreeSet;

    let journal = harness.root::<Journal>();
    let mut store = MemoryStore::new();
    let mut stack = vec![root];
    let mut seen = BTreeSet::new();
    while let Some(tree_ref) = stack.pop() {
        if !seen.insert(tree_ref) {
            continue;
        }
        let asked = harness.ask(journal, &ReadArtifact { digest: tree_ref.digest() })?;
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
            panic!("tree missing in journal");
        };
        let tree: Tree = from_bytes(harness.read(&payload).expect("payload bytes"), &mut Budget::new(1 << 20))?;
        store.write_tree(&tree).expect("cache tree");
        for node in tree.entries.values() {
            if let Some(sub) = node.readable_tree() {
                stack.push(sub);
            }
        }
    }

    Ok(store)
}

/// Reads raw bytes of `blob_ref` from `Journal`.
#[cfg(feature = "bundled")]
fn read_journal_blob(harness: &mut Harness<Headless>, blob_ref: Ref<Blob>) -> Result<Vec<u8>, Unheard> {
    use aethereal_bloomery_journal::{ArtifactRead, ReadArtifact};

    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: blob_ref.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
        panic!("blob missing in journal");
    };
    let Blob(bytes) = from_bytes(harness.read(&payload).expect("payload bytes"), &mut Budget::new(1 << 20))?;

    Ok(bytes)
}

/// Mounts a cross-branch link via `link_branch` and waits until `BranchView` reflects the new commit.
#[cfg(feature = "bundled")]
fn mount_link_and_wait(
    harness: &mut Harness<Headless>,
    target: Head<Commit>,
    local_path: &str,
    upstream: &str,
    source_path: Option<&str>,
    follow: bool,
) -> Result<aethereal_bloomery_views::LinkUpdated, Unheard> {
    use aethereal_bloomery_tree::TreePath;
    use aethereal_bloomery_views::LinkBranch;

    let tp = |raw: &str| TreePath::parse(raw).unwrap_or_else(|error| panic!("valid path {raw}: {error}"));
    let updated = call(
        harness,
        &LinkBranch {
            branch: Str::copy_str(target.symbol().as_str()),
            local_path: tp(local_path),
            head: Str::copy_str(upstream),
            source_path: source_path.map(tp),
            follow,
            owned_branch: None,
        },
    )?
    .unwrap_or_else(|why| panic!("link {local_path}: {why}"));
    listed(harness, |snap| snap.get(target.symbol()).is_some_and(|head| head.commit == updated.commit))?;

    Ok(updated)
}

/// Returns `links`'s reported status for `path`.
#[cfg(feature = "bundled")]
fn link_status_of(links: &aethereal_bloomery_views::BranchLinks, path: &str) -> aethereal_bloomery_views::LinkStatus {
    links.links.iter().find(|item| item.local_path.as_str() == path).expect("link present").status
}

/// Verifies transparent read-through of `path` and `ReadOnlyLink` refusal on writes inside `link_path`.
#[cfg(feature = "bundled")]
fn assert_link_read_and_write_fence(
    harness: &mut Harness<Headless>,
    tree: Ref<Tree>,
    file_path: &str,
    link_path: &str,
    upstream_head: Symbol,
    expected_bytes: &[u8],
) -> Result<(), Unheard> {
    use aethereal_bloomery_tree::{TreeError, TreePath, lookup, write};

    let file = TreePath::parse(file_path).expect("valid file path");
    let link = TreePath::parse(link_path).expect("valid link path");
    let mut store = read_tree_into_memory(harness, tree)?;
    let blob_ref = lookup(&store, tree, &file)
        .expect("transparent lookup")
        .expect("file exists")
        .readable_blob()
        .expect("entry is blob");
    assert_eq!(read_journal_blob(harness, blob_ref)?, expected_bytes);

    let refused = write(&mut store, tree, &file, Node::File(blob_ref));
    assert_eq!(refused, Err(TreeError::read_only_link(file, link, upstream_head)));
    assert_eq!(
        format!("{}", refused.expect_err("write inside link refused")),
        format!("path '{file_path}' is inside read-only link '{link_path}' from '{upstream_head}'")
    );

    Ok(())
}

/// Commits one revision of `project/character-atelier` with configurable shader and scratch notes bytes.
#[cfg(feature = "bundled")]
fn commit_atelier_revision(
    harness: &mut Harness<Headless>,
    atelier: Head<Commit>,
    parent: Option<Ref<Commit>>,
    shader: &[u8],
    notes: &[u8],
) -> Result<Ref<Commit>, Unheard> {
    let (commit_ref, _) = commit_project_files(
        harness,
        atelier,
        parent,
        &[
            ("exports/wren/wren.sculpt", b"wren-mesh-v1"),
            ("exports/wren/shader.wgsl", shader),
            ("exports/hero.sculpt", b"hero-mesh-v1"),
            ("scratch/notes.md", notes),
        ],
    )?;

    Ok(commit_ref)
}

#[test]
#[cfg(feature = "bundled")]
#[allow(clippy::too_many_lines, reason = "one journal followed end to end, each step on the state the last left")]
fn cross_branch_links_end_to_end_across_two_projects() -> Result<(), Unheard> {
    // End-to-end two-project Studio Arc S1 test (`project/character-atelier` -> `project/world-director`).
    use aethereal_bloomery_tree::{LinkTarget, TreePath};
    use aethereal_bloomery_views::{LinkStatus, ListLinks, SyncLink, UnlinkBranch};

    let dir = Dir::new("cross-branch-links");
    let mut harness = engine(&dir, SabiSeedSettings::default())?;
    let _ = deploy_and_stage_app(&mut harness)?;

    let atelier = Head::<Commit>::new(Symbol::new("project/character-atelier"));
    let world = Head::<Commit>::new(Symbol::new("project/world-director"));
    let world_name = Str::from_static("project/world-director");
    let tp = |raw: &str| TreePath::parse(raw).unwrap_or_else(|error| panic!("valid path {raw}: {error}"));

    let atelier_c1 = commit_atelier_revision(&mut harness, atelier, None, b"fn fs_main() { /* v1 */ }", b"draft 1")?;
    let _ = commit_project_files(&mut harness, world, None, &[("src/world.rs", b"pub fn run() {}")])?;

    let linked_wren = mount_link_and_wait(
        &mut harness,
        world,
        "assets/wren",
        "project/character-atelier",
        Some("exports/wren"),
        true,
    )?;
    let linked_hero = mount_link_and_wait(
        &mut harness,
        world,
        "assets/hero.sculpt",
        "project/character-atelier",
        Some("exports/hero.sculpt"),
        false,
    )?;
    let linked_whole =
        mount_link_and_wait(&mut harness, world, "vendor/atelier", "project/character-atelier", None, false)?;
    assert!(linked_wren.changed && matches!(linked_wren.link.target, LinkTarget::Tree(_)));
    assert!(linked_hero.changed && matches!(linked_hero.link.target, LinkTarget::Blob(_)));

    let initial = call(&mut harness, &ListLinks { branch: world_name.clone() })?
        .unwrap_or_else(|why| panic!("list_links: {why}"));
    assert_eq!(initial.links.len(), 3);
    assert!(initial.links.iter().all(|item| item.status == LinkStatus::UpToDate));

    assert_link_read_and_write_fence(
        &mut harness,
        linked_whole.tree,
        "assets/wren/shader.wgsl",
        "assets/wren",
        atelier.symbol(),
        b"fn fs_main() { /* v1 */ }",
    )?;

    let atelier_c2 = commit_atelier_revision(
        &mut harness,
        atelier,
        Some(atelier_c1),
        b"fn fs_main() { /* v1 */ }",
        b"draft 2 - unrelated",
    )?;
    let after_unrelated = call(&mut harness, &ListLinks { branch: world_name.clone() })?
        .unwrap_or_else(|why| panic!("list_links: {why}"));
    assert_eq!(link_status_of(&after_unrelated, "assets/wren"), LinkStatus::UpToDate);
    assert_eq!(link_status_of(&after_unrelated, "assets/hero.sculpt"), LinkStatus::UpToDate);
    assert!(matches!(link_status_of(&after_unrelated, "vendor/atelier"), LinkStatus::UpdateAvailable { .. }));

    let noop = call(
        &mut harness,
        &SyncLink { branch: world_name.clone(), local_path: None, follow_only: true, owned_branch: None },
    )?
    .unwrap_or_else(|why| panic!("noop sync: {why}"));
    assert!(!noop.changed && noop.commit == linked_whole.commit && noop.unchanged == vec![tp("assets/wren")]);

    let _ = commit_atelier_revision(
        &mut harness,
        atelier,
        Some(atelier_c2),
        b"fn fs_main() { /* v2 */ }",
        b"draft 2 - unrelated",
    )?;
    let after_real = call(&mut harness, &ListLinks { branch: world_name.clone() })?
        .unwrap_or_else(|why| panic!("list_links: {why}"));
    assert!(matches!(link_status_of(&after_real, "assets/wren"), LinkStatus::UpdateAvailable { .. }));

    let synced_follow = call(
        &mut harness,
        &SyncLink { branch: world_name.clone(), local_path: None, follow_only: true, owned_branch: None },
    )?
    .unwrap_or_else(|why| panic!("sync followed: {why}"));
    assert!(synced_follow.changed && synced_follow.updated.len() == 1);
    assert_eq!(synced_follow.updated[0].local_path, tp("assets/wren"));
    listed(&mut harness, |snap| snap.get(world.symbol()).is_some_and(|head| head.commit == synced_follow.commit))?;

    assert_link_read_and_write_fence(
        &mut harness,
        synced_follow.tree,
        "assets/wren/shader.wgsl",
        "assets/wren",
        atelier.symbol(),
        b"fn fs_main() { /* v2 */ }",
    )?;

    let synced_pinned = call(
        &mut harness,
        &SyncLink {
            branch: world_name.clone(),
            local_path: Some(tp("vendor/atelier")),
            follow_only: false,
            owned_branch: None,
        },
    )?
    .unwrap_or_else(|why| panic!("sync pinned: {why}"));
    assert!(synced_pinned.changed && synced_pinned.updated.len() == 1);
    listed(&mut harness, |snap| snap.get(world.symbol()).is_some_and(|head| head.commit == synced_pinned.commit))?;

    let unlinked = call(
        &mut harness,
        &UnlinkBranch { branch: world_name.clone(), local_path: tp("assets/hero.sculpt"), owned_branch: None },
    )?
    .unwrap_or_else(|why| panic!("unlink: {why}"));
    assert_eq!(unlinked.local_path, tp("assets/hero.sculpt"));
    listed(&mut harness, |snap| snap.get(world.symbol()).is_some_and(|head| head.commit == unlinked.commit))?;

    let final_links =
        call(&mut harness, &ListLinks { branch: world_name })?.unwrap_or_else(|why| panic!("final list_links: {why}"));
    assert_eq!(final_links.links.len(), 2);
    assert!(final_links.links.iter().all(|item| item.status == LinkStatus::UpToDate));

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
#[allow(clippy::too_many_lines, reason = "one journal asked for every write an owned branch allows and refuses")]
fn source_tools_enforces_actor_owned_branch_isolation() -> Result<(), Unheard> {
    use aethereal_bloomery_tree::TreePath;
    use aethereal_bloomery_views::{LinkBranch, OwnedBranch, SyncLink, UnlinkBranch};

    // Catches host SourceTools allowing an agent to mutate engine/main, project/*, another agent's branch, any
    // arbitrary static branch, or create unowned branches, while still allowing mutations on its own branch and
    // read-only cross-branch links/merges into its own branch (Bloomery ADR-0001).
    let dir = Dir::new("owned-branch-isolation");
    let mut harness = engine(&dir, SabiSeedSettings::default())?;
    let _ = deploy_and_stage_app(&mut harness)?;

    let p1 = Head::<Commit>::new(Symbol::new("project/1"));
    let p2 = Head::<Commit>::new(Symbol::new("project/2"));
    let agent1 = Head::<Commit>::new(Symbol::new("branch/desk-agent-1"));
    let agent2 = Head::<Commit>::new(Symbol::new("branch/desk-agent-2"));
    let static_branch = Head::<Commit>::new(Symbol::new("branch/wren"));
    let (p1_commit, _) = commit_project_files(&mut harness, p1, None, &[("src/app.rs", b"pub fn p1() {}")])?;
    let _ = commit_project_files(&mut harness, p2, None, &[("exports/wren.sculpt", b"SCULPT")])?;
    let _ =
        commit_project_files(&mut harness, agent1, Some(p1_commit), &[("src/app.rs", b"pub fn p1() { /* edit */ }")])?;
    let _ = commit_project_files(
        &mut harness,
        agent2,
        Some(p1_commit),
        &[("src/app.rs", b"pub fn p1() {}"), ("src/other.rs", b"pub fn p2() {}")],
    )?;
    let _ = commit_project_files(&mut harness, static_branch, None, &[("README.md", b"wren")])?;

    let heads = listed(&mut harness, |snap| {
        snap.get(p1.symbol()).is_some()
            && snap.get(p2.symbol()).is_some()
            && snap.get(agent1.symbol()).is_some()
            && snap.get(agent2.symbol()).is_some()
            && snap.get(static_branch.symbol()).is_some()
    })?;
    let agent1_tree = heads.get(agent1.symbol()).expect("agent1 head").tree;
    let agent1_owned = Some(OwnedBranch::new(agent1.symbol(), p1.symbol()));

    // 1. Agent 1 ALLOWS committing to its own branch and REFUSES every other branch regardless of name.
    assert!(
        call(
            &mut harness,
            &CommitWorkspace {
                branch: text!("branch/desk-agent-1"),
                tree: agent1_tree,
                message: text!("own branch ok"),
                owned_branch: agent1_owned,
            },
        )?
        .is_ok()
    );
    for forbidden in ["engine/main", "project/1", "project/2", "branch/desk-agent-2", "branch/wren"] {
        let refused = call(
            &mut harness,
            &CommitWorkspace {
                branch: Str::from_static(forbidden),
                tree: agent1_tree,
                message: text!("foreign branch commit"),
                owned_branch: agent1_owned,
            },
        )?;
        assert!(refused.is_err(), "Agent 1 CommitWorkspace to `{forbidden}` must be refused");
    }

    // 2. Agent 1 cannot mint arbitrary unowned branches via CreateBranch.
    for name in ["scratch", "project-1-exp"] {
        assert!(
            call(
                &mut harness,
                &CreateBranch { name: Str::from_static(name), from: text!("project/1"), owned_branch: agent1_owned },
            )?
            .is_err(),
            "Agent 1 CreateBranch `{name}` must be refused",
        );
    }

    // 3. Agent 1 ALLOWS MergeBranch INTO its own branch (e.g. integrating peer work) and REFUSES merging into any
    //    other branch (engine/main, project/1, project/2, branch/desk-agent-2).
    for forbidden in ["engine/main", "project/1", "project/2", "branch/desk-agent-2"] {
        assert!(
            call(
                &mut harness,
                &MergeBranch {
                    from: text!("branch/desk-agent-1"),
                    into: Str::from_static(forbidden),
                    owned_branch: agent1_owned,
                    resolutions: Vec::new(),
                    conflict_policy: MergeConflictPolicy::Refuse,
                },
            )?
            .is_err(),
            "Agent 1 MergeBranch into `{forbidden}` must be refused",
        );
    }
    assert!(
        call(
            &mut harness,
            &MergeBranch {
                from: text!("branch/desk-agent-2"),
                into: text!("branch/desk-agent-1"),
                owned_branch: agent1_owned,
                resolutions: Vec::new(),
                conflict_policy: MergeConflictPolicy::Refuse,
            },
        )?
        .is_ok()
    );

    // 4. Agent 1 ALLOWS mounting/syncing/unlinking read-only BranchLinks FROM project/2 ONTO its own branch,
    //    and REFUSES LinkBranch / SyncLink / UnlinkBranch targeting any branch it does not own.
    let tp = |raw: &str| TreePath::parse(raw).expect("valid tree path");
    assert!(
        call(
            &mut harness,
            &LinkBranch {
                branch: text!("branch/desk-agent-1"),
                local_path: tp("assets/wren.sculpt"),
                head: text!("project/2"),
                source_path: Some(tp("exports/wren.sculpt")),
                follow: true,
                owned_branch: agent1_owned,
            },
        )?
        .is_ok()
    );
    for forbidden in ["project/1", "project/2", "branch/desk-agent-2"] {
        assert!(
            call(
                &mut harness,
                &LinkBranch {
                    branch: Str::from_static(forbidden),
                    local_path: tp("assets/stolen.rs"),
                    head: text!("project/1"),
                    source_path: Some(tp("src/app.rs")),
                    follow: false,
                    owned_branch: agent1_owned,
                },
            )?
            .is_err(),
            "Agent 1 LinkBranch onto `{forbidden}` must be refused",
        );
        assert!(
            call(
                &mut harness,
                &SyncLink {
                    branch: Str::from_static(forbidden),
                    local_path: None,
                    follow_only: false,
                    owned_branch: agent1_owned,
                },
            )?
            .is_err(),
            "Agent 1 SyncLink onto `{forbidden}` must be refused",
        );
        assert!(
            call(
                &mut harness,
                &UnlinkBranch {
                    branch: Str::from_static(forbidden),
                    local_path: tp("assets/wren.sculpt"),
                    owned_branch: agent1_owned,
                },
            )?
            .is_err(),
            "Agent 1 UnlinkBranch onto `{forbidden}` must be refused",
        );
    }
    assert!(
        call(
            &mut harness,
            &SyncLink {
                branch: text!("branch/desk-agent-1"),
                local_path: None,
                follow_only: false,
                owned_branch: agent1_owned,
            },
        )?
        .is_ok()
    );
    assert!(
        call(
            &mut harness,
            &UnlinkBranch {
                branch: text!("branch/desk-agent-1"),
                local_path: tp("assets/wren.sculpt"),
                owned_branch: agent1_owned,
            },
        )?
        .is_ok()
    );

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn publish_build_updates_active_stages_head_and_preserves_existing_bundles() -> Result<(), Unheard> {
    // Catches `SourceTools::publish_build` dropping `bloomery.stages` modules from `stages/active`, failing to
    // preserve previously deployed `StageSet` entries, or failing to update `ACTIVE_STAGES` atomically with
    // `BuildDeployed` (Bloomery ADR-0003).
    use crate::runtime::release::bundled_pong_wasm;
    use aethereal_bloomery_journal::{EntriesRead, Entry, HeadMoved, ReadArtifact, ReadEntries};
    use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
    use aethereal_data::{Budget, FixedStr, from_bytes};

    let dir = Dir::new("deploy-stage-set");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { main, tree, .. } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;

    // Seed an existing `StageSet` entry at `ACTIVE_STAGES` to prove `publish_build` merges rather than clobbers.
    let existing_key = FixedStr::<64>::try_from("existing-stage").expect("existing key");
    let mut seed_batch = Batch::new();
    let existing_blob = seed_batch.stage(&Blob(b"existing-stage-wasm".to_vec()))?;
    let mut initial_set = StageSet::default();
    initial_set.bundles.insert(existing_key, existing_blob);
    let initial_set_ref = seed_batch.stage(&initial_set)?;
    seed_batch.event(&ACTIVE_STAGES.move_to(initial_set_ref).into_event(), Cause::Seed)?;
    commit(&mut harness, &seed_batch)?;

    // Build and deploy the real compiled `Pong` `.wasm` (which embeds `bloomery.stages`).
    let pong_wasm = bundled_pong_wasm().expect("bundled pong wasm");
    link_into_place(&mut harness, pong_wasm)?;
    let (build, status) = built(&mut harness, tree, app_graph())?;
    let BuildStatus::Completed { wasm: pong_ref, .. } = status else {
        panic!("expected completed build, got {status:?}");
    };
    deploy(&mut harness, at(MAIN_SOURCE), &[build], false)?.unwrap_or_else(|why| panic!("stage build deploys: {why}"));

    // Scan journal entries for the latest `ACTIVE_STAGES` head move and read its `StageSet` artifact.
    let journal = harness.root::<Journal>();
    let asked_entries = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 1024 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked_entries)? else {
        panic!("journal ReadEntries must answer");
    };
    let entry_bytes = harness.read(&entries).expect("read entries").to_vec();
    let mut budget = Budget::new(entry_bytes.len().saturating_mul(4).max(1 << 20));
    let log: Vec<Entry> = from_bytes(&entry_bytes, &mut budget).expect("decode entries");
    let empty_schemas = BTreeMap::new();
    let mut latest_stages = None;
    for entry in &log {
        let _ = entry.dispatch(&empty_schemas).on(|moved: HeadMoved| {
            if moved.symbol == ACTIVE_STAGES.symbol() {
                if let Some(stage_set_ref) = moved.to.typed::<StageSet>() {
                    latest_stages = Some(stage_set_ref);
                }
            }
        });
    }
    let latest_stages = latest_stages.expect("ACTIVE_STAGES head must be moved by publish_build");
    assert_ne!(latest_stages, initial_set_ref, "ACTIVE_STAGES must advance past the seeded StageSet");

    let asked_art = harness.ask(journal, &ReadArtifact { digest: latest_stages.digest() })?;
    let payload = match harness.answer(asked_art)? {
        Answered::Yes(aethereal_bloomery_journal::ArtifactRead::Found { payload, .. }) => payload,
        _ => panic!("updated StageSet artifact must be readable"),
    };
    let payload_bytes = harness.read(&payload).expect("read StageSet payload").to_vec();
    let mut sb = Budget::new(payload_bytes.len().saturating_mul(4).max(1 << 16));
    let updated: StageSet = from_bytes(&payload_bytes, &mut sb).expect("decode updated StageSet");
    let app_key = FixedStr::<64>::try_from("app").expect("app key");
    assert_eq!(updated.bundles.get(&existing_key).copied(), Some(existing_blob));
    assert_eq!(updated.bundles.get(&app_key).copied(), Some(pong_ref));
    let _ = main;
    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn a_promotion_asked_beside_a_merge_leaves_the_merge_in_main() -> Result<(), Unheard> {
    // Catches a promotion recorded from the `engine/main` its commit's history was read against, dropping a merge that
    // landed while the library published its modules.
    use crate::runtime::release::bundled_pong_wasm;

    let dir = Dir::new("promotes_beside_a_merge");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { main, tree } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;
    link_into_place(&mut harness, bundled_pong_wasm().unwrap_or_else(|| panic!("pong is built in")))?;
    let (build, _) = built(&mut harness, tree, app_graph())?;
    let (left, _) = advance(&mut harness, branch("left"), &[("a.rs", b"a, left")], main)?;

    let promotion = PublishBuild { target: DeployTarget::Commit(main), builds: vec![build], promote: true };
    let merge = MergeBranch {
        from: text!("branch/left"),
        into: text!("engine/main"),
        owned_branch: None,
        resolutions: Vec::new(),
        conflict_policy: MergeConflictPolicy::Refuse,
    };
    let promoting = ask_tool(&mut harness, &promotion)?;
    let merging = ask_tool(&mut harness, &merge)?;
    let promoted = told::<PublishBuild>(&mut harness, promoting)?;
    told::<MergeBranch>(&mut harness, merging)?.unwrap_or_else(|why| panic!("the merge lands: {why}"));

    assert!(promoted.is_err(), "the promotion is refused, not answered as done: {promoted:?}");
    assert!(main_history(&mut harness)?.contains(&left), "`engine/main` holds the merge");

    Ok(())
}

#[test]
fn build_query_completed_for_tree_returns_matching_cached_build_and_ignores_other_trees_or_failures() {
    // Catches `BuildQuery::CompletedForTree` missing `-`/`_` crate normalization, returning failed/running builds, or
    // matching the wrong tree hash.
    let mut run = ViewRun::new::<BuildView>();
    let mut tree_a_batch = Batch::new();
    let tree_a = tree_a_batch.stage(&Tree::empty()).expect("stage tree_a");
    let mut tree_b_entries = BTreeMap::new();
    let b_blob = blob(b"tree-b-content");
    tree_b_entries.insert(
        aethereal_bloomery_tree::Name::parse("file.txt").expect("segment"),
        aethereal_bloomery_tree::Node::File(b_blob),
    );
    let tree_b = tree_a_batch.stage(&Tree { entries: tree_b_entries }).expect("stage tree_b");

    let mut req_a = request("aethereal-bloomery-agents");
    req_a.tree = tree_a;
    let mut b1 = Batch::new();
    assert_eq!(b1.event(&req_a, Cause::Seed), Ok(()));
    assert_eq!(run.fold_batch(entries(b1, 1)), ViewFoldStep::Done);
    let build_a = Seq::new(1);

    // Still running -> CompletedForTree must return empty.
    let while_running =
        ask(&run, &BuildQuery::CompletedForTree { tree: tree_a, target: text!("aethereal_bloomery_agents") });
    assert!(while_running.ended.is_empty(), "running build must not be returned as cached hit");

    let mut b2 = Batch::new();
    assert_eq!(
        b2.event(
            &BuildCompleted {
                build: build_a,
                target: text!("aethereal-bloomery-agents"),
                wasm: blob(b"wasm-a"),
                diagnostics: Str::empty(),
                cached_steps: 1,
                ran_steps: 2,
            },
            Cause::Entry(build_a),
        ),
        Ok(()),
    );
    let mut req_b = request("aethereal-bloomery-agents");
    req_b.tree = tree_b;
    assert_eq!(b2.event(&req_b, Cause::Seed), Ok(()));
    let build_b = Seq::new(3);
    assert_eq!(
        b2.event(
            &BuildFailed {
                build: build_b,
                target: text!("aethereal-bloomery-agents"),
                failed_crate: text!("aethereal-bloomery-agents"),
                detail: text!("compile error"),
                diagnostics: Str::empty(),
            },
            Cause::Entry(build_b),
        ),
        Ok(()),
    );
    assert_eq!(run.fold_batch(entries(b2, 2)), ViewFoldStep::Done);

    // Querying tree_a with underscore-normalized target returns build_a!
    let hit = ask(&run, &BuildQuery::CompletedForTree { tree: tree_a, target: text!("aethereal_bloomery_agents") });
    assert_eq!(hit.ended.len(), 1);
    assert_eq!(hit.ended[0].build, build_a);
    assert_eq!(hit.ended[0].tree(), tree_a);

    // Querying tree_b (only failed) or another crate on tree_a returns empty.
    let miss_b = ask(&run, &BuildQuery::CompletedForTree { tree: tree_b, target: text!("aethereal-bloomery-agents") });
    assert!(miss_b.ended.is_empty());
    let miss_crate = ask(&run, &BuildQuery::CompletedForTree { tree: tree_a, target: text!("other-crate") });
    assert!(miss_crate.ended.is_empty());
}

#[cfg(feature = "bundled")]
fn read_journal_log(harness: &mut Harness<Headless>) -> Result<Vec<aethereal_bloomery_journal::Entry>, Unheard> {
    use aethereal_bloomery_journal::{EntriesRead, Entry, ReadEntries};
    use aethereal_data::{Budget, from_bytes};

    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 4096 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked)? else {
        panic!("journal ReadEntries must answer");
    };
    let bytes = harness.read(&entries).expect("read entries").to_vec();
    let mut budget = Budget::new(bytes.len().saturating_mul(4).max(1 << 20));

    Ok(from_bytes::<Vec<Entry>>(&bytes, &mut budget).expect("decode journal entries"))
}

#[cfg(feature = "bundled")]
fn read_typed_artifact<T: Plain>(harness: &mut Harness<Headless>, reference: Ref<T>) -> Result<T, Unheard> {
    use aethereal_bloomery_journal::{ArtifactRead, ReadArtifact};
    use aethereal_data::{Budget, from_bytes};

    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
        panic!("artifact {} must be readable", reference.digest());
    };
    let bytes = harness.read(&payload).expect("read artifact payload").to_vec();
    let mut budget = Budget::new(bytes.len().saturating_mul(4).max(1 << 16));

    Ok(from_bytes::<T>(&bytes, &mut budget).expect("decode artifact"))
}

#[cfg(feature = "bundled")]
fn target_graph(target: &'static str) -> BuildGraph {
    let mut graph = app_graph();
    let name = Str::from_static(target);
    graph.target = name.clone();
    graph.crates[0].name = name;
    graph
}

#[cfg(feature = "bundled")]
fn rebuilt_wasm(module: &[u8], tag: u8) -> Vec<u8> {
    [module, &[0, 2, 1, tag]].concat()
}

#[cfg(feature = "bundled")]
fn malformed_section_wasm(section_name: &str) -> Vec<u8> {
    let name_bytes = section_name.as_bytes();
    let bad_payload = [0xff_u8, 0xff, 0xff, 0xff];
    let mut section_body = Vec::with_capacity(1 + name_bytes.len() + bad_payload.len());
    section_body.push(u8::try_from(name_bytes.len()).expect("short section name"));
    section_body.extend_from_slice(name_bytes);
    section_body.extend_from_slice(&bad_payload);

    let mut wasm = b"\0asm\x01\0\0\0".to_vec();
    wasm.push(0);
    wasm.push(u8::try_from(section_body.len()).expect("short custom section"));
    wasm.extend_from_slice(&section_body);
    wasm
}

#[test]
#[cfg(feature = "bundled")]
fn publish_build_updates_active_agents_head_and_preserves_existing_bundles() -> Result<(), Unheard> {
    // Catches `SourceTools::publish_build` omitting `bloomery.agents` modules from `agents/active`, clobbering
    // previously deployed `AgentSet` entries, or skipping `Library::PublishBytes` for actor-declaring agent bundles.
    use crate::runtime::release::bundled_agents_wasm;
    use aethereal_bloomery_agent::{ACTIVE_AGENTS, AgentSet};
    use aethereal_bloomery_journal::HeadMoved;
    use aethereal_data::FixedStr;

    let dir = Dir::new("deploy-agent-set");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { tree, .. } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;

    let existing_key = FixedStr::<64>::try_from("existing-agent").expect("existing key");
    let mut seed_batch = Batch::new();
    let existing_blob = seed_batch.stage(&Blob(b"existing-agent-wasm".to_vec()))?;
    let mut initial_set = AgentSet::default();
    initial_set.bundles.insert(existing_key, existing_blob);
    let initial_set_ref = seed_batch.stage(&initial_set)?;
    seed_batch.event(&ACTIVE_AGENTS.move_to(initial_set_ref).into_event(), Cause::Seed)?;
    commit(&mut harness, &seed_batch)?;

    let agents_wasm = bundled_agents_wasm().expect("bundled agents wasm");
    link_into_place(&mut harness, agents_wasm)?;
    let (build, status) = built(&mut harness, tree, target_graph("aethereal-bloomery-agents"))?;
    let BuildStatus::Completed { wasm: agents_ref, .. } = status else {
        panic!("expected completed build, got {status:?}");
    };
    let published = deploy(&mut harness, at(MAIN_SOURCE), &[build], false)?
        .unwrap_or_else(|why| panic!("agent build deploys: {why}"));
    assert!(published.publish > 0, "agent module must publish to Library");
    assert!(!published.kinds.is_empty(), "agent module must report exported actor kinds");

    let log = read_journal_log(&mut harness)?;
    let empty_schemas = BTreeMap::new();
    let mut latest_agents = None;
    for entry in &log {
        let _ = entry.dispatch(&empty_schemas).on(|moved: HeadMoved| {
            if moved.symbol == ACTIVE_AGENTS.symbol() {
                if let Some(agent_set_ref) = moved.to.typed::<AgentSet>() {
                    latest_agents = Some(agent_set_ref);
                }
            }
        });
    }
    let latest_agents = latest_agents.expect("ACTIVE_AGENTS head must be moved by publish_build");
    assert_ne!(latest_agents, initial_set_ref, "ACTIVE_AGENTS must advance past the seeded AgentSet");

    let updated = read_typed_artifact(&mut harness, latest_agents)?;
    let target_key = FixedStr::<64>::try_from("aethereal-bloomery-agents").expect("target key");
    assert_eq!(updated.bundles.get(&existing_key).copied(), Some(existing_blob));
    assert_eq!(updated.bundles.get(&target_key).copied(), Some(agents_ref));

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn publish_build_routes_pure_views_reactors_and_programs_bundles_without_library_publish() -> Result<(), Unheard> {
    // Catches `SourceTools::publish_build` sending pure `bloomery.views`, `bloomery.reactors`, or `bloomery.programs`
    // bundles to `Library::PublishBytes` (failing with `MakesNothing`), dropping reactor configs, or failing to
    // atomically advance `ACTIVE_REACTORS`, `RELEASE_HEAD`, and emit `ProgramBundleUpgraded`.
    use crate::runtime::release::{
        TREE_PROGRAMS_KEY, bundled_programs_wasm, bundled_reactors_wasm, bundled_views_wasm,
    };
    use aethereal_bloomery_journal::HeadMoved;
    use aethereal_bloomery_llm::ProgramBundleUpgraded;
    use aethereal_bloomery_reactor::{ReactorRef, read_reactor_manifest, read_view_manifest};
    use aethereal_data::FixedStr;

    let dir = Dir::new("deploy-pure-bundles");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { main, tree } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;

    let views_wasm = bundled_views_wasm().expect("bundled views wasm");
    let reactors_wasm = bundled_reactors_wasm().expect("bundled reactors wasm");
    let programs_wasm = bundled_programs_wasm().expect("bundled programs wasm");
    let reactor_manifest = read_reactor_manifest(reactors_wasm).expect("valid bundled reactors manifest");
    let first_reactor_name = reactor_manifest.reactors[0].name;
    let view_manifest = read_view_manifest(views_wasm).expect("valid bundled views manifest");

    let mut init_batch = Batch::new();
    let initial_views_blob = init_batch.stage(&Blob(views_wasm.to_vec()))?;
    let initial_reactors_blob = init_batch.stage(&Blob(reactors_wasm.to_vec()))?;
    let config_blob = init_batch.stage(&Blob(b"preserved-reactor-config".to_vec()))?.erase();
    let old_programs_blob = init_batch.stage(&Blob(b"old-programs-wasm".to_vec()))?;
    let mut initial_set = ReactorSet::default();
    for name in [BuildView::NAME, BranchView::NAME, GenesisView::NAME] {
        initial_set.views.insert(name, ViewRef { bundle: initial_views_blob, name });
    }
    initial_set.reactors.insert(
        first_reactor_name,
        ReactorRef { bundle: initial_reactors_blob, name: first_reactor_name, config: Some(config_blob) },
    );
    let initial_set_ref = init_batch.stage(&initial_set)?;
    let programs_key = FixedStr::<64>::try_from(TREE_PROGRAMS_KEY).expect("programs key");
    let initial_release = Release {
        version: ReleaseVersion::new(0, 1, 0),
        source: main,
        programs: BTreeMap::from([(programs_key, old_programs_blob)]),
        screens: BTreeMap::new(),
        reactors: initial_set_ref,
    };
    let initial_release_ref = init_batch.stage(&initial_release)?;
    init_batch.event(&ACTIVE_REACTORS.move_to(initial_set_ref).into_event(), Cause::Seed)?;
    init_batch.event(&RELEASE_HEAD.move_to(initial_release_ref).into_event(), Cause::Seed)?;
    commit(&mut harness, &init_batch)?;

    // 1. Pure `bloomery.views` bundle skips Library and updates ACTIVE_REACTORS + RELEASE_HEAD.
    let new_views_bytes = rebuilt_wasm(views_wasm, b'v');
    link_into_place(&mut harness, &new_views_bytes)?;
    let (views_build, views_status) = built(&mut harness, tree, target_graph("aethereal-bloomery-views"))?;
    let BuildStatus::Completed { wasm: views_ref, .. } = views_status else {
        panic!("expected completed views build, got {views_status:?}");
    };
    let views_published = deploy(&mut harness, at(MAIN_SOURCE), &[views_build], false)?
        .unwrap_or_else(|why| panic!("pure views bundle deploys without MakesNothing: {why}"));
    assert_eq!(views_published.publish, 0, "pure views bundle must skip Library::PublishBytes");
    assert!(views_published.kinds.is_empty(), "pure views bundle exports no actor kinds");

    let log = read_journal_log(&mut harness)?;
    let empty_schemas = BTreeMap::new();
    let mut latest_reactors = None;
    let mut latest_release = None;
    for entry in &log {
        let _ = entry.dispatch(&empty_schemas).on(|moved: HeadMoved| {
            if moved.symbol == ACTIVE_REACTORS.symbol() {
                if let Some(set_ref) = moved.to.typed::<ReactorSet>() {
                    latest_reactors = Some(set_ref);
                }
            } else if moved.symbol == RELEASE_HEAD.symbol() {
                if let Some(release_ref) = moved.to.typed::<Release>() {
                    latest_release = Some(release_ref);
                }
            }
        });
    }
    let after_views_set_ref = latest_reactors.expect("ACTIVE_REACTORS advanced");
    let after_views_release_ref = latest_release.expect("RELEASE_HEAD advanced");
    assert_ne!(after_views_set_ref, initial_set_ref);
    let after_views_set = read_typed_artifact(&mut harness, after_views_set_ref)?;
    let after_views_release = read_typed_artifact(&mut harness, after_views_release_ref)?;
    assert_eq!(after_views_release.reactors, after_views_set_ref);
    for view in &view_manifest.views {
        assert_eq!(after_views_set.views.get(&view.name).map(|entry| entry.bundle), Some(views_ref));
    }

    // 2. Pure `bloomery.reactors` bundle skips Library, updates ACTIVE_REACTORS + RELEASE_HEAD, and preserves config.
    let new_reactors_bytes = rebuilt_wasm(reactors_wasm, b'r');
    link_into_place(&mut harness, &new_reactors_bytes)?;
    let (reactors_build, reactors_status) = built(&mut harness, tree, target_graph("aethereal-bloomery-reactors"))?;
    let BuildStatus::Completed { wasm: reactors_ref, .. } = reactors_status else {
        panic!("expected completed reactors build, got {reactors_status:?}");
    };
    let reactors_published = deploy(&mut harness, at(MAIN_SOURCE), &[reactors_build], false)?
        .unwrap_or_else(|why| panic!("pure reactors bundle deploys: {why}"));
    assert_eq!(reactors_published.publish, 0);
    assert!(reactors_published.kinds.is_empty());

    let log = read_journal_log(&mut harness)?;
    let mut latest_reactors = None;
    let mut latest_release = None;
    for entry in &log {
        let _ = entry.dispatch(&empty_schemas).on(|moved: HeadMoved| {
            if moved.symbol == ACTIVE_REACTORS.symbol() {
                if let Some(set_ref) = moved.to.typed::<ReactorSet>() {
                    latest_reactors = Some(set_ref);
                }
            } else if moved.symbol == RELEASE_HEAD.symbol() {
                if let Some(release_ref) = moved.to.typed::<Release>() {
                    latest_release = Some(release_ref);
                }
            }
        });
    }
    let after_reactors_set_ref = latest_reactors.expect("ACTIVE_REACTORS advanced for reactors");
    let after_reactors_release_ref = latest_release.expect("RELEASE_HEAD advanced for reactors");
    assert_ne!(after_reactors_set_ref, after_views_set_ref);
    let after_reactors_set = read_typed_artifact(&mut harness, after_reactors_set_ref)?;
    let after_reactors_release = read_typed_artifact(&mut harness, after_reactors_release_ref)?;
    assert_eq!(after_reactors_release.reactors, after_reactors_set_ref);
    for reactor in &reactor_manifest.reactors {
        assert_eq!(after_reactors_set.reactors.get(&reactor.name).map(|entry| entry.bundle), Some(reactors_ref));
    }
    assert_eq!(
        after_reactors_set.reactors.get(&first_reactor_name).and_then(|entry| entry.config),
        Some(config_blob),
        "existing reactor config must be preserved across PublishBuild"
    );

    // 3. Pure `bloomery.programs` bundle skips Library, updates RELEASE_HEAD::programs["tree"], and emits ProgramBundleUpgraded.
    let new_programs_bytes = rebuilt_wasm(programs_wasm, b'p');
    link_into_place(&mut harness, &new_programs_bytes)?;
    let (programs_build, programs_status) = built(&mut harness, tree, target_graph("aethereal-bloomery-programs"))?;
    let BuildStatus::Completed { wasm: programs_ref, .. } = programs_status else {
        panic!("expected completed programs build, got {programs_status:?}");
    };
    let programs_published = deploy(&mut harness, at(MAIN_SOURCE), &[programs_build], false)?
        .unwrap_or_else(|why| panic!("pure programs bundle deploys: {why}"));
    assert_eq!(programs_published.publish, 0);
    assert!(programs_published.kinds.is_empty());

    let log = read_journal_log(&mut harness)?;
    let mut latest_release = None;
    let mut upgraded_events = Vec::new();
    for entry in &log {
        let _ = entry
            .dispatch(&empty_schemas)
            .on(|moved: HeadMoved| {
                if moved.symbol == RELEASE_HEAD.symbol() {
                    if let Some(release_ref) = moved.to.typed::<Release>() {
                        latest_release = Some(release_ref);
                    }
                }
            })
            .on(|upgraded: ProgramBundleUpgraded| upgraded_events.push(upgraded));
    }
    let after_programs_release_ref = latest_release.expect("RELEASE_HEAD advanced for programs");
    assert_ne!(after_programs_release_ref, after_reactors_release_ref);
    let after_programs_release = read_typed_artifact(&mut harness, after_programs_release_ref)?;
    assert_eq!(after_programs_release.programs.get(&programs_key).copied(), Some(programs_ref));
    assert_eq!(
        upgraded_events,
        vec![ProgramBundleUpgraded { from: old_programs_blob, to: programs_ref }],
        "ProgramBundleUpgraded must record old -> new program bundle transition"
    );

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn publish_build_handles_mixed_actor_and_views_group_atomically() -> Result<(), Unheard> {
    // Catches `SourceTools::publish_build` failing when one deploy group mixes an actor `.wasm` with a pure
    // `bloomery.views` bundle from the same tree (sending the views bundle to Library or dropping ACTIVE_REACTORS).
    use crate::runtime::release::bundled_views_wasm;
    use aethereal_bloomery_journal::HeadMoved;

    let dir = Dir::new("deploy-mixed-group");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { main, tree } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;

    let views_wasm = bundled_views_wasm().expect("bundled views wasm");
    let mut init_batch = Batch::new();
    let initial_views_blob = init_batch.stage(&Blob(views_wasm.to_vec()))?;
    let mut initial_set = ReactorSet::default();
    for name in [BuildView::NAME, BranchView::NAME, GenesisView::NAME] {
        initial_set.views.insert(name, ViewRef { bundle: initial_views_blob, name });
    }
    let initial_set_ref = init_batch.stage(&initial_set)?;
    let initial_release_ref = init_batch.stage(&Release {
        version: ReleaseVersion::new(0, 1, 0),
        source: main,
        programs: BTreeMap::new(),
        screens: BTreeMap::new(),
        reactors: initial_set_ref,
    })?;
    init_batch.event(&ACTIVE_REACTORS.move_to(initial_set_ref).into_event(), Cause::Seed)?;
    init_batch.event(&RELEASE_HEAD.move_to(initial_release_ref).into_event(), Cause::Seed)?;
    commit(&mut harness, &init_batch)?;

    link_into_place(&mut harness, RELOAD)?;
    let (actor_build, _) = built(&mut harness, tree, target_graph("greeter"))?;
    let mixed_views_bytes = rebuilt_wasm(views_wasm, b'm');
    link_into_place(&mut harness, &mixed_views_bytes)?;
    let (views_build, views_status) = built(&mut harness, tree, target_graph("aethereal-bloomery-views"))?;
    let BuildStatus::Completed { wasm: views_ref, .. } = views_status else {
        panic!("expected completed views build, got {views_status:?}");
    };

    let published = deploy(&mut harness, at(MAIN_SOURCE), &[actor_build, views_build], false)?
        .unwrap_or_else(|why| panic!("mixed actor + views group deploys atomically: {why}"));
    assert!(published.publish > 0, "actor module in mixed group must publish to Library");
    assert!(published.kinds.contains(&Greeter::NAME), "Greeter kind must be published: {:?}", published.kinds);
    assert!(harness.host().engine().head(&Greeter::NAME).is_some(), "Greeter must be live in Library");

    let log = read_journal_log(&mut harness)?;
    let empty_schemas = BTreeMap::new();
    let mut latest_reactors = None;
    for entry in &log {
        let _ = entry.dispatch(&empty_schemas).on(|moved: HeadMoved| {
            if moved.symbol == ACTIVE_REACTORS.symbol() {
                if let Some(set_ref) = moved.to.typed::<ReactorSet>() {
                    latest_reactors = Some(set_ref);
                }
            }
        });
    }
    let updated_set_ref = latest_reactors.expect("ACTIVE_REACTORS updated alongside actor deploy");
    let updated_set = read_typed_artifact(&mut harness, updated_set_ref)?;
    assert_eq!(updated_set.views.get(&BuildView::NAME).map(|entry| entry.bundle), Some(views_ref));

    Ok(())
}

#[test]
#[cfg(feature = "bundled")]
fn publish_build_refuses_malformed_bloomery_sections_before_mutating_library_or_journal() -> Result<(), Unheard> {
    // Catches `SourceTools::publish_build` mutating `Library` or advancing journal heads when any module in the
    // deploy group carries a malformed `bloomery.agents`, `bloomery.views`, `bloomery.reactors`, or
    // `bloomery.programs` section.
    let dir = Dir::new("deploy-malformed-sections");
    let mut harness = engine(&dir, dir.seed())?;
    assert!(matches!(seeding(&mut harness)?, SeedOutcome::Seeded { .. }));
    let Source { main, tree } = deploy_and_stage_app(&mut harness)?;
    overview(&mut harness, |snapshot| snapshot.toolchain.is_some() && snapshot.base.is_some())?;

    link_into_place(&mut harness, RELOAD)?;
    let (actor_build, _) = built(&mut harness, tree, target_graph("greeter"))?;

    let cases = [
        ("bloomery.agents", "bad-agents", "bloomery.agents"),
        ("bloomery.views", "bad-views", "invalid views bundle"),
        ("bloomery.reactors", "bad-reactors", "invalid reactors bundle"),
        ("bloomery.programs", "bad-programs", "invalid programs bundle"),
    ];
    for (section, target, expected_reason) in cases {
        let bad_wasm = malformed_section_wasm(section);
        link_into_place(&mut harness, &bad_wasm)?;
        let (bad_build, _) = built(&mut harness, tree, target_graph(target))?;

        let head_before = head(&mut harness)?;
        let refused = deploy(&mut harness, at(MAIN_SOURCE), &[actor_build, bad_build], false)?;
        assert!(
            refused.as_ref().is_err_and(|why| why.contains(expected_reason)),
            "section `{section}` expected refusal containing `{expected_reason}`, got {refused:?}"
        );
        assert_eq!(head(&mut harness)?, head_before, "refused deploy for `{section}` must not append to the journal");
        assert!(
            harness.host().engine().head(&Greeter::NAME).is_none(),
            "refused deploy for `{section}` must not mutate Library"
        );
        assert_eq!(heads(&mut harness)?, (Some(main), Some(main)));
    }

    Ok(())
}

/// Runs `SyncBranchProgram` directly against the live `SourceTools` host actor on `harness`.
#[cfg(feature = "bundled")]
fn run_sync_branch_program(
    harness: &mut Harness<Headless>,
    workspace: Ref<Tree>,
    owned: aethereal_bloomery_views::OwnedBranch,
    from: SyncFrom,
    resolutions: Vec<aethereal_bloomery_tree::ConflictResolution>,
) -> Result<Result<SyncBranchOutput, Str>, Unheard> {
    use aethereal_bloomery_effects::tools::{CallToolRequest, ToolOutcome};
    use aethereal_bloomery_journal::{ArtifactRead, ReadArtifact};
    use aethereal_bloomery_program::{EffectResult, ResumeInput, Run, Step};
    use aethereal_data::{Kind as _, KindId, from_bytes};
    use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, Tools};

    let mut owned_batch = Batch::new();
    let owned_ref = owned_batch.stage(&owned).expect("stage owned_branch");
    let owned_bytes = owned_batch
        .artifacts()
        .iter()
        .find(|a| a.reference().digest() == owned_ref.digest())
        .expect("owned artifact")
        .payload()
        .to_vec();

    let input = SyncBranchInput { tree: workspace, owned_branch: owned_ref, from, resolutions };
    let input_bytes = to_bytes(&input).expect("encode SyncBranchInput");
    let mut input_batch = Batch::new();
    let input_ref = input_batch.stage(&input).expect("stage input");

    let mut run = Run::new();
    let mut step = run.start::<SyncBranchProgram>(input_ref.erase(), &input_bytes);
    loop {
        match step {
            Step::Read(refs) => {
                let mut found = Vec::with_capacity(refs.len());
                for r in refs {
                    if r.digest() == owned_ref.digest() {
                        found.push(Some(owned_bytes.clone()));
                    } else {
                        let journal = harness.root::<Journal>();
                        let asked = harness.ask(journal, &ReadArtifact { digest: r.digest() })?;
                        match harness.answer(asked)? {
                            Answered::Yes(ArtifactRead::Found { payload, .. }) => {
                                found.push(Some(harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default()));
                            }
                            _ => found.push(None),
                        }
                    }
                }
                step = run.resume(ResumeInput::Artifacts(found));
            }
            Step::Effect(request) => {
                let req: CallToolRequest =
                    from_bytes(&request.payload, &mut Budget::new(1 << 20)).expect("CallToolRequest");
                let tools = harness.root::<Tools>();
                let listed = harness.ask(tools, &ListTools)?;
                let Answered::Yes(Sheets { revision, .. }) = harness.answer(listed)? else {
                    panic!("the tools list");
                };
                let input_bytes = harness.put(req.input)?;
                let asked = harness
                    .ask(tools, &CallTool { tool: req.tool, revision, input: input_bytes, caller: Caller::Owner })?;
                let outcome = match harness.answer(asked)? {
                    Answered::Yes(Called::Output(bytes)) => {
                        let out = harness.read(&bytes).map(<[u8]>::to_vec).unwrap_or_default();
                        ToolOutcome::Output(out)
                    }
                    Answered::Yes(Called::Refused(why)) => ToolOutcome::Refused(why),
                    other => panic!("unexpected SourceTools reply: {other:?}"),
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
                let decoded =
                    from_bytes::<SyncBranchOutput>(bytes, &mut Budget::new(1 << 20)).expect("decode SyncBranchOutput");
                return Ok(Ok(decoded));
            }
            Step::Fault(fault) => return Ok(Err(fault)),
        }
    }
}

#[test]
#[cfg(feature = "bundled")]
fn merge_branch_and_sync_branch_handle_fast_forward_dirty_workspace_conflicts_and_resolutions() -> Result<(), Unheard> {
    // Catches `SourceTools::merge_branch` failing to stage WriteText blobs before trees, failing to report structured
    // conflicts without mutating the branch, accepting invalid resolution paths, or `SyncBranchProgram` losing
    // uncommitted workspace edits or failing to rebind `tree` to the merged tree.
    use aethereal_bloomery_journal::{ArtifactRead, ReadArtifact};
    use aethereal_bloomery_tree::{ConflictAction, ConflictResolution, Node, TreePath};
    use aethereal_bloomery_views::OwnedBranch;

    let dir = Dir::new("sync_branch_conflicts");
    let mut harness = engine(&dir, SabiSeedSettings::default())?;
    let Source { main: genesis, .. } = deploy_and_stage_app(&mut harness)?;
    let (base_commit, _) =
        advance(&mut harness, MAIN_SOURCE, &[("a.rs", b"a base"), ("b.rs", b"b base"), ("c.rs", b"c base")], genesis)?;

    // Create agent branch at base_commit.
    let agent_branch = branch("desk-agent-7");
    let created = call(
        &mut harness,
        &CreateBranch { name: text!("desk-agent-7"), from: text!("engine/main"), owned_branch: None },
    )?;
    assert_eq!(created.expect("created").commit, base_commit);
    let owned = OwnedBranch::new(agent_branch.symbol(), MAIN_SOURCE.symbol());

    // 1. Advance engine/main and fast-forward via sync_branch.
    let (main_v2, main_v2_tree) = advance(
        &mut harness,
        MAIN_SOURCE,
        &[("a.rs", b"a main v2"), ("b.rs", b"b base"), ("c.rs", b"c base")],
        base_commit,
    )?;
    let base_tree = read_commit(&mut harness, base_commit)?.tree;
    let ff = run_sync_branch_program(&mut harness, base_tree, owned, SyncFrom::EngineMain, Vec::new())?
        .expect("fast-forward succeeds");
    assert_eq!(ff.status, SyncBranchStatus::FastForward);
    assert_eq!(ff.commit, main_v2);
    assert_eq!(ff.tree, main_v2_tree, "sync_branch returns fast-forwarded tree for workspace rebinding");
    assert!(!ff.workspace_committed);
    assert!(ff.conflicts.is_empty());

    // 2. Dirty workspace edits on agent branch + non-conflicting edit on engine/main -> commits workspace first,
    //    then cleanly 3-way merges into a 2-parent merge commit.
    let (main_v3, _) = advance(
        &mut harness,
        MAIN_SOURCE,
        &[("a.rs", b"a main v2"), ("b.rs", b"b main v3"), ("c.rs", b"c base")],
        main_v2,
    )?;
    let mut dirty_batch = Batch::new();
    let dirty_tree =
        stage_app(&mut dirty_batch, &[("a.rs", b"a main v2"), ("b.rs", b"b base"), ("c.rs", b"c agent dirty")])?;
    dirty_batch.event(&scratch().move_to(dirty_tree).into_event(), Cause::Seed).expect("stage dirty");
    commit(&mut harness, &dirty_batch)?;

    let clean_merge = run_sync_branch_program(&mut harness, dirty_tree, owned, SyncFrom::EngineMain, Vec::new())?
        .expect("dirty workspace commits and merges cleanly");
    assert_eq!(clean_merge.status, SyncBranchStatus::Merged);
    assert!(clean_merge.workspace_committed, "dirty workspace must be committed before merging");
    assert!(clean_merge.conflicts.is_empty());
    let merged_commit = read_commit(&mut harness, clean_merge.commit)?;
    assert_eq!(merged_commit.parents.len(), 2, "3-way merge produces a 2-parent commit");
    assert_eq!(merged_commit.parents[1], main_v3);
    let mut expected_clean = Batch::new();
    let expected_clean_tree =
        stage_app(&mut expected_clean, &[("a.rs", b"a main v2"), ("b.rs", b"b main v3"), ("c.rs", b"c agent dirty")])?;
    assert_eq!(clean_merge.tree, expected_clean_tree);

    // 3. Create conflicting changes on both engine/main and desk-agent-7 across a.rs, b.rs, and c.rs.
    let (main_v4, _) = advance(
        &mut harness,
        MAIN_SOURCE,
        &[("a.rs", b"a main v4"), ("b.rs", b"b main v4"), ("c.rs", b"c main v4")],
        main_v3,
    )?;
    let (agent_conflict_commit, agent_conflict_tree) = advance(
        &mut harness,
        agent_branch,
        &[("a.rs", b"a agent v4"), ("b.rs", b"b agent v4"), ("c.rs", b"c agent v4")],
        clean_merge.commit,
    )?;

    // First sync with empty resolutions reports all 3 conflicts structurally without mutating the branch.
    let conflicted =
        run_sync_branch_program(&mut harness, agent_conflict_tree, owned, SyncFrom::EngineMain, Vec::new())?
            .expect("conflict returns structured SyncBranchOutput");
    assert_eq!(conflicted.status, SyncBranchStatus::Conflicted);
    assert_eq!(conflicted.commit, agent_conflict_commit, "conflicted sync must not move the branch");
    assert_eq!(conflicted.tree, agent_conflict_tree, "conflicted sync keeps workspace tree unchanged");
    assert!(!conflicted.workspace_committed);
    assert!(conflicted.guidance.contains("read_history"));
    assert_eq!(
        conflicted.conflicts,
        vec![
            MergeConflictInfo {
                path: TreePath::parse("app/src/a.rs").expect("path"),
                kind: MergeConflictKind::BothModified,
            },
            MergeConflictInfo {
                path: TreePath::parse("app/src/b.rs").expect("path"),
                kind: MergeConflictKind::BothModified,
            },
            MergeConflictInfo {
                path: TreePath::parse("app/src/c.rs").expect("path"),
                kind: MergeConflictKind::BothModified,
            },
        ]
    );

    // Invalid resolution path is refused cleanly without mutating the branch.
    let bad_res = run_sync_branch_program(
        &mut harness,
        agent_conflict_tree,
        owned,
        SyncFrom::EngineMain,
        vec![ConflictResolution {
            path: TreePath::parse("app/Cargo.toml").expect("path"),
            action: ConflictAction::KeepOurs,
        }],
    )?;
    assert!(bad_res.as_ref().is_err_and(|why| why.contains("did not conflict")), "{bad_res:?}");

    // 4. Resolve all 3 conflicts with KeepOurs, TakeTheirs, and WriteText -> lands 2-parent merge commit and stages
    //    the resolved WriteText blob into the Journal!
    let resolved = run_sync_branch_program(
        &mut harness,
        agent_conflict_tree,
        owned,
        SyncFrom::EngineMain,
        vec![
            ConflictResolution {
                path: TreePath::parse("app/src/a.rs").expect("path"),
                action: ConflictAction::KeepOurs,
            },
            ConflictResolution {
                path: TreePath::parse("app/src/b.rs").expect("path"),
                action: ConflictAction::TakeTheirs,
            },
            ConflictResolution {
                path: TreePath::parse("app/src/c.rs").expect("path"),
                action: ConflictAction::WriteText { content: Str::from_static("c manually merged") },
            },
        ],
    )?
    .expect("resolved sync lands cleanly");
    assert_eq!(resolved.status, SyncBranchStatus::Merged);
    assert!(resolved.conflicts.is_empty());
    let resolved_commit = read_commit(&mut harness, resolved.commit)?;
    assert_eq!(resolved_commit.parents, vec![agent_conflict_commit, main_v4]);

    // Verify every file in the merged tree, including the freshly staged WriteText blob, is readable from the Journal.
    let mut expected_resolved = Batch::new();
    let expected_resolved_tree = stage_app(
        &mut expected_resolved,
        &[("a.rs", b"a agent v4"), ("b.rs", b"b main v4"), ("c.rs", b"c manually merged")],
    )?;
    assert_eq!(resolved.tree, expected_resolved_tree);

    let root_tree = {
        let journal = harness.root::<Journal>();
        let asked = harness.ask(journal, &ReadArtifact { digest: resolved.tree.digest() })?;
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
            panic!("resolved tree readable from journal");
        };
        let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        from_bytes::<Tree>(&bytes, &mut Budget::new(1 << 20)).expect("decode root tree")
    };
    let Some(Node::Directory(app_dir_ref)) = root_tree.get("app") else {
        panic!("app dir present");
    };
    let app_tree = {
        let journal = harness.root::<Journal>();
        let asked = harness.ask(journal, &ReadArtifact { digest: app_dir_ref.digest() })?;
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
            panic!("app dir readable");
        };
        let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        from_bytes::<Tree>(&bytes, &mut Budget::new(1 << 20)).expect("decode app tree")
    };
    let Some(Node::Directory(src_dir_ref)) = app_tree.get("src") else {
        panic!("src dir present");
    };
    let src_tree = {
        let journal = harness.root::<Journal>();
        let asked = harness.ask(journal, &ReadArtifact { digest: src_dir_ref.digest() })?;
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
            panic!("src dir readable");
        };
        let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        from_bytes::<Tree>(&bytes, &mut Budget::new(1 << 20)).expect("decode src tree")
    };
    let Some(Node::File(c_blob_ref)) = src_tree.get("c.rs") else {
        panic!("c.rs file present");
    };
    let journal = harness.root::<Journal>();
    let c_asked = harness.ask(journal, &ReadArtifact { digest: c_blob_ref.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(c_asked)? else {
        panic!("c.rs WriteText blob must be staged in journal");
    };
    let c_bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
    let c_blob = from_bytes::<Blob>(&c_bytes, &mut Budget::new(1 << 20)).expect("decode blob");
    assert_eq!(c_blob.0, b"c manually merged");

    // 5. Direct MergeBranch with owned_branch enforces ownership: refuses merging into engine/main.
    let forbidden = call(
        &mut harness,
        &MergeBranch {
            from: text!("branch/desk-agent-7"),
            into: text!("engine/main"),
            owned_branch: Some(owned),
            resolutions: Vec::new(),
            conflict_policy: MergeConflictPolicy::Report,
        },
    )?;
    assert!(forbidden.is_err(), "agent owned_branch must never merge into engine/main");

    Ok(())
}

#[test]
fn plan_crate_graph_uses_base_sources_digests_when_deployed_lags_behind_main() -> Result<(), Unheard> {
    // Catches `BuildView` + `BuildTools` falling back to a stale `engine/deployed` tree when `BASE_SOURCES` records
    // exact per-crate sidecar digests matching a newer `engine/main` tree, which would falsely mark prebuilt crates
    // (including proc-macros) dirty on unedited guests.
    use aethereal_bloomery_build::{BaseCrateDigest, BaseHealth, BaseSources, DepTarget, PrebuiltLibrary, TestHarness};
    use aethereal_bloomery_tree::{
        BlobRead, BlobWrite, MemoryStore, Node, TreePath, TreeRead, TreeWrite, lookup, write,
    };
    use aethereal_bloomery_views::{BASE_LAYER, BASE_SOURCES};

    let dir = Dir::new("plan-base-sources-digests");
    let mut harness = engine(&dir, SabiSeedSettings::default())?;
    deploy_and_stage_app(&mut harness)?;

    let workspace = b"[workspace]\nmembers = [\"crates/*\", \"apps/*\"]\n";
    let derive_toml = br#"[package]
name = "actor-derive"
edition = "2024"

[lib]
proc-macro = true

[dependencies]
proc-macro2 = "1"
"#;
    let actor_toml = br#"[package]
name = "actor"
edition = "2024"

[dependencies]
actor-derive = { path = "../actor-derive" }
"#;
    let pong_toml = br#"[package]
name = "pong"
edition = "2024"

[dependencies]
actor = { path = "../../crates/actor" }
"#;

    let stage_tree = |batch: &mut Batch, derive_src: &[u8], actor_src: &[u8]| -> (Ref<Tree>, Digest, Digest) {
        let mut store = MemoryStore::new();
        let mut root = store.write_tree(&Tree::empty()).expect("empty tree");
        for (path, bytes) in [
            ("Cargo.toml", workspace.as_slice()),
            ("crates/actor-derive/Cargo.toml", derive_toml.as_slice()),
            ("crates/actor-derive/src/lib.rs", derive_src),
            ("crates/actor/Cargo.toml", actor_toml.as_slice()),
            ("crates/actor/src/lib.rs", actor_src),
            ("apps/pong/Cargo.toml", pong_toml.as_slice()),
            ("apps/pong/src/lib.rs", b"pub fn run() { let _ = actor::v(); }".as_slice()),
        ] {
            let blob = store.write_blob(&Blob(bytes.to_vec())).expect("write blob");
            let parsed = TreePath::parse(path).expect("parse path");
            root = write(&mut store, root, &parsed, Node::File(blob)).expect("write node");
        }
        fn stage_recursive(store: &MemoryStore, tree_ref: Ref<Tree>, batch: &mut Batch) {
            let tree = store.read_tree(tree_ref).expect("read tree");
            for node in tree.entries.values() {
                match node {
                    Node::File(blob_ref) => {
                        let blob = store.read_blob(*blob_ref).expect("read blob");
                        batch.stage(&blob).expect("stage blob");
                    }
                    Node::Directory(sub) => stage_recursive(store, *sub, batch),
                    Node::Executable(_) | Node::Symlink(_) | Node::Link(_) => {}
                }
            }
            batch.stage(&tree).expect("stage tree");
        }
        stage_recursive(&store, root, batch);
        let dir_digest = |path: &str| match lookup(&store, root, &TreePath::parse(path).expect("path")).expect("lookup")
        {
            Some(Node::Directory(sub)) => sub.digest(),
            other => panic!("expected dir at {path}, got {other:?}"),
        };
        (root, dir_digest("crates/actor-derive"), dir_digest("crates/actor"))
    };

    let mut batch = Batch::new();
    let (deployed_tree, _, _) = stage_tree(&mut batch, b"// genesis derive", b"pub fn v() -> u32 { 1 }");
    let (main_tree, main_derive_digest, main_actor_digest) =
        stage_tree(&mut batch, b"// newer derive", b"pub fn v() -> u32 { 2 }");
    let deployed_commit = batch
        .stage(&Commit { tree: deployed_tree, parents: Vec::new(), message: text!("genesis"), author: None })
        .expect("stage deployed commit");
    let main_commit = batch
        .stage(&Commit { tree: main_tree, parents: vec![deployed_commit], message: text!("main"), author: None })
        .expect("stage main commit");
    let base_layer = batch
        .stage(&BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: vec![
                PrebuiltLibrary { crate_name: text!("actor"), set: Digest::of(b"actor-set") },
                PrebuiltLibrary { crate_name: text!("actor_derive"), set: Digest::of(b"actor-derive-set") },
            ],
            test_harness: TestHarness::Absent,
            artifacts: Vec::new(),
        })
        .expect("stage base layer");
    let base_sources = batch
        .stage(&BaseSources {
            base: base_layer,
            crates: vec![
                BaseCrateDigest { path: text!("crates/actor"), tree: main_actor_digest },
                BaseCrateDigest { path: text!("crates/actor-derive"), tree: main_derive_digest },
            ],
            proc_macros: Vec::new(),
            health: BaseHealth::Healthy,
        })
        .expect("stage base sources");

    batch.event(&DEPLOYED_SOURCE.move_to(deployed_commit).into_event(), Cause::Seed).expect("move deployed");
    batch.event(&MAIN_SOURCE.move_to(main_commit).into_event(), Cause::Seed).expect("move main");
    batch.event(&BASE_LAYER.move_to(base_layer).into_event(), Cause::Seed).expect("move base");
    batch.event(&BASE_SOURCES.move_to(base_sources).into_event(), Cause::Seed).expect("move base sources");
    commit(&mut harness, &batch)?;

    let status =
        overview(&mut harness, |snapshot| snapshot.base == Some(base_layer) && snapshot.base_crate_digests.len() == 2)?;
    assert_eq!(status.base_health, BaseHealth::Healthy);
    assert_eq!(status.base_tree, Some(deployed_tree), "legacy base_tree still points at lagging engine/deployed");

    let graph =
        call(&mut harness, &PlanCrateGraph { tree: main_tree, crate_dir: text!("apps/pong"), mode: PlanMode::Guest })?
            .expect("plan_crate_graph succeeds using BASE_SOURCES digests despite lagging engine/deployed");
    let names: Vec<&str> = graph.crates.iter().map(|node| node.name.as_str()).collect();
    assert_eq!(names, ["pong"], "prebuilt crates matching BASE_SOURCES digests stay Prebuilt");
    assert_eq!(
        graph.crates[0].deps.iter().map(|dep| (dep.extern_name.as_str(), &dep.target)).collect::<Vec<_>>(),
        [("actor", &DepTarget::Prebuilt(text!("actor")))]
    );

    // Now move BASE_SOURCES to a degraded proc-macro state and verify both build_status and plan_crate_graph surface
    // actionable `cargo xtask pack-sabi-base` guidance instead of a cryptic `proc-macro2` error.
    let degraded_health = BaseHealth::Degraded {
        refusal: aethereal_bloomery_build::repack::RepackRefusal::ProcMacroChanged {
            crates: vec![text!("crates/actor-derive")],
        },
        detail: text!("procedural macro crate(s) changed (crates/actor-derive); run `cargo xtask pack-sabi-base`"),
    };
    let mut degraded_batch = Batch::new();
    let degraded_sources = degraded_batch
        .stage(&BaseSources {
            base: base_layer,
            crates: vec![
                BaseCrateDigest { path: text!("crates/actor"), tree: main_actor_digest },
                BaseCrateDigest { path: text!("crates/actor-derive"), tree: main_derive_digest },
            ],
            proc_macros: Vec::new(),
            health: degraded_health.clone(),
        })
        .expect("stage degraded base sources");
    degraded_batch
        .event(&BASE_SOURCES.move_to(degraded_sources).into_event(), Cause::Seed)
        .expect("move degraded base sources");
    commit(&mut harness, &degraded_batch)?;

    let degraded_status = overview(&mut harness, |snapshot| snapshot.base_health == degraded_health)?;
    assert_eq!(degraded_status.base_health, degraded_health);

    let refused =
        call(&mut harness, &PlanCrateGraph { tree: main_tree, crate_dir: text!("apps/pong"), mode: PlanMode::Guest })?
            .expect_err("degraded proc-macro base must refuse plan_crate_graph");
    assert!(refused.as_str().contains("actor-derive"), "refusal names proc-macro crate: {refused}");
    assert!(refused.as_str().contains("cargo xtask pack-sabi-base"), "refusal names pack-sabi-base: {refused}");
    assert!(!refused.as_str().contains("proc-macro2"), "refusal must not mention proc-macro2: {refused}");

    Ok(())
}

#[test]
fn build_and_run_tests_programs_preserve_inline_edits_when_planning_is_refused() {
    // Catches `BuildProgram` and `RunTestsProgram` faulting on `PlanCrateGraph` refusal via `?`, which skipped their
    // `new_tree` output binding and caused subsequent tool calls and turn checkpointing to overwrite the workspace
    // with the pre-edit tree.
    use aethereal_bloomery_effects::tools::{CallToolRequest, ToolOutcome};
    use aethereal_bloomery_program::{EffectResult, ResumeInput, Run, Step};
    use aethereal_bloomery_programs::{
        ApplyTreeEdits, BuildBranch, BuildCrate, BuildCrateOutcome, BuildCrateOutput, BuildCrateTarget, BuildProgram,
        BuildTimeout, FilePatch, RunPolicy, RunTestsInput, RunTestsOutcome, RunTestsOutput, RunTestsProgram,
        TestBranch, TestFilter, TestSuiteTarget, TestTimeout, TreeEditsApplied,
    };
    use aethereal_bloomery_test::IgnorePolicy;
    use aethereal_bloomery_tree::programs::FileEdit;
    use aethereal_bloomery_views::OwnedBranch;
    use aethereal_data::KindId;

    fn stage_ref<T: aethereal_data::Kind + aethereal_data::Encode<aethereal_bloomery_journal::Journaled>>(
        value: &T,
    ) -> Ref<T> {
        let mut batch = Batch::new();
        batch.stage(value).expect("stage")
    }

    let initial_tree = stage_ref(&Tree::empty());
    let edited_blob = stage_ref(&Blob(b"pub fn edited() -> u32 { 42 }\n".to_vec()));
    let edited_tree =
        stage_ref(&Tree::new(BTreeMap::from([(Name::parse("lib.rs").expect("name"), Node::File(edited_blob))])));
    assert_ne!(initial_tree, edited_tree);

    let owned = OwnedBranch::new(Symbol::new("branch/desk-agent-4"), Symbol::new("engine/main"));
    let owned_ref = stage_ref(&owned);
    let commit_ref =
        stage_ref(&Commit { tree: edited_tree, parents: Vec::new(), message: text!("build"), author: None });
    let refusal =
        text!("cannot build against stale procedural macro crate(s) `actor-derive`: run `cargo xtask pack-sabi-base`");

    let edit = FilePatch {
        path: TreePath::parse("apps/pong/src/lib.rs").expect("path"),
        edit: FileEdit::Write { content: text!("pub fn edited() -> u32 {{ 42 }}\n") },
    };

    // 1. BuildProgram with inline edits when plan_crate_graph refuses must return Ok(BuildCrateOutput { new_tree:
    //    edited_tree, outcome: Refused { .. } }) instead of faulting.
    let build_input = BuildCrate {
        tree: initial_tree,
        owned_branch: owned_ref,
        branch: BuildBranch::Owned,
        crate_dir: BuildCrateTarget::CrateDir(text!("apps/pong")),
        edits: vec![edit.clone()],
        timeout: BuildTimeout::Default,
    };
    let input_bytes = to_bytes(&build_input).expect("encode BuildCrate");
    let mut run = Run::new();
    let mut step = run.start::<BuildProgram>(stage_ref(&build_input).erase(), &input_bytes);
    let build_output = loop {
        match step {
            Step::Read(refs) => {
                assert_eq!(refs.len(), 1);
                assert_eq!(refs[0].digest(), owned_ref.digest());
                step = run.resume(ResumeInput::Artifacts(vec![Some(to_bytes(&owned).expect("encode owned"))]));
            }
            Step::Effect(request) => {
                let req: CallToolRequest =
                    from_bytes(&request.payload, &mut Budget::new(1 << 20)).expect("decode CallToolRequest");
                let outcome = match req.tool.as_str() {
                    "apply_tree_edits" => {
                        let applied: ApplyTreeEdits =
                            from_bytes(&req.input, &mut Budget::new(1 << 20)).expect("decode ApplyTreeEdits");
                        assert_eq!(applied.tree, initial_tree);
                        assert_eq!(applied.edits.len(), 1);
                        ToolOutcome::Output(
                            to_bytes(&TreeEditsApplied {
                                new_tree: edited_tree,
                                edits_applied: 1,
                                inferred_crate_dir: Some(text!("apps/pong")),
                            })
                            .expect("encode TreeEditsApplied"),
                        )
                    }
                    "commit_workspace" => {
                        let committed: CommitWorkspace =
                            from_bytes(&req.input, &mut Budget::new(1 << 20)).expect("decode CommitWorkspace");
                        assert_eq!(committed.tree, edited_tree);
                        ToolOutcome::Output(
                            to_bytes(&WorkspaceCommitted {
                                head: owned.branch,
                                commit: commit_ref,
                                tree: edited_tree,
                                changed: true,
                            })
                            .expect("encode WorkspaceCommitted"),
                        )
                    }
                    "plan_crate_graph" => ToolOutcome::Refused(refusal.clone()),
                    other => panic!("unexpected tool called by BuildProgram: {other}"),
                };
                step = run.resume(ResumeInput::EffectReply(EffectResult {
                    kind_key: ToolOutcome::KEY,
                    kind_id: KindId::of::<ToolOutcome>(),
                    payload: to_bytes(&outcome).expect("encode ToolOutcome"),
                }));
            }
            Step::Done { result, batch } => {
                let bytes = batch
                    .artifacts()
                    .iter()
                    .find(|artifact| artifact.reference().digest() == result.digest())
                    .expect("result staged")
                    .payload();
                break from_bytes::<BuildCrateOutput>(bytes, &mut Budget::new(1 << 20))
                    .expect("decode BuildCrateOutput");
            }
            Step::Fault(fault) => panic!("BuildProgram must preserve edits via Refused outcome, not fault: {fault}"),
        }
    };
    assert_eq!(build_output.new_tree, edited_tree, "new_tree must preserve inline edits on planning refusal");
    assert_eq!(build_output.edits_applied, 1);
    assert_eq!(build_output.crate_dir.as_str(), "apps/pong");
    assert_eq!(build_output.outcome, BuildCrateOutcome::Refused { detail: refusal.clone() });

    // 2. RunTestsProgram with inline edits when plan_crate_graph refuses also returns BuildRefused preserving new_tree.
    let test_input = RunTestsInput {
        tree: initial_tree,
        owned_branch: owned_ref,
        branch: TestBranch::TreeOnly,
        crate_dir: BuildCrateTarget::CrateDir(text!("apps/pong")),
        suite: TestSuiteTarget::Unit,
        filter: TestFilter::All,
        ignore_policy: IgnorePolicy::SkipIgnored,
        run_policy: RunPolicy::UseCachedPass,
        edits: vec![edit],
        build_timeout: BuildTimeout::Default,
        test_timeout: TestTimeout::Default,
    };
    let test_bytes = to_bytes(&test_input).expect("encode RunTestsInput");
    let mut test_run = Run::new();
    let mut test_step = test_run.start::<RunTestsProgram>(stage_ref(&test_input).erase(), &test_bytes);
    let test_output = loop {
        match test_step {
            Step::Effect(request) => {
                let req: CallToolRequest =
                    from_bytes(&request.payload, &mut Budget::new(1 << 20)).expect("decode CallToolRequest");
                let outcome = match req.tool.as_str() {
                    "apply_tree_edits" => ToolOutcome::Output(
                        to_bytes(&TreeEditsApplied {
                            new_tree: edited_tree,
                            edits_applied: 1,
                            inferred_crate_dir: Some(text!("apps/pong")),
                        })
                        .expect("encode TreeEditsApplied"),
                    ),
                    "plan_crate_graph" => ToolOutcome::Refused(refusal.clone()),
                    other => panic!("unexpected tool called by RunTestsProgram: {other}"),
                };
                test_step = test_run.resume(ResumeInput::EffectReply(EffectResult {
                    kind_key: ToolOutcome::KEY,
                    kind_id: KindId::of::<ToolOutcome>(),
                    payload: to_bytes(&outcome).expect("encode ToolOutcome"),
                }));
            }
            Step::Done { result, batch } => {
                let bytes = batch
                    .artifacts()
                    .iter()
                    .find(|artifact| artifact.reference().digest() == result.digest())
                    .expect("result staged")
                    .payload();
                break from_bytes::<RunTestsOutput>(bytes, &mut Budget::new(1 << 20)).expect("decode RunTestsOutput");
            }
            Step::Read(refs) => panic!("unexpected artifact read: {refs:?}"),
            Step::Fault(fault) => {
                panic!("RunTestsProgram must preserve edits via BuildRefused outcome, not fault: {fault}")
            }
        }
    };
    assert_eq!(test_output.new_tree, edited_tree, "RunTestsOutput::new_tree must preserve inline edits");
    assert_eq!(test_output.edits_applied, 1);
    assert_eq!(
        test_output.outcome,
        RunTestsOutcome::BuildRefused { tree: edited_tree, crate_dir: text!("apps/pong"), detail: refusal }
    );
}
