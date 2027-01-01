//! Tests for manifest-based guest `cdylib` target resolution (`resolve_guest_crate_dir` and
//! `resolve_guest_crate_dir_in_vault`).

use super::{Builder, Stock};
use crate::programs::{GuestTargetResolution, resolve_guest_crate_dir};
use crate::samples::{name, path};
use crate::{Node, Tree, TreePath};
use aethereal_bloomery_journal::{Batch, Ref};
use aethereal_bloomery_program::program;
use aethereal_data::{Plain, text};
use alloc::borrow::ToOwned as _;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

/// Minimal pure program wrapper exercising [`resolve_guest_crate_dir`] over [`Stock::run`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.test.resolve_target_input")]
struct ResolveTargetInput {
    tree: Ref<Tree>,
    paths: Vec<TreePath>,
}

#[program(name = "bloomery.tree.test.resolve_target", as = ResolveTargetProbe)]
async fn resolve_target_probe(
    input: &ResolveTargetInput,
    env: &mut Env<_>,
) -> Result<GuestTargetResolution, FaultError> {
    resolve_guest_crate_dir(env, input.tree, &input.paths).await
}

/// Inserts a nested file `file_path` holding `bytes` into an in-memory directory builder map.
fn insert_tree_file(
    dirs: &mut BTreeMap<std::string::String, BTreeMap<std::string::String, Vec<u8>>>,
    file_path: &str,
    bytes: &[u8],
) {
    let (dir, file_name) = match file_path.rsplit_once('/') {
        Some((parent, leaf)) => (parent, leaf),
        None => ("", file_path),
    };
    dirs.entry(dir.to_owned()).or_default().insert(file_name.to_owned(), bytes.to_vec());
}

/// Builds a staged [`Batch`] and root [`Ref<Tree>`] from a flat list of `(path, content)` files.
fn build_tree(files: &[(&str, &[u8])]) -> (Batch, Ref<Tree>) {
    let mut dirs: BTreeMap<std::string::String, BTreeMap<std::string::String, Vec<u8>>> = BTreeMap::new();
    let mut all_dirs: std::collections::BTreeSet<std::string::String> = std::collections::BTreeSet::new();
    all_dirs.insert(std::string::String::new());

    for &(file_path, bytes) in files {
        insert_tree_file(&mut dirs, file_path, bytes);
        let mut cursor = match file_path.rsplit_once('/') {
            Some((parent, _)) => parent,
            None => "",
        };
        while !cursor.is_empty() {
            all_dirs.insert(cursor.to_owned());
            cursor = match cursor.rsplit_once('/') {
                Some((parent, _)) => parent,
                None => "",
            };
        }
    }

    let mut ordered_dirs: Vec<std::string::String> = all_dirs.into_iter().collect();
    ordered_dirs.sort_by(|left, right| {
        let left_depth = left.matches('/').count() + usize::from(!left.is_empty());
        let right_depth = right.matches('/').count() + usize::from(!right.is_empty());
        right_depth.cmp(&left_depth).then_with(|| left.cmp(right))
    });

    let mut built = Builder::new();
    let mut dir_refs: BTreeMap<std::string::String, Ref<Tree>> = BTreeMap::new();

    for dir in ordered_dirs {
        let mut entries = BTreeMap::new();
        if let Some(dir_files) = dirs.get(&dir) {
            for (file_name, bytes) in dir_files {
                entries.insert(name(file_name), built.file(bytes));
            }
        }
        for (child_dir, &child_ref) in &dir_refs {
            let child_name = if dir.is_empty() {
                if child_dir.contains('/') || child_dir.is_empty() {
                    continue;
                }
                child_dir.as_str()
            } else {
                let Some(rest) = child_dir.strip_prefix(&dir) else {
                    continue;
                };
                let Some(leaf) = rest.strip_prefix('/') else {
                    continue;
                };
                if leaf.contains('/') || leaf.is_empty() {
                    continue;
                }
                leaf
            };
            entries.insert(name(child_name), Node::Directory(child_ref));
        }

        let tree_ref = built.batch.stage(&Tree::new(entries)).expect("tree stages");
        dir_refs.insert(dir, tree_ref);
    }

    let root = dir_refs[""];
    (built.into_batch(), root)
}

fn run_resolve(batch: &Batch, root: Ref<Tree>, paths: &[&str]) -> (GuestTargetResolution, usize) {
    let mut stock = Stock::of(batch);
    let input = ResolveTargetInput { tree: root, paths: paths.iter().map(|p| path(p)).collect() };
    let resolution = stock.run::<ResolveTargetProbe>(&input).expect("resolve succeeds");

    (resolution, stock.rounds().len())
}

#[test]
fn direct_cdylib_resolves_immediately_without_scanning_workspace() {
    // Catches an unnecessary full-workspace scan or false downstream jump when the edited crate is itself a cdylib.
    let (batch, root) = build_tree(&[
        (
            "Cargo.toml",
            b"[workspace]\nmembers = [\"crates/guest-a\", \"crates/guest-b\"]\n",
        ),
        (
            "crates/guest-a/Cargo.toml",
            b"[package]\nname = \"guest-a\"\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n",
        ),
        ("crates/guest-a/src/lib.rs", b"pub fn a() {}\n"),
        (
            "crates/guest-b/Cargo.toml",
            b"[package]\nname = \"guest-b\"\n[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\nguest-a = { path = \"../guest-a\" }\n",
        ),
        ("crates/guest-b/src/lib.rs", b"pub fn b() {}\n"),
    ]);

    let (resolution, rounds) = run_resolve(&batch, root, &["crates/guest-a/src/lib.rs"]);
    assert_eq!(resolution, GuestTargetResolution::Direct(text!("crates/guest-a")));
    // Root + crates + guest-a + src (4 tree rounds) + 1 blob round = 5 rounds; never touches guest-b.
    assert!(rounds <= 6, "expected no workspace scan for direct cdylib, got {rounds} rounds");
}

#[test]
fn transitive_rlib_workspace_dep_and_wasm_target_resolve_to_single_cdylib() {
    // Catches missing transitive edges, ignored `[workspace.dependencies]`, ignored `cfg(target_arch = "wasm32")`
    // tables, or false edges from host-only `cfg(not(target_arch = "wasm32"))` / disabled optional deps.
    let (batch, root) = build_tree(&[
        (
            "Cargo.toml",
            br#"[workspace]
members = [
    "crates/lib-core",
    "crates/lib-mid",
    "crates/lib-opt",
    "crates/lib-host-only",
    "crates/guest-app",
    "crates/guest-other",
]

[workspace.dependencies]
lib-core = { path = "crates/lib-core" }
"#,
        ),
        ("crates/lib-core/Cargo.toml", b"[package]\nname = \"lib-core\"\n"),
        ("crates/lib-core/src/lib.rs", b"pub fn core_fn() {}\n"),
        (
            "crates/lib-mid/Cargo.toml",
            br#"[package]
name = "lib-mid"

[features]
default = ["ui"]
ui = ["dep:lib-opt"]
host = ["dep:lib-host-only"]

[dependencies]
lib-core = { workspace = true }
lib-opt = { path = "../lib-opt", optional = true }
lib-host-only = { path = "../lib-host-only", optional = true }
"#,
        ),
        ("crates/lib-mid/src/lib.rs", b"pub fn mid_fn() {}\n"),
        ("crates/lib-opt/Cargo.toml", b"[package]\nname = \"lib-opt\"\n"),
        ("crates/lib-opt/src/lib.rs", b"pub fn opt_fn() {}\n"),
        ("crates/lib-host-only/Cargo.toml", b"[package]\nname = \"lib-host-only\"\n"),
        ("crates/lib-host-only/src/lib.rs", b"pub fn host_fn() {}\n"),
        (
            "crates/guest-app/Cargo.toml",
            br#"[package]
name = "guest-app"

[lib]
crate-type = ["cdylib", "rlib"]

[target.'cfg(target_arch = "wasm32")'.dependencies]
lib-mid = { path = "../lib-mid" }
"#,
        ),
        ("crates/guest-app/src/lib.rs", b"pub fn app() {}\n"),
        (
            "crates/guest-other/Cargo.toml",
            br#"[package]
name = "guest-other"

[lib]
crate-type = ["cdylib"]

[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
lib-core = { path = "../lib-core" }
"#,
        ),
        ("crates/guest-other/src/lib.rs", b"pub fn other() {}\n"),
    ]);

    let (core_res, _) = run_resolve(&batch, root, &["crates/lib-core/src/lib.rs"]);
    assert_eq!(
        core_res,
        GuestTargetResolution::ResolvedDownstream {
            edited: text!("crates/lib-core"),
            target: text!("crates/guest-app"),
        }
    );

    let (opt_res, _) = run_resolve(&batch, root, &["crates/lib-opt/src/lib.rs"]);
    assert_eq!(
        opt_res,
        GuestTargetResolution::ResolvedDownstream {
            edited: text!("crates/lib-opt"),
            target: text!("crates/guest-app"),
        }
    );

    let (host_res, _) = run_resolve(&batch, root, &["crates/lib-host-only/src/lib.rs"]);
    assert_eq!(host_res, GuestTargetResolution::NoDownstreamGuest { edited: text!("crates/lib-host-only") });
    let err = host_res.into_target_dir().expect_err("host-only library must error");
    assert!(err.detail().contains("run_tests"), "error should suggest run_tests: {err}");
}

#[test]
fn ambiguous_shared_library_and_multi_crate_disambiguation() {
    // Catches nondeterministic candidate order for shared libraries, or failing to prefer a directly edited cdylib
    // or intersection when multiple crates change together.
    let (batch, root) = build_tree(&[
        (
            "Cargo.toml",
            b"[workspace]\nmembers = [\"crates/shared-ui\", \"crates/ichor-lib\", \"crates/guest-zeta\", \"crates/guest-alpha\"]\n",
        ),
        ("crates/shared-ui/Cargo.toml", b"[package]\nname = \"shared-ui\"\n"),
        ("crates/shared-ui/src/lib.rs", b"pub fn theme() {}\n"),
        ("crates/ichor-lib/Cargo.toml", b"[package]\nname = \"ichor-lib\"\n"),
        ("crates/ichor-lib/src/lib.rs", b"pub fn mesh() {}\n"),
        (
            "crates/guest-zeta/Cargo.toml",
            b"[package]\nname = \"guest-zeta\"\n[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\nshared-ui = { path = \"../shared-ui\" }\n",
        ),
        ("crates/guest-zeta/src/lib.rs", b"pub fn zeta() {}\n"),
        (
            "crates/guest-alpha/Cargo.toml",
            b"[package]\nname = \"guest-alpha\"\n[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\nshared-ui = { path = \"../shared-ui\" }\nichor-lib = { path = \"../ichor-lib\" }\n",
        ),
        ("crates/guest-alpha/src/lib.rs", b"pub fn alpha() {}\n"),
    ]);

    let (ambiguous, _) = run_resolve(&batch, root, &["crates/shared-ui/src/lib.rs"]);
    assert_eq!(
        ambiguous,
        GuestTargetResolution::Ambiguous {
            edited: text!("crates/shared-ui"),
            candidates: vec![text!("crates/guest-alpha"), text!("crates/guest-zeta")],
        }
    );
    let err = ambiguous.into_target_dir().expect_err("ambiguous must error");
    assert!(err.detail().contains("crates/guest-alpha"), "error lists alpha: {err}");
    assert!(err.detail().contains("crates/guest-zeta"), "error lists zeta: {err}");

    // Editing both shared-ui and guest-zeta prefers the directly edited cdylib.
    let (direct_combo, _) = run_resolve(&batch, root, &["crates/shared-ui/src/lib.rs", "crates/guest-zeta/src/lib.rs"]);
    assert_eq!(direct_combo, GuestTargetResolution::Direct(text!("crates/guest-zeta")));

    // Editing shared-ui + ichor-lib narrows via intersection to guest-alpha.
    let (intersected, _) = run_resolve(&batch, root, &["crates/shared-ui/src/lib.rs", "crates/ichor-lib/src/lib.rs"]);
    assert_eq!(
        intersected,
        GuestTargetResolution::ResolvedDownstream {
            edited: text!("crates/ichor-lib"),
            target: text!("crates/guest-alpha"),
        }
    );

    // Editing two cdylibs directly is ambiguous with sorted candidates.
    let (two_guests, _) = run_resolve(&batch, root, &["crates/guest-zeta/src/lib.rs", "crates/guest-alpha/src/lib.rs"]);
    assert_eq!(
        two_guests,
        GuestTargetResolution::Ambiguous {
            edited: text!("crates/guest-alpha"),
            candidates: vec![text!("crates/guest-alpha"), text!("crates/guest-zeta")],
        }
    );
}

#[test]
fn standalone_cdylib_glob_members_exclude_and_non_crate_paths() {
    // Catches failures on non-workspace cdylibs, `[workspace].members` glob expansion + `exclude`, or non-crate files.
    let (standalone_batch, standalone_root) = build_tree(&[
        ("README.md", b"docs\n"),
        ("guests/tool/Cargo.toml", b"[package]\nname = \"tool\"\n[lib]\ncrate-type = [\"cdylib\"]\n"),
        ("guests/tool/src/lib.rs", b"pub fn run() {}\n"),
    ]);

    let (standalone_res, _) = run_resolve(&standalone_batch, standalone_root, &["guests/tool/src/lib.rs"]);
    assert_eq!(standalone_res, GuestTargetResolution::Direct(text!("guests/tool")));

    let (no_crate, _) = run_resolve(&standalone_batch, standalone_root, &["README.md"]);
    assert_eq!(no_crate, GuestTargetResolution::NoCrateFound);

    let (glob_batch, glob_root) = build_tree(&[
        ("Cargo.toml", b"[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/sample-guest\"]\n"),
        ("crates/core-lib/Cargo.toml", b"[package]\nname = \"core-lib\"\n"),
        ("crates/core-lib/src/lib.rs", b"pub fn core() {}\n"),
        (
            "crates/real-guest/Cargo.toml",
            b"[package]\nname = \"real-guest\"\n[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\ncore-lib = { path = \"../core-lib\" }\n",
        ),
        ("crates/real-guest/src/lib.rs", b"pub fn real() {}\n"),
        (
            "crates/sample-guest/Cargo.toml",
            b"[package]\nname = \"sample-guest\"\n[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\ncore-lib = { path = \"../core-lib\" }\n",
        ),
        ("crates/sample-guest/src/lib.rs", b"pub fn sample() {}\n"),
    ]);

    let (glob_res, _) = run_resolve(&glob_batch, glob_root, &["crates/core-lib/src/lib.rs"]);
    assert_eq!(
        glob_res,
        GuestTargetResolution::ResolvedDownstream {
            edited: text!("crates/core-lib"),
            target: text!("crates/real-guest"),
        }
    );
}

#[cfg(feature = "vault")]
#[test]
fn find_edited_crate_dirs_in_vault_returns_all_edited_package_crates_sorted() {
    // Catches `find_edited_crate_dirs_in_vault` dropping edited library crates when a guest crate is also edited,
    // returning workspace-only roots without `[package]`, or missing single-crate root packages.
    use crate::programs::{dir_has_package_manifest_in_vault, find_edited_crate_dirs_in_vault};
    use aethereal_bloomery_journal::{Seq, Vault, memory::Memory};
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};

    fn block_ready<F: Future>(future: F) -> F::Output {
        let mut context = Context::from_waker(Waker::noop());
        match pin!(future).poll(&mut context) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("Memory vault future yielded Pending"),
        }
    }

    let (batch, root) = build_tree(&[
        ("Cargo.toml", b"[workspace]\nmembers = [\"crates/*\"]\n"),
        ("README.md", b"docs\n"),
        ("crates/ui-lib/Cargo.toml", b"[package]\nname = \"ui-lib\"\n"),
        ("crates/ui-lib/src/lib.rs", b"pub fn ui() {}\n"),
        ("crates/app-guest/Cargo.toml", b"[package]\nname = \"app-guest\"\n[lib]\ncrate-type = [\"cdylib\"]\n"),
        ("crates/app-guest/src/lib.rs", b"pub fn app() {}\n"),
    ]);

    let vault = Memory::default();
    let _ = block_ready(vault.open()).expect("vault opens");
    let (artifacts, events, schemas) = batch.into_parts();
    let _ = block_ready(vault.append(Seq::ZERO, 1, events, artifacts, schemas)).expect("seed appends");

    let paths = vec![
        TreePath::parse("README.md").expect("path"),
        TreePath::parse("crates/ui-lib/src/lib.rs").expect("path"),
        TreePath::parse("crates/app-guest/src/lib.rs").expect("path"),
    ];
    let edited = block_ready(find_edited_crate_dirs_in_vault(&vault, root, &paths)).expect("finds edited crates");
    assert_eq!(edited, vec![text!("crates/app-guest"), text!("crates/ui-lib")]);

    let docs_only = vec![TreePath::parse("README.md").expect("path")];
    let none = block_ready(find_edited_crate_dirs_in_vault(&vault, root, &docs_only)).expect("docs only");
    assert!(none.is_empty());

    assert!(block_ready(dir_has_package_manifest_in_vault(&vault, root, "crates/ui-lib")).expect("check lib"));
    assert!(!block_ready(dir_has_package_manifest_in_vault(&vault, root, "")).expect("check ws root"));
}
