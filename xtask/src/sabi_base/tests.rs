//! Patching a graph, packing a synthetic store as `sabi-pipe graph` leaves one, and building an incremental repack
//! recipe for `<bundle>.sources.toml`.

use super::LEFT_OUT;
use super::graph::{Described, GraphCrate, GraphDep, GraphMacro, GraphProcMacroDep, describe, patch};
use super::pack::{Store, bundle_of, gzip, libraries, packed_sets, read_bundle, write_bundle};
use super::sidecar::{AbiStamp, SidecarRecipe, WORKSPACE_ABI, render};
use aethereal_actor::GUEST_ABI_HASH;
use aethereal_bloomery_build::repack::{BuildScriptOutputs, REPACK_RECIPE_VERSION, RepackDep};
use aethereal_bloomery_build::sabi::from_sabi;
use aethereal_bloomery_build::sidecar::parse_sidecar;
use aethereal_data::Str;
use sabi_contracts::{CrateMetadata, Digest, Library, LibraryCode, LibrarySet, Module, Object, Ref, SourceTree, frame};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

/// A crate of a graph as Sabi's `graph` writes one: its id, its name, its crate types, and the ids it depends on.
fn graph_crate(id: &str, crate_name: &str, types: &[&str], deps: &[&str]) -> Value {
    let mut flags = vec![json!("--crate-name"), json!(crate_name)];
    for crate_type in types {
        flags.extend([json!("--crate-type"), json!(crate_type)]);
    }
    flags.extend([json!("-C"), json!("opt-level=3")]);
    let deps: Vec<Value> = deps.iter().map(|dep| json!({ "extern_name": dep, "id": dep })).collect();

    json!({ "id": id, "crate_name": crate_name, "flags": flags, "deps": deps, "proc_macro_deps": [] })
}

/// Minimal synthetic [`GraphCrate`] helper for unit tests.
fn simple_graph_crate(id: &str, crate_name: &str, source_dir: Option<PathBuf>, deps: Vec<GraphDep>) -> GraphCrate {
    GraphCrate {
        id: String::from(id),
        crate_name: String::from(crate_name),
        root: String::from("src/lib.rs"),
        source_dir,
        flags: Vec::new(),
        env: BTreeMap::new(),
        deps,
        proc_macro_deps: Vec::new(),
    }
}

/// The crate types `krate`'s flags name.
fn crate_types(krate: &Value) -> Vec<&str> {
    let flags: Vec<&str> = krate["flags"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    flags.windows(2).filter(|pair| pair[0] == "--crate-type").map(|pair| pair[1]).collect()
}

#[test]
fn a_patched_graph_drops_its_seed_and_the_desk_and_builds_a_dependency_declared_a_cdylib_too_as_a_library() {
    // Catches the seed or the desk kept, whose build over the bundle would then meet itself packed; a crate only the seed
    // names dropped with them; a desk that a packed library needs dropped from under it; a dependency
    // declared `cdylib` and `rlib` left a cdylib, which Sabi links as a module where a library must be packed; an rlib's
    // flags touched; and a dependency that is only a cdylib packed as nothing.
    let graph = json!({
        "schema": "sabi.build_graph.v1",
        "crates": [
            graph_crate("data", "aethereal_data", &["lib"], &[]),
            graph_crate("views", "aethereal_bloomery_views", &["cdylib", "rlib"], &["data"]),
            graph_crate("sdf", "aethereal_ichor_sdf", &["lib"], &["data"]),
            graph_crate("desk", "aethereal_bloomery_desk", &["cdylib", "rlib"], &["views", "data"]),
            graph_crate("seed", "aethereal_bloomery_sabi_base", &["lib"], &["desk", "sdf"]),
        ],
    });

    let patched = patch(graph, LEFT_OUT).unwrap_or_else(|failure| panic!("it patches: {}", failure.message()));
    assert_eq!(patched.dropped, ["seed", "desk"]);
    assert_eq!(patched.stripped, ["views"]);
    let crates = patched.graph["crates"].as_array().cloned().unwrap_or_default();
    let ids: Vec<&str> = crates.iter().filter_map(|krate| krate["id"].as_str()).collect();
    assert_eq!(ids, ["data", "views", "sdf"]);
    assert_eq!(crate_types(&crates[0]), ["lib"]);
    assert_eq!(crate_types(&crates[1]), ["rlib"]);
    assert_eq!(crates[1]["flags"].as_array().map(Vec::len), Some(6), "only the cdylib pair is dropped");

    let only = json!({ "crates": [
        graph_crate("plugin", "plugin", &["cdylib"], &[]),
        graph_crate("desk", "aethereal_bloomery_desk", &["rlib"], &["plugin"]),
        graph_crate("seed", "seed", &["lib"], &["desk"]),
    ] });
    assert!(patch(only, LEFT_OUT).is_err(), "a dependency that is only a cdylib");

    let needed = json!({ "crates": [
        graph_crate("desk", "aethereal_bloomery_desk", &["rlib"], &[]),
        graph_crate("views", "views", &["rlib"], &["desk"]),
        graph_crate("seed", "seed", &["lib"], &["desk", "views"]),
    ] });
    assert!(patch(needed, LEFT_OUT).is_err(), "a packed library that depends on the desk");
}

/// A directory for one test, named for it, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("xtask-sabi-base-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap_or_else(|error| panic!("the directory is made: {error}"));
        Self(root)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Frames `value` into the store at `store`, as Sabi's store keeps it, and answers its reference.
fn put<K: sabi_contracts::Kind>(store: &Path, value: &K) -> Ref<K> {
    let framed = frame(value).unwrap_or_else(|error| panic!("a {} frames: {error:?}", K::NAME));
    let digest = Digest::of(&framed);
    let name = digest.to_string();
    let dir = store.join(&name[..2]);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("the store's directory is made: {error}"));
    fs::write(dir.join(&name), framed).unwrap_or_else(|error| panic!("the artifact is written: {error}"));
    Ref::new(digest)
}

/// The library `name` of metadata `metadata`, framed into `store`, with the objects `objects` framed there too.
fn library(store: &Path, name: &str, metadata: &[u8], objects: &[&[u8]]) -> Library {
    let objects = objects.iter().map(|object| put(store, &Object(object.to_vec()))).collect();
    Library {
        crate_name: name.to_owned(),
        extern_name: None,
        metadata: put(store, &CrateMetadata(metadata.to_vec())),
        code: LibraryCode::Objects { objects },
        source: Some(put(store, &SourceTree::default())),
    }
}

/// The set of `libraries` in Sabi's order, framed into `store`.
fn set(store: &Path, mut libraries: Vec<Library>) -> Digest {
    libraries.sort_by(|first, second| {
        (first.crate_name.as_bytes(), first.metadata.digest())
            .cmp(&(second.crate_name.as_bytes(), second.metadata.digest()))
    });
    put(store, &LibrarySet { libraries }).digest()
}

/// The library as a crate using it was compiled against: with no objects.
fn compiled(library: &Library) -> Library {
    Library { code: LibraryCode::Objects { objects: Vec::new() }, ..library.clone() }
}

#[test]
fn a_built_graph_packs_each_crate_as_it_was_packed_two_versions_of_one_name_apart_and_its_procedural_macros() {
    // Catches a crate taken from a dependent's set, where it has no objects, rather than its own; two versions of one
    // crate folded into one or the wrong one taken as a crate's own; a crate of the sysroot's name taken for the crate;
    // a procedural macro left out or packed without its program; an artifact a library cites left out of the bundle;
    // and a bundle that does not read back as written, raw or gzipped.
    let dir = Dir::new("packs");
    let store = dir.0.join("store");
    let core = library(&store, "core", b"core", &[b"core object"]);
    let sysroot = set(&store, vec![core.clone()]);
    let old = library(&store, "miniz_oxide", b"miniz 0.8.9", &[b"old object"]);
    let new = library(&store, "miniz_oxide", b"miniz 0.9.1", &[b"new object"]);
    let flate = library(&store, "flate", b"flate", &[b"flate object 0", b"flate object 1"]);
    let flate_set = set(&store, vec![core.clone(), compiled(&old), compiled(&new), flate.clone()]);
    let log = format!(
        "compiled id=old name=miniz_oxide at_millis=1\n\
         crate id=old name=miniz_oxide status=packed library-set={} objects=1 wall_millis=1\n\
         crate id=new name=miniz_oxide status=packed library-set={} objects=1 wall_millis=1\n\
         crate id=flate name=flate status=packed library-set={flate_set} objects=2 wall_millis=1\n\
         graph crates=3 ok=3 failed=0 jobs=1 wall_millis=3\n",
        set(&store, vec![core.clone(), old.clone()]),
        set(&store, vec![core.clone(), new.clone()]),
    );
    let program = put(&store, &Module(b"\0asm\x01\0\0\0".to_vec()));
    let metadata_path = dir.0.join("derive_it.rmeta");
    fs::write(&metadata_path, b"derive_it metadata").unwrap_or_else(|error| panic!("the metadata is written: {error}"));
    let described = Described {
        target: None,
        sysroot: Some(sysroot),
        crates: vec![
            simple_graph_crate("old", "miniz_oxide", None, Vec::new()),
            simple_graph_crate("new", "miniz_oxide", None, Vec::new()),
            simple_graph_crate(
                "flate",
                "flate",
                None,
                vec![
                    GraphDep { extern_name: String::from("old"), id: String::from("old") },
                    GraphDep { extern_name: String::from("new"), id: String::from("new") },
                ],
            ),
        ],
        proc_macros: vec![GraphMacro {
            id: String::from("derive_it@0.1.0"),
            crate_name: String::from("derive_it"),
            metadata_path,
            program: program.digest(),
        }],
    };

    let packed = packed_sets(&log).unwrap_or_else(|failure| panic!("the log reads: {}", failure.message()));
    let store = Store(store);
    let packed_libs = libraries(&described, sysroot, &packed, &store)
        .unwrap_or_else(|failure| panic!("it packs: {}", failure.message()));
    let names: Vec<&str> = packed_libs.set.libraries.iter().map(|library| library.crate_name.as_str()).collect();
    assert_eq!(names, ["derive_it", "flate", "miniz_oxide", "miniz_oxide"]);
    assert!(
        packed_libs.set.libraries.contains(&flate)
            && packed_libs.set.libraries.contains(&old)
            && packed_libs.set.libraries.contains(&new)
    );
    let LibraryCode::ProcMacro { program: packed_program } = packed_libs.set.libraries[0].code else {
        panic!("the macro is packed as one");
    };
    assert_eq!(packed_program, program);

    let bundle = bundle_of(&packed_libs, &store).unwrap_or_else(|failure| panic!("it bundles: {}", failure.message()));
    for cited in [
        from_sabi(program.digest()),
        from_sabi(flate.metadata.digest()),
        from_sabi(packed_libs.set.libraries[0].metadata.digest()),
    ] {
        assert!(bundle.artifacts.contains_key(&cited), "{cited} is bundled");
    }
    assert!(!bundle.artifacts.contains_key(&from_sabi(core.metadata.digest())), "the sysroot is not bundled");
    let raw = write_bundle(&bundle).unwrap_or_else(|failure| panic!("it writes: {}", failure.message()));
    for written in [raw.clone(), gzip(&raw).unwrap_or_default()] {
        let read = read_bundle(&written).unwrap_or_else(|failure| panic!("it reads: {}", failure.message()));
        assert_eq!(read, bundle);
    }
    // Tripwire: the layout Bloomery's seed reads, `WRB1`, the set's digest, then the count of artifacts.
    assert_eq!(&raw[..4], b"WRB1");
    assert_eq!(&raw[4..36], &bundle.set.bytes());
    assert_eq!(raw[36..40], u32::try_from(bundle.artifacts.len()).unwrap_or(u32::MAX).to_le_bytes());

    let unpacked = format!("crate id=flate name=flate status=packed-metadata library-set={flate_set} wall_millis=1\n");
    assert!(packed_sets(&unpacked).is_err(), "a library packed as metadata alone links nothing");
    let mut missing = packed;
    missing.remove("old");
    assert!(libraries(&described, sysroot, &missing, &store).is_err(), "a crate the pipe did not pack");
}

#[test]
fn a_graph_is_described_with_its_sysroot_crates_and_procedural_macros_its_paths_from_its_directory() {
    // Catches a procedural macro's metadata read from where the tool runs rather than beside the graph, and the
    // sysroot a graph names ignored.
    let program = Digest::of(b"program");
    let graph = json!({
        "target": "wasm32-unknown-unknown",
        "sysroot_libraries": Digest::of(b"sysroot").to_string(),
        "crates": [graph_crate("views", "views", &["rlib"], &[])],
        "proc_macros": [{
            "id": "derive@0.1.0",
            "crate_name": "derive_it",
            "metadata_path": "macros/derive_it.rmeta",
            "program_digest": program.to_string(),
        }],
    });

    let described = describe(&graph, Path::new("work")).unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_eq!(described.target.as_deref(), Some("wasm32-unknown-unknown"));
    assert_eq!(described.sysroot, Some(Digest::of(b"sysroot")));
    assert_eq!(described.crates.len(), 1);
    assert_eq!(described.crates[0].id, "views");
    assert_eq!(described.crates[0].crate_name, "views");
    assert_eq!(described.crates[0].root, "src/lib.rs");
    let expected = GraphMacro {
        id: String::from("derive@0.1.0"),
        crate_name: String::from("derive_it"),
        metadata_path: Path::new("work").join("macros/derive_it.rmeta"),
        program,
    };
    assert_eq!(described.proc_macros, [expected]);
}

#[test]
fn default_work_dir_respects_cargo_target_dir_and_falls_back_to_workspace_target() {
    // Catches `pack-sabi-base` ignoring `CARGO_TARGET_DIR` and writing staging outputs into `<repo>/target/sabi-base`.
    let root = Path::new("/workspace/repo");
    assert_eq!(
        super::default_work_dir(root, Some(OsStr::new("/cache/target"))),
        PathBuf::from("/cache/target/sabi-base")
    );
    assert_eq!(super::default_work_dir(root, Some(OsStr::new(""))), PathBuf::from("/workspace/repo/target/sabi-base"));
    assert_eq!(super::default_work_dir(root, None), PathBuf::from("/workspace/repo/target/sabi-base"));
}

#[test]
fn clean_work_dir_removes_stale_staging_outputs_without_touching_unrelated_files() {
    // Catches `pack-sabi-base` leaving stale staged graphs, logs, `stage/`, `build-scripts/`, or unit outputs across
    // workspace edits.
    let dir = Dir::new("clean-work");
    let keep = dir.0.join("keep.txt");
    let stale_graph = dir.0.join("base-graph.json");
    let stale_out = dir.0.join("out").join("unit.o");
    let stale_sources = dir.0.join("sources").join("lib.rs");
    let stale_stage = dir.0.join("stage").join("aethereal_ui_0_1_0").join("src").join("lib.rs");
    let stale_build_scripts = dir.0.join("build-scripts").join("dep").join("out.rs");
    for path in [&stale_out, &stale_sources, &stale_stage, &stale_build_scripts] {
        fs::create_dir_all(path.parent().unwrap_or(&dir.0)).unwrap_or_else(|e| panic!("{e}"));
        fs::write(path, b"old").unwrap_or_else(|e| panic!("{e}"));
    }
    fs::write(&keep, b"keep").unwrap_or_else(|e| panic!("{e}"));
    fs::write(&stale_graph, b"{}").unwrap_or_else(|e| panic!("{e}"));

    super::clean_work_dir(&dir.0).unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert!(!stale_graph.exists(), "stale graph removed");
    assert!(!dir.0.join("out").exists(), "stale out dir removed");
    assert!(!dir.0.join("sources").exists(), "stale sources dir removed");
    assert!(!dir.0.join("stage").exists(), "stale stage dir removed");
    assert!(!dir.0.join("build-scripts").exists(), "stale build-scripts dir removed");
    assert!(keep.exists(), "unrelated file preserved");
}

#[test]
fn workspace_source_digests_tracks_workspace_edits_and_ignores_target_and_external_crates() {
    // Catches base-bundle freshness fingerprints missing edits to workspace crates, hashing nested `target/` outputs,
    // or including external registry crates outside the workspace.
    let workspace = Dir::new("ws-digest");
    let external = Dir::new("ext-digest");
    let crate_dir = workspace.0.join("crates").join("sample");
    let src_dir = crate_dir.join("src");
    let target_dir = crate_dir.join("target");
    fs::create_dir_all(&src_dir).unwrap_or_else(|e| panic!("{e}"));
    fs::create_dir_all(&target_dir).unwrap_or_else(|e| panic!("{e}"));
    fs::write(crate_dir.join("Cargo.toml"), b"[package]\nname = \"sample\"\n").unwrap_or_else(|e| panic!("{e}"));
    fs::write(src_dir.join("lib.rs"), b"pub fn v() -> u32 { 1 }").unwrap_or_else(|e| panic!("{e}"));
    fs::write(target_dir.join("ignored.o"), b"a").unwrap_or_else(|e| panic!("{e}"));

    let crates = vec![
        simple_graph_crate("sample@0.1.0", "sample", Some(crate_dir), Vec::new()),
        simple_graph_crate("ext@1.0.0", "ext", Some(external.0.clone()), Vec::new()),
    ];

    let first = super::workspace_source_digests(&workspace.0, &crates, &[])
        .unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_eq!(first.len(), 1, "only workspace crates are fingerprinted");
    assert!(first.contains_key("crates/sample"));

    fs::write(target_dir.join("ignored.o"), b"changed build artifact").unwrap_or_else(|e| panic!("{e}"));
    let after_target = super::workspace_source_digests(&workspace.0, &crates, &[])
        .unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_eq!(first, after_target, "target/ changes do not alter source digest");

    fs::write(src_dir.join("lib.rs"), b"pub fn v() -> u32 { 2 }").unwrap_or_else(|e| panic!("{e}"));
    let after_edit = super::workspace_source_digests(&workspace.0, &crates, &[])
        .unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_ne!(first["crates/sample"], after_edit["crates/sample"], "source edits change digest");
}

#[test]
fn workspace_source_digests_resolves_staged_crates_and_proc_macros_back_to_workspace_dirs() {
    // Catches Sabi staging crate sources into `<work>/stage/<id>` outside the workspace root causing
    // `workspace_source_digests` to skip every crate and never write `<bundle>.sources.toml`.
    let workspace = Dir::new("ws-staged");
    let work_stage = Dir::new("work-stage");

    let ui_dir = workspace.0.join("crates").join("aethereal-ui");
    let ui_src = ui_dir.join("src");
    let views_dir = workspace.0.join("crates").join("chassis").join("guests").join("views");
    let views_src = views_dir.join("src");
    let macro_dir = workspace.0.join("crates").join("aethereal-ui-macros");
    let macro_src = macro_dir.join("src");
    for dir in [&ui_src, &views_src, &macro_src] {
        fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{e}"));
    }
    fs::write(ui_dir.join("Cargo.toml"), b"[package]\nname = \"aethereal-ui\"\n").unwrap_or_else(|e| panic!("{e}"));
    fs::write(ui_src.join("lib.rs"), b"pub fn widget() -> u32 { 1 }\n").unwrap_or_else(|e| panic!("{e}"));
    fs::write(views_dir.join("Cargo.toml"), b"[package]\nname = \"aethereal-bloomery-views\"\n")
        .unwrap_or_else(|e| panic!("{e}"));
    fs::write(views_src.join("lib.rs"), b"pub struct View;\n").unwrap_or_else(|e| panic!("{e}"));
    fs::write(macro_dir.join("Cargo.toml"), b"[package]\nname = \"aethereal-ui-macros\"\n")
        .unwrap_or_else(|e| panic!("{e}"));
    fs::write(macro_src.join("lib.rs"), b"pub fn expand() {}\n").unwrap_or_else(|e| panic!("{e}"));

    let staged_ui = work_stage.0.join("stage").join("aethereal_ui_0_1_0");
    let staged_views = work_stage.0.join("stage").join("aethereal_bloomery_views_0_1_0");
    let staged_ext = work_stage.0.join("stage").join("arrayvec_0_7_8");
    for dir in [&staged_ui, &staged_views, &staged_ext] {
        fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{e}"));
    }

    let crates = vec![
        simple_graph_crate("aethereal_ui_0_1_0", "aethereal_ui", Some(staged_ui), Vec::new()),
        simple_graph_crate(
            "aethereal_bloomery_views_0_1_0",
            "aethereal_bloomery_views",
            Some(staged_views),
            Vec::new(),
        ),
        simple_graph_crate("arrayvec_0_7_8", "arrayvec", Some(staged_ext), Vec::new()),
    ];
    let proc_macros = vec![GraphMacro {
        id: String::from("aethereal-ui-macros@0.1.0"),
        crate_name: String::from("aethereal_ui_macros"),
        metadata_path: work_stage.0.join("macros").join("aethereal_ui_macros.rmeta"),
        program: Digest::of(b"macro"),
    }];

    let first = super::workspace_source_digests(&workspace.0, &crates, &proc_macros)
        .unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_eq!(first.len(), 3, "workspace crates and proc-macros resolved; external crate ignored");
    assert!(first.contains_key("crates/aethereal-ui"));
    assert!(first.contains_key("crates/chassis/guests/views"));
    assert!(first.contains_key("crates/aethereal-ui-macros"));

    fs::write(ui_src.join("lib.rs"), b"pub fn widget() -> u32 { 2 }\n").unwrap_or_else(|e| panic!("{e}"));
    let after_edit = super::workspace_source_digests(&workspace.0, &crates, &proc_macros)
        .unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_ne!(
        first["crates/aethereal-ui"], after_edit["crates/aethereal-ui"],
        "edits to real workspace crate change digest even when staged copy is untouched"
    );
}

#[test]
fn build_repack_recipe_captures_workspace_graph_third_party_lock_and_out_dir_and_round_trips() {
    // Catches `pack-sabi-base` omitting workspace deps, third-party metadata digests, proc-macro tracking, Cargo.lock
    // stamps, or `OUT_DIR` from the `[repack]` sidecar section.
    let workspace = Dir::new("recipe-ws");
    let data_dir = workspace.0.join("crates").join("aethereal-data");
    let render_dir = workspace.0.join("crates").join("aethereal-ichor-render");
    let macro_dir = workspace.0.join("crates").join("aethereal-data-derive");
    let base_dir = workspace.0.join("crates").join("aethereal-bloomery-sabi-base");
    for dir in [&data_dir, &render_dir, &macro_dir, &base_dir] {
        fs::create_dir_all(dir.join("src")).unwrap_or_else(|e| panic!("{e}"));
    }
    fs::write(data_dir.join("Cargo.toml"), b"[package]\nname = \"aethereal-data\"\n").unwrap_or_else(|e| panic!("{e}"));
    fs::write(render_dir.join("Cargo.toml"), b"[package]\nname = \"aethereal-ichor-render\"\n")
        .unwrap_or_else(|e| panic!("{e}"));
    fs::write(macro_dir.join("Cargo.toml"), b"[package]\nname = \"aethereal-data-derive\"\n")
        .unwrap_or_else(|e| panic!("{e}"));
    fs::write(base_dir.join("Cargo.toml"), b"[package]\nname = \"aethereal-bloomery-sabi-base\"\n")
        .unwrap_or_else(|e| panic!("{e}"));
    fs::write(
        workspace.0.join("Cargo.lock"),
        b"[[package]]\nname = \"blake3\"\nversion = \"1.8.2\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
    )
    .unwrap_or_else(|e| panic!("{e}"));

    let blake3_meta = aethereal_data::Digest::of(b"blake3-meta");
    let derive_meta = aethereal_data::Digest::of(b"derive-meta");
    let described = Described {
        target: Some(String::from("wasm32-unknown-unknown")),
        sysroot: None,
        crates: vec![
            GraphCrate {
                id: String::from("blake3_1_8_2"),
                crate_name: String::from("blake3"),
                root: String::from("src/lib.rs"),
                source_dir: None,
                flags: vec![String::from("--edition"), String::from("2021")],
                env: BTreeMap::from([(String::from("CARGO_PKG_NAME"), String::from("blake3"))]),
                deps: Vec::new(),
                proc_macro_deps: Vec::new(),
            },
            GraphCrate {
                id: String::from("data_0_1_0"),
                crate_name: String::from("aethereal_data"),
                root: String::from("src/lib.rs"),
                source_dir: Some(data_dir),
                flags: vec![
                    String::from("--crate-name"),
                    String::from("aethereal_data"),
                    String::from("--edition"),
                    String::from("2024"),
                    String::from("--crate-type"),
                    String::from("lib"),
                    String::from("--cfg"),
                    String::from("feature=\"json\""),
                    String::from("-C"),
                    String::from("opt-level=3"),
                ],
                env: BTreeMap::from([(String::from("CARGO_CRATE_NAME"), String::from("aethereal_data"))]),
                deps: vec![GraphDep { extern_name: String::from("blake3"), id: String::from("blake3_1_8_2") }],
                proc_macro_deps: vec![GraphProcMacroDep {
                    extern_name: String::from("aethereal_data_derive"),
                    proc_macro_id: String::from("aethereal-data-derive@0.1.0"),
                }],
            },
            GraphCrate {
                id: String::from("ichor_render_0_1_0"),
                crate_name: String::from("aethereal_ichor_render"),
                root: String::from("src/lib.rs"),
                source_dir: Some(render_dir),
                flags: vec![
                    String::from("--edition"),
                    String::from("2024"),
                    String::from("--crate-type"),
                    String::from("lib"),
                ],
                env: BTreeMap::from([(String::from("OUT_DIR"), String::from("/_sabi_out"))]),
                deps: vec![GraphDep { extern_name: String::from("aethereal_data"), id: String::from("data_0_1_0") }],
                proc_macro_deps: Vec::new(),
            },
        ],
        proc_macros: vec![GraphMacro {
            id: String::from("aethereal-data-derive@0.1.0"),
            crate_name: String::from("aethereal_data_derive"),
            metadata_path: PathBuf::from("macros/derive.rmeta"),
            program: Digest::of(b"prog"),
        }],
    };
    let crate_meta = BTreeMap::from([(String::from("blake3_1_8_2"), blake3_meta)]);
    let macro_meta = BTreeMap::from([(String::from("aethereal-data-derive@0.1.0"), derive_meta)]);

    let recipe = super::build_repack_recipe(&workspace.0, &described, &crate_meta, &macro_meta)
        .unwrap_or_else(|failure| panic!("recipe builds: {}", failure.message()));
    assert_eq!(recipe.version, REPACK_RECIPE_VERSION);
    assert_eq!(recipe.proc_macros.len(), 1);
    assert_eq!(recipe.proc_macros[0].workspace_dir, "crates/aethereal-data-derive");
    assert!(recipe.third_party_lock.contains_key("blake3"));
    assert_eq!(recipe.crates.len(), 2);

    let data_crate = recipe.crates.iter().find(|k| k.crate_name == "aethereal_data").expect("data crate");
    assert_eq!(data_crate.cfgs, [Str::from_static("feature=\"json\"")]);
    assert!(data_crate.deps.contains(&RepackDep::Prebuilt {
        extern_name: Str::from_static("blake3"),
        crate_name: Str::from_static("blake3"),
        metadata: blake3_meta,
    }));
    assert!(data_crate.deps.contains(&RepackDep::ProcMacro {
        extern_name: Str::from_static("aethereal_data_derive"),
        crate_name: Str::from_static("aethereal_data_derive"),
        metadata: derive_meta,
    }));

    let render_crate = recipe.crates.iter().find(|k| k.crate_name == "aethereal_ichor_render").expect("render crate");
    assert_eq!(render_crate.build_script, BuildScriptOutputs::StagedOutDir(Str::from_static("/_sabi_out")));

    let rendered = render(WORKSPACE_ABI, &BTreeMap::new(), SidecarRecipe::Present(recipe.clone()))
        .unwrap_or_else(|failure| panic!("renders: {}", failure.message()));
    let parsed = parse_sidecar(&rendered).unwrap_or_else(|error| panic!("parses: {error}"));
    assert_eq!(parsed.recipe, SidecarRecipe::Present(recipe));
}

#[test]
fn a_sidecar_records_the_abi_beside_the_crates_under_the_names_bloomery_reads() {
    // Catches a stamp of something other than the guest SDK's own hash, the hash cut to a TOML integer's 63 bits or
    // written without its leading zeros, which Bloomery refuses, and `[crates]` moved or renamed.
    let digests = BTreeMap::from([(String::from("crates/sample"), String::from("abc123"))]);
    let text = render(WORKSPACE_ABI, &digests, SidecarRecipe::Absent)
        .unwrap_or_else(|failure| panic!("{}", failure.message()));

    // Tripwire: the sidecar's text, whose names and forms Bloomery's seed reads in a crate this one does not build.
    let expected =
        format!("[abi]\nguest_abi_hash = \"0x{GUEST_ABI_HASH:016x}\"\n\n[crates]\n\"crates/sample\" = \"abc123\"\n");
    assert_eq!(text, expected);

    let short = render(AbiStamp { guest_abi_hash: 0xAB }, &BTreeMap::new(), SidecarRecipe::Absent);
    let short = short.unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_eq!(short, "[abi]\nguest_abi_hash = \"0x00000000000000ab\"\n");
}

#[test]
fn a_sidecar_of_no_workspace_crates_records_the_abi_and_no_crates_table() {
    // Catches the ABI left unwritten when nothing was fingerprinted, and an empty `[crates]`, which Bloomery would take
    // for a bundle whose every crate is fresh.
    let text = render(WORKSPACE_ABI, &BTreeMap::new(), SidecarRecipe::Absent)
        .unwrap_or_else(|failure| panic!("{}", failure.message()));
    let table: toml::Table = text.parse().unwrap_or_else(|error| panic!("the sidecar reads: {error}"));

    assert!(table.contains_key("abi"));
    assert!(!table.contains_key("crates"));
}

#[test]
fn test_harness_helpers_strip_sysroot_test_parse_compile_log_and_pack_into_bundle() {
    // Catches sysroot `test` remaining when building the drop-in harness, compile log parsing regressions, or
    // `attach_test_harness` dropping the custom `test` crate or its artifacts from the final WRB1 bundle.
    let dir = Dir::new("test-harness-pack");
    let store = Store(dir.0.join("store"));

    let put_kind = |bytes: Vec<u8>| store.put(&bytes).unwrap_or_else(|failure| panic!("{}", failure.message()));
    let core_meta = put_kind(frame(&CrateMetadata(b"core-meta".to_vec())).unwrap_or_default());
    let sys_test_meta = put_kind(frame(&CrateMetadata(b"sys-test-meta".to_vec())).unwrap_or_default());
    let core_lib = Library {
        crate_name: String::from("core"),
        extern_name: None,
        metadata: Ref::new(core_meta),
        code: LibraryCode::Objects { objects: Vec::new() },
        source: None,
    };
    let sys_test_lib = Library {
        crate_name: String::from("test"),
        extern_name: None,
        metadata: Ref::new(sys_test_meta),
        code: LibraryCode::Objects { objects: Vec::new() },
        source: None,
    };
    let sysroot_set =
        put_kind(frame(&LibrarySet { libraries: vec![core_lib.clone(), sys_test_lib] }).unwrap_or_default());

    let stripped_digest = super::pack::sysroot_without_test(&store, sysroot_set)
        .unwrap_or_else(|failure| panic!("strips sysroot test: {}", failure.message()));
    let stripped: LibrarySet =
        sabi_contracts::unframe(&store.get(stripped_digest).unwrap_or_else(|f| panic!("{}", f.message())))
            .unwrap_or_else(|error| panic!("unframes: {error}"));
    let names: Vec<&str> = stripped.libraries.iter().map(|lib| lib.crate_name.as_str()).collect();
    assert_eq!(names, ["core"]);

    let harness_meta = put_kind(frame(&CrateMetadata(b"bloomery-harness-meta".to_vec())).unwrap_or_default());
    let harness_obj = put_kind(frame(&Object(b"bloomery-harness-obj".to_vec())).unwrap_or_default());
    let harness_src = put_kind(frame(&SourceTree::default()).unwrap_or_default());
    let harness_lib = Library {
        crate_name: String::from("test"),
        extern_name: Some(String::from("test")),
        metadata: Ref::new(harness_meta),
        code: LibraryCode::Objects { objects: vec![Ref::new(harness_obj)] },
        source: Some(Ref::new(harness_src)),
    };
    let compiled_set = put_kind(frame(&LibrarySet { libraries: vec![core_lib, harness_lib] }).unwrap_or_default());
    let log = format!("ran wall_millis=12\npacked library-set={compiled_set} objects=1\n");
    assert_eq!(super::pack::parse_packed_compile_set(&log).ok(), Some(compiled_set));
    assert!(super::pack::parse_packed_compile_set("analyse-failed\n").is_err());

    let extracted = super::pack::extract_test_harness(&store, compiled_set)
        .unwrap_or_else(|failure| panic!("extracts harness: {}", failure.message()));
    assert_eq!(extracted.crate_name, "test");
    assert_eq!(extracted.extern_name, None);

    let mut packed = super::pack::PackedLibraries {
        set: LibrarySet { libraries: Vec::new() },
        extra: BTreeMap::new(),
        crate_metadata: BTreeMap::new(),
        macro_metadata: BTreeMap::new(),
    };
    super::pack::attach_test_harness(&mut packed, extracted);
    let bundle = bundle_of(&packed, &store).unwrap_or_else(|failure| panic!("bundles: {}", failure.message()));
    let found = bundle.find_test_harness().unwrap_or_else(|error| panic!("finds harness: {error}"));
    assert_eq!(found.map(|lib| lib.metadata.digest()), Some(harness_meta));
    assert!(bundle.artifacts.contains_key(&from_sabi(harness_obj)));

    let workspace = Dir::new("harness-repack-crate");
    let harness_dir = workspace.0.join(super::TEST_HARNESS_DIR);
    fs::create_dir_all(&harness_dir).expect("create harness dir");
    fs::write(harness_dir.join("Cargo.toml"), "[package]\nname = \"aethereal-bloomery-test-harness\"\n")
        .expect("write manifest");
    let repack_entry = super::test_harness_repack_crate(&workspace.0)
        .unwrap_or_else(|failure| panic!("repack crate: {}", failure.message()));
    assert_eq!(repack_entry.crate_name, "test");
    assert_eq!(repack_entry.workspace_dir, super::TEST_HARNESS_DIR);
    assert!(repack_entry.deps.is_empty());
}
