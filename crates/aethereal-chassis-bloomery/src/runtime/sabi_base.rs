//! [`DescribeSabiBaseProgram`] run over trees of manifests kept in memory, the workspace's own among them, as the
//! driver hands a run what the journal holds (ADR-0071).

use aethereal_bloomery_journal::{Batch, Blob, Ref};
use aethereal_bloomery_program::{ResumeInput, Run, Step, decode};
use aethereal_bloomery_programs::{
    DescribeSabiBaseInput, DescribeSabiBaseOutput, DescribeSabiBaseProgram, PackedCrate,
};
use aethereal_bloomery_tree::{
    BlobWrite as _, MemoryStore, Node, Tree, TreePath, TreeRead as _, TreeWrite as _, write,
};
use aethereal_data::{Digest, Str, to_bytes};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use toml::{Table, Value};

/// The seed's manifest, from the root of a tree or of this repository.
const SEED: &str = "crates/aethereal-bloomery-sabi-base/Cargo.toml";

/// A tree of manifests, and every artifact it is made of as the journal keeps it, by digest.
struct Workspace {
    tree: Ref<Tree>,
    artifacts: BTreeMap<Digest, Vec<u8>>,
}

/// What a run came to: its answer or its fault, and how many rounds of reads it took.
struct Described {
    answer: Result<DescribeSabiBaseOutput, Str>,
    rounds: usize,
}

impl Workspace {
    /// The tree holding each of `manifests`, a `Cargo.toml`'s path and its text.
    fn of(manifests: &[(&str, &str)]) -> Self {
        let mut store = MemoryStore::new();
        let mut artifacts = BTreeMap::new();
        let mut tree = store.write_tree(&Tree::empty()).expect("the empty tree is kept");
        for (path, manifest) in manifests {
            let blob = Blob(manifest.as_bytes().to_vec());
            let held = store.write_blob(&blob).expect("a manifest is kept");
            artifacts.insert(held.digest(), to_bytes(&blob).expect("a manifest encodes"));

            let path = TreePath::parse(path).expect("a path");
            tree = write(&mut store, tree, &path, Node::File(held)).expect("a manifest is put in the tree");
        }
        keep_trees(&store, tree, &mut artifacts);

        Self { tree, artifacts }
    }

    /// Runs the program on the tree, answering each round of reads from the artifacts.
    fn describe(&self) -> Described {
        let input = DescribeSabiBaseInput { tree: self.tree };
        let input_ref = Batch::new().stage(&input).expect("the input stages");
        let bytes = to_bytes(&input).expect("the input encodes");
        let mut run = Run::new();
        let mut step = run.start::<DescribeSabiBaseProgram>(input_ref.erase(), &bytes);
        let mut rounds = 0;

        loop {
            step = match step {
                Step::Read(targets) => {
                    rounds += 1;
                    let found = targets.iter().map(|target| self.artifacts.get(&target.digest()).cloned()).collect();
                    run.resume(ResumeInput::Artifacts(found))
                }
                Step::Done { result, batch } => {
                    let staged = batch.artifacts().iter().find(|staged| staged.reference().digest() == result.digest());
                    let staged = staged.expect("the result is staged");
                    let answer = decode(staged.payload()).expect("the result decodes");
                    return Described { answer: Ok(answer), rounds };
                }
                Step::Fault(detail) => return Described { answer: Err(detail), rounds },
                Step::Effect(effect) => panic!("a pure program calls on no effect: {effect:?}"),
            };
        }
    }

    /// The crates the program lists, by name.
    fn packed(&self) -> BTreeMap<Str, PackedCrate> {
        let answer = self.describe().answer.expect("the crates are listed");

        answer.crates.into_iter().map(|packed| (packed.name.clone(), packed)).collect()
    }
}

/// Keeps in `artifacts` the directory `root` of `store`, and each beneath it.
fn keep_trees(store: &MemoryStore, root: Ref<Tree>, artifacts: &mut BTreeMap<Digest, Vec<u8>>) {
    let mut stack = vec![root];
    while let Some(reference) = stack.pop() {
        let tree = store.read_tree(reference).expect("a kept tree reads");
        artifacts.insert(reference.digest(), to_bytes(&tree).expect("a tree encodes"));
        stack.extend(tree.entries.values().filter_map(Node::directory));
    }
}

/// Every manifest of this repository the seed's leads to by path, itself among them, by its path from the root.
///
/// It follows dependencies from the seed rather than listing the crates' directory, so each manifest it reads is of a
/// crate the seed depends on, and this package's dev-dependency on the seed has a change to any of them run this test.
/// It follows optional ones too, which the program leaves out.
#[allow(clippy::disallowed_methods, reason = "the test reads this repository's own manifests, with no engine to ask")]
fn manifests_reached() -> BTreeMap<String, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("the repository is there");
    let mut held = BTreeMap::new();
    let mut stack = vec![root.join(SEED)];
    while let Some(file) = stack.pop() {
        let path = file.strip_prefix(&root).expect("a path dependency stays in the repository");
        let path = path.to_str().expect("a manifest's path is UTF-8").to_owned();
        if held.contains_key(&path) {
            continue;
        }

        let text = fs::read_to_string(&file).expect("a manifest reads");
        let manifest: Table = text.parse().expect("a manifest is TOML");
        let directory = file.parent().expect("a manifest is in a directory");
        for dependency in path_dependencies(&manifest) {
            let manifest = directory.join(dependency).join("Cargo.toml");
            stack.push(manifest.canonicalize().expect("a path dependency has a manifest"));
        }

        held.insert(path, text);
    }

    held
}

/// The path of each dependency `manifest` declares by one, for every target, but not for its build or its tests.
fn path_dependencies(manifest: &Table) -> Vec<&str> {
    let targets = manifest.get("target").and_then(Value::as_table).into_iter().flat_map(Table::values);
    let targeted = targets.filter_map(|target| target.get("dependencies"));

    manifest
        .get("dependencies")
        .into_iter()
        .chain(targeted)
        .filter_map(Value::as_table)
        .flat_map(Table::values)
        .filter_map(|dependency| dependency.get("path"))
        .filter_map(Value::as_str)
        .collect()
}

#[test]
fn the_workspace_s_own_seed_describes_the_crates_a_screen_is_built_of() {
    // Catches a listing of the seed's own entries alone, which names the desk and Ichor and none of the UI, the
    // renderer, or the math they bring, and a manifest of this repository written in a way the parser misreads.
    let held = manifests_reached();
    let manifests: Vec<(&str, &str)> = held.iter().map(|(path, manifest)| (path.as_str(), manifest.as_str())).collect();
    let packed = Workspace::of(&manifests).packed();

    for name in [
        "aethereal-actor",
        "aethereal-audio",
        "aethereal-bloomery-stage",
        "aethereal-data",
        "aethereal-ichor-asset",
        "aethereal-ichor-mesh",
        "aethereal-ichor-render",
        "aethereal-ichor-rig",
        "aethereal-ichor-sdf",
        "aethereal-ichor-viewer",
        "aethereal-lattice",
        "aethereal-math",
        "aethereal-render",
        "aethereal-ui",
    ] {
        let found = packed.get(name).unwrap_or_else(|| panic!("{name} is packed: {:?}", packed.keys()));
        assert!(!found.purpose.is_empty(), "{name} says what it is for");
    }
    for name in
        ["aethereal-substrate", "aethereal-data-derive", "aethereal-guest-build", "aethereal-bloomery-sabi-base"]
    {
        assert!(!packed.contains_key(name), "{name} is nothing a guest names");
    }

    let render = &packed["aethereal-render"];
    assert_eq!(
        render.dependency, "aethereal-render = { path = \"../../../aethereal-render\", default-features = false }",
        "a guest that took the renderer's defaults would link its GPU host",
    );
    assert_eq!(packed["aethereal-bloomery-stage"].dependency, "aethereal-bloomery-stage = { path = \"../stage\" }");
}

#[test]
fn only_what_a_guest_s_build_always_takes_is_listed_and_each_crate_once() {
    // Catches an optional, dev-, build-, or native-only dependency listed as packed, a procedural macro or what it
    // depends on listed, a crate two others share listed twice, and a comment, a comma, or a line break in a value
    // cutting an entry short.
    let packed = Workspace::of(&[
        (
            SEED,
            r#"
            [package]
            name = "seed"
            [dependencies]
            # left = { path = "../commented" }
            left = { path = "../left", features = [
                "one", # the first
                "two",
            ], default-features = false }
            right = { path = "../nested/right" }
            outside = "1"
            "#,
        ),
        (
            "crates/left/Cargo.toml",
            r#"
            [package]
            name = "left"
            description = "Left, # and all [of it"
            [dependencies]
            shared = { path = "../shared" }
            macros = { path = "../macros" }
            spare = { path = "../spare", optional = true }
            [build-dependencies]
            builder = { path = "../builder" }
            [dev-dependencies]
            tester = { path = "../tester" }
            [target.'cfg(not(target_arch = "wasm32"))'.dependencies]
            native = { path = "../native" }
            "#,
        ),
        (
            "crates/nested/right/Cargo.toml",
            r#"
            [package]
            name = "right"
            [target.'cfg(target_arch = "wasm32")'.dependencies]
            shared = { path = "../../shared", features = ["late"] }
            "#,
        ),
        ("crates/shared/Cargo.toml", "[package]\nname = \"shared\"\n"),
        (
            "crates/macros/Cargo.toml",
            r#"
            [package]
            name = "macros"
            [lib]
            proc-macro = true
            [dependencies]
            syntax = { path = "../syntax" }
            "#,
        ),
    ])
    .describe()
    .answer
    .expect("the crates are listed");

    let names: Vec<&str> = packed.crates.iter().map(|packed| packed.name.as_str()).collect();
    assert_eq!(names, ["left", "right", "shared"]);
    assert_eq!(packed.crates[0].purpose, "Left, # and all [of it");
    assert_eq!(
        packed.crates[0].dependency,
        "left = { path = \"../../../left\", default-features = false, features = [\"one\", \"two\"] }",
    );
    assert_eq!(packed.crates[1].path.as_str(), "crates/nested/right");
    assert_eq!(packed.crates[1].dependency, "right = { path = \"../../../nested/right\" }");
}

#[test]
fn a_tree_without_a_manifest_the_seed_leads_to_is_refused_naming_it() {
    // Catches a branch that lost a crate answered as if the crate were not packed, or refused without saying which.
    let no_seed = Workspace::of(&[("crates/other/Cargo.toml", "[package]\nname = \"other\"\n")]).describe();
    let fault = no_seed.answer.expect_err("a tree without the seed is refused");
    assert!(fault.contains(SEED), "{fault}");

    let seed = "[package]\nname = \"seed\"\n[dependencies]\ngone = { path = \"../gone\" }\n";
    let no_crate = Workspace::of(&[(SEED, seed)]).describe();
    let fault = no_crate.answer.expect_err("a tree without a packed crate is refused");
    assert!(fault.contains("crates/gone/Cargo.toml"), "{fault}");

    let seed = "[package]\nname = \"seed\"\n[dependencies]\nup = { path = \"../../../up\" }\n";
    let outside = Workspace::of(&[(SEED, seed)]).describe();
    let fault = outside.answer.expect_err("a path out of the tree is refused");
    assert!(fault.contains("`../../../up`"), "{fault}");
}

#[test]
fn crates_beside_each_other_are_read_in_one_round() {
    // Catches a walk that reads each crate's directory and manifest on its own, a round trip to the journal for each
    // of the dozens packed: as many rounds for one crate as for twenty.
    let named: Vec<(String, String)> = (0..20)
        .map(|index| (format!("crates/leaf-{index}/Cargo.toml"), format!("[package]\nname = \"leaf-{index}\"\n")))
        .collect();
    let rounds = |count: usize| {
        let leaves: Vec<String> =
            (0..count).map(|index| format!("leaf-{index} = {{ path = \"../leaf-{index}\" }}")).collect();
        let seed = format!("[package]\nname = \"seed\"\n[dependencies]\n{}\n", leaves.join("\n"));

        let mut manifests: Vec<(&str, &str)> = vec![(SEED, &seed)];
        manifests.extend(named.iter().map(|(path, manifest)| (path.as_str(), manifest.as_str())));

        let described = Workspace::of(&manifests).describe();
        let listed = described.answer.expect("the crates are listed").crates.len();
        assert_eq!(listed, count);

        described.rounds
    };

    assert_eq!(rounds(20), rounds(1));
}
