//! Pure incremental Sabi base-bundle self-repack planner and compile-set builder (ADR-0071).
//!
//! Given a [`RepackRecipe`] recorded beside a `WRB1` libraries bundle and a [`WorkspaceCheck`] of the live workspace,
//! [`plan_repack`] computes the minimal dirty closure of workspace `wasm32` libraries in topological order or refuses
//! honestly with a typed [`RepackRefusal`] whenever a full `cargo xtask pack-sabi-base` is required (procedural macro
//! edits, direct edits to crates with `OUT_DIR` build-script outputs, `Cargo.toml` / base-manifest edits, or changed
//! third-party `Cargo.lock` entries).

use crate::sabi::{FlagError, from_sabi, library_set, options};
use crate::{CrateNode, CrateType, EnvVar, TEST_HARNESS_CRATE_NAME};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Digest, Plain, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;
use sabi_contracts::{Library, LibraryCode, LibrarySet, Options};

/// Current schema version of [`RepackRecipe`] written to `<bundle>.sources.toml`.
pub const REPACK_RECIPE_VERSION: u32 = 1;

/// Rustc crate name of the guest SDK crate that carries `GUEST_ABI_HASH`: forced into the dirty set whenever the host
/// binary's guest ABI differs from the bundle sidecar's stamp.
const ABI_CRATE_NAME: &str = "aethereal_actor";

/// How a workspace library crate's build script contributes generated files to `analyse.wasm`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.repack_build_script")]
pub enum BuildScriptOutputs {
    /// No `OUT_DIR` build-script files are required to compile this crate for `wasm32`.
    #[default]
    None,
    /// `OUT_DIR` is mounted at this virtual path (for example `"/_sabi_out"`): direct edits to the crate require a
    /// full `cargo xtask pack-sabi-base`, while transitive recompiles carry forward its staged `OUT_DIR` files from the
    /// existing bundle's `Library::source`.
    StagedOutDir(Str),
}

/// One direct dependency of a workspace library crate in a [`RepackRecipe`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.repack_dep")]
pub enum RepackDep {
    /// Another workspace library crate in the same recipe, resolved by its rustc crate name.
    Workspace { extern_name: Str, crate_name: Str },
    /// A prebuilt third-party library kept in the bundle, disambiguated by its exact metadata digest.
    Prebuilt { extern_name: Str, crate_name: Str, metadata: Digest },
    /// A prebuilt procedural macro kept in the bundle, disambiguated by its exact metadata digest.
    ProcMacro { extern_name: Str, crate_name: Str, metadata: Digest },
}

/// Everything needed to compile one workspace library crate with embedded Sabi during incremental base self-repack.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.repack_crate")]
pub struct RepackCrate {
    /// Rustc crate name (underscores, e.g. `"aethereal_ui"`).
    pub crate_name: Str,
    /// Workspace-relative crate directory (forward slashes, e.g. `"crates/example-ui"`).
    pub workspace_dir: Str,
    /// BLAKE3 digest of `<workspace_dir>/Cargo.toml` at pack time, used to detect manifest or dependency edits.
    pub manifest_digest: Str,
    /// Crate root path relative to `workspace_dir` (e.g. `"src/lib.rs"`).
    pub root: Str,
    /// Rust edition (e.g. `"2024"`).
    pub edition: Str,
    /// Crate type passed to `analyse.wasm` (e.g. `"lib"` or `"rlib"`).
    pub crate_type: Str,
    /// `--cfg` values (without the `--cfg` prefix).
    pub cfgs: Vec<Str>,
    /// Extra rustc flags accepted by [`crate::sabi::options`] (`-C`, `--check-cfg`, `--cap-lints`, `-A/-W/-D/-F`, `-Z`).
    pub extra_args: Vec<Str>,
    /// Environment variables passed to `analyse.wasm`, sorted by variable name.
    pub env: BTreeMap<Str, Str>,
    /// Whether this crate expects generated build-script outputs in `OUT_DIR`.
    pub build_script: BuildScriptOutputs,
    /// Direct dependencies (workspace libraries, prebuilt third-party libraries, and procedural macros).
    pub deps: Vec<RepackDep>,
}

/// One workspace procedural macro tracked by a [`RepackRecipe`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.repack_proc_macro")]
pub struct RepackProcMacro {
    /// Rustc crate name (e.g. `"aethereal_actor_derive"`).
    pub crate_name: Str,
    /// Workspace-relative crate directory (e.g. `"crates/example-derive"`).
    pub workspace_dir: Str,
}

/// Compact, deterministic recipe written to `<bundle>.sources.toml` by `cargo xtask pack-sabi-base` so Bloomery can
/// incrementally recompile stale workspace `wasm32` libraries using its embedded Sabi toolchain.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.repack_recipe")]
pub struct RepackRecipe {
    /// Schema version of the recipe (currently [`REPACK_RECIPE_VERSION`]).
    pub version: u32,
    /// Target triple (e.g. `"wasm32-unknown-unknown"`).
    pub target: Str,
    /// Workspace-relative path of the seed manifest (`"crates/example-base/Cargo.toml"`).
    pub base_manifest: Str,
    /// BLAKE3 digest of `base_manifest` at pack time.
    pub base_manifest_digest: Str,
    /// Third-party packages packed in the bundle: Cargo package name -> sorted version/source stamps from `Cargo.lock`.
    pub third_party_lock: BTreeMap<Str, Vec<Str>>,
    /// Workspace procedural macros whose modification requires a full `cargo xtask pack-sabi-base`.
    pub proc_macros: Vec<RepackProcMacro>,
    /// Workspace library crates eligible for incremental recompilation.
    pub crates: Vec<RepackCrate>,
}

/// Live workspace state inspected to decide whether a stale base bundle can be incrementally self-repacked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceCheck {
    /// Whether the host binary's `GUEST_ABI_HASH` differs from the bundle sidecar's recorded ABI.
    pub abi_mismatch: bool,
    /// Workspace-relative crate directories whose live source digest differs from the bundle sidecar.
    pub changed_dirs: BTreeSet<Str>,
    /// Live BLAKE3 digest of `recipe.base_manifest` on disk (empty if missing or unreadable).
    pub live_base_manifest_digest: Str,
    /// Live BLAKE3 digests of `<workspace_dir>/Cargo.toml` for workspace directories in `changed_dirs`.
    pub live_manifest_digests: BTreeMap<Str, Str>,
    /// Live `Cargo.lock` version/source stamps for packages named in `recipe.third_party_lock`.
    pub live_third_party_lock: BTreeMap<Str, Vec<Str>>,
}

/// Reason incremental self-repack refuses to run and requires a full `cargo xtask pack-sabi-base`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.repack_refusal")]
pub enum RepackRefusal {
    /// The bundle's `.sources.toml` sidecar does not include a `[repack]` recipe.
    MissingRecipe,
    /// The recipe's schema version is not supported by this binary.
    UnsupportedRecipeVersion { found: u32, supported: u32 },
    /// The seed manifest (`crates/example-base/Cargo.toml`) changed.
    BaseManifestChanged { manifest: Str },
    /// One or more third-party crate entries in `Cargo.lock` used by the bundle changed.
    ThirdPartyLockChanged { packages: Vec<Str> },
    /// One or more workspace procedural macro crates changed.
    ProcMacroChanged { crates: Vec<Str> },
    /// One or more workspace crates with native `build.rs` `OUT_DIR` outputs were directly modified.
    BuildScriptCrateChanged { crates: Vec<Str> },
    /// One or more modified workspace crates also changed their `Cargo.toml`.
    ManifestChanged { crates: Vec<Str> },
    /// A modified crate directory in `[crates]` is not accounted for by the repack recipe.
    UnknownWorkspaceCrate { crates: Vec<Str> },
    /// The workspace crate dependency graph in the recipe contains a cycle or dangling workspace dependency.
    InvalidGraph { detail: Str },
}

impl fmt::Display for RepackRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingRecipe => write!(
                f,
                "bundle sidecar has no [repack] recipe; run `cargo xtask pack-sabi-base` once to enable incremental self-repack"
            ),
            Self::UnsupportedRecipeVersion { found, supported } => write!(
                f,
                "bundle sidecar [repack] version {found} is unsupported (expected {supported}); run `cargo xtask pack-sabi-base`"
            ),
            Self::BaseManifestChanged { manifest } => write!(
                f,
                "base bundle manifest `{manifest}` changed; run `cargo xtask pack-sabi-base` for a full repack"
            ),
            Self::ThirdPartyLockChanged { packages } => write!(
                f,
                "third-party Cargo.lock entries changed for {}; run `cargo xtask pack-sabi-base` for a full repack",
                join_names(packages)
            ),
            Self::ProcMacroChanged { crates } => write!(
                f,
                "procedural macro crate(s) changed ({}); run `cargo xtask pack-sabi-base` for a full repack",
                join_names(crates)
            ),
            Self::BuildScriptCrateChanged { crates } => write!(
                f,
                "crate(s) with native build.rs OUT_DIR outputs changed ({}); run `cargo xtask pack-sabi-base` for a full repack",
                join_names(crates)
            ),
            Self::ManifestChanged { crates } => write!(
                f,
                "Cargo.toml changed for modified crate(s) ({}); run `cargo xtask pack-sabi-base` for a full repack",
                join_names(crates)
            ),
            Self::UnknownWorkspaceCrate { crates } => write!(
                f,
                "modified crate(s) not present in repack recipe ({}); run `cargo xtask pack-sabi-base` for a full repack",
                join_names(crates)
            ),
            Self::InvalidGraph { detail } => {
                write!(f, "invalid repack recipe dependency graph ({detail}); run `cargo xtask pack-sabi-base`")
            }
        }
    }
}

/// Ordered incremental compilation plan produced by [`plan_repack`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.repack_plan")]
pub struct RepackPlan {
    /// Target triple for compilation.
    pub target: Str,
    /// Dirty workspace crates in topological order (dependencies before dependents).
    pub ordered: Vec<RepackCrate>,
    /// Rustc crate names of every dirty workspace crate in `ordered`.
    pub dirty_crate_names: BTreeSet<Str>,
    /// Workspace-relative directories of directly modified crates.
    pub direct_dirty_dirs: BTreeSet<Str>,
}

/// Outcome of incremental base-bundle self-repack planning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepackDecision {
    /// Everything checked matches the bundle.
    UpToDate,
    /// Recompile only the planned dirty closure and surgically replace it in the bundle.
    Repack(RepackPlan),
    /// Cannot safely self-repack; a full `cargo xtask pack-sabi-base` is required.
    Refused(RepackRefusal),
}

/// Decides whether a base bundle is up to date, can be incrementally self-repacked, or requires a full
/// `cargo xtask pack-sabi-base`.
#[must_use]
pub fn plan_repack(recipe: Option<&RepackRecipe>, check: &WorkspaceCheck) -> RepackDecision {
    if !check.abi_mismatch && check.changed_dirs.is_empty() {
        return RepackDecision::UpToDate;
    }
    let Some(recipe) = recipe else {
        return RepackDecision::Refused(RepackRefusal::MissingRecipe);
    };
    if recipe.version != REPACK_RECIPE_VERSION {
        return RepackDecision::Refused(RepackRefusal::UnsupportedRecipeVersion {
            found: recipe.version,
            supported: REPACK_RECIPE_VERSION,
        });
    }
    if let Some(refusal) = check_global_invariants(recipe, check) {
        return RepackDecision::Refused(refusal);
    }

    let by_dir: BTreeMap<&str, &RepackCrate> =
        recipe.crates.iter().map(|krate| (krate.workspace_dir.as_str(), krate)).collect();
    let by_name: BTreeMap<&str, &RepackCrate> =
        recipe.crates.iter().map(|krate| (krate.crate_name.as_str(), krate)).collect();

    if let Some(refusal) = check_direct_changes(&by_dir, check) {
        return RepackDecision::Refused(refusal);
    }

    let mut direct_seeds: BTreeSet<Str> = check
        .changed_dirs
        .iter()
        .filter_map(|dir| by_dir.get(dir.as_str()).map(|krate| krate.crate_name.clone()))
        .collect();
    if check.abi_mismatch {
        if let Some(actor) = by_name.get(ABI_CRATE_NAME) {
            direct_seeds.insert(actor.crate_name.clone());
        } else if direct_seeds.is_empty() {
            direct_seeds.extend(recipe.crates.iter().map(|krate| krate.crate_name.clone()));
        }
    }
    if direct_seeds.is_empty() {
        return RepackDecision::UpToDate;
    }

    match compute_topological_closure(&recipe.crates, &by_name, &direct_seeds) {
        Ok((ordered, dirty_crate_names)) => RepackDecision::Repack(RepackPlan {
            target: recipe.target.clone(),
            ordered,
            dirty_crate_names,
            direct_dirty_dirs: check.changed_dirs.clone(),
        }),
        Err(refusal) => RepackDecision::Refused(refusal),
    }
}

/// Checks base manifest, third-party lock stamps, and procedural macros before inspecting individual library crates.
fn check_global_invariants(recipe: &RepackRecipe, check: &WorkspaceCheck) -> Option<RepackRefusal> {
    if !recipe.base_manifest_digest.is_empty() && check.live_base_manifest_digest != recipe.base_manifest_digest {
        return Some(RepackRefusal::BaseManifestChanged { manifest: recipe.base_manifest.clone() });
    }

    let mut changed_lock = Vec::new();
    for (package, expected) in &recipe.third_party_lock {
        if check.live_third_party_lock.get(package) != Some(expected) {
            changed_lock.push(package.clone());
        }
    }
    if !changed_lock.is_empty() {
        return Some(RepackRefusal::ThirdPartyLockChanged { packages: changed_lock });
    }

    let changed_macros: Vec<Str> = recipe
        .proc_macros
        .iter()
        .filter(|proc_macro| check.changed_dirs.contains(&proc_macro.workspace_dir))
        .map(|proc_macro| proc_macro.workspace_dir.clone())
        .collect();
    if !changed_macros.is_empty() {
        return Some(RepackRefusal::ProcMacroChanged { crates: changed_macros });
    }

    None
}

/// Checks every directly changed crate directory against the recipe: unknown crates, direct `build.rs` `OUT_DIR`
/// crates, and changed `Cargo.toml` manifests all refuse cleanly.
fn check_direct_changes(by_dir: &BTreeMap<&str, &RepackCrate>, check: &WorkspaceCheck) -> Option<RepackRefusal> {
    let mut unknown = Vec::new();
    let mut build_script_changed = Vec::new();
    let mut manifest_changed = Vec::new();

    for dir in &check.changed_dirs {
        let Some(krate) = by_dir.get(dir.as_str()) else {
            unknown.push(dir.clone());
            continue;
        };
        if krate.build_script != BuildScriptOutputs::None {
            build_script_changed.push(dir.clone());
        }
        if !krate.manifest_digest.is_empty()
            && check.live_manifest_digests.get(dir).map(Str::as_str) != Some(krate.manifest_digest.as_str())
        {
            manifest_changed.push(dir.clone());
        }
    }

    if !unknown.is_empty() {
        return Some(RepackRefusal::UnknownWorkspaceCrate { crates: unknown });
    }
    if !build_script_changed.is_empty() {
        return Some(RepackRefusal::BuildScriptCrateChanged { crates: build_script_changed });
    }
    if !manifest_changed.is_empty() {
        return Some(RepackRefusal::ManifestChanged { crates: manifest_changed });
    }

    None
}

/// Expands `direct_seeds` to all transitive workspace dependents and returns them in deterministic topological order.
fn compute_topological_closure(
    crates: &[RepackCrate],
    by_name: &BTreeMap<&str, &RepackCrate>,
    direct_seeds: &BTreeSet<Str>,
) -> Result<(Vec<RepackCrate>, BTreeSet<Str>), RepackRefusal> {
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for krate in crates {
        for dep in &krate.deps {
            if let RepackDep::Workspace { crate_name, .. } = dep {
                if !by_name.contains_key(crate_name.as_str()) {
                    return Err(RepackRefusal::InvalidGraph {
                        detail: text!("`{}` depends on unknown workspace crate `{crate_name}`", krate.crate_name),
                    });
                }
                dependents.entry(crate_name.as_str()).or_default().push(krate.crate_name.as_str());
            }
        }
    }

    let mut dirty = BTreeSet::new();
    let mut stack: Vec<Str> = direct_seeds.iter().cloned().collect();
    while let Some(name) = stack.pop() {
        if !dirty.insert(name.clone()) {
            continue;
        }
        if let Some(reverse) = dependents.get(name.as_str()) {
            for &dependent in reverse {
                if !dirty.contains(dependent) {
                    stack.push(Str::copy_str(dependent));
                }
            }
        }
    }

    let mut in_degree: BTreeMap<&str, usize> = BTreeMap::new();
    let mut dirty_dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for name in &dirty {
        in_degree.entry(name.as_str()).or_insert(0);
    }
    for name in &dirty {
        let krate = by_name[name.as_str()];
        let mut seen_deps = BTreeSet::new();
        for dep in &krate.deps {
            if let RepackDep::Workspace { crate_name, .. } = dep
                && dirty.contains(crate_name.as_str())
                && seen_deps.insert(crate_name.as_str())
            {
                *in_degree.entry(name.as_str()).or_insert(0) += 1;
                dirty_dependents.entry(crate_name.as_str()).or_default().push(name.as_str());
            }
        }
    }

    let mut ready: BTreeSet<&str> = in_degree.iter().filter_map(|(&name, &deg)| (deg == 0).then_some(name)).collect();
    let mut ordered = Vec::with_capacity(dirty.len());

    while let Some(next) = ready.pop_first() {
        ordered.push(by_name[next].clone());
        if let Some(reverse) = dirty_dependents.get(next) {
            for &dependent in reverse {
                if let Some(deg) = in_degree.get_mut(dependent) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        ready.insert(dependent);
                    }
                }
            }
        }
    }

    if ordered.len() != dirty.len() {
        return Err(RepackRefusal::InvalidGraph { detail: text!("workspace dependency cycle among dirty crates") });
    }

    Ok((ordered, dirty))
}

/// Builds Sabi `Options` for `krate` compiled against `target`, reusing [`crate::sabi::options`].
///
/// # Errors
///
/// [`FlagError`] when `krate.extra_args` contains an unsupported or malformed flag or duplicate environment keys.
pub fn crate_options(krate: &RepackCrate, target: &str) -> Result<Options, FlagError> {
    let node = CrateNode {
        name: krate.crate_name.clone(),
        crate_type: CrateType::Rlib,
        edition: krate.edition.clone(),
        source_root: None,
        root_file: TreePath::parse(krate.root.as_str())
            .unwrap_or_else(|_| TreePath::parse("src/lib.rs").unwrap_or_else(|_| unreachable!())),
        cfgs: krate.cfgs.clone(),
        env: krate.env.iter().map(|(name, value)| EnvVar { name: name.clone(), value: value.clone() }).collect(),
        extra_args: krate.extra_args.clone(),
        deps: Vec::new(),
    };

    options(&node, krate.crate_type.as_str(), target)
}

/// Builds the `LibrarySet` that `analyse.wasm` compiles `krate` against during incremental self-repack:
///
/// - Every library of `sysroot` (unnamed, objects cleared).
/// - Every untouched library of `existing_bundle` (third-party crates, procedural macros with their programs intact, and
///   unchanged workspace crates not in `dirty_crate_names`), naming direct dependencies by their `extern_name` and
///   disambiguating multi-version third-party crates by exact metadata digest.
/// - Every already-recompiled dirty workspace crate in `recompiled`, naming direct dependencies by `extern_name`.
///
/// Old versions of crates in `dirty_crate_names` are omitted so rustc never resolves against stale metadata.
///
/// # Errors
///
/// Any direct dependency named in `krate.deps` is missing from `existing_bundle` and `recompiled`.
pub fn build_compile_library_set(
    krate: &RepackCrate,
    sysroot: &LibrarySet,
    existing_bundle: &LibrarySet,
    dirty_crate_names: &BTreeSet<Str>,
    recompiled: &BTreeMap<Str, Library>,
) -> Result<LibrarySet, Str> {
    let mut libraries = Vec::with_capacity(sysroot.libraries.len() + existing_bundle.libraries.len());
    let mut matched_deps = vec![false; krate.deps.len()];

    let is_building_test_harness = krate.crate_name == TEST_HARNESS_CRATE_NAME;
    for library in &sysroot.libraries {
        if is_building_test_harness && library.crate_name == TEST_HARNESS_CRATE_NAME {
            continue;
        }
        libraries.push(for_compile(library, None));
    }

    for library in &existing_bundle.libraries {
        let is_proc_macro = matches!(library.code, LibraryCode::ProcMacro { .. });
        if !is_proc_macro && library.crate_name == TEST_HARNESS_CRATE_NAME {
            continue;
        }
        if !is_proc_macro && dirty_crate_names.contains(library.crate_name.as_str()) {
            continue;
        }
        let lib_meta = from_sabi(library.metadata.digest());
        let mut matched_any = false;
        for (index, dep) in krate.deps.iter().enumerate() {
            let matches_dep = match dep {
                RepackDep::Workspace { crate_name, .. } => !is_proc_macro && library.crate_name == crate_name.as_str(),
                RepackDep::Prebuilt { crate_name, metadata, .. } => {
                    !is_proc_macro && library.crate_name == crate_name.as_str() && lib_meta == *metadata
                }
                RepackDep::ProcMacro { crate_name, metadata, .. } => {
                    is_proc_macro && library.crate_name == crate_name.as_str() && lib_meta == *metadata
                }
            };
            if matches_dep {
                matched_deps[index] = true;
                matched_any = true;
                let extern_name = match dep {
                    RepackDep::Workspace { extern_name, .. }
                    | RepackDep::Prebuilt { extern_name, .. }
                    | RepackDep::ProcMacro { extern_name, .. } => extern_name.as_str(),
                };
                libraries.push(for_compile(library, Some(extern_name)));
            }
        }
        if !matched_any {
            libraries.push(for_compile(library, None));
        }
    }

    for library in recompiled.values() {
        let mut matched_any = false;
        for (index, dep) in krate.deps.iter().enumerate() {
            if let RepackDep::Workspace { extern_name, crate_name } = dep
                && library.crate_name == crate_name.as_str()
            {
                matched_deps[index] = true;
                matched_any = true;
                libraries.push(for_compile(library, Some(extern_name.as_str())));
            }
        }
        if !matched_any {
            libraries.push(for_compile(library, None));
        }
    }

    for (dep, matched) in krate.deps.iter().zip(matched_deps) {
        if !matched {
            return match dep {
                RepackDep::Workspace { crate_name, .. } => Err(text!(
                    "repack `{}`: missing workspace dependency `{crate_name}` in compile library set",
                    krate.crate_name
                )),
                RepackDep::Prebuilt { crate_name, metadata, .. } => Err(text!(
                    "repack `{}`: missing prebuilt dependency `{crate_name}` ({metadata}) in base bundle",
                    krate.crate_name
                )),
                RepackDep::ProcMacro { crate_name, metadata, .. } => Err(text!(
                    "repack `{}`: missing procedural macro `{crate_name}` ({metadata}) in base bundle",
                    krate.crate_name
                )),
            };
        }
    }

    Ok(library_set(libraries))
}

/// Clones `library` for `analyse.wasm`: clears `.o` object references (which analysis never reads) while keeping
/// procedural macro programs intact, and sets `extern_name`.
fn for_compile(library: &Library, extern_name: Option<&str>) -> Library {
    let mut copy = library.clone();
    copy.extern_name = extern_name.map(String::from);
    if let LibraryCode::Objects { objects } = &mut copy.code {
        objects.clear();
    }
    copy
}

/// Formats a non-empty list of crate/package names separated by `, `.
fn join_names(names: &[Str]) -> String {
    let mut out = String::new();
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(name.as_str());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sabi_contracts::{CrateMetadata, Module, Object, frame, reference};

    fn sample_crate(
        crate_name: &str,
        workspace_dir: &str,
        manifest_digest: &str,
        build_script: BuildScriptOutputs,
        deps: Vec<RepackDep>,
    ) -> RepackCrate {
        RepackCrate {
            crate_name: Str::copy_str(crate_name),
            workspace_dir: Str::copy_str(workspace_dir),
            manifest_digest: Str::copy_str(manifest_digest),
            root: Str::from_static("src/lib.rs"),
            edition: Str::from_static("2024"),
            crate_type: Str::from_static("lib"),
            cfgs: Vec::new(),
            extra_args: vec![Str::from_static("-Copt-level=3")],
            env: BTreeMap::new(),
            build_script,
            deps,
        }
    }

    fn ws_dep(name: &str) -> RepackDep {
        RepackDep::Workspace { extern_name: Str::copy_str(name), crate_name: Str::copy_str(name) }
    }

    fn sample_recipe() -> RepackRecipe {
        RepackRecipe {
            version: REPACK_RECIPE_VERSION,
            target: Str::from_static("wasm32-unknown-unknown"),
            base_manifest: Str::from_static("crates/sample-sabi-base/Cargo.toml"),
            base_manifest_digest: Str::from_static("base-manifest-v1"),
            third_party_lock: BTreeMap::from([(Str::from_static("blake3"), vec![Str::from_static("1.8.2")])]),
            proc_macros: vec![RepackProcMacro {
                crate_name: Str::from_static("aethereal_actor_derive"),
                workspace_dir: Str::from_static("crates/sample-actor-derive"),
            }],
            crates: vec![
                sample_crate("aethereal_data", "crates/sample-data", "m-data", BuildScriptOutputs::None, vec![]),
                sample_crate(
                    "aethereal_actor",
                    "crates/sample-actor",
                    "m-actor",
                    BuildScriptOutputs::None,
                    vec![ws_dep("aethereal_data")],
                ),
                sample_crate(
                    "aethereal_math",
                    "crates/sample-math",
                    "m-math",
                    BuildScriptOutputs::None,
                    vec![ws_dep("aethereal_data")],
                ),
                sample_crate(
                    "aethereal_ui",
                    "crates/sample-ui",
                    "m-ui",
                    BuildScriptOutputs::None,
                    vec![ws_dep("aethereal_actor"), ws_dep("aethereal_math")],
                ),
                sample_crate(
                    "aethereal_ichor_render",
                    "crates/sample-ichor-render",
                    "m-ichor-render",
                    BuildScriptOutputs::StagedOutDir(Str::from_static("/_sabi_out")),
                    vec![ws_dep("aethereal_actor")],
                ),
                sample_crate(
                    "aethereal_ichor_viewer",
                    "crates/sample-ichor-viewer",
                    "m-ichor-viewer",
                    BuildScriptOutputs::None,
                    vec![ws_dep("aethereal_ichor_render"), ws_dep("aethereal_ui")],
                ),
            ],
        }
    }

    fn clean_check(recipe: &RepackRecipe) -> WorkspaceCheck {
        WorkspaceCheck {
            abi_mismatch: false,
            changed_dirs: BTreeSet::new(),
            live_base_manifest_digest: recipe.base_manifest_digest.clone(),
            live_manifest_digests: recipe
                .crates
                .iter()
                .map(|krate| (krate.workspace_dir.clone(), krate.manifest_digest.clone()))
                .collect(),
            live_third_party_lock: recipe.third_party_lock.clone(),
        }
    }

    #[test]
    fn dirty_closure_recompiles_only_modified_crate_and_dependents_skipping_untouched_siblings() {
        // Catches topological planner recompiling untouched upstream/sibling crates or emitting dependents before
        // dependencies.
        let recipe = sample_recipe();
        let mut check = clean_check(&recipe);
        check.changed_dirs.insert(Str::from_static("crates/sample-ui"));

        let RepackDecision::Repack(plan) = plan_repack(Some(&recipe), &check) else {
            panic!("expected incremental repack plan");
        };
        let names: Vec<&str> = plan.ordered.iter().map(|krate| krate.crate_name.as_str()).collect();
        assert_eq!(names, ["aethereal_ui", "aethereal_ichor_viewer"]);
        assert!(!plan.dirty_crate_names.contains("aethereal_data"));
        assert!(!plan.dirty_crate_names.contains("aethereal_math"));
        assert!(!plan.dirty_crate_names.contains("aethereal_actor"));
        assert!(!plan.dirty_crate_names.contains("aethereal_ichor_render"));
    }

    #[test]
    fn abi_mismatch_forces_actor_and_dependents_and_allows_transitive_build_script_dependent() {
        // Catches GUEST_ABI_HASH mismatch skipping aethereal_actor or wrongly refusing an unmodified transitive
        // dependent whose OUT_DIR files already live in the existing bundle.
        let recipe = sample_recipe();
        let mut check = clean_check(&recipe);
        check.abi_mismatch = true;

        let RepackDecision::Repack(plan) = plan_repack(Some(&recipe), &check) else {
            panic!("expected incremental repack on ABI mismatch");
        };
        let names: Vec<&str> = plan.ordered.iter().map(|krate| krate.crate_name.as_str()).collect();
        assert_eq!(names, ["aethereal_actor", "aethereal_ichor_render", "aethereal_ui", "aethereal_ichor_viewer"]);
        assert!(!plan.dirty_crate_names.contains("aethereal_data"));
        assert!(!plan.dirty_crate_names.contains("aethereal_math"));
    }

    #[test]
    fn planner_refuses_proc_macros_direct_build_script_edits_manifests_lock_and_missing_recipe() {
        // Catches incremental self-repack silently producing a broken bundle when a proc-macro, native build.rs crate,
        // Cargo.toml, base manifest, third-party lock entry, or missing recipe requires a full xtask repack.
        let recipe = sample_recipe();

        let mut check = clean_check(&recipe);
        check.changed_dirs.insert(Str::from_static("crates/sample-ui"));
        assert_eq!(plan_repack(None, &check), RepackDecision::Refused(RepackRefusal::MissingRecipe));

        let mut pm_check = clean_check(&recipe);
        pm_check.changed_dirs.insert(Str::from_static("crates/sample-actor-derive"));
        assert_eq!(
            plan_repack(Some(&recipe), &pm_check),
            RepackDecision::Refused(RepackRefusal::ProcMacroChanged {
                crates: vec![Str::from_static("crates/sample-actor-derive")],
            })
        );

        let mut bs_check = clean_check(&recipe);
        bs_check.changed_dirs.insert(Str::from_static("crates/sample-ichor-render"));
        assert_eq!(
            plan_repack(Some(&recipe), &bs_check),
            RepackDecision::Refused(RepackRefusal::BuildScriptCrateChanged {
                crates: vec![Str::from_static("crates/sample-ichor-render")],
            })
        );

        let mut manifest_check = clean_check(&recipe);
        manifest_check.changed_dirs.insert(Str::from_static("crates/sample-ui"));
        manifest_check
            .live_manifest_digests
            .insert(Str::from_static("crates/sample-ui"), Str::from_static("m-ui-edited"));
        assert_eq!(
            plan_repack(Some(&recipe), &manifest_check),
            RepackDecision::Refused(RepackRefusal::ManifestChanged {
                crates: vec![Str::from_static("crates/sample-ui")],
            })
        );

        let mut base_manifest_check = clean_check(&recipe);
        base_manifest_check.changed_dirs.insert(Str::from_static("crates/sample-ui"));
        base_manifest_check.live_base_manifest_digest = Str::from_static("base-manifest-v2");
        assert_eq!(
            plan_repack(Some(&recipe), &base_manifest_check),
            RepackDecision::Refused(RepackRefusal::BaseManifestChanged {
                manifest: Str::from_static("crates/sample-sabi-base/Cargo.toml"),
            })
        );

        let mut lock_check = clean_check(&recipe);
        lock_check.changed_dirs.insert(Str::from_static("crates/sample-ui"));
        lock_check.live_third_party_lock.insert(Str::from_static("blake3"), vec![Str::from_static("1.8.3")]);
        assert_eq!(
            plan_repack(Some(&recipe), &lock_check),
            RepackDecision::Refused(RepackRefusal::ThirdPartyLockChanged {
                packages: vec![Str::from_static("blake3")],
            })
        );
    }

    #[test]
    fn compile_library_set_replaces_dirty_crates_and_disambiguates_multi_version_third_party_deps() {
        // Catches analyse.wasm receiving stale metadata for a dirty crate, losing proc-macro programs, leaving .o
        // objects attached during analysis, or picking the wrong version of a multi-version third-party crate.
        let mk_lib = |name: &str, meta: &[u8]| {
            let meta_bytes = frame(&CrateMetadata(meta.to_vec())).unwrap_or_default();
            let obj_bytes = frame(&Object(b"obj".to_vec())).unwrap_or_default();
            Library {
                crate_name: String::from(name),
                extern_name: None,
                metadata: reference::<CrateMetadata>(&meta_bytes),
                code: LibraryCode::Objects { objects: vec![reference::<Object>(&obj_bytes)] },
                source: None,
            }
        };
        let mk_macro = |name: &str, meta: &[u8]| {
            let meta_bytes = frame(&CrateMetadata(meta.to_vec())).unwrap_or_default();
            let prog_bytes = frame(&Module(b"\0asm\x01\0\0\0".to_vec())).unwrap_or_default();
            Library {
                crate_name: String::from(name),
                extern_name: None,
                metadata: reference::<CrateMetadata>(&meta_bytes),
                code: LibraryCode::ProcMacro { program: reference::<Module>(&prog_bytes) },
                source: None,
            }
        };

        let core = mk_lib("core", b"core");
        let miniz_old = mk_lib("miniz_oxide", b"miniz-0.8");
        let miniz_new = mk_lib("miniz_oxide", b"miniz-0.9");
        let derive = mk_macro("aethereal_data_derive", b"derive");
        let data_stale = mk_lib("aethereal_data", b"data-stale");
        let data_fresh = mk_lib("aethereal_data", b"data-fresh");
        let consumer_stale = mk_lib("aethereal_tree", b"tree-stale");

        let sysroot = library_set(vec![core]);
        let existing =
            library_set(vec![miniz_old.clone(), miniz_new.clone(), derive.clone(), data_stale, consumer_stale]);
        let dirty = BTreeSet::from([Str::from_static("aethereal_data"), Str::from_static("aethereal_tree")]);
        let recompiled = BTreeMap::from([(Str::from_static("aethereal_data"), data_fresh.clone())]);

        let target = sample_crate(
            "aethereal_tree",
            "crates/sample-tree",
            "m",
            BuildScriptOutputs::None,
            vec![
                ws_dep("aethereal_data"),
                RepackDep::Prebuilt {
                    extern_name: Str::from_static("miniz_oxide"),
                    crate_name: Str::from_static("miniz_oxide"),
                    metadata: from_sabi(miniz_new.metadata.digest()),
                },
                RepackDep::ProcMacro {
                    extern_name: Str::from_static("aethereal_data_derive"),
                    crate_name: Str::from_static("aethereal_data_derive"),
                    metadata: from_sabi(derive.metadata.digest()),
                },
            ],
        );

        let compile_set = build_compile_library_set(&target, &sysroot, &existing, &dirty, &recompiled)
            .unwrap_or_else(|error| panic!("compile set builds: {error}"));
        assert!(
            compile_set.libraries.iter().all(|lib| lib.crate_name != "aethereal_tree"),
            "current dirty crate must not appear in its own compile set"
        );
        let data = compile_set.libraries.iter().find(|lib| lib.crate_name == "aethereal_data").expect("data present");
        assert_eq!(data.metadata, data_fresh.metadata, "freshly recompiled metadata used instead of stale");
        assert_eq!(data.extern_name.as_deref(), Some("aethereal_data"));
        assert_eq!(data.code, LibraryCode::Objects { objects: Vec::new() }, "objects stripped for analyse");

        let miniz_entries: Vec<&Library> =
            compile_set.libraries.iter().filter(|lib| lib.crate_name == "miniz_oxide").collect();
        assert_eq!(miniz_entries.len(), 2);
        let named_miniz = miniz_entries.iter().find(|lib| lib.extern_name.is_some()).expect("one miniz named");
        assert_eq!(named_miniz.metadata, miniz_new.metadata, "exact metadata digest disambiguates multi-version dep");

        let pm = compile_set.libraries.iter().find(|lib| lib.crate_name == "aethereal_data_derive").expect("macro");
        assert_eq!(pm.extern_name.as_deref(), Some("aethereal_data_derive"));
        assert!(matches!(pm.code, LibraryCode::ProcMacro { .. }), "proc-macro program preserved");
    }

    #[test]
    fn compile_library_set_isolates_test_harness_from_normal_crates_and_strips_sysroot_test_for_harness() {
        // Catches incremental self-repack exposing two `test` crates to normal workspace crates or failing to strip
        // sysroot's `test` when recompiling the drop-in `test` harness itself.
        let sysroot = library_set(vec![
            crate::samples::library("core", b"sys-core"),
            crate::samples::library("test", b"sys-test"),
        ]);
        let existing = library_set(vec![
            crate::samples::library("aethereal_data", b"data-v1"),
            crate::samples::library("test", b"bloomery-harness"),
        ]);

        let normal_crate = sample_crate("aethereal_ui", "crates/ui", "m", BuildScriptOutputs::None, vec![]);
        let normal_set =
            build_compile_library_set(&normal_crate, &sysroot, &existing, &BTreeSet::new(), &BTreeMap::new())
                .unwrap_or_else(|error| panic!("normal compile set: {error}"));
        let normal_test_metas: Vec<_> = normal_set
            .libraries
            .iter()
            .filter(|entry| entry.crate_name == "test")
            .map(|entry| entry.metadata.digest())
            .collect();
        assert_eq!(normal_test_metas.len(), 1, "normal crates see only sysroot test, never duplicate test");
        assert_eq!(
            normal_test_metas[0],
            crate::samples::library("test", b"sys-test").metadata.digest(),
            "normal crate keeps sysroot test"
        );

        let harness_crate = sample_crate("test", "crates/harness", "m", BuildScriptOutputs::None, vec![]);
        let dirty = BTreeSet::from([Str::from_static("test")]);
        let harness_set = build_compile_library_set(&harness_crate, &sysroot, &existing, &dirty, &BTreeMap::new())
            .unwrap_or_else(|error| panic!("harness compile set: {error}"));
        assert!(
            harness_set.libraries.iter().all(|entry| entry.crate_name != "test"),
            "compiling the drop-in test harness strips sysroot test"
        );
    }
}
