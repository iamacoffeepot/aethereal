//! A plan driven through whole builds, each step answered here with framed results as Sabi's programs write them.

use super::*;
use crate::samples::{kept, library, node};
use crate::{BuildGraph, CrateType, PrebuiltLibrary};
use aethereal_data::text;
use alloc::vec;
use sabi_contracts::{
    AnalyseInput, Blob, CrateMetadata, Diagnostics, EmitOutcome, Kind, Library, LibraryCode, LibrarySet,
    LinkDirectives, LinkInput, LinkOutcome, Module, Object, UnitIr, frame, unframe,
};

/// The framed object `bytes` of a prebuilt library.
fn object(bytes: &[u8]) -> Vec<u8> {
    frame(&Object(bytes.to_vec())).unwrap_or_default()
}

/// The framed program `bytes` of a prebuilt procedural macro.
fn program(bytes: &[u8]) -> Vec<u8> {
    frame(&Module(bytes.to_vec())).unwrap_or_default()
}

/// The framed one-library set of the sysroot's `core`.
fn core_set() -> Vec<u8> {
    let mut core = library("core", b"core metadata");
    core.code = LibraryCode::Objects { objects: vec![sabi_contracts::reference::<Object>(&object(b"core object"))] };
    frame(&LibrarySet { libraries: vec![core] }).unwrap_or_default()
}

/// A plan of `lib_a` and `app`, which depends on it, over a base layer of `core` alone.
fn plan() -> Plan {
    let graph = BuildGraph {
        target: text!("app"),
        crates: vec![node("app", CrateType::Cdylib, &["lib_a"]), node("lib_a", CrateType::Rlib, &[])],
    };
    let order = graph.validate().unwrap_or_else(|error| panic!("the graph is valid: {error}"));
    let core = kept(&core_set());
    let base = BaseLayer {
        triple: text!("wasm32-unknown-unknown"),
        sysroot_libraries: vec![PrebuiltLibrary { crate_name: text!("core"), set: core.sabi_digest }],
        libraries: Vec::new(),
        artifacts: vec![core],
    };
    let file = |text: &str| vec![(Str::from_static("src/lib.rs"), text.as_bytes().to_vec())];
    let programs = Programs {
        analyse: Digest::of(b"analyse.wasm"),
        emit: Digest::of(b"emit.wasm"),
        link: Digest::of(b"link.wasm"),
    };
    let inputs = Inputs { graph, order, base, sources: vec![file("pub fn a() {}"), file("fn app() {}")], programs };

    Plan::new(inputs).unwrap_or_else(|failure| panic!("the plan is made: {failure:?}"))
}

/// Frames `value` into the plan's store.
fn put<K: Kind>(plan: &mut Plan, value: &K) -> Ref<K> {
    plan.store_mut().put_kind(value).unwrap_or_else(|_| panic!("a {} frames", K::NAME))
}

/// Answers `step` with `result`, framed into the store with what it cites.
fn answer<K: Kind>(plan: &mut Plan, step: &Step, result: &K) {
    let result = put(plan, result);
    plan.answered(step.id, from_sabi(result.digest())).unwrap_or_else(|error| panic!("{error}"));
}

/// An analysis of the crate `name` that compiled to a unit of each name in `units`, linked with `linked`.
fn compiled(plan: &mut Plan, name: &str, units: &[&str], linked: Vec<u32>) -> AnalyseResult {
    let diagnostics = put(plan, &Diagnostics { items: vec![alloc::format!(r#"{{"rendered":"warning: {name}\n"}}"#)] });
    let empty = put(plan, &Blob(Vec::new()));
    let metadata = put(plan, &CrateMetadata(name.as_bytes().to_vec()));
    let units = units
        .iter()
        .map(|unit| {
            let unit = UnitIr {
                name: (*unit).into(),
                target: "wasm32-unknown-unknown".into(),
                cranelift_version: "0".into(),
                flags: BTreeMap::new(),
                symbols: Vec::new(),
                functions: Vec::new(),
                data: Vec::new(),
                source_files: Vec::new(),
                source_locations: Vec::new(),
                debug: None,
            };
            put(plan, &unit)
        })
        .collect();
    let outcome = AnalyseOutcome::Compiled {
        metadata,
        units,
        link: LinkDirectives::default(),
        crate_types: Vec::new(),
        linked_libraries: linked,
        symbols: None,
    };

    AnalyseResult { diagnostics, outcome, standard_output: empty, standard_error: empty, outputs: Vec::new() }
}

/// An emit that lowered its unit to an object of `bytes`.
fn emitted(plan: &mut Plan, bytes: &[u8]) -> EmitResult {
    let object = put(plan, &Object(bytes.to_vec()));
    EmitResult { outcome: EmitOutcome::Emitted { object } }
}

/// Advances `plan`, filling from `kept` each artifact it names to fetch, until it needs none.
fn advance(plan: &mut Plan, kept: &BTreeMap<Digest, Vec<u8>>) -> Advanced {
    let mut all = Advanced::default();
    loop {
        let advanced = plan.advance();
        all.ready.extend(advanced.ready);
        all.accepted.extend(advanced.accepted);
        if advanced.fetch.is_empty() {
            return all;
        }
        for blob in advanced.fetch {
            let Some(bytes) = kept.get(&blob.sabi_digest) else {
                panic!("the journal keeps {}", blob.sabi_digest);
            };
            plan.store_mut().fill(blob.sabi_digest, bytes.clone()).unwrap_or_else(|error| panic!("{error}"));
        }
    }
}

/// What the steps `ready` are, as their stage, crate, and unit.
fn named(ready: &[Step]) -> Vec<(BuildStage, &str, &str)> {
    ready.iter().map(|step| (step.stage, step.crate_name.as_str(), step.unit_name.as_str())).collect()
}

/// The framed input of `step`, read from the plan's store as a `K`.
fn input<K: Kind>(plan: &Plan, step: &Step) -> K {
    let bytes = plan.store().bytes(step.input).unwrap_or_else(|_| panic!("the input is held"));
    unframe::<K>(bytes).unwrap_or_else(|error| panic!("the input is a {}: {error:?}", K::NAME))
}

#[test]
fn a_two_crate_build_compiles_its_library_first_emits_units_side_by_side_and_links_with_the_library_s_objects() {
    // Catches a dependent analysed before its library compiled, units emitted one after another, a library named
    // without its extern name, a link handed out before the library's objects exist, without them, or without the object
    // that names what it takes from them (a start-up hook in a library is then dropped with no word), and diagnostics of
    // a crate lost on the way to the build's end.
    let kept = BTreeMap::from([(Digest::of(&core_set()), core_set())]);
    let mut plan = plan();

    let first = advance(&mut plan, &kept);
    assert_eq!(named(&first.ready), [(BuildStage::Analyse, "lib_a", "lib_a")]);
    let analyse_lib = &first.ready[0];
    assert_eq!(analyse_lib.module, Digest::of(b"analyse.wasm"));
    let lib_input = input::<AnalyseInput>(&plan, analyse_lib);
    assert_eq!(lib_input.root, "src/lib.rs");
    let lib_set = plan.store().kind(lib_input.libraries).unwrap_or_else(|_| panic!("the set is held"));
    assert_eq!(lib_set.libraries.iter().map(|library| library.crate_name.as_str()).collect::<Vec<_>>(), ["core"]);

    let analysis = compiled(&mut plan, "lib_a", &["lib_a.0", "lib_a.1"], vec![0]);
    answer(&mut plan, analyse_lib, &analysis);
    let second = advance(&mut plan, &kept);
    assert_eq!(second.accepted, [analyse_lib.id]);
    assert_eq!(
        named(&second.ready),
        [
            (BuildStage::Emit, "lib_a", "unit-0"),
            (BuildStage::Emit, "lib_a", "unit-1"),
            (BuildStage::Analyse, "app", "app")
        ]
    );
    let app_input = input::<AnalyseInput>(&plan, &second.ready[2]);
    let app_set = plan.store().kind(app_input.libraries).unwrap_or_else(|_| panic!("the set is held"));
    let lib_a = app_set.libraries.iter().find(|library| library.crate_name == "lib_a");
    assert_eq!(lib_a.and_then(|library| library.extern_name.as_deref()), Some("lib_a"));
    assert_eq!(lib_a.map(|library| &library.code), Some(&LibraryCode::Objects { objects: Vec::new() }));

    let mut analysis = compiled(&mut plan, "app", &["app.0"], vec![0, 1]);
    let names_symbols = put(&mut plan, &Object(b"names what the link takes".to_vec()));
    if let AnalyseOutcome::Compiled { symbols, .. } = &mut analysis.outcome {
        *symbols = Some(names_symbols);
    }
    answer(&mut plan, &second.ready[2], &analysis);
    let third = advance(&mut plan, &kept);
    assert_eq!(named(&third.ready), [(BuildStage::Emit, "app", "unit-0")]);

    let objects: [(&Step, &[u8]); 3] =
        [(&second.ready[0], b"lib object 0"), (&second.ready[1], b"lib object 1"), (&third.ready[0], b"app object")];
    for (step, bytes) in &objects[..2] {
        let result = emitted(&mut plan, bytes);
        answer(&mut plan, step, &result);
    }
    let fourth = advance(&mut plan, &kept);
    assert!(fourth.ready.is_empty(), "the app's own unit is still out: {:?}", named(&fourth.ready));
    let result = emitted(&mut plan, objects[2].1);
    answer(&mut plan, objects[2].0, &result);
    let fifth = advance(&mut plan, &kept);
    assert_eq!(named(&fifth.ready), [(BuildStage::Link, "app", "app")]);

    let link = input::<LinkInput>(&plan, &fifth.ready[0]);
    assert_eq!(
        link.objects,
        [
            names_symbols,
            sabi_contracts::reference::<Object>(&frame(&Object(b"app object".to_vec())).unwrap_or_default())
        ]
    );
    let libraries = plan.store().kind(link.libraries).unwrap_or_else(|_| panic!("the libraries are held"));
    let linked: Vec<(&str, usize)> =
        libraries.libraries.iter().map(|library| (library.crate_name.as_str(), library.objects.len())).collect();
    assert_eq!(linked, [("core", 1), ("lib_a", 2)]);

    let wasm = b"\0asm\x01\0\0\0".to_vec();
    let diagnostics = put(&mut plan, &Diagnostics::default());
    let module = put(&mut plan, &Module(wasm.clone()));
    let standard_output = put(&mut plan, &Blob(Vec::new()));
    let result = LinkResult { diagnostics, outcome: LinkOutcome::Linked { module }, standard_output };
    answer(&mut plan, &fifth.ready[0], &result);
    let last = advance(&mut plan, &kept);
    assert_eq!(last.accepted, [fifth.ready[0].id]);
    assert_eq!(plan.outcome(), &Outcome::Linked { wasm, diagnostics: text!("warning: lib_a\nwarning: app\n") });
}

#[test]
fn a_crate_that_does_not_compile_fails_the_build_at_its_step_with_its_diagnostics() {
    // Catches a failed analysis taken as a compiled crate with no units, the failing step not named, which the driver
    // records as failed, and its diagnostics lost.
    let kept = BTreeMap::from([(Digest::of(&core_set()), core_set())]);
    let mut plan = plan();
    let first = advance(&mut plan, &kept);

    let diagnostics = put(&mut plan, &Diagnostics { items: vec![String::from(r#"{"rendered":"error: nope\n"}"#)] });
    let empty = put(&mut plan, &Blob(Vec::new()));
    let failed = AnalyseResult {
        diagnostics,
        outcome: AnalyseOutcome::Failed {},
        standard_output: empty,
        standard_error: empty,
        outputs: Vec::new(),
    };
    answer(&mut plan, &first.ready[0], &failed);
    let after = advance(&mut plan, &kept);

    assert!(after.ready.is_empty() && after.accepted.is_empty());
    let failure = Failure {
        crate_name: text!("lib_a"),
        step: Some(first.ready[0].id),
        detail: text!("`lib_a` did not compile"),
        diagnostics: text!("error: nope\n"),
    };
    assert_eq!(plan.outcome(), &Outcome::Failed(failure));
    assert!(plan.advance().ready.is_empty());
}

/// The framed one-library set of `library`, and the base layer's entry for it.
fn prebuilt_of(library: Library) -> (Vec<u8>, PrebuiltLibrary) {
    let crate_name = Str::copy_str(&library.crate_name);
    let set = frame(&LibrarySet { libraries: vec![library] }).unwrap_or_default();
    let entry = PrebuiltLibrary { crate_name, set: Digest::of(&set) };

    (set, entry)
}

/// A plan of `app`, depending on the crate of the graph `lib_a` and on each prebuilt crate `prebuilt` names by its
/// extern name, over a base layer of `core`, with an object, and, each with its metadata: `flate`, which was compiled against both versions of `miniz_oxide`;
/// those two versions; the procedural macro `derive_it`, with its program; and a prebuilt `lib_a`, which the graph's shadows. Answers the
/// plan, or why it was not made, and every framed set the journal keeps.
fn prebuilt_plan(prebuilt: &[(&'static str, &'static str)]) -> (Result<Plan, Failure>, BTreeMap<Digest, Vec<u8>>) {
    let mut flate = library("flate", b"flate metadata");
    flate.code = LibraryCode::Objects { objects: vec![sabi_contracts::reference::<Object>(&object(b"flate object"))] };
    let mut derive = library("derive_it", b"derive metadata");
    derive.code = LibraryCode::ProcMacro { program: sabi_contracts::reference::<Module>(&program(b"derive program")) };
    let libraries = [
        flate,
        library("miniz_oxide", b"miniz 0.8.9"),
        library("miniz_oxide", b"miniz 0.9.1"),
        derive,
        library("lib_a", b"prebuilt lib_a"),
    ];
    let mut journal = BTreeMap::new();
    let mut entries = Vec::new();
    let mut artifacts = Vec::new();
    let metadata: [&[u8]; 6] =
        [b"core metadata", b"flate metadata", b"miniz 0.8.9", b"miniz 0.9.1", b"derive metadata", b"prebuilt lib_a"];
    let metadata = metadata.map(|bytes| frame(&CrateMetadata(bytes.to_vec())).unwrap_or_default());
    let framed = [core_set(), object(b"core object"), object(b"flate object"), program(b"derive program")];
    for framed in framed.into_iter().chain(metadata) {
        artifacts.push(kept(&framed));
        journal.insert(Digest::of(&framed), framed);
    }
    for library in libraries {
        let (set, entry) = prebuilt_of(library);
        artifacts.push(kept(&set));
        journal.insert(entry.set, set);
        entries.push(entry);
    }

    let mut app = node("app", CrateType::Cdylib, &["lib_a"]);
    app.deps.extend(prebuilt.iter().map(|(extern_name, crate_name)| crate::CrateDep {
        extern_name: Str::from_static(extern_name),
        target: DepTarget::Prebuilt(Str::from_static(crate_name)),
    }));
    let graph = BuildGraph { target: text!("app"), crates: vec![app, node("lib_a", CrateType::Rlib, &[])] };
    let order = graph.validate().unwrap_or_else(|error| panic!("the graph is valid: {error}"));
    let base = BaseLayer {
        triple: text!("wasm32-unknown-unknown"),
        sysroot_libraries: vec![PrebuiltLibrary { crate_name: text!("core"), set: Digest::of(&core_set()) }],
        libraries: entries,
        artifacts,
    };
    let file = |text: &str| vec![(Str::from_static("src/lib.rs"), text.as_bytes().to_vec())];
    let programs = Programs {
        analyse: Digest::of(b"analyse.wasm"),
        emit: Digest::of(b"emit.wasm"),
        link: Digest::of(b"link.wasm"),
    };
    let inputs = Inputs { graph, order, base, sources: vec![file("pub fn a() {}"), file("fn app() {}")], programs };

    (Plan::new(inputs), journal)
}

/// A library as a test compares one: its crate name, its extern name, and its metadata.
type Named = (String, Option<String>, Digest);

/// The digest of `library`'s metadata.
fn metadata_of(library: &Library) -> Digest {
    from_sabi(library.metadata.digest())
}

/// Each library of the set `step` is analysed against, sorted.
fn analysed_against(plan: &Plan, step: &Step) -> Vec<Named> {
    let set = plan.store().kind(input::<AnalyseInput>(plan, step).libraries).unwrap_or_else(|_| panic!("held"));
    let mut named: Vec<Named> = set
        .libraries
        .iter()
        .map(|library| (library.crate_name.clone(), library.extern_name.clone(), metadata_of(library)))
        .collect();
    named.sort();
    named
}

#[test]
fn prebuilt_crates_are_named_by_the_crates_using_them_reached_unnamed_otherwise_and_shadowed_by_the_graph() {
    // Catches a prebuilt crate a crate names given no extern name, so rustc cannot find it; one it reaches only
    // through another prebuilt crate left out, or only one version of two of one name kept, so rustc cannot resolve
    // what `flate` was compiled against; a prebuilt crate of a name the graph compiles kept beside the graph's, which
    // rustc would see as two crates of one name; and a procedural macro's program handed to the link.
    let (plan, kept) = prebuilt_plan(&[("flate", "flate"), ("derive", "derive_it")]);
    let mut plan = plan.unwrap_or_else(|failure| panic!("the plan is made: {failure:?}"));

    let first = advance(&mut plan, &kept);
    assert_eq!(named(&first.ready), [(BuildStage::Analyse, "lib_a", "lib_a")]);
    let unnamed = |name: &str, metadata: &[u8]| (String::from(name), None, metadata_of(&library(name, metadata)));
    let prebuilt = [
        unnamed("derive_it", b"derive metadata"),
        unnamed("flate", b"flate metadata"),
        unnamed("miniz_oxide", b"miniz 0.8.9"),
        unnamed("miniz_oxide", b"miniz 0.9.1"),
    ];
    let lib_a_set = analysed_against(&plan, &first.ready[0]);
    let mut expected = vec![unnamed("core", b"core metadata")];
    expected.extend(prebuilt.iter().cloned());
    expected.sort();
    assert_eq!(lib_a_set, expected, "every prebuilt crate but the shadowed `lib_a`, none named");

    let analysis = compiled(&mut plan, "lib_a", &[], Vec::new());
    answer(&mut plan, &first.ready[0], &analysis);
    let second = advance(&mut plan, &kept);
    assert_eq!(named(&second.ready), [(BuildStage::Analyse, "app", "app")]);
    let app_set = analysed_against(&plan, &second.ready[0]);
    let named_as = |name: &str, extern_name: &str, metadata: &[u8]| {
        (String::from(name), Some(String::from(extern_name)), metadata_of(&library(name, metadata)))
    };
    let mut expected = vec![
        unnamed("core", b"core metadata"),
        named_as("derive_it", "derive", b"derive metadata"),
        named_as("flate", "flate", b"flate metadata"),
        named_as("lib_a", "lib_a", b"lib_a"),
        prebuilt[2].clone(),
        prebuilt[3].clone(),
    ];
    expected.sort();
    assert_eq!(app_set, expected, "the graph's `lib_a`, and what `app` names by its names");

    let set = plan
        .store()
        .kind(input::<AnalyseInput>(&plan, &second.ready[0]).libraries)
        .unwrap_or_else(|_| panic!("the set is held"));
    let linked: Vec<u32> = ["derive_it", "flate", "lib_a"]
        .iter()
        .filter_map(|name| set.libraries.iter().position(|library| library.crate_name == *name))
        .filter_map(|position| u32::try_from(position).ok())
        .collect();
    let analysis = compiled(&mut plan, "app", &[], linked);
    answer(&mut plan, &second.ready[0], &analysis);
    let third = advance(&mut plan, &kept);
    assert_eq!(named(&third.ready), [(BuildStage::Link, "app", "app")]);
    let link = input::<LinkInput>(&plan, &third.ready[0]);
    let libraries = plan.store().kind(link.libraries).unwrap_or_else(|_| panic!("the libraries are held"));
    let linked: Vec<&str> = libraries.libraries.iter().map(|library| library.crate_name.as_str()).collect();
    assert_eq!(linked, ["flate", "lib_a"], "the procedural macro brings no objects to the link");
}

#[test]
fn a_prebuilt_dependency_must_name_exactly_one_prebuilt_crate_the_graph_does_not_compile() {
    // Catches a name two versions share taken as either, which would compile against whichever came first, a name the
    // graph compiles taken as the prebuilt crate it shadows, and a name the base layer does not hold left to fail in
    // rustc.
    for (prebuilt, why) in [
        ([("miniz", "miniz_oxide")], "versions a dependency's name cannot tell apart"),
        ([("lib_b", "lib_a")], "compiled by the build"),
        ([("nothing", "nothing")], "holds no prebuilt `nothing`"),
    ] {
        let (plan, _) = prebuilt_plan(&prebuilt);
        let Err(failure) = plan else {
            panic!("{prebuilt:?} is refused");
        };
        assert_eq!(failure.crate_name, "app");
        assert!(failure.detail.contains(why), "{prebuilt:?}: {}", failure.detail);
    }
}

/// The closure of `root` in `plan`'s store, each member still in the journal filled from `kept` first.
fn closure(plan: &mut Plan, kept: &BTreeMap<Digest, Vec<u8>>, root: Digest) -> BTreeSet<Digest> {
    loop {
        match plan.store().closure(root) {
            Ok(closure) => return closure,
            Err(Unready::Fetch(fetch)) => {
                for blob in fetch {
                    let bytes = kept.get(&blob.sabi_digest).unwrap_or_else(|| panic!("kept: {}", blob.sabi_digest));
                    plan.store_mut().fill(blob.sabi_digest, bytes.clone()).unwrap_or_else(|error| panic!("{error}"));
                }
            }
            Err(Unready::Broken(detail)) => panic!("the closure is whole: {detail}"),
        }
    }
}

#[test]
fn an_analysis_reads_no_prebuilt_object_and_a_link_reads_those_it_links() {
    // Catches the sysroot's and the prebuilt crates' objects left in what a crate is compiled against, which every
    // analysis would read from the journal, hash, and lay out in its store for nothing, a procedural macro's program
    // stripped with them, which the analysis runs, and objects stripped from a link, which would then miss symbols.
    let (plan, kept) = prebuilt_plan(&[("flate", "flate"), ("derive", "derive_it")]);
    let mut plan = plan.unwrap_or_else(|failure| panic!("the plan is made: {failure:?}"));
    let (core_object, flate_object) = (Digest::of(&object(b"core object")), Digest::of(&object(b"flate object")));
    let derive_program = Digest::of(&program(b"derive program"));

    let first = advance(&mut plan, &kept);
    let analysis = compiled(&mut plan, "lib_a", &[], Vec::new());
    answer(&mut plan, &first.ready[0], &analysis);
    let second = advance(&mut plan, &kept);
    assert_eq!(named(&second.ready), [(BuildStage::Analyse, "app", "app")]);
    for step in [&first.ready[0], &second.ready[0]] {
        let read = closure(&mut plan, &kept, step.input);
        assert!(!read.contains(&core_object) && !read.contains(&flate_object), "{} reads no object", step.crate_name);
        assert!(read.contains(&derive_program), "{} runs the procedural macro", step.crate_name);
    }

    let set = plan
        .store()
        .kind(input::<AnalyseInput>(&plan, &second.ready[0]).libraries)
        .unwrap_or_else(|_| panic!("the set is held"));
    let linked: Vec<u32> = ["core", "flate", "lib_a"]
        .iter()
        .filter_map(|name| set.libraries.iter().position(|library| library.crate_name == *name))
        .filter_map(|position| u32::try_from(position).ok())
        .collect();
    let analysis = compiled(&mut plan, "app", &[], linked);
    answer(&mut plan, &second.ready[0], &analysis);
    let third = advance(&mut plan, &kept);
    assert_eq!(named(&third.ready), [(BuildStage::Link, "app", "app")]);
    let read = closure(&mut plan, &kept, third.ready[0].input);
    assert!(read.contains(&core_object) && read.contains(&flate_object), "the link reads the objects it links");
}

#[test]
fn every_prebuilt_set_still_in_the_journal_is_named_to_fetch_at_once() {
    // Catches a set of libraries that stops at the first set still in the journal, which reads a base layer of many
    // prebuilt crates one round trip at a time, and a shadowed prebuilt crate read though no crate is compiled
    // against it.
    let (plan, kept) = prebuilt_plan(&[]);
    let mut plan = plan.unwrap_or_else(|failure| panic!("the plan is made: {failure:?}"));

    let advanced = plan.advance();
    let fetched: BTreeSet<Digest> = advanced.fetch.iter().map(|blob| blob.sabi_digest).collect();
    let (_, shadowed) = prebuilt_of(library("lib_a", b"prebuilt lib_a"));
    let sets: BTreeSet<Digest> = kept
        .iter()
        .filter(|(digest, framed)| **digest != shadowed.set && unframe::<LibrarySet>(framed).is_ok())
        .map(|(digest, _)| *digest)
        .collect();
    assert!(advanced.ready.is_empty());
    assert_eq!(sets.len(), 5, "`core`, `flate`, two `miniz_oxide`, and `derive_it`");
    assert_eq!(fetched, sets);
}
