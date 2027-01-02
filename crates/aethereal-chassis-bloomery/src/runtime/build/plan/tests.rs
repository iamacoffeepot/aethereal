#![allow(
    clippy::disallowed_methods,
    reason = "the tests read this repository's own manifests from the disk, as the tree a desk edits holds them"
)]

use super::{FallbackTree, GUEST_CFG, PlanBaseline, Planned, Sources, Unread, directory, plan};
use aethereal_bloomery_build::repack::RepackRefusal;
use aethereal_bloomery_build::{BaseHealth, BuildGraph, CrateNode, CrateType, DepTarget};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_programs::PlanMode;
use aethereal_bloomery_tree::Name;
use aethereal_bloomery_tree::{BlobRead, BlobWrite, MemoryStore, Node, Tree, TreePath, TreeRead, TreeWrite, write};
use aethereal_data::{Str, text};
use core::iter;
use std::fs;
use std::path::Path;

/// A tree of `files`, each a path and its bytes, in `store`.
fn tree_of(store: &mut MemoryStore, files: &[(&str, &[u8])]) -> Ref<Tree> {
    let mut root = store.write_tree(&Tree::empty()).unwrap_or_else(|error| panic!("the root is written: {error}"));
    for (path, bytes) in files {
        let blob = store.write_blob(&Blob(bytes.to_vec())).unwrap_or_else(|error| panic!("{path} is written: {error}"));
        let at = TreePath::parse(path).unwrap_or_else(|error| panic!("{path} is a path: {error:?}"));
        root = write(store, root, &at, Node::File(blob)).unwrap_or_else(|error| panic!("{path} is placed: {error}"));
    }

    root
}

/// What planning `crate_dir` of `root` against `prebuilt` comes to, each directory and file it asks for read from
/// `store` as the journal would answer it, one at a time.
fn planned(store: &MemoryStore, root: Ref<Tree>, crate_dir: &str, prebuilt: &[&str]) -> Result<BuildGraph, Str> {
    planned_with_baseline(store, root, crate_dir, prebuilt, None)
}

/// What planning `crate_dir` of `root` against `prebuilt` and optional `baseline` comes to, reading unread entries from
/// `store` one at a time.
fn planned_with_baseline(
    store: &MemoryStore,
    root: Ref<Tree>,
    crate_dir: &str,
    prebuilt: &[&str],
    baseline: Option<Ref<Tree>>,
) -> Result<BuildGraph, Str> {
    planned_in_mode(store, root, crate_dir, &PlanMode::Guest, prebuilt, baseline)
}

/// What planning `crate_dir` of `root` in `mode` against `prebuilt` and optional `baseline` comes to.
fn planned_in_mode(
    store: &MemoryStore,
    root: Ref<Tree>,
    crate_dir: &str,
    mode: &PlanMode,
    prebuilt: &[&str],
    baseline: Option<Ref<Tree>>,
) -> Result<BuildGraph, Str> {
    let baseline = baseline.map_or(PlanBaseline::None, PlanBaseline::Tree);
    planned_full(store, root, crate_dir, mode, prebuilt, &baseline, &BaseHealth::Healthy)
}

/// What planning `crate_dir` of `root` in `mode` against `prebuilt`, `baseline`, and `base_health` comes to.
fn planned_full(
    store: &MemoryStore,
    root: Ref<Tree>,
    crate_dir: &str,
    mode: &PlanMode,
    prebuilt: &[&str],
    baseline: &PlanBaseline,
    base_health: &BaseHealth,
) -> Result<BuildGraph, Str> {
    let prebuilt: Vec<Str> = prebuilt.iter().copied().map(Str::copy_str).collect();
    let crate_dir = directory(crate_dir)?;
    let mut sources = Sources::default();
    loop {
        match plan(&sources, root, crate_dir.as_ref(), mode, &prebuilt, baseline, base_health) {
            Planned::Graph(graph) => return Ok(graph),
            Planned::Refused(why) => return Err(why),
            Planned::Read(Unread::Tree(tree)) => {
                let read = store.read_tree(tree).unwrap_or_else(|error| panic!("the store holds {tree:?}: {error}"));
                sources.keep_tree(tree, read);
            }
            Planned::Read(Unread::Blob(blob)) => {
                let read = store.read_blob(blob).unwrap_or_else(|error| panic!("the store holds {blob:?}: {error}"));
                sources.keep_blob(blob, read);
            }
        }
    }
}

/// The node of `graph` named `name`.
fn node<'a>(graph: &'a BuildGraph, name: &str) -> &'a CrateNode {
    graph.node(name).unwrap_or_else(|| panic!("{name} is planned: {graph:?}"))
}

/// The workspace's own file at `path`, from its root.
fn repository_file(path: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::read(root.join(path)).unwrap_or_else(|error| panic!("{path} reads: {error}"))
}

/// The tree of the workspace's root manifest and `manifest`, a crate's, read from this repository, and the crate's
/// directory.
fn repository<'a>(store: &mut MemoryStore, manifest: &'a str) -> (Ref<Tree>, &'a str) {
    let root = repository_file("Cargo.toml");
    let own = repository_file(manifest);
    let tree = tree_of(store, &[("Cargo.toml", &root), (manifest, &own)]);
    let dir = manifest.strip_suffix("/Cargo.toml").unwrap_or_else(|| panic!("{manifest} is a crate's manifest"));

    (tree, dir)
}

#[test]
fn the_backdrop_plans_as_one_guest_crate_over_the_prebuilt_sdk() {
    // Catches the plan the live desk had to work out by hand for `VoidBackdrop`: an edition not inherited from the
    // workspace, a root file or source root off the crate's directory, the guest cfg left out, a dev-dependency
    // (`aethereal-math`) taken as the guest's, and an SDK crate the base layer holds compiled from the tree.
    let mut store = MemoryStore::new();
    let (root, dir) = repository(&mut store, "crates/aethereal-chassis-bloomery/guests/backdrop/Cargo.toml");
    let prebuilt = [
        "aethereal_actor",
        "aethereal_bloomery_stage",
        "aethereal_data",
        "aethereal_lattice",
        "aethereal_render",
        "aethereal_ui",
        "aethereal_window",
    ];

    let graph = planned(&store, root, dir, &prebuilt).unwrap_or_else(|why| panic!("the backdrop plans: {why}"));
    assert_eq!(graph.target, text!("aethereal-bloomery-backdrop"));
    assert_eq!(graph.crates.len(), 1, "every dependency is prebuilt: {graph:?}");
    let backdrop = node(&graph, "aethereal-bloomery-backdrop");
    assert_eq!(backdrop.crate_type, CrateType::Cdylib);
    assert_eq!(backdrop.edition, text!("2024"));
    assert_eq!(backdrop.source_root.as_ref().map(TreePath::as_str), Some(dir));
    assert_eq!(backdrop.root_file.as_str(), "src/lib.rs");
    assert_eq!(backdrop.cfgs, [Str::from_static(GUEST_CFG)], "no default feature, and `bundled` stays off");
    let deps: Vec<(&str, &DepTarget)> =
        backdrop.deps.iter().map(|dep| (dep.extern_name.as_str(), &dep.target)).collect();
    let expected: Vec<(&str, DepTarget)> =
        prebuilt.iter().map(|name| (*name, DepTarget::Prebuilt(Str::copy_str(name)))).collect();
    assert_eq!(deps, expected.iter().map(|(name, target)| (*name, target)).collect::<Vec<_>>());
}

#[test]
fn the_desk_plans_with_its_guest_dependencies_and_none_of_its_native_chassis_s() {
    // Catches `[target.'cfg(not(target_arch = "wasm32"))'.dependencies]` taken for a guest, which would put the
    // substrate, the desktop chassis, and the build driver in the desk's graph; and the target compiled without the
    // default features its own build script builds it with.
    let mut store = MemoryStore::new();
    let (root, dir) = repository(&mut store, "crates/aethereal-chassis-bloomery/guests/desk/Cargo.toml");
    // The guest SDK the base layer packs, and the native crates a chassis alone builds with, which it holds none of
    // but which a guest's plan must not reach for either way.
    let prebuilt = [
        "aethereal_acp",
        "aethereal_actor",
        "aethereal_audio",
        "aethereal_bloomery_acp",
        "aethereal_bloomery_agent",
        "aethereal_bloomery_backdrop",
        "aethereal_bloomery_desk_ui",
        "aethereal_bloomery_git",
        "aethereal_bloomery_journal",
        "aethereal_bloomery_llm",
        "aethereal_bloomery_program",
        "aethereal_bloomery_reactor",
        "aethereal_bloomery_stage",
        "aethereal_bloomery_tree",
        "aethereal_bloomery_views",
        "aethereal_daemons",
        "aethereal_data",
        "aethereal_files",
        "aethereal_lattice",
        "aethereal_math",
        "aethereal_render",
        "aethereal_tools",
        "aethereal_ui",
        "aethereal_window",
        "aethereal_substrate",
        "aethereal_chassis_desktop",
        "aethereal_bloomery_build",
        "toml",
        "flate2",
    ];

    let graph = planned(&store, root, dir, &prebuilt).unwrap_or_else(|why| panic!("the desk plans: {why}"));
    assert_eq!(graph.crates.len(), 1, "{graph:?}");
    let desk = node(&graph, "aethereal-bloomery-desk");
    assert_eq!(desk.crate_type, CrateType::Cdylib);
    assert_eq!(desk.cfgs, [Str::from_static(GUEST_CFG)], "no default feature, and bundled stays off");
    let names: Vec<&str> = desk.deps.iter().map(|dep| dep.extern_name.as_str()).collect();
    for guest in [
        "aethereal_actor",
        "aethereal_audio",
        "aethereal_ui",
        "aethereal_bloomery_backdrop",
        "aethereal_bloomery_desk_ui",
        "aethereal_bloomery_views",
    ] {
        assert!(names.contains(&guest), "{guest} is the desk's: {names:?}");
    }
    for native in ["aethereal_substrate", "aethereal_chassis_desktop", "aethereal_bloomery_build", "toml", "flate2"] {
        assert!(!names.contains(&native), "{native} is the native chassis's alone: {names:?}");
    }
    assert!(desk.deps.iter().all(|dep| matches!(dep.target, DepTarget::Prebuilt(_))), "{:?}", desk.deps);
}

/// The manifests of a standalone guest crate, `crates/sabi-badge`, over a helper of its own the base layer does not
/// hold, in a workspace that sets its edition and a dependency.
fn badge() -> (MemoryStore, Ref<Tree>) {
    let workspace = br#"
[workspace]
members = ["crates/*"]

[workspace.package]
edition = "2021"
version = "0.3.0"

[workspace.dependencies]
helper = { path = "crates/badge-helper", package = "badge-helper", default-features = false }
"#;
    let badge = br#"
[package]
name = "sabi-badge"
edition.workspace = true
version.workspace = true

[lib]
path = "lib/badge.rs"

[features]
default = ["shine"]
shine = ["helper/glow", "extra?/loud"]

[dependencies]
helper = { workspace = true, features = ["shapes"] }
aethereal-ui = { path = "../aethereal-ui" }
extra = { path = "../extra", optional = true }

[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
native-only = "1"

[dev-dependencies]
proptest = "1"
"#;
    let helper = br#"
[package]
name = "badge-helper"
edition = "2024"

[features]
default = ["slow"]
slow = []
shapes = []
glow = ["dep:palette"]

[dependencies]
palette = { path = "../palette", optional = true }
"#;
    let palette = b"[package]\nname = \"palette\"\nedition = \"2024\"\n[lib]\nproc-macro = true\n";
    let mut store = MemoryStore::new();
    let root = tree_of(
        &mut store,
        &[
            ("Cargo.toml", workspace),
            ("crates/sabi-badge/Cargo.toml", badge),
            ("crates/badge-helper/Cargo.toml", helper),
            ("crates/palette/Cargo.toml", palette),
        ],
    );

    (store, root)
}

#[test]
fn a_standalone_guest_compiles_its_own_path_dependencies_from_the_tree_with_the_features_turned_on() {
    // Catches a workspace path dependency the base layer lacks taken as prebuilt (a build refused for a crate it
    // cannot find), a renamed dependency named by its package rather than its key, `default-features = false` from the
    // workspace ignored, a feature forwarded to a dependency (`helper/glow`) or the optional dependency it turns on
    // (`dep:palette`) lost, a weak feature (`extra?/loud`) turning on what it names, and a procedural macro compiled
    // as a library.
    let (store, root) = badge();

    let graph = planned(&store, root, "crates/sabi-badge/", &["aethereal_ui"])
        .unwrap_or_else(|why| panic!("the badge plans: {why}"));
    let names: Vec<&str> = graph.crates.iter().map(|node| node.name.as_str()).collect();
    assert_eq!(names, ["sabi-badge", "badge-helper", "palette"], "the target first, then each crate as it was found");

    let target = node(&graph, "sabi-badge");
    assert_eq!((target.crate_type, target.edition.as_str()), (CrateType::Cdylib, "2021"));
    assert_eq!(target.root_file.as_str(), "lib/badge.rs");
    assert_eq!(target.cfgs, [text!("aethereal_guest"), text!("feature=\"default\""), text!("feature=\"shine\"")]);
    let deps: Vec<(&str, &DepTarget)> = target.deps.iter().map(|dep| (dep.extern_name.as_str(), &dep.target)).collect();
    let helper = DepTarget::Workspace(text!("badge-helper"));
    let ui = DepTarget::Prebuilt(text!("aethereal_ui"));
    assert_eq!(deps, [("aethereal_ui", &ui), ("helper", &helper)], "the optional `extra` stays off");
    assert!(target.env.iter().any(|var| var.name.as_str() == "CARGO_PKG_VERSION" && var.value.as_str() == "0.3.0"));
    assert!(target.env.iter().any(|var| var.name.as_str() == "SABI_EMIT_COST" && var.value.as_str() == "1"));
    assert!(target.env.iter().any(|var| var.name.as_str() == "SABI_EMIT_ATTENTION" && var.value.as_str() == "1"));

    let helper = node(&graph, "badge-helper");
    assert_eq!((helper.crate_type, helper.edition.as_str()), (CrateType::Rlib, "2024"));
    assert_eq!(helper.source_root.as_ref().map(TreePath::as_str), Some("crates/badge-helper"));
    assert_eq!(
        helper.cfgs,
        [text!("feature=\"glow\""), text!("feature=\"shapes\"")],
        "no defaults, as the workspace says"
    );
    let palette = DepTarget::Workspace(text!("palette"));
    assert_eq!(helper.deps.iter().map(|dep| &dep.target).collect::<Vec<_>>(), [&palette]);
    assert_eq!(node(&graph, "palette").crate_type, CrateType::ProcMacro);
}

#[test]
fn a_dependency_neither_the_base_layer_nor_the_tree_gives_or_one_it_cannot_tell_apart_is_refused_by_name() {
    // Catches a graph planned with a dependency silently dropped, which rustc would refuse only after the build ran,
    // a name the base layer holds two versions of taken as either, and a directory with no crate planned at all.
    let mut store = MemoryStore::new();
    let manifest = b"[package]\nname = \"app\"\nedition = \"2024\"\n[dependencies]\nminiz_oxide = \"0.8\"\n";
    let root = tree_of(&mut store, &[("app/Cargo.toml", manifest)]);

    let missing = planned(&store, root, "app", &[]);
    assert!(missing.as_ref().is_err_and(|why| why.contains("`app` depends on `miniz_oxide`")), "{missing:?}");
    let ambiguous = planned(&store, root, "app", &["miniz_oxide", "miniz_oxide"]);
    assert!(ambiguous.as_ref().is_err_and(|why| why.contains("2 versions")), "{ambiguous:?}");
    let held = planned(&store, root, "app", &["miniz_oxide"]);
    assert!(held.is_ok_and(|graph| graph.crates[0].deps[0].target == DepTarget::Prebuilt(text!("miniz_oxide"))));

    let absent = planned(&store, root, "elsewhere", &[]);
    assert!(absent.as_ref().is_err_and(|why| why.contains("holds no `elsewhere/Cargo.toml`")), "{absent:?}");
    assert!(directory("../outside").is_err(), "a directory out of the tree's root is refused");
}

#[test]
fn small_crates_plan_one_codegen_unit_and_large_crates_plan_four_with_debuginfo_disabled() {
    let manifest = b"[package]\nname = \"widget\"\nedition = \"2024\"\n";
    let mut store = MemoryStore::new();
    let small_root = tree_of(&mut store, &[("widget/Cargo.toml", manifest), ("widget/src/lib.rs", b"")]);
    let small_graph = planned(&store, small_root, "widget", &[]).unwrap_or_else(|why| panic!("small plans: {why}"));
    assert_eq!(
        node(&small_graph, "widget").extra_args,
        [text!("-Ccodegen-units=1"), text!("-Cdebuginfo=0"), text!("-Cstrip=symbols")]
    );

    let large_files: Vec<(String, &[u8])> = iter::once((String::from("widget/Cargo.toml"), manifest.as_slice()))
        .chain((0..10).map(|index| (format!("widget/src/mod_{index}.rs"), b"".as_slice())))
        .collect();
    let borrowed: Vec<(&str, &[u8])> = large_files.iter().map(|(path, bytes)| (path.as_str(), *bytes)).collect();
    let large_root = tree_of(&mut store, &borrowed);
    let large_graph = planned(&store, large_root, "widget", &[]).unwrap_or_else(|why| panic!("large plans: {why}"));
    assert_eq!(
        node(&large_graph, "widget").extra_args,
        [text!("-Ccodegen-units=4"), text!("-Cdebuginfo=0"), text!("-Cstrip=symbols")]
    );
}

#[test]
fn a_guest_project_depending_on_aethereal_audio_plans_prebuilt_without_engine_or_substrate() {
    // Catches a Bloomery guest manifest depending on `aethereal-audio` failing to resolve against the prebuilt SDK
    // base layer or pulling in host-only `engine` / `aethereal_substrate` dependencies on `wasm32-unknown-unknown`.
    let manifest = br#"
[package]
name = "piano-inspector"
edition = "2024"

[dependencies]
aethereal-actor = { path = "../aethereal-actor", features = ["guest"] }
aethereal-audio = { path = "../aethereal-audio", default-features = false }
aethereal-data = { path = "../aethereal-data" }
aethereal-ui = { path = "../aethereal-ui" }
"#;
    let mut store = MemoryStore::new();
    let root = tree_of(&mut store, &[("piano-inspector/Cargo.toml", manifest), ("piano-inspector/src/lib.rs", b"")]);
    let prebuilt = ["aethereal_actor", "aethereal_audio", "aethereal_data", "aethereal_ui", "aethereal_substrate"];

    let graph = planned(&store, root, "piano-inspector", &prebuilt)
        .unwrap_or_else(|why| panic!("audio guest project plans: {why}"));
    assert_eq!(graph.target, text!("piano-inspector"));
    assert_eq!(graph.crates.len(), 1, "every SDK dependency resolves prebuilt: {graph:?}");
    let app = node(&graph, "piano-inspector");
    assert_eq!(app.crate_type, CrateType::Cdylib);
    let audio_dep = app.deps.iter().find(|dep| dep.extern_name.as_str() == "aethereal_audio");
    assert_eq!(
        audio_dep.map(|dep| &dep.target),
        Some(&DepTarget::Prebuilt(text!("aethereal_audio"))),
        "aethereal_audio resolves as a prebuilt SDK crate: {:?}",
        app.deps
    );
    assert!(
        !app.deps.iter().any(|dep| dep.extern_name.as_str() == "aethereal_substrate"),
        "guest plan never reaches aethereal_substrate: {:?}",
        app.deps
    );
}

#[test]
fn editing_a_prebuilt_workspace_crate_auto_promotes_it_and_its_transitive_dependents() {
    // Catches `plan_crate_graph` silently masking edits to a prebuilt workspace crate (such as `desk-ui` or a deeper
    // dependency like `lattice`) by resolving it to `DepTarget::Prebuilt` instead of compiling the edited crate and
    // its transitive reverse dependents from the tree.
    let lattice_manifest = b"[package]\nname = \"aethereal-lattice\"\nedition = \"2024\"\n";
    let desk_ui_manifest = b"[package]\nname = \"aethereal-bloomery-desk-ui\"\nedition = \"2024\"\n\
[dependencies]\naethereal-lattice = { path = \"../lattice\" }\n";
    let desk_manifest = b"[package]\nname = \"aethereal-bloomery-desk\"\nedition = \"2024\"\n\
[dependencies]\naethereal-bloomery-desk-ui = { path = \"../desk-ui\" }\n\
aethereal-lattice = { path = \"../lattice\" }\n";
    let prebuilt = ["aethereal_bloomery_desk_ui", "aethereal_lattice"];

    let mut store = MemoryStore::new();
    let baseline = tree_of(
        &mut store,
        &[
            ("crates/lattice/Cargo.toml", lattice_manifest),
            ("crates/lattice/src/lib.rs", b"pub fn tone() -> u32 { 1 }"),
            ("crates/desk-ui/Cargo.toml", desk_ui_manifest),
            ("crates/desk-ui/src/lib.rs", b"pub fn chrome() -> u32 { aethereal_lattice::tone() }"),
            ("crates/desk/Cargo.toml", desk_manifest),
            ("crates/desk/src/lib.rs", b"pub fn render() -> u32 { aethereal_bloomery_desk_ui::chrome() }"),
        ],
    );

    // Editing only the target crate keeps untouched prebuilt workspace crates prebuilt.
    let desk_only = tree_of(
        &mut store,
        &[
            ("crates/lattice/Cargo.toml", lattice_manifest),
            ("crates/lattice/src/lib.rs", b"pub fn tone() -> u32 { 1 }"),
            ("crates/desk-ui/Cargo.toml", desk_ui_manifest),
            ("crates/desk-ui/src/lib.rs", b"pub fn chrome() -> u32 { aethereal_lattice::tone() }"),
            ("crates/desk/Cargo.toml", desk_manifest),
            ("crates/desk/src/lib.rs", b"pub fn render() -> u32 { 42 }"),
        ],
    );
    let clean = planned_with_baseline(&store, desk_only, "crates/desk", &prebuilt, Some(baseline))
        .unwrap_or_else(|why| panic!("desk-only edit plans: {why}"));
    assert_eq!(clean.crates.len(), 1, "untouched prebuilt deps stay prebuilt: {clean:?}");
    assert!(
        node(&clean, "aethereal-bloomery-desk").deps.iter().all(|dep| matches!(dep.target, DepTarget::Prebuilt(_)))
    );

    // Editing `desk-ui` promotes `desk-ui` out of prebuilt into a Workspace Rlib while keeping `lattice` prebuilt.
    let edited_ui = tree_of(
        &mut store,
        &[
            ("crates/lattice/Cargo.toml", lattice_manifest),
            ("crates/lattice/src/lib.rs", b"pub fn tone() -> u32 { 1 }"),
            ("crates/desk-ui/Cargo.toml", desk_ui_manifest),
            ("crates/desk-ui/src/lib.rs", b"pub fn chrome() -> u32 { 0x3b82f6 }"),
            ("crates/desk/Cargo.toml", desk_manifest),
            ("crates/desk/src/lib.rs", b"pub fn render() -> u32 { aethereal_bloomery_desk_ui::chrome() }"),
        ],
    );
    let two_crate = planned_with_baseline(&store, edited_ui, "crates/desk", &prebuilt, Some(baseline))
        .unwrap_or_else(|why| panic!("desk-ui edit plans: {why}"));
    assert_eq!(two_crate.crates.len(), 2, "desk-ui + desk both compile: {two_crate:?}");
    let desk_node = node(&two_crate, "aethereal-bloomery-desk");
    assert!(desk_node.deps.iter().any(|dep| dep.target == DepTarget::Workspace(text!("aethereal-bloomery-desk-ui"))));
    assert!(desk_node.deps.iter().any(|dep| dep.target == DepTarget::Prebuilt(text!("aethereal_lattice"))));
    let ui_node = node(&two_crate, "aethereal-bloomery-desk-ui");
    assert_eq!(ui_node.crate_type, CrateType::Rlib);
    assert!(
        !ui_node.extra_args.iter().any(|arg| arg.as_str() == "-Cstrip=symbols"),
        "only cdylib targets carry -Cstrip=symbols"
    );

    // Editing transitive dep `lattice` promotes both `lattice` and its reverse dependent `desk-ui`.
    let edited_lattice = tree_of(
        &mut store,
        &[
            ("crates/lattice/Cargo.toml", lattice_manifest),
            ("crates/lattice/src/lib.rs", b"pub fn tone() -> u32 { 2 }"),
            ("crates/desk-ui/Cargo.toml", desk_ui_manifest),
            ("crates/desk-ui/src/lib.rs", b"pub fn chrome() -> u32 { aethereal_lattice::tone() }"),
            ("crates/desk/Cargo.toml", desk_manifest),
            ("crates/desk/src/lib.rs", b"pub fn render() -> u32 { aethereal_bloomery_desk_ui::chrome() }"),
        ],
    );
    let cascade = planned_with_baseline(&store, edited_lattice, "crates/desk", &prebuilt, Some(baseline))
        .unwrap_or_else(|why| panic!("transitive lattice edit plans: {why}"));
    assert_eq!(cascade.crates.len(), 3, "lattice + desk-ui + desk all compile: {cascade:?}");
    let cascade_ui = node(&cascade, "aethereal-bloomery-desk-ui");
    assert!(cascade_ui.deps.iter().any(|dep| dep.target == DepTarget::Workspace(text!("aethereal-lattice"))));
    let cascade_desk = node(&cascade, "aethereal-bloomery-desk");
    assert!(
        cascade_desk.deps.iter().any(|dep| dep.target == DepTarget::Workspace(text!("aethereal-bloomery-desk-ui")))
    );
    assert!(cascade_desk.deps.iter().any(|dep| dep.target == DepTarget::Workspace(text!("aethereal-lattice"))));
}

#[test]
fn unit_tests_mode_plans_test_target_with_wasm32_dev_deps_only_and_skips_host_only_dev_deps() {
    // Catches `PlanMode::UnitTests` leaking `aethereal_guest` cfg or `-Cstrip=symbols`, forgetting target-only
    // `[dev-dependencies]`, leaking transitive `[dev-dependencies]` of dependencies, or failing to filter out
    // `[target.'cfg(not(target_arch = "wasm32"))'.dev-dependencies]` such as `aethereal-substrate` or `wgpu`.
    let mut store = MemoryStore::new();
    let tree = tree_of(
        &mut store,
        &[
            (
                "crates/dep/Cargo.toml",
                br#"[package]
name = "dep"
version = "0.1.0"
edition = "2024"

[dev-dependencies]
should_never_be_walked = "1"
"#,
            ),
            ("crates/dep/src/lib.rs", b"pub fn helper() -> u32 { 7 }"),
            (
                "crates/target/Cargo.toml",
                br#"[package]
name = "target-crate"
version = "0.1.0"
edition = "2024"

[dependencies]
dep = { path = "../dep" }

[dev-dependencies]
aethereal-math = { path = "../math" }

[target.'cfg(not(target_arch = "wasm32"))'.dev-dependencies]
aethereal-substrate = { path = "../substrate" }
wgpu = "24"

[target.'cfg(target_arch = "wasm32")'.dev-dependencies]
wasm_only_dev = "1"
"#,
            ),
            ("crates/target/src/lib.rs", b"#[test] fn works() { assert_eq!(dep::helper(), 7); }"),
        ],
    );

    let graph = planned_in_mode(
        &store,
        tree,
        "crates/target",
        &PlanMode::UnitTests,
        &["aethereal_math", "wasm_only_dev"],
        None,
    )
    .unwrap_or_else(|why| panic!("unit tests plan: {why}"));

    assert_eq!(graph.target, "target-crate");
    let target = node(&graph, "target-crate");
    assert_eq!(target.crate_type, CrateType::Test);
    assert_eq!(target.root_file.as_str(), "src/lib.rs");
    assert!(!target.cfgs.iter().any(|cfg| cfg.as_str() == GUEST_CFG), "unit tests do not set aethereal_guest");
    assert!(
        !target.extra_args.iter().any(|arg| arg.as_str() == "-Cstrip=symbols"),
        "test targets keep symbols for diagnostics"
    );
    assert!(target.deps.iter().any(|dep| dep.target == DepTarget::Workspace(text!("dep"))));
    assert!(target.deps.iter().any(|dep| dep.target == DepTarget::Prebuilt(text!("aethereal_math"))));
    assert!(target.deps.iter().any(|dep| dep.target == DepTarget::Prebuilt(text!("wasm_only_dev"))));
    assert!(!target.deps.iter().any(|dep| dep.extern_name == "aethereal_substrate"));
    assert!(!target.deps.iter().any(|dep| dep.extern_name == "wgpu"));

    let dep = node(&graph, "dep");
    assert_eq!(dep.crate_type, CrateType::Rlib);
    assert!(dep.deps.is_empty(), "transitive dev-dependencies are never walked");
}

#[test]
fn integration_test_mode_compiles_tests_file_against_own_rlib_and_dev_deps() {
    // Catches `PlanMode::IntegrationTest` failing to compile the crate's own library as an `Rlib` dependency,
    // pointing `root_file` at `src/lib.rs` instead of `tests/<name>.rs`, or missing refusal for an absent test file.
    let mut store = MemoryStore::new();
    let tree = tree_of(
        &mut store,
        &[
            (
                "crates/widget/Cargo.toml",
                br#"[package]
name = "aethereal-widget"
version = "0.1.0"
edition = "2024"

[dependencies]
aethereal-data = { path = "../data" }

[dev-dependencies]
aethereal-math = { path = "../math" }

[target.'cfg(not(target_arch = "wasm32"))'.dev-dependencies]
aethereal-substrate = { path = "../substrate" }
"#,
            ),
            ("crates/widget/src/lib.rs", b"pub fn area() -> u32 { 4 }"),
            ("crates/widget/tests/bakes.rs", b"#[test] fn checks_area() { assert_eq!(aethereal_widget::area(), 4); }"),
        ],
    );

    let bakes = Name::parse("bakes").unwrap_or_else(|error| panic!("valid name: {error:?}"));
    let graph = planned_in_mode(
        &store,
        tree,
        "crates/widget",
        &PlanMode::IntegrationTest(bakes),
        &["aethereal_data", "aethereal_math"],
        None,
    )
    .unwrap_or_else(|why| panic!("integration test plans: {why}"));

    assert_eq!(graph.target, "bakes");
    let test_node = node(&graph, "bakes");
    assert_eq!(test_node.crate_type, CrateType::Test);
    assert_eq!(test_node.root_file.as_str(), "tests/bakes.rs");
    assert_eq!(test_node.source_root.as_ref().map(|p| p.as_str()), Some("crates/widget"));
    assert!(test_node.deps.iter().any(|dep| {
        dep.extern_name == "aethereal_widget" && dep.target == DepTarget::Workspace(text!("aethereal-widget"))
    }));
    assert!(test_node.deps.iter().any(|dep| dep.target == DepTarget::Prebuilt(text!("aethereal_math"))));
    assert!(!test_node.deps.iter().any(|dep| dep.extern_name == "aethereal_substrate"));

    let lib_node = node(&graph, "aethereal-widget");
    assert_eq!(lib_node.crate_type, CrateType::Rlib);
    assert_eq!(lib_node.root_file.as_str(), "src/lib.rs");
    assert!(lib_node.deps.iter().any(|dep| dep.target == DepTarget::Prebuilt(text!("aethereal_data"))));
    assert!(
        !lib_node.deps.iter().any(|dep| dep.target == DepTarget::Prebuilt(text!("aethereal_math"))),
        "own library rlib must not take dev-dependencies"
    );

    let missing = Name::parse("nonexistent").unwrap_or_else(|error| panic!("valid name: {error:?}"));
    let refused = planned_in_mode(
        &store,
        tree,
        "crates/widget",
        &PlanMode::IntegrationTest(missing),
        &["aethereal_data", "aethereal_math"],
        None,
    );
    assert!(refused.is_err_and(|why| why.contains("tests/nonexistent.rs")));
}

#[test]
fn real_workspace_crates_plan_cleanly_in_unit_tests_mode() {
    // Catches real manifest quirks (workspace inheritance, cfg-gated host dev-deps like `aethereal-substrate`,
    // optional features) breaking `PlanMode::UnitTests` for `aethereal-ichor-asset`, `aethereal-ichor-sdf`, and
    // `aethereal-actor`.
    let mut store = MemoryStore::new();
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("Cargo.toml", repository_file("Cargo.toml")),
        ("crates/aethereal-ichor-asset/Cargo.toml", repository_file("crates/aethereal-ichor-asset/Cargo.toml")),
        ("crates/aethereal-ichor-asset/src/lib.rs", b"// stub".to_vec()),
        ("crates/aethereal-ichor-sdf/Cargo.toml", repository_file("crates/aethereal-ichor-sdf/Cargo.toml")),
        ("crates/aethereal-ichor-sdf/src/lib.rs", b"// stub".to_vec()),
        ("crates/aethereal-actor/Cargo.toml", repository_file("crates/aethereal-actor/Cargo.toml")),
        ("crates/aethereal-actor/src/lib.rs", b"// stub".to_vec()),
    ];
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(path, bytes)| (*path, bytes.as_slice())).collect();
    let tree = tree_of(&mut store, &refs);
    let prebuilt = [
        "aethereal_actor",
        "aethereal_actor_derive",
        "aethereal_data",
        "aethereal_data_derive",
        "aethereal_ichor_mesh",
        "aethereal_ichor_render",
        "aethereal_ichor_rig",
        "aethereal_ichor_sdf",
        "aethereal_math",
        "crossbeam_queue",
        "libm",
    ];

    for (manifest, crate_name) in [
        ("crates/aethereal-ichor-asset/Cargo.toml", "aethereal-ichor-asset"),
        ("crates/aethereal-ichor-sdf/Cargo.toml", "aethereal-ichor-sdf"),
        ("crates/aethereal-actor/Cargo.toml", "aethereal-actor"),
    ] {
        let dir = manifest.strip_suffix("/Cargo.toml").unwrap_or_else(|| panic!("{manifest} is a manifest"));
        let graph = planned_in_mode(&store, tree, dir, &PlanMode::UnitTests, &prebuilt, None)
            .unwrap_or_else(|why| panic!("{crate_name} unit tests plan failed: {why}"));
        assert_eq!(graph.target, crate_name);
        let target = node(&graph, crate_name);
        assert_eq!(target.crate_type, CrateType::Test);
        assert!(
            !target.deps.iter().any(|dep| dep.extern_name == "aethereal_substrate"),
            "{crate_name} must skip host-only aethereal-substrate dev-dep on wasm32"
        );
        assert!(
            target.extra_args.iter().any(|arg| arg.as_str() == "-Aunfulfilled_lint_expectations"),
            "{crate_name} must forward root [workspace.lints.rust] flags: {:?}",
            target.extra_args
        );
    }
}

#[test]
fn workspace_and_local_rust_lints_forward_sorted_by_priority_while_skipping_clippy() {
    // Catches `plan_crate_graph` dropping `[workspace.lints.rust]` inheritance, ignoring `[lints.rust]` local overrides,
    // misordering `(priority, name)` lint flags, emitting unknown-tool `clippy` flags to plain `rustc`, or polluting
    // crates without `[lints]`.
    let workspace = br#"[workspace]
members = ["crates/*"]

[workspace.lints.rust]
missing_docs = "warn"
rust_2018_idioms = { level = "deny", priority = -1 }
unsafe_code = "forbid"
unfulfilled_lint_expectations = "allow"
dead_code = { level = "warn", priority = 2 }

[workspace.lints.clippy]
unwrap_used = "deny"
pedantic = { level = "warn", priority = -1 }
"#;
    let inherited_crate = br#"[package]
name = "inherited-guest"
version = "0.1.0"
edition = "2024"

[dependencies]
local-lib = { path = "../local-lib" }
plain-lib = { path = "../plain-lib" }

[lints]
workspace = true
"#;
    let local_crate = br#"[package]
name = "local-lib"
version = "0.1.0"
edition = "2024"

[lints.rust]
unused_variables = "allow"
warnings = { level = "deny", priority = -2 }
unexpected_cfgs = { level = "warn", check-cfg = ["cfg(aethereal_guest)"] }

[lints.clippy]
dbg_macro = "warn"
"#;
    let plain_crate = br#"[package]
name = "plain-lib"
version = "0.1.0"
edition = "2024"
"#;
    let bad_lint_crate = br#"[package]
name = "bad-lint"
version = "0.1.0"
edition = "2024"

[lints.rust]
dead_code = "bogus"
"#;

    let mut store = MemoryStore::new();
    let root = tree_of(
        &mut store,
        &[
            ("Cargo.toml", workspace),
            ("crates/inherited-guest/Cargo.toml", inherited_crate),
            ("crates/inherited-guest/src/lib.rs", b""),
            ("crates/local-lib/Cargo.toml", local_crate),
            ("crates/local-lib/src/lib.rs", b""),
            ("crates/plain-lib/Cargo.toml", plain_crate),
            ("crates/plain-lib/src/lib.rs", b""),
            ("crates/bad-lint/Cargo.toml", bad_lint_crate),
            ("crates/bad-lint/src/lib.rs", b""),
        ],
    );

    let graph = planned(&store, root, "crates/inherited-guest", &[])
        .unwrap_or_else(|why| panic!("lint workspace plans: {why}"));

    let inherited = node(&graph, "inherited-guest");
    assert_eq!(
        inherited.extra_args,
        [
            text!("-Ccodegen-units=1"),
            text!("-Cdebuginfo=0"),
            text!("-Cstrip=symbols"),
            text!("-Drust_2018_idioms"),
            text!("-Wmissing_docs"),
            text!("-Aunfulfilled_lint_expectations"),
            text!("-Funsafe_code"),
            text!("-Wdead_code"),
        ],
        "workspace rust lints must sort by (priority, name) and skip clippy"
    );

    let local = node(&graph, "local-lib");
    assert_eq!(
        local.extra_args,
        [
            text!("-Ccodegen-units=1"),
            text!("-Cdebuginfo=0"),
            text!("-Dwarnings"),
            text!("-Wunexpected_cfgs"),
            text!("--check-cfg=cfg(aethereal_guest)"),
            text!("-Aunused_variables"),
        ],
        "crate-local [lints.rust] must override workspace lints, forward check-cfg, and skip clippy"
    );

    let plain = node(&graph, "plain-lib");
    assert_eq!(
        plain.extra_args,
        [text!("-Ccodegen-units=1"), text!("-Cdebuginfo=0")],
        "crate without [lints] must emit no extra lint flags"
    );

    let refused = planned(&store, root, "crates/bad-lint", &[]);
    assert!(refused.as_ref().is_err_and(|why| why.contains("unknown level `bogus`")), "{refused:?}");
}

#[test]
fn workspace_lints_with_only_clippy_table_emits_no_rust_lint_flags() {
    // Catches `[lints] workspace = true` failing when `[workspace.lints]` only defines `clippy` and omits `rust`.
    let workspace = br#"[workspace]
members = ["crates/*"]

[workspace.lints.clippy]
unwrap_used = "warn"
"#;
    let member = br#"[package]
name = "clippy-only"
version = "0.1.0"
edition = "2024"

[lints]
workspace = true
"#;
    let mut store = MemoryStore::new();
    let root = tree_of(
        &mut store,
        &[("Cargo.toml", workspace), ("crates/clippy-only/Cargo.toml", member), ("crates/clippy-only/src/lib.rs", b"")],
    );

    let graph = planned(&store, root, "crates/clippy-only", &[])
        .unwrap_or_else(|why| panic!("clippy-only workspace plans: {why}"));

    assert_eq!(
        node(&graph, "clippy-only").extra_args,
        [text!("-Ccodegen-units=1"), text!("-Cdebuginfo=0"), text!("-Cstrip=symbols")]
    );
}

#[test]
fn sidecar_crate_digests_keep_matching_prebuilt_crates_clean_even_when_deployed_tree_is_older() {
    // Catches `dirty_prebuilt` comparing against a stale `engine/deployed` tree instead of the seeded base bundle's
    // `.sources.toml` per-crate digests, which falsely marked current prebuilt crates (including proc-macros like
    // `aethereal-actor-derive`) dirty and broke every build with a cryptic `proc-macro2` error.
    use aethereal_bloomery_tree::lookup;
    use std::collections::BTreeMap;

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

    let mut store = MemoryStore::new();
    let deployed_tree = tree_of(
        &mut store,
        &[
            ("Cargo.toml", workspace),
            ("crates/actor-derive/Cargo.toml", derive_toml),
            ("crates/actor-derive/src/lib.rs", b"// genesis derive"),
            ("crates/actor/Cargo.toml", actor_toml),
            ("crates/actor/src/lib.rs", b"pub fn v() -> u32 { 1 }"),
            ("apps/pong/Cargo.toml", pong_toml),
            ("apps/pong/src/lib.rs", b"pub fn run() { let _ = actor::v(); }"),
        ],
    );
    let main_tree = tree_of(
        &mut store,
        &[
            ("Cargo.toml", workspace),
            ("crates/actor-derive/Cargo.toml", derive_toml),
            ("crates/actor-derive/src/lib.rs", b"// newer derive packed in base bundle"),
            ("crates/actor/Cargo.toml", actor_toml),
            ("crates/actor/src/lib.rs", b"pub fn v() -> u32 { 2 }"),
            ("apps/pong/Cargo.toml", pong_toml),
            ("apps/pong/src/lib.rs", b"pub fn run() { let _ = actor::v(); }"),
        ],
    );
    let branch_tree = tree_of(
        &mut store,
        &[
            ("Cargo.toml", workspace),
            ("crates/actor-derive/Cargo.toml", derive_toml),
            ("crates/actor-derive/src/lib.rs", b"// newer derive packed in base bundle"),
            ("crates/actor/Cargo.toml", actor_toml),
            ("crates/actor/src/lib.rs", b"pub fn v() -> u32 { 3 }"),
            ("apps/pong/Cargo.toml", pong_toml),
            ("apps/pong/src/lib.rs", b"pub fn run() { let _ = actor::v(); }"),
        ],
    );

    let dir_digest = |root: Ref<Tree>, path: &str| {
        let parsed = TreePath::parse(path).expect("valid tree path");
        match lookup(&store, root, &parsed).expect("lookup succeeds") {
            Some(Node::Directory(sub)) => sub.digest(),
            other => panic!("expected directory at {path}, got {other:?}"),
        }
    };

    let sidecar_digests = BTreeMap::from([
        (Str::from_static("crates/actor-derive"), dir_digest(main_tree, "crates/actor-derive")),
        (Str::from_static("crates/actor"), dir_digest(main_tree, "crates/actor")),
    ]);
    let baseline = PlanBaseline::CrateDigests { crates: sidecar_digests, fallback: FallbackTree::Tree(deployed_tree) };
    let prebuilt = ["actor", "actor_derive"];

    // 1. Unedited `pong` on `main_tree` plans `actor` as Prebuilt even though `deployed_tree` lags behind `main_tree`.
    let graph =
        planned_full(&store, main_tree, "apps/pong", &PlanMode::Guest, &prebuilt, &baseline, &BaseHealth::Healthy)
            .unwrap_or_else(|why| panic!("sidecar digests match main_tree: {why}"));
    let names: Vec<&str> = graph.crates.iter().map(|node| node.name.as_str()).collect();
    assert_eq!(names, ["pong"], "matching sidecar digests must keep prebuilt crates out of the graph");
    assert_eq!(
        node(&graph, "pong").deps.iter().map(|dep| (dep.extern_name.as_str(), &dep.target)).collect::<Vec<_>>(),
        [("actor", &DepTarget::Prebuilt(text!("actor")))]
    );

    // 2. When `crates/actor` is actually modified relative to the sidecar, `actor` is promoted to Workspace while the
    //    matching proc-macro `actor-derive` stays Prebuilt.
    let edited =
        planned_full(&store, branch_tree, "apps/pong", &PlanMode::Guest, &prebuilt, &baseline, &BaseHealth::Healthy)
            .unwrap_or_else(|why| panic!("edited actor promotes cleanly: {why}"));
    let edited_names: Vec<&str> = edited.crates.iter().map(|node| node.name.as_str()).collect();
    assert_eq!(edited_names, ["pong", "actor"], "only modified regular crate promotes to Workspace");
    assert_eq!(
        node(&edited, "actor").deps.iter().map(|dep| (dep.extern_name.as_str(), &dep.target)).collect::<Vec<_>>(),
        [("actor_derive", &DepTarget::Prebuilt(text!("actor_derive")))]
    );
}

#[test]
fn dirty_or_degraded_prebuilt_proc_macro_refuses_with_pack_sabi_base_guidance() {
    // Catches modified or startup-degraded procedural macro crates falling through into graph resolution and failing
    // with a cryptic `depends on proc-macro2` refusal instead of naming the stale proc-macro crate and instructing
    // `cargo xtask pack-sabi-base`.
    use aethereal_bloomery_tree::lookup;
    use std::collections::BTreeMap;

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

    let mut store = MemoryStore::new();
    let base_tree = tree_of(
        &mut store,
        &[
            ("Cargo.toml", workspace),
            ("crates/actor-derive/Cargo.toml", derive_toml),
            ("crates/actor-derive/src/lib.rs", b"// v1"),
            ("crates/actor/Cargo.toml", actor_toml),
            ("crates/actor/src/lib.rs", b"pub fn v() -> u32 { 1 }"),
            ("apps/pong/Cargo.toml", pong_toml),
            ("apps/pong/src/lib.rs", b"pub fn run() { let _ = actor::v(); }"),
        ],
    );
    let dirty_macro_tree = tree_of(
        &mut store,
        &[
            ("Cargo.toml", workspace),
            ("crates/actor-derive/Cargo.toml", derive_toml),
            ("crates/actor-derive/src/lib.rs", b"// v2 edited proc-macro"),
            ("crates/actor/Cargo.toml", actor_toml),
            ("crates/actor/src/lib.rs", b"pub fn v() -> u32 { 1 }"),
            ("apps/pong/Cargo.toml", pong_toml),
            ("apps/pong/src/lib.rs", b"pub fn run() { let _ = actor::v(); }"),
        ],
    );

    let dir_digest = |root: Ref<Tree>, path: &str| {
        let parsed = TreePath::parse(path).expect("valid tree path");
        match lookup(&store, root, &parsed).expect("lookup succeeds") {
            Some(Node::Directory(sub)) => sub.digest(),
            other => panic!("expected directory at {path}, got {other:?}"),
        }
    };

    let sidecar_digests = BTreeMap::from([
        (Str::from_static("crates/actor-derive"), dir_digest(base_tree, "crates/actor-derive")),
        (Str::from_static("crates/actor"), dir_digest(base_tree, "crates/actor")),
    ]);
    let baseline = PlanBaseline::CrateDigests { crates: sidecar_digests, fallback: FallbackTree::None };
    let prebuilt = ["actor", "actor_derive"];

    // Case A: dirty prebuilt proc-macro detected via sidecar digest mismatch.
    let err = planned_full(
        &store,
        dirty_macro_tree,
        "apps/pong",
        &PlanMode::Guest,
        &prebuilt,
        &baseline,
        &BaseHealth::Healthy,
    )
    .expect_err("dirty prebuilt proc-macro must refuse");
    assert!(err.as_str().contains("actor-derive"), "refusal must name proc-macro crate: {err}");
    assert!(err.as_str().contains("cargo xtask pack-sabi-base"), "refusal must name pack-sabi-base: {err}");
    assert!(!err.as_str().contains("proc-macro2"), "must not leak cryptic proc-macro2 error: {err}");

    // Case B: degraded base health recorded at startup for `crates/actor-derive`.
    let degraded = BaseHealth::Degraded {
        refusal: RepackRefusal::ProcMacroChanged { crates: vec![Str::from_static("crates/actor-derive")] },
        detail: text!("procedural macro crate(s) changed (crates/actor-derive); run `cargo xtask pack-sabi-base`"),
    };
    let err_degraded =
        planned_full(&store, base_tree, "apps/pong", &PlanMode::Guest, &prebuilt, &PlanBaseline::None, &degraded)
            .expect_err("degraded proc-macro base must refuse");
    assert!(err_degraded.as_str().contains("actor-derive"), "refusal must name proc-macro crate: {err_degraded}");
    assert!(
        err_degraded.as_str().contains("cargo xtask pack-sabi-base"),
        "refusal must name pack-sabi-base: {err_degraded}"
    );
    assert!(!err_degraded.as_str().contains("proc-macro2"), "must not leak cryptic proc-macro2 error: {err_degraded}");
}
