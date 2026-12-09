//! A plan driven through whole builds, each step answered here with framed results as Sabi's programs write them.

use super::*;
use crate::samples::{kept, library, node};
use crate::{BuildGraph, CrateType, PrebuiltLibrary};
use aethereal_data::text;
use alloc::vec;
use sabi_contracts::{
    AnalyseInput, Blob, CrateMetadata, Diagnostics, EmitOutcome, Kind, LibraryCode, LibrarySet, LinkDirectives,
    LinkInput, LinkOutcome, Module, Object, UnitIr, frame, unframe,
};

/// The framed one-library set of the sysroot's `core`.
fn core_set() -> Vec<u8> {
    let mut core = library("core", b"core metadata");
    core.code = LibraryCode::Objects { objects: vec![sabi_contracts::reference::<Object>(b"core object")] };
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
    // without its extern name, a link handed out before the library's objects exist or without them, and diagnostics
    // of a crate lost on the way to the build's end.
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

    let analysis = compiled(&mut plan, "app", &["app.0"], vec![0, 1]);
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
        [sabi_contracts::reference::<Object>(&frame(&Object(b"app object".to_vec())).unwrap_or_default())]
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
