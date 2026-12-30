//! Patching a graph, and packing a synthetic store as `sabi-pipe graph` leaves one.

use super::LEFT_OUT;
use super::graph::{Described, GraphCrate, GraphMacro, describe, patch};
use super::pack::{Bundle, Store, gzip, libraries, packed_sets};
use super::sidecar::{AbiStamp, render};
use aethereal_actor::GUEST_ABI_HASH;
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
        sysroot: Some(sysroot),
        crates: vec![
            GraphCrate {
                id: String::from("old"),
                crate_name: String::from("miniz_oxide"),
                source_dir: None,
                deps: Vec::new(),
            },
            GraphCrate {
                id: String::from("new"),
                crate_name: String::from("miniz_oxide"),
                source_dir: None,
                deps: Vec::new(),
            },
            GraphCrate {
                id: String::from("flate"),
                crate_name: String::from("flate"),
                source_dir: None,
                deps: vec![String::from("old"), String::from("new")],
            },
        ],
        proc_macros: vec![GraphMacro {
            crate_name: String::from("derive_it"),
            metadata_path,
            program: program.digest(),
        }],
    };

    let packed = packed_sets(&log).unwrap_or_else(|failure| panic!("the log reads: {}", failure.message()));
    let store = Store(store);
    let (packed_set, extra) = libraries(&described, sysroot, &packed, &store)
        .unwrap_or_else(|failure| panic!("it packs: {}", failure.message()));
    let names: Vec<&str> = packed_set.libraries.iter().map(|library| library.crate_name.as_str()).collect();
    assert_eq!(names, ["derive_it", "flate", "miniz_oxide", "miniz_oxide"]);
    assert!(
        packed_set.libraries.contains(&flate)
            && packed_set.libraries.contains(&old)
            && packed_set.libraries.contains(&new)
    );
    let LibraryCode::ProcMacro { program: packed_program } = packed_set.libraries[0].code else {
        panic!("the macro is packed as one");
    };
    assert_eq!(packed_program, program);

    let bundle =
        Bundle::of(&packed_set, &extra, &store).unwrap_or_else(|failure| panic!("it bundles: {}", failure.message()));
    for cited in [program.digest(), flate.metadata.digest(), packed_set.libraries[0].metadata.digest()] {
        assert!(bundle.artifacts.contains_key(&cited), "{cited} is bundled");
    }
    assert!(!bundle.artifacts.contains_key(&core.metadata.digest()), "the sysroot is not bundled");
    let raw = bundle.write().unwrap_or_else(|failure| panic!("it writes: {}", failure.message()));
    for written in [raw.clone(), gzip(&raw).unwrap_or_default()] {
        let read = Bundle::read(&written).unwrap_or_else(|failure| panic!("it reads: {}", failure.message()));
        assert_eq!(read, bundle);
    }
    // Tripwire: the layout Bloomery's seed reads, `WRB1`, the set's digest, then the count of artifacts.
    assert_eq!(&raw[..4], b"WRB1");
    assert_eq!(&raw[4..36], bundle.set.bytes());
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
    assert_eq!(described.sysroot, Some(Digest::of(b"sysroot")));
    assert_eq!(
        described.crates,
        [GraphCrate {
            id: String::from("views"),
            crate_name: String::from("views"),
            source_dir: None,
            deps: Vec::new()
        }]
    );
    let expected = GraphMacro {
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
        GraphCrate {
            id: String::from("sample@0.1.0"),
            crate_name: String::from("sample"),
            source_dir: Some(crate_dir),
            deps: Vec::new(),
        },
        GraphCrate {
            id: String::from("ext@1.0.0"),
            crate_name: String::from("ext"),
            source_dir: Some(external.0.clone()),
            deps: Vec::new(),
        },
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
        GraphCrate {
            id: String::from("aethereal_ui_0_1_0"),
            crate_name: String::from("aethereal_ui"),
            source_dir: Some(staged_ui),
            deps: Vec::new(),
        },
        GraphCrate {
            id: String::from("aethereal_bloomery_views_0_1_0"),
            crate_name: String::from("aethereal_bloomery_views"),
            source_dir: Some(staged_views),
            deps: Vec::new(),
        },
        GraphCrate {
            id: String::from("arrayvec_0_7_8"),
            crate_name: String::from("arrayvec"),
            source_dir: Some(staged_ext),
            deps: Vec::new(),
        },
    ];
    let proc_macros = vec![GraphMacro {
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
fn a_sidecar_records_the_abi_beside_the_crates_under_the_names_bloomery_reads() {
    // Catches a stamp of something other than the guest SDK's own hash, the hash cut to a TOML integer's 63 bits or
    // written without its leading zeros, which Bloomery refuses, and `[crates]` moved or renamed.
    let digests = BTreeMap::from([(String::from("crates/sample"), String::from("abc123"))]);
    let text = render(&AbiStamp::WORKSPACE, &digests).unwrap_or_else(|failure| panic!("{}", failure.message()));

    // Tripwire: the sidecar's text, whose names and forms Bloomery's seed reads in a crate this one does not build.
    let expected =
        format!("[abi]\nguest_abi_hash = \"0x{GUEST_ABI_HASH:016x}\"\n\n[crates]\n\"crates/sample\" = \"abc123\"\n");
    assert_eq!(text, expected);

    let short = render(&AbiStamp { guest_abi_hash: 0xAB }, &BTreeMap::new());
    let short = short.unwrap_or_else(|failure| panic!("{}", failure.message()));
    assert_eq!(short, "[abi]\nguest_abi_hash = \"0x00000000000000ab\"\n");
}

#[test]
fn a_sidecar_of_no_workspace_crates_records_the_abi_and_no_crates_table() {
    // Catches the ABI left unwritten when nothing was fingerprinted, and an empty `[crates]`, which Bloomery would take
    // for a bundle whose every crate is fresh.
    let text = render(&AbiStamp::WORKSPACE, &BTreeMap::new()).unwrap_or_else(|failure| panic!("{}", failure.message()));
    let table: toml::Table = text.parse().unwrap_or_else(|error| panic!("the sidecar reads: {error}"));

    assert!(table.contains_key("abi"));
    assert!(!table.contains_key("crates"));
}
