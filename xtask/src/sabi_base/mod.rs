//! `cargo xtask pack-sabi-base`: packs the libraries Bloomery's guests are built against (the SDK, its third-party
//! crates, and its procedural macros) as a `WRB1` bundle Bloomery's seed lays over Sabi's sysroot
//! (`--sabi.libraries-bundle`, ADR-0071).
//!
//! The crates are those reachable from `aethereal-bloomery-sabi-base`'s library for `wasm32-unknown-unknown`: what
//! Bloomery's desk is built from, and the Ichor crates a guest names (ICDR-0001). The seed itself and the desk are left
//! out. From a Sabi checkout it runs Sabi's `cargo xtask graph` for the graph of them, patches it to build
//! the libraries alone, builds it with `sabi-pipe graph`, and packs what that left in the store. From a graph already
//! built it packs alone, reading the graph, the pipe's log, and the store, so packing runs nothing.

mod graph;
mod pack;
mod sidecar;
#[cfg(test)]
mod tests;

use crate::cargo::{root, run as run_step};
use crate::failure::Failure;
use aethereal_bloomery_build::TEST_HARNESS_CRATE_NAME;
use aethereal_bloomery_build::repack::{
    BuildScriptOutputs, REPACK_RECIPE_VERSION, RepackCrate, RepackDep, RepackProcMacro, RepackRecipe,
};
use aethereal_bloomery_build::sidecar::{SidecarRecipe, parse_lock_packages, sidecar_path as shared_sidecar_path};
use aethereal_bloomery_tree::MemoryStore;
use aethereal_bloomery_tree::archive::{default_workspace_filter, import_archive, snapshot_directory};
use aethereal_data::{Digest as DataDigest, Str};
use pack::{
    Store, attach_test_harness, bundle_of, code_of, extract_test_harness, gzip, libraries, packed_sets,
    parse_packed_compile_set, read_bundle, sysroot_without_test, write_bundle, write_file,
};
use sidecar::WORKSPACE_ABI;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The manifest whose library's graph is packed, from the workspace's root: a crate of no code, which names what a guest
/// may link.
const MANIFEST: &str = "crates/aethereal-bloomery-sabi-base/Cargo.toml";

/// The crate, by the name rustc gives it, that the seed names for what it is built from and not for itself: Bloomery
/// builds it anew over the libraries packed.
const LEFT_OUT: &str = "aethereal_bloomery_desk";

/// The target the libraries are compiled for: the one Bloomery's builds link for.
const TARGET: &str = "wasm32-unknown-unknown";

/// Workspace-relative directory of the zero-dependency drop-in `--crate-name test` harness compiled into the base
/// bundle for WASM unit and integration tests.
const TEST_HARNESS_DIR: &str = "crates/aethereal-bloomery-test-harness";

/// Crate root of [`TEST_HARNESS_DIR`].
const TEST_HARNESS_ROOT: &str = "src/lib.rs";

/// Subdirectory name under `CARGO_TARGET_DIR` (or `<workspace>/target`) when `--work` is omitted.
const WORK_SUBDIR: &str = "sabi-base";

/// Generated files cleared from a build work directory before each run so stale graphs or logs are never reused.
const STALE_WORK_FILES: [&str; 3] = ["build-graph.json", "base-graph.json", "pipe.log"];

/// Generated directories cleared from a build work directory before each run so stale staged sources or outputs are
/// never reused across workspace edits.
const STALE_WORK_DIRS: [&str; 6] = ["out", "macros", "sources", "stage", "build-scripts", "target"];

/// What `cargo xtask pack-sabi-base` was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Where the libraries come from.
    pub source: Source,
    /// The bundle written.
    pub out: PathBuf,
    /// Whether the bundle is written raw where its name would gzip it.
    pub raw: bool,
}

impl Request {
    /// Whether the bundle is gzipped: its name ends `.gz`, and `--raw` was not asked.
    pub fn gzipped(&self) -> bool {
        let is_gz = self.out.extension().is_some_and(|extension| extension == "gz");
        is_gz && !self.raw
    }
}

/// Where the packed libraries come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Built here, with a Sabi checkout's tools.
    Build {
        /// The Sabi checkout.
        sabi_repo: PathBuf,
        /// Sabi's `programs` file: its programs, and the sysroot's set.
        programs: PathBuf,
        /// Sabi's store, which the build fills.
        store: PathBuf,
        /// Where the graph, its sources, and the pipe's log are written, when named.
        work: Option<PathBuf>,
        /// The `sabi-pipe` binary, when named; otherwise the checkout's, built in release.
        pipe: Option<PathBuf>,
    },
    /// Built already: its patched graph, what `sabi-pipe graph` printed building it, and its store.
    Built {
        /// The graph, as patched.
        graph: PathBuf,
        /// What `sabi-pipe graph` printed.
        pipe_log: PathBuf,
        /// Sabi's store.
        store: PathBuf,
        /// Sabi's `programs` file, for the sysroot's set when the graph names none.
        programs: Option<PathBuf>,
    },
}

/// Builds or reads the libraries, packs them, writes the bundle, and reads it back to check it.
pub fn run(request: &Request) -> Result<(), Failure> {
    let (graph_path, log, store, programs, test_harness_set) = match &request.source {
        Source::Build { sabi_repo, programs, store, work, pipe } => {
            let target_dir = env::var_os("CARGO_TARGET_DIR");
            let work = work.clone().unwrap_or_else(|| default_work_dir(root(), target_dir.as_deref()));
            let (graph, log, harness_set) = build(sabi_repo, programs, store, &work, pipe.as_deref())?;
            (graph, log, store.clone(), Some(programs.clone()), Some(harness_set))
        }
        Source::Built { graph, pipe_log, store, programs } => {
            let log = fs::read_to_string(pipe_log)
                .map_err(|error| Failure::new(format_args!("failed to read {}: {error}", pipe_log.display())))?;
            (graph.clone(), log, store.clone(), programs.clone(), None)
        }
    };
    let text = fs::read_to_string(&graph_path)
        .map_err(|error| Failure::new(format_args!("failed to read {}: {error}", graph_path.display())))?;
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| Failure::new(format_args!("refused graph: {error}")))?;
    let base_dir = graph_path.parent().unwrap_or_else(|| Path::new("."));
    let described = graph::describe(&value, base_dir)?;
    let sysroot = match (described.sysroot, &programs) {
        (Some(sysroot), _) => sysroot,
        (None, Some(programs)) => sysroot_of(programs)?,
        (None, None) => return Err(Failure::new("refused: the graph names no sysroot, so --programs must")),
    };

    let store = Store(store);
    let mut packed = libraries(&described, sysroot, &packed_sets(&log)?, &store)?;
    if let Some(harness_set) = test_harness_set {
        let harness = extract_test_harness(&store, harness_set)?;
        attach_test_harness(&mut packed, harness);
    }
    let bundle = bundle_of(&packed, &store)?;
    let raw = write_bundle(&bundle)?;
    let written = if request.gzipped() {
        gzip(&raw)?
    } else {
        raw.clone()
    };
    write_file(&request.out, &written)?;

    let read_back = fs::read(&request.out)
        .map_err(|error| Failure::new(format_args!("failed to read back {}: {error}", request.out.display())))?;
    if read_bundle(&read_back)? != bundle {
        return Err(Failure::new(format_args!(
            "failed check={}: it does not read back as written",
            request.out.display()
        )));
    }
    for library in &packed.set.libraries {
        println!(
            "library name={} code={} metadata={}",
            library.crate_name,
            code_of(library),
            library.metadata.digest()
        );
    }
    let mut source_digests = workspace_source_digests(root(), &described.crates, &described.proc_macros)?;
    let mut recipe = build_repack_recipe(root(), &described, &packed.crate_metadata, &packed.macro_metadata)?;
    if test_harness_set.is_some() {
        let canonical_root = fs::canonicalize(root()).unwrap_or_else(|_| root().to_path_buf());
        let harness_dir = canonical_root.join(TEST_HARNESS_DIR);
        insert_crate_digest(&canonical_root, &harness_dir, &mut source_digests)?;

        recipe.crates.push(test_harness_repack_crate(&canonical_root)?);
        recipe.crates.sort_by(|a, b| a.crate_name.cmp(&b.crate_name));
    }
    let sidecar_path = sources_sidecar_path(&request.out);
    let rendered = sidecar::render(WORKSPACE_ABI, &source_digests, SidecarRecipe::Present(recipe))?;
    write_file(&sidecar_path, rendered.as_bytes())?;
    println!("fingerprint crates={} out={}", source_digests.len(), sidecar_path.display());

    let proc_macros = packed.set.libraries.iter().filter(|library| code_of(library) == "proc-macro").count();
    println!(
        "packed libraries={} proc_macros={proc_macros} artifacts={} raw_bytes={} bytes={} set={} out={}",
        packed.set.libraries.len(),
        bundle.artifacts.len(),
        raw.len(),
        written.len(),
        bundle.set,
        request.out.display()
    );

    Ok(())
}

/// Builds the libraries with the Sabi checkout `sabi_repo`: its graph of [`MANIFEST`]'s library, patched, built by
/// `sabi-pipe graph`. Answers where the patched graph is, and what the pipe printed.
fn build(
    sabi_repo: &Path,
    programs: &Path,
    store: &Path,
    work: &Path,
    pipe: Option<&Path>,
) -> Result<(PathBuf, String, sabi_contracts::Digest), Failure> {
    clean_work_dir(work)?;
    let built_graph = work.join("build-graph.json");
    let manifest = root().join(MANIFEST);
    let mut graph = sabi_command(sabi_repo, "cargo");
    graph.args(["xtask", "graph", "--lib", "--target", TARGET]).arg("--manifest-path").arg(&manifest);
    graph
        .arg("--work")
        .arg(work)
        .arg("--programs")
        .arg(programs)
        .arg("--store")
        .arg(store)
        .arg("--out")
        .arg(&built_graph);
    run_step(&mut graph, "step=sabi-graph")?;

    let text = fs::read_to_string(&built_graph)
        .map_err(|error| Failure::new(format_args!("failed to read {}: {error}", built_graph.display())))?;
    let value = serde_json::from_str(&text).map_err(|error| Failure::new(format_args!("refused graph: {error}")))?;
    let graph::Patched { graph, dropped, stripped } = graph::patch(value, LEFT_OUT)?;
    let base_graph = work.join("base-graph.json");
    let pretty = serde_json::to_string_pretty(&graph).map_err(|error| Failure::new(format_args!("graph: {error}")))?;
    write_file(&base_graph, pretty.as_bytes())?;
    println!(
        "patched graph={} dropped={} stripped_cdylib={}",
        base_graph.display(),
        dropped.join(","),
        stripped.join(",")
    );

    let pipe = if let Some(pipe) = pipe {
        pipe.to_path_buf()
    } else {
        let mut built = sabi_command(sabi_repo, "cargo");
        built.args(["build", "--release", "-p", "sabi-pipe"]);
        run_step(&mut built, "step=sabi-pipe-build")?;
        sabi_repo.join("target/release/sabi-pipe")
    };
    let mut command = sabi_command(sabi_repo, &pipe);
    command.arg("graph").arg("--graph").arg(&base_graph).arg("--programs").arg(programs).arg("--store").arg(store);
    command.arg("--out-dir").arg(work.join("out"));
    let log = printed(&mut command)?;
    write_file(&work.join("pipe.log"), log.as_bytes())?;

    let sysroot = sysroot_of(programs)?;
    let sysroot_no_test = sysroot_without_test(&Store(store.to_path_buf()), sysroot)?;
    let harness_dir = root().join(TEST_HARNESS_DIR);
    let mut compile_harness = sabi_command(sabi_repo, &pipe);
    compile_harness
        .arg("compile")
        .arg("--programs")
        .arg(programs)
        .arg("--source")
        .arg(&harness_dir)
        .arg("--root")
        .arg(TEST_HARNESS_ROOT)
        .arg("--libraries")
        .arg(sysroot_no_test.to_string())
        .arg("--store")
        .arg(store)
        .args([
            "--",
            "--crate-name",
            TEST_HARNESS_CRATE_NAME,
            "--crate-type",
            "rlib",
            "--edition",
            "2024",
            "--target",
            TARGET,
            "-C",
            "opt-level=2",
        ]);
    let harness_log = printed(&mut compile_harness)?;
    let harness_set = parse_packed_compile_set(&harness_log)?;

    Ok((base_graph, log, harness_set))
}

/// Builds the incremental [`RepackCrate`] entry for Bloomery's zero-dependency `--crate-name test` harness.
pub fn test_harness_repack_crate(workspace_root: &Path) -> Result<RepackCrate, Failure> {
    let harness_dir = workspace_root.join(TEST_HARNESS_DIR);
    let manifest_digest = file_digest(&harness_dir.join("Cargo.toml"))?;

    Ok(RepackCrate {
        crate_name: Str::from_static(TEST_HARNESS_CRATE_NAME),
        workspace_dir: Str::from_static(TEST_HARNESS_DIR),
        manifest_digest,
        root: Str::from_static(TEST_HARNESS_ROOT),
        edition: Str::from_static("2024"),
        crate_type: Str::from_static("rlib"),
        cfgs: Vec::new(),
        extra_args: vec![Str::from_static("-C"), Str::from_static("opt-level=2")],
        env: BTreeMap::new(),
        build_script: BuildScriptOutputs::None,
        deps: Vec::new(),
    })
}

/// A command of `program` run in the Sabi checkout `sabi_repo`, with the toolchain its own files name: none of this
/// tool's cargo, toolchain, or target directory is handed on.
fn sabi_command(sabi_repo: &Path, program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.current_dir(sabi_repo).env("CARGO_TARGET_DIR", sabi_repo.join("target"));
    for name in ["CARGO", "RUSTC", "RUSTDOC", "RUSTUP_TOOLCHAIN", "CARGO_MANIFEST_DIR"] {
        command.env_remove(name);
    }
    command
}

/// Runs `command`, printing each line it prints as it prints it, and answers them all.
fn printed(command: &mut Command) -> Result<String, Failure> {
    let mut child = command.stdout(Stdio::piped()).spawn()?;
    let mut log = String::new();
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines() {
            let line = line?;
            println!("{line}");
            log.push_str(&line);
            log.push('\n');
        }
    }
    let succeeded = child.wait()?.success();
    if !succeeded {
        return Err(Failure::new("failed step=sabi-pipe-graph"));
    }

    Ok(log)
}

/// The sysroot's set Sabi's `programs` file names on its `libraries=` line.
fn sysroot_of(programs: &Path) -> Result<sabi_contracts::Digest, Failure> {
    let text = fs::read_to_string(programs)
        .map_err(|error| Failure::new(format_args!("failed to read {}: {error}", programs.display())))?;
    let hex = text.lines().find_map(|line| line.trim().strip_prefix("libraries="));
    let hex =
        hex.ok_or_else(|| Failure::new(format_args!("refused {}: it names no libraries=", programs.display())))?;

    graph::digest(hex.trim())
}

/// Resolves the default staging work directory: `$CARGO_TARGET_DIR/sabi-base` when `cargo_target_dir` is set and
/// non-empty, otherwise `<workspace_root>/target/sabi-base`.
pub fn default_work_dir(workspace_root: &Path, cargo_target_dir: Option<&OsStr>) -> PathBuf {
    if let Some(dir) = cargo_target_dir.filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir).join(WORK_SUBDIR);
    }

    workspace_root.join("target").join(WORK_SUBDIR)
}

/// Removes stale staging files and subdirectories created by earlier `pack-sabi-base` runs inside `work` without
/// touching unrelated files or Sabi's content-addressed `--store`.
pub fn clean_work_dir(work: &Path) -> Result<(), Failure> {
    for file in STALE_WORK_FILES {
        let path = work.join(file);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Failure::new(format_args!("failed to remove stale {}: {error}", path.display())));
            }
        }
    }
    for dir in STALE_WORK_DIRS {
        let path = work.join(dir);
        match fs::remove_dir_all(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Failure::new(format_args!("failed to remove stale {}: {error}", path.display())));
            }
        }
    }

    Ok(())
}

/// Sidecar path beside `bundle_out` (`<bundle>.sources.toml`), holding its guest ABI, per-crate workspace source
/// digests, and incremental repack recipe.
pub fn sources_sidecar_path(bundle_out: &Path) -> PathBuf {
    shared_sidecar_path(bundle_out)
}

/// Builds a deterministic [`RepackRecipe`] from the packed build graph so Bloomery can incrementally recompile stale
/// workspace `wasm32` libraries inside its embedded Sabi toolchain without an external Sabi checkout.
pub fn build_repack_recipe(
    workspace_root: &Path,
    described: &graph::Described,
    crate_metadata: &BTreeMap<String, DataDigest>,
    macro_metadata: &BTreeMap<String, DataDigest>,
) -> Result<RepackRecipe, Failure> {
    let canonical_root = fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let discovered = discover_workspace_crates(&canonical_root);

    let mut workspace_ids: BTreeMap<&str, (&graph::GraphCrate, PathBuf)> = BTreeMap::new();
    let mut crates_by_id: BTreeMap<&str, &graph::GraphCrate> = BTreeMap::new();
    let mut third_party_packages: BTreeSet<String> = BTreeSet::new();
    for krate in &described.crates {
        crates_by_id.insert(krate.id.as_str(), krate);
        if let Some(dir) =
            resolve_workspace_crate_dir(&canonical_root, krate.source_dir.as_deref(), &krate.crate_name, &discovered)
        {
            workspace_ids.insert(krate.id.as_str(), (krate, dir));
        } else {
            let pkg = krate.env.get("CARGO_PKG_NAME").cloned().unwrap_or_else(|| krate.crate_name.clone());
            third_party_packages.insert(pkg);
        }
    }

    let macros_by_id: BTreeMap<&str, &graph::GraphMacro> =
        described.proc_macros.iter().map(|found| (found.id.as_str(), found)).collect();
    let macros_by_name: BTreeMap<&str, &graph::GraphMacro> =
        described.proc_macros.iter().map(|found| (found.crate_name.as_str(), found)).collect();

    let mut proc_macros = Vec::new();
    for found in &described.proc_macros {
        if let Some(dir) = resolve_workspace_crate_dir(&canonical_root, None, &found.crate_name, &discovered)
            && let Ok(rel) = dir.strip_prefix(&canonical_root)
        {
            proc_macros.push(RepackProcMacro {
                crate_name: Str::copy_str(&found.crate_name),
                workspace_dir: Str::copy_str(&rel.to_string_lossy().replace('\\', "/")),
            });
        }
    }
    proc_macros.sort_by(|a, b| a.workspace_dir.cmp(&b.workspace_dir));

    let mut crates = Vec::new();
    for krate in &described.crates {
        let Some((_, dir)) = workspace_ids.get(krate.id.as_str()) else {
            continue;
        };
        let Ok(rel) = dir.strip_prefix(&canonical_root) else {
            continue;
        };
        let workspace_dir = Str::copy_str(&rel.to_string_lossy().replace('\\', "/"));
        let manifest_digest = file_digest(&dir.join("Cargo.toml"))?;
        let parsed = parse_crate_flags(&krate.flags);
        let build_script = krate
            .env
            .get("OUT_DIR")
            .map_or(BuildScriptOutputs::None, |out_dir| BuildScriptOutputs::StagedOutDir(Str::copy_str(out_dir)));
        let env = krate.env.iter().map(|(k, v)| (Str::copy_str(k), Str::copy_str(v))).collect();

        let mut deps = Vec::with_capacity(krate.deps.len() + krate.proc_macro_deps.len());
        for dep in &krate.deps {
            let Some(&dep_crate) = crates_by_id.get(dep.id.as_str()) else {
                return Err(Failure::new(format_args!(
                    "repack recipe: `{}` references unknown dep `{}`",
                    krate.crate_name, dep.id
                )));
            };
            if workspace_ids.contains_key(dep.id.as_str()) {
                deps.push(RepackDep::Workspace {
                    extern_name: Str::copy_str(&dep.extern_name),
                    crate_name: Str::copy_str(&dep_crate.crate_name),
                });
            } else {
                let Some(&metadata) = crate_metadata.get(&dep.id) else {
                    return Err(Failure::new(format_args!(
                        "repack recipe: missing metadata digest for prebuilt dep `{}`",
                        dep.id
                    )));
                };
                deps.push(RepackDep::Prebuilt {
                    extern_name: Str::copy_str(&dep.extern_name),
                    crate_name: Str::copy_str(&dep_crate.crate_name),
                    metadata,
                });
            }
        }
        for pm_dep in &krate.proc_macro_deps {
            let found = macros_by_id
                .get(pm_dep.proc_macro_id.as_str())
                .or_else(|| macros_by_name.get(pm_dep.extern_name.as_str()));
            let Some(&found) = found else {
                return Err(Failure::new(format_args!(
                    "repack recipe: `{}` references unknown proc-macro `{}`",
                    krate.crate_name, pm_dep.proc_macro_id
                )));
            };
            let Some(&metadata) = macro_metadata.get(&found.id) else {
                return Err(Failure::new(format_args!(
                    "repack recipe: missing metadata digest for proc-macro `{}`",
                    found.id
                )));
            };
            deps.push(RepackDep::ProcMacro {
                extern_name: Str::copy_str(&pm_dep.extern_name),
                crate_name: Str::copy_str(&found.crate_name),
                metadata,
            });
        }

        crates.push(RepackCrate {
            crate_name: Str::copy_str(&krate.crate_name),
            workspace_dir,
            manifest_digest,
            root: Str::copy_str(&krate.root),
            edition: parsed.edition,
            crate_type: parsed.crate_type,
            cfgs: parsed.cfgs,
            extra_args: parsed.extra_args,
            env,
            build_script,
            deps,
        });
    }
    crates.sort_by(|a, b| a.crate_name.cmp(&b.crate_name));

    let base_manifest_path = canonical_root.join(MANIFEST);
    let base_manifest_digest = if base_manifest_path.is_file() {
        file_digest(&base_manifest_path)?
    } else {
        Str::empty()
    };

    let mut third_party_lock = BTreeMap::new();
    let lock_path = canonical_root.join("Cargo.lock");
    if let Ok(lock_text) = fs::read_to_string(&lock_path) {
        let all_locked = parse_lock_packages(&lock_text);
        for pkg in third_party_packages {
            if let Some(stamps) = all_locked.get(pkg.as_str()) {
                third_party_lock.insert(Str::copy_str(&pkg), stamps.clone());
            }
        }
    }

    Ok(RepackRecipe {
        version: REPACK_RECIPE_VERSION,
        target: Str::copy_str(described.target.as_deref().unwrap_or(TARGET)),
        base_manifest: Str::from_static(MANIFEST),
        base_manifest_digest,
        third_party_lock,
        proc_macros,
        crates,
    })
}

/// Parsed subset of a crate's `flags` array from `base-graph.json`.
struct ParsedFlags {
    edition: Str,
    crate_type: Str,
    cfgs: Vec<Str>,
    extra_args: Vec<Str>,
}

/// Splits `base-graph.json` rustc flags into `edition`, `crate_type`, `cfgs`, and `extra_args` accepted by
/// `aethereal_bloomery_build::sabi::options`.
fn parse_crate_flags(flags: &[String]) -> ParsedFlags {
    let mut edition = Str::from_static("2024");
    let mut crate_type = Str::from_static("lib");
    let mut cfgs = Vec::new();
    let mut extra_args = Vec::new();
    let mut iter = flags.iter();

    while let Some(word) = iter.next() {
        match word.as_str() {
            "--crate-name" | "--target" => {
                let _ = iter.next();
            }
            "--edition" => {
                if let Some(value) = iter.next() {
                    edition = Str::copy_str(value);
                }
            }
            "--crate-type" => {
                if let Some(value) = iter.next() {
                    crate_type = Str::copy_str(value);
                }
            }
            "--cfg" => {
                if let Some(value) = iter.next() {
                    cfgs.push(Str::copy_str(value));
                }
            }
            "-C" | "-Z" | "--check-cfg" | "--cap-lints" | "-A" | "-W" | "-D" | "-F" => {
                if let Some(value) = iter.next() {
                    extra_args.push(Str::copy_str(word));
                    extra_args.push(Str::copy_str(value));
                }
            }
            other if other.starts_with("--edition=") => {
                edition = Str::copy_str(&other["--edition=".len()..]);
            }
            other if other.starts_with("--crate-type=") => {
                crate_type = Str::copy_str(&other["--crate-type=".len()..]);
            }
            other if other.starts_with("--cfg=") => {
                cfgs.push(Str::copy_str(&other["--cfg=".len()..]));
            }
            other
                if other.starts_with("-C")
                    || other.starts_with("-Z")
                    || other.starts_with("--check-cfg=")
                    || other.starts_with("--cap-lints=")
                    || other.starts_with("-A")
                    || other.starts_with("-W")
                    || other.starts_with("-D")
                    || other.starts_with("-F") =>
            {
                extra_args.push(Str::copy_str(other));
            }
            _ => {}
        }
    }

    ParsedFlags { edition, crate_type, cfgs, extra_args }
}

/// Computes the hex BLAKE3 digest of a single file on disk.
fn file_digest(path: &Path) -> Result<Str, Failure> {
    let bytes =
        fs::read(path).map_err(|error| Failure::new(format_args!("failed to read {}: {error}", path.display())))?;
    let digest = DataDigest::of(&bytes);

    Ok(Str::copy_str(&digest.to_string()))
}

/// Computes deterministic BLAKE3 source digests (via `aethereal-bloomery-tree`'s `snapshot_directory` with
/// `default_workspace_filter`) for every workspace library crate in `crates` and procedural macro in `proc_macros`.
///
/// Sabi's `cargo xtask graph` stages crate sources under `<work>/stage/<id>` outside `workspace_root`, so crates whose
/// `source_dir` lies outside `workspace_root` (and `proc_macros`, which carry no `source_dir`) are resolved back to
/// their workspace crate directory by normalized crate name.
pub fn workspace_source_digests(
    workspace_root: &Path,
    crates: &[graph::GraphCrate],
    proc_macros: &[graph::GraphMacro],
) -> Result<BTreeMap<String, String>, Failure> {
    let canonical_root = fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let discovered = discover_workspace_crates(&canonical_root);
    let mut digests = BTreeMap::new();

    for krate in crates {
        let resolved =
            resolve_workspace_crate_dir(&canonical_root, krate.source_dir.as_deref(), &krate.crate_name, &discovered);
        if let Some(crate_dir) = resolved {
            insert_crate_digest(&canonical_root, &crate_dir, &mut digests)?;
        }
    }
    for proc_macro in proc_macros {
        let resolved = resolve_workspace_crate_dir(&canonical_root, None, &proc_macro.crate_name, &discovered);
        if let Some(crate_dir) = resolved {
            insert_crate_digest(&canonical_root, &crate_dir, &mut digests)?;
        }
    }

    Ok(digests)
}

/// Resolves a graph crate or proc-macro to its canonical directory beneath `canonical_root`: first checking a direct
/// workspace `source_dir`, then falling back to `discovered` workspace crates by normalized crate name.
fn resolve_workspace_crate_dir(
    canonical_root: &Path,
    source_dir: Option<&Path>,
    crate_name: &str,
    discovered: &BTreeMap<String, PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = source_dir {
        let canonical_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if canonical_dir.strip_prefix(canonical_root).is_ok() {
            return Some(canonical_dir);
        }
    }

    let normalized = crate_name.replace('-', "_");
    discovered.get(&normalized).cloned()
}

/// Walks `<canonical_root>/crates` (including nested excluded guest crates, skipping `target` and `.git`) and maps
/// normalized Rust crate names (`-` replaced by `_`) to their canonical workspace crate directories.
fn discover_workspace_crates(canonical_root: &Path) -> BTreeMap<String, PathBuf> {
    let mut crates = BTreeMap::new();
    let crates_root = canonical_root.join("crates");
    if !crates_root.is_dir() {
        return crates;
    }

    let mut stack = vec![crates_root];
    while let Some(dir) = stack.pop() {
        let manifest = dir.join("Cargo.toml");
        if manifest.is_file() {
            register_manifest_crates(&dir, &manifest, &mut crates);
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let is_dir = meta.is_dir();
            let Some(name) = path.file_name().and_then(OsStr::to_str) else {
                continue;
            };
            if is_dir && name != "target" && name != ".git" {
                stack.push(path);
            }
        }
    }

    crates
}

/// Parses `manifest` for `[package].name` and `[lib].name` and registers their normalized crate names in `crates`.
fn register_manifest_crates(dir: &Path, manifest: &Path, crates: &mut BTreeMap<String, PathBuf>) {
    let Ok(text) = fs::read_to_string(manifest) else {
        return;
    };
    let Ok(table) = text.parse::<toml::Table>() else {
        return;
    };
    let canonical_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if let Some(pkg) = table.get("package").and_then(toml::Value::as_table) {
        if let Some(name) = pkg.get("name").and_then(toml::Value::as_str) {
            crates.entry(name.replace('-', "_")).or_insert_with(|| canonical_dir.clone());
        }
    }
    if let Some(lib) = table.get("lib").and_then(toml::Value::as_table) {
        if let Some(name) = lib.get("name").and_then(toml::Value::as_str) {
            crates.entry(name.replace('-', "_")).or_insert(canonical_dir);
        }
    }
}

/// Snapshots `crate_dir` beneath `canonical_root` and records its BLAKE3 tree digest under its workspace-relative key.
fn insert_crate_digest(
    canonical_root: &Path,
    crate_dir: &Path,
    digests: &mut BTreeMap<String, String>,
) -> Result<(), Failure> {
    let Ok(relative) = crate_dir.strip_prefix(canonical_root) else {
        return Ok(());
    };
    let key = relative.to_string_lossy().replace('\\', "/");
    if digests.contains_key(&key) {
        return Ok(());
    }

    let archive = snapshot_directory(crate_dir, default_workspace_filter)
        .map_err(|error| Failure::new(format_args!("failed to snapshot {}: {error}", crate_dir.display())))?;
    let mut store = MemoryStore::new();
    let tree_ref = import_archive(&archive, &mut store)
        .map_err(|error| Failure::new(format_args!("failed to hash {}: {error}", crate_dir.display())))?;
    digests.insert(key, tree_ref.digest().to_string());

    Ok(())
}
