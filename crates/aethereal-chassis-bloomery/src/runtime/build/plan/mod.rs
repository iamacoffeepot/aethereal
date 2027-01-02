//! The planner behind `plan_crate_graph` (ADR-0071): the [`BuildGraph`] that builds a guest crate of a tree, read from
//! the manifests the tree holds as Cargo reads them, so an agent passes it to `request_build` as it is.
//!
//! The crate the plan is asked of is the target, a [`CrateType::Cdylib`] compiled with its default features and
//! [`GUEST_CFG`], as Bloomery's build scripts build a guest. Each of its dependencies, and theirs in turn, that a guest
//! takes (its `[dependencies]`, and those of each `[target.…]` table that holds for `wasm32-unknown-unknown`; an
//! optional one only once a feature turns it on) is resolved against the base layer's prebuilt crates by the name
//! rustc gives it: a crate the base layer holds once is [`DepTarget::Prebuilt`], and a path dependency it holds none
//! of, or several versions of, is compiled from the tree as a crate of the graph ([`DepTarget::Workspace`]), with the
//! features its dependents turn on. A dependency neither the base layer nor the tree gives is refused, naming it.
//!
//! The planner reads the tree through [`Sources`], what the journal has answered so far: a plan that meets a
//! directory or a file not yet read says so ([`Planned::Read`]), and is made again once it is, so the planner holds
//! nothing of its own between reads.

mod target;
#[cfg(test)]
mod tests;

use aethereal_bloomery_build::sabi::{SABI_EMIT_ATTENTION_ENV, SABI_EMIT_COST_ENV};
use aethereal_bloomery_build::{BaseHealth, BuildGraph, CrateDep, CrateNode, CrateType, DepTarget, EnvVar};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_programs::PlanMode;
use aethereal_bloomery_tree::{BlobRead, Name, Node, Tree, TreeError, TreePath, TreeRead, lookup};
use aethereal_data::{Digest, Plain, Str, text};
use core::fmt;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use toml::{Table, Value};

/// The cfg the target is compiled with, as Bloomery's build scripts build each guest.
pub const GUEST_CFG: &str = "aethereal_guest";

/// The most crates a plan compiles from the tree.
const MOST_CRATES: usize = 256;

/// The manifest every crate's directory holds.
const MANIFEST: &str = "Cargo.toml";

/// The most `.rs` source files a crate holds before the planner asks rustc for several codegen units: small guest
/// crates compile with one codegen unit so Sabi runs one `emit` step instead of sixteen.
const SMALL_CRATE_SOURCE_FILES: usize = 8;

/// Codegen flag for a small crate: one `emit` step.
const SMALL_CRATE_CODEGEN_UNITS: &str = "-Ccodegen-units=1";

/// Codegen flag for a larger crate: bounded parallelism that fits inside one wave of concurrent WASI steps while
/// preserving per-unit memo reuse on incremental edits.
const LARGE_CRATE_CODEGEN_UNITS: &str = "-Ccodegen-units=4";

/// Omit DWARF debug info on guest builds to cut emit time and output size.
const NO_DEBUGINFO: &str = "-Cdebuginfo=0";

/// Strip DWARF debug sections and symbol `name` tables from linked guest `cdylib` modules (`--strip-all` in Wild,
/// which preserves the custom `aethereal.declared` section while cutting linked `.wasm` size by ~40-46%).
const STRIP_SYMBOLS: &str = "-Cstrip=symbols";

/// An artifact a plan needs read from the journal before it goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Unread {
    /// A directory of the tree.
    Tree(Ref<Tree>),
    /// A file of it.
    Blob(Ref<Blob>),
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tree(tree) => write!(f, "the directory {} is not read yet", tree.digest()),
            Self::Blob(blob) => write!(f, "the file {} is not read yet", blob.digest()),
        }
    }
}

/// The directories and files of a tree read from the journal so far, by reference.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub struct Sources {
    trees: BTreeMap<Ref<Tree>, Tree>,
    blobs: BTreeMap<Ref<Blob>, Blob>,
}

impl Sources {
    /// Keeps the directory read as `reference`.
    pub fn keep_tree(&mut self, reference: Ref<Tree>, tree: Tree) {
        self.trees.insert(reference, tree);
    }

    /// Keeps the file read as `reference`.
    pub fn keep_blob(&mut self, reference: Ref<Blob>, blob: Blob) {
        self.blobs.insert(reference, blob);
    }
}

impl TreeRead for Sources {
    type Error = Unread;

    fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, Unread> {
        self.trees.get(&tree).cloned().ok_or(Unread::Tree(tree))
    }
}

impl BlobRead for Sources {
    type Error = Unread;

    fn read_blob(&self, blob: Ref<Blob>) -> Result<Blob, Unread> {
        self.blobs.get(&blob).cloned().ok_or(Unread::Blob(blob))
    }
}

/// What a plan came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Planned {
    /// The graph, checked as `request_build` checks it.
    Graph(BuildGraph),
    /// It needs this read first.
    Read(Unread),
    /// It cannot be made, and why.
    Refused(Str),
}

/// Fallback tree baseline for prebuilt workspace crates absent from a sidecar's per-crate digest map.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_plan.fallback_tree")]
pub enum FallbackTree {
    /// No fallback tree is available.
    #[default]
    None,
    /// Compare unlisted prebuilt workspace crates against this tree.
    Tree(Ref<Tree>),
}

/// How [`plan`] compares reachable workspace crates against the seeded Sabi base layer to detect dirty prebuilt crates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_plan.baseline")]
pub enum PlanBaseline {
    /// No baseline available: treat every prebuilt crate in `prebuilt` as clean.
    #[default]
    None,
    /// Fallback when the base layer was seeded without `.sources.toml` per-crate digests: compare each crate's Merkle
    /// subtree against this baseline tree.
    Tree(Ref<Tree>),
    /// Exact per-crate Merkle subtree digests recorded in the seeded base bundle's `.sources.toml` sidecar, with an
    /// optional fallback tree for any prebuilt workspace crate absent from the sidecar.
    CrateDigests {
        /// Workspace-relative crate directory -> Merkle subtree digest packed in the base bundle.
        crates: BTreeMap<Str, Digest>,
        /// Fallback tree when a prebuilt workspace crate is absent from `crates`.
        fallback: FallbackTree,
    },
}

/// Plans the graph that builds the crate at `crate_dir` of `tree` (the tree's root when none), resolving dependencies
/// against `prebuilt`, the names of the base layer's prebuilt crates as `build_status` lists them, from what `sources`
/// has read of the tree.
///
/// Any workspace path-dependency crate whose Merkle subtree in `tree` differs from `baseline` (along with its
/// transitive reverse dependents in the workspace) is automatically promoted out of `prebuilt` so edits to prebuilt
/// workspace crates are never silently masked. When a reachable prebuilt procedural macro crate is dirty or listed as
/// stale in `base_health`, planning refuses with actionable `cargo xtask pack-sabi-base` guidance instead of failing
/// downstream on host-only proc-macro dependencies.
#[must_use]
pub fn plan(
    sources: &Sources,
    tree: Ref<Tree>,
    crate_dir: Option<&TreePath>,
    mode: &PlanMode,
    prebuilt: &[Str],
    baseline: &PlanBaseline,
    base_health: &BaseHealth,
) -> Planned {
    let planner = Planner { sources, tree, prebuilt, baseline, base_health };
    match planner.graph(crate_dir, mode) {
        Ok(graph) => Planned::Graph(graph),
        Err(Halt::Read(unread)) => Planned::Read(unread),
        Err(Halt::Refused(why)) => Planned::Refused(why),
    }
}

/// The directory `text` names in a tree: none for its root (`""` or `"."`), its segments otherwise, each `.` let go
/// and each `..` stepping out of the last, and a trailing `/` read as none.
///
/// # Errors
///
/// Why `text` names no directory of a tree: it steps out of the root, or holds a segment no tree's name can be.
pub fn directory(text: &str) -> Result<Option<TreePath>, Str> {
    joined(None, text)
}

/// Why a plan stopped.
enum Halt {
    Read(Unread),
    Refused(Str),
}

impl From<Unread> for Halt {
    fn from(unread: Unread) -> Self {
        Self::Read(unread)
    }
}

impl From<Str> for Halt {
    fn from(why: Str) -> Self {
        Self::Refused(why)
    }
}

/// A directory of the tree a crate stands in: none for the tree's root.
type Dir = Option<TreePath>;

/// One crate's manifest, as the plan reads it.
#[derive(Debug, Clone)]
struct Crate {
    /// Its package's name, which names it in the graph.
    name: Str,
    edition: Str,
    version: Str,
    /// Its library's root file, from its directory.
    root_file: TreePath,
    proc_macro: bool,
    /// What each of its features turns on, by name.
    features: BTreeMap<Str, Vec<Str>>,
    /// Each normal dependency a `wasm32-unknown-unknown` build takes.
    deps: Vec<Dependency>,
    /// Each `[dev-dependencies]` entry (and matching `[target.'...'.dev-dependencies]`), populated only for the target
    /// crate when planning tests.
    dev_deps: Vec<Dependency>,
    /// Rustc lint flags (`-A`, `-W`, `-D`, `-F`, and `--check-cfg`) from `[lints.rust]` or inherited
    /// `[workspace.lints.rust]`, sorted by `(priority, name)`.
    rust_lints: Vec<Str>,
}

impl Crate {
    /// The dependency it names `key`, when it has one.
    fn dep(&self, key: &str) -> Option<&Dependency> {
        self.deps.iter().find(|dep| dep.key.as_str() == key)
    }
}

/// One dependency of a manifest.
#[derive(Debug, Clone)]
struct Dependency {
    /// Its key in the manifest, which names it in features, and, with each `-` read as `_`, in the crate's code.
    key: Str,
    /// The package it names.
    package: Str,
    /// The directory of the tree it stands in, for a path dependency.
    path: Option<Dir>,
    optional: bool,
    default_features: bool,
    features: Vec<Str>,
}

/// What a crate's features turn on.
#[derive(Debug, Clone, Default)]
struct Activated {
    /// Every feature on, the crate's own or an optional dependency's.
    features: BTreeSet<Str>,
    /// Each optional dependency turned on, by key.
    optional: BTreeSet<Str>,
    /// Each feature turned on of a dependency, by the dependency's key.
    forwarded: Vec<(Str, Str)>,
}

/// Where a dependency is taken from.
enum Resolved {
    Prebuilt(Str),
    Tree(Dir),
}

/// Role a crate node plays in the planned [`BuildGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeRole {
    /// A guest `cdylib` target compiled with [`GUEST_CFG`] and stripped symbols.
    GuestTarget,
    /// A library unit-test `rustc --test` target compiled without [`GUEST_CFG`].
    UnitTestTarget,
    /// A non-target library (`rlib`) or procedural macro dependency.
    Dependency,
}

/// Plans over one tree, with what has been read of it.
struct Planner<'a> {
    sources: &'a Sources,
    tree: Ref<Tree>,
    prebuilt: &'a [Str],
    baseline: &'a PlanBaseline,
    base_health: &'a BaseHealth,
}

impl Planner<'_> {
    /// The graph building the crate at `target` in `mode`: every crate compiled from the tree is found, then their
    /// features settled, as one dependent's feature can turn on a dependency, until nothing more is turned on.
    fn graph(&self, target: Option<&TreePath>, mode: &PlanMode) -> Result<BuildGraph, Halt> {
        let target: Dir = target.cloned();
        let include_dev_deps = !matches!(mode, PlanMode::Guest);
        let integration_root = match mode {
            PlanMode::IntegrationTest(name) => Some(self.integration_test_root(target.as_ref(), name)?),
            PlanMode::Guest | PlanMode::UnitTests => None,
        };
        let target_crate = self.krate(target.as_ref(), include_dev_deps)?;
        let dirty = self.dirty_prebuilt(&target, &target_crate, include_dev_deps)?;
        let mut order: Vec<Dir> = vec![target.clone()];
        let mut crates: BTreeMap<Dir, Crate> = BTreeMap::from([(target.clone(), target_crate)]);
        let mut seeds: BTreeMap<Dir, BTreeSet<Str>> =
            BTreeMap::from([(target.clone(), BTreeSet::from([text!("default")]))]);
        let mut resolved: BTreeMap<Dir, (Activated, Vec<CrateDep>)> = BTreeMap::new();
        let mut integration_deps: Vec<CrateDep> = Vec::new();

        loop {
            let mut changed = false;
            let mut index = 0;
            while let Some(dir) = order.get(index).cloned() {
                index += 1;
                let krate = crates[&dir].clone();
                let activated = activate(&krate, &seeds[&dir]);
                let is_target = dir == target;
                let (active_deps, extra_test_deps) = if is_target {
                    match mode {
                        PlanMode::Guest => (active_normal_deps(&krate, &activated), Vec::new()),
                        PlanMode::UnitTests => {
                            let (merged, self_features) = merge_target_dev_deps(&krate, &activated, &target);
                            let seeded = seeds.entry(target.clone()).or_default();
                            let before = seeded.len();
                            seeded.extend(self_features);
                            changed |= seeded.len() != before;
                            (merged, Vec::new())
                        }
                        PlanMode::IntegrationTest(_) => {
                            let normal = active_normal_deps(&krate, &activated);
                            let (merged, self_features) = merge_target_dev_deps(&krate, &activated, &target);
                            let seeded = seeds.entry(target.clone()).or_default();
                            let before = seeded.len();
                            seeded.extend(self_features);
                            changed |= seeded.len() != before;
                            (normal, merged)
                        }
                    }
                } else {
                    (active_normal_deps(&krate, &activated), Vec::new())
                };

                let deps = self.resolve_deps(
                    &krate,
                    &active_deps,
                    &activated,
                    &dirty,
                    &mut order,
                    &mut crates,
                    &mut seeds,
                    &mut changed,
                )?;
                if is_target && matches!(mode, PlanMode::IntegrationTest(_)) {
                    integration_deps = self.resolve_deps(
                        &krate,
                        &extra_test_deps,
                        &activated,
                        &dirty,
                        &mut order,
                        &mut crates,
                        &mut seeds,
                        &mut changed,
                    )?;
                }
                resolved.insert(dir, (activated, deps));
            }
            if !changed {
                break;
            }
        }

        let mut nodes = Vec::with_capacity(order.len() + usize::from(integration_root.is_some()));
        let mut target_activated = Activated::default();
        for dir in &order {
            let krate = &crates[dir];
            let Some((activated, deps)) = resolved.remove(dir) else {
                continue;
            };
            let is_large = self.is_large_crate(dir.as_ref(), &krate.root_file)?;
            let role = if *dir == target {
                match mode {
                    PlanMode::Guest => NodeRole::GuestTarget,
                    PlanMode::UnitTests => NodeRole::UnitTestTarget,
                    PlanMode::IntegrationTest(_) => {
                        target_activated = activated.clone();
                        NodeRole::Dependency
                    }
                }
            } else {
                NodeRole::Dependency
            };
            nodes.push(node(krate, dir, role, is_large, &activated, deps));
        }

        let graph_target = match (mode, integration_root) {
            (PlanMode::IntegrationTest(test_name), Some(root_file)) => {
                let lib_crate = &crates[&target];
                let lib_extern = extern_name(&lib_crate.name);
                let mut test_node_name = Str::copy_str(test_name.as_str());
                let collides = nodes.iter().any(|existing| extern_name(&existing.name) == extern_name(&test_node_name));
                if collides {
                    test_node_name = text!("{}_test_{}", lib_crate.name, test_name);
                }
                let mut deps = Vec::with_capacity(integration_deps.len() + 1);
                deps.push(CrateDep {
                    extern_name: lib_extern.clone(),
                    target: DepTarget::Workspace(lib_crate.name.clone()),
                });
                deps.extend(integration_deps.into_iter().filter(|dep| dep.extern_name != lib_extern));
                let is_large = self.is_large_crate(target.as_ref(), &root_file)?;
                nodes.push(integration_test_node(
                    lib_crate,
                    &target,
                    &test_node_name,
                    root_file,
                    is_large,
                    &target_activated,
                    deps,
                ));
                test_node_name
            }
            _ => crates[&target].name.clone(),
        };

        let graph = BuildGraph { target: graph_target, crates: nodes };
        graph.validate().map_err(|error| text!("the planned graph cannot be built: {error}"))?;

        Ok(graph)
    }

    /// Resolves `dep_list` for `krate`, registering newly discovered workspace path crates in `order`/`crates`/`seeds`
    /// and forwarding requested features.
    #[allow(clippy::too_many_arguments, reason = "internal fixed-point graph builder state")]
    fn resolve_deps(
        &self,
        krate: &Crate,
        dep_list: &[Dependency],
        activated: &Activated,
        dirty: &BTreeSet<Str>,
        order: &mut Vec<Dir>,
        crates: &mut BTreeMap<Dir, Crate>,
        seeds: &mut BTreeMap<Dir, BTreeSet<Str>>,
        changed: &mut bool,
    ) -> Result<Vec<CrateDep>, Halt> {
        let mut deps = Vec::with_capacity(dep_list.len());
        for dep in dep_list {
            let extern_name = extern_name(&dep.key);
            match self.resolve(krate, dep, dirty)? {
                Resolved::Prebuilt(name) => {
                    deps.push(CrateDep { extern_name, target: DepTarget::Prebuilt(name) });
                }
                Resolved::Tree(beneath) => {
                    if !crates.contains_key(&beneath) {
                        if crates.len() == MOST_CRATES {
                            return Err(Halt::Refused(text!(
                                "the graph would compile more than {MOST_CRATES} crates from the tree"
                            )));
                        }
                        crates.insert(beneath.clone(), self.krate(beneath.as_ref(), false)?);
                        seeds.insert(beneath.clone(), BTreeSet::new());
                        order.push(beneath.clone());
                        *changed = true;
                    }
                    let mut wanted: BTreeSet<Str> = dep.features.iter().cloned().collect();
                    if dep.default_features {
                        wanted.insert(text!("default"));
                    }
                    wanted.extend(
                        activated
                            .forwarded
                            .iter()
                            .filter(|(key, _)| *key == dep.key)
                            .map(|(_, feature)| feature.clone()),
                    );
                    let seeded = seeds.entry(beneath.clone()).or_default();
                    let before = seeded.len();
                    seeded.extend(wanted);
                    *changed |= seeded.len() != before;
                    deps.push(CrateDep { extern_name, target: DepTarget::Workspace(crates[&beneath].name.clone()) });
                }
            }
        }

        Ok(deps)
    }

    /// Resolves the crate-relative root file of an integration test `test_name` (`tests/<name>.rs` or
    /// `tests/<name>/main.rs`).
    fn integration_test_root(&self, dir: Option<&TreePath>, test_name: &Name) -> Result<TreePath, Halt> {
        let stem = test_name.as_str();
        let valid_stem =
            !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
        if !valid_stem {
            return Err(Halt::Refused(text!(
                "integration test name `{stem}` must be a bare test target name (without `.rs`)"
            )));
        }
        let at = shown(dir);
        let single_rel = tree_path(&format!("tests/{stem}.rs"))?;
        if self.blob_exists(dir, &single_rel)? {
            return Ok(single_rel);
        }
        let nested_rel = tree_path(&format!("tests/{stem}/main.rs"))?;
        if self.blob_exists(dir, &nested_rel)? {
            return Ok(nested_rel);
        }

        Err(Halt::Refused(text!("`{at}tests/{stem}.rs` does not exist in the tree")))
    }

    /// Whether `relative` beneath `dir` points to a readable blob in `self.tree`.
    fn blob_exists(&self, dir: Option<&TreePath>, relative: &TreePath) -> Result<bool, Halt> {
        let Some(full) = joined(dir, relative.as_str())? else {
            return Ok(false);
        };
        match lookup(self.sources, self.tree, &full) {
            Ok(Some(node)) => Ok(node.readable_blob().is_some()),
            Ok(None) => Ok(false),
            Err(TreeError::Store(unread)) => Err(Halt::Read(unread)),
            Err(error) => Err(Halt::Refused(text!("`{full}`: {error}"))),
        }
    }

    /// Prebuilt workspace crates reachable from `target` whose Merkle subtree differs from `baseline`, together with
    /// every transitive reverse dependent in the workspace so a modified prebuilt crate is compiled alongside every
    /// crate that depends on it.
    fn dirty_prebuilt(
        &self,
        target: &Dir,
        target_crate: &Crate,
        include_dev_deps: bool,
    ) -> Result<BTreeSet<Str>, Halt> {
        let stale_macro_dirs = self.base_health.stale_proc_macro_dirs();
        let can_skip = match self.baseline {
            PlanBaseline::None => stale_macro_dirs.is_empty(),
            PlanBaseline::Tree(base_tree) => *base_tree == self.tree && stale_macro_dirs.is_empty(),
            PlanBaseline::CrateDigests { .. } => false,
        };
        if can_skip {
            return Ok(BTreeSet::new());
        }

        let mut order: Vec<Dir> = vec![target.clone()];
        let mut manifests: BTreeMap<Dir, Crate> = BTreeMap::from([(target.clone(), target_crate.clone())]);
        let mut seeds: BTreeMap<Dir, BTreeSet<Str>> =
            BTreeMap::from([(target.clone(), BTreeSet::from([text!("default")]))]);
        let mut reverse: BTreeMap<Dir, BTreeSet<Dir>> = BTreeMap::new();
        let mut dirty_dirs: BTreeSet<Dir> = BTreeSet::new();
        let mut stale_proc_macros: BTreeMap<Str, Str> = BTreeMap::new();

        loop {
            let mut changed = false;
            let mut index = 0;
            while let Some(dir) = order.get(index).cloned() {
                index += 1;
                let krate = manifests[&dir].clone();
                let activated = activate(&krate, &seeds[&dir]);
                let dep_list = if dir == *target && include_dev_deps {
                    let (merged, self_features) = merge_target_dev_deps(&krate, &activated, target);
                    let seeded = seeds.entry(target.clone()).or_default();
                    let before = seeded.len();
                    seeded.extend(self_features);
                    changed |= seeded.len() != before;
                    merged
                } else {
                    active_normal_deps(&krate, &activated)
                };
                for dep in &dep_list {
                    let Some(dep_dir) = dep.path.clone() else {
                        continue;
                    };
                    if dep_dir == *target {
                        continue;
                    }
                    let Some(current) = self.dir_tree_ref(self.tree, dep_dir.as_ref())? else {
                        continue;
                    };
                    reverse.entry(dep_dir.clone()).or_default().insert(dir.clone());
                    if !manifests.contains_key(&dep_dir) {
                        if manifests.len() >= MOST_CRATES {
                            continue;
                        }
                        let dep_crate = self.krate(dep_dir.as_ref(), false)?;
                        let dep_path = dep_dir.as_ref().map_or("", TreePath::as_str);
                        let is_dirty = self.is_dep_dirty(dep_dir.as_ref(), current, &dep_crate)?;
                        let is_prebuilt = self.is_prebuilt_crate(&dep_crate);
                        let listed_stale_macro = stale_macro_dirs.iter().any(|entry| entry.as_str() == dep_path);
                        if (dep_crate.proc_macro && is_prebuilt && is_dirty) || listed_stale_macro {
                            stale_proc_macros.insert(Str::copy_str(dep_path), dep_crate.name.clone());
                        }
                        if is_dirty {
                            dirty_dirs.insert(dep_dir.clone());
                        }
                        manifests.insert(dep_dir.clone(), dep_crate);
                        seeds.insert(dep_dir.clone(), BTreeSet::new());
                        order.push(dep_dir.clone());
                        changed = true;
                    }
                    let mut wanted: BTreeSet<Str> = dep.features.iter().cloned().collect();
                    if dep.default_features {
                        wanted.insert(text!("default"));
                    }
                    wanted.extend(
                        activated
                            .forwarded
                            .iter()
                            .filter(|(key, _)| *key == dep.key)
                            .map(|(_, feature)| feature.clone()),
                    );
                    let seeded = seeds.entry(dep_dir).or_default();
                    let before = seeded.len();
                    seeded.extend(wanted);
                    changed |= seeded.len() != before;
                }
            }
            if !changed {
                break;
            }
        }

        if !stale_proc_macros.is_empty() {
            return Err(Halt::Refused(stale_proc_macro_refusal(&stale_proc_macros, self.base_health)));
        }

        let mut queue: VecDeque<Dir> = dirty_dirs.iter().cloned().collect();
        while let Some(dir) = queue.pop_front() {
            let Some(parents) = reverse.get(&dir) else {
                continue;
            };
            for parent in parents {
                let is_non_target = parent != target;
                if is_non_target && dirty_dirs.insert(parent.clone()) {
                    queue.push_back(parent.clone());
                }
            }
        }

        let names =
            dirty_dirs.iter().filter_map(|dir| manifests.get(dir)).map(|krate| extern_name(&krate.name)).collect();

        Ok(names)
    }

    /// Whether `krate` matches a prebuilt crate held in the seeded base layer.
    fn is_prebuilt_crate(&self, krate: &Crate) -> bool {
        let rustc_name = extern_name(&krate.name);

        self.prebuilt.contains(&rustc_name)
    }

    /// Whether workspace crate `krate` at `dir` (whose current Merkle subtree is `current`) differs from `baseline`.
    fn is_dep_dirty(&self, dir: Option<&TreePath>, current: Ref<Tree>, krate: &Crate) -> Result<bool, Halt> {
        match self.baseline {
            PlanBaseline::None => Ok(false),
            PlanBaseline::Tree(base_tree) => {
                if *base_tree == self.tree {
                    return Ok(false);
                }
                let previous = self.dir_tree_ref(*base_tree, dir)?;

                Ok(Some(current) != previous)
            }
            PlanBaseline::CrateDigests { crates, fallback } => {
                let key = dir.map_or("", TreePath::as_str);
                if let Some(&expected) = crates.get(key) {
                    return Ok(current.digest() != expected);
                }
                if !self.is_prebuilt_crate(krate) {
                    return Ok(false);
                }
                match fallback {
                    FallbackTree::None => Ok(false),
                    FallbackTree::Tree(base_tree) => {
                        if *base_tree == self.tree {
                            return Ok(false);
                        }
                        let previous = self.dir_tree_ref(*base_tree, dir)?;

                        Ok(Some(current) != previous)
                    }
                }
            }
        }
    }

    /// The Merkle subtree reference of `dir` inside `root`, or `None` when `dir` is absent or not a directory.
    fn dir_tree_ref(&self, root: Ref<Tree>, dir: Option<&TreePath>) -> Result<Option<Ref<Tree>>, Halt> {
        let Some(path) = dir else {
            return Ok(Some(root));
        };
        match lookup(self.sources, root, path) {
            Ok(Some(Node::Directory(sub))) => Ok(Some(sub)),
            Ok(Some(_) | None) => Ok(None),
            Err(TreeError::Store(unread)) => Err(Halt::Read(unread)),
            Err(error) => Err(Halt::Refused(text!("`{path}`: {error}"))),
        }
    }

    /// Where `dep`, a dependency of `owner`, is taken from: the base layer when it holds one crate of its name and
    /// `dirty` does not mark that workspace crate modified, or the tree when it is a path dependency that is modified,
    /// absent from the base layer, or ambiguous across several prebuilt versions.
    fn resolve(&self, owner: &Crate, dep: &Dependency, dirty: &BTreeSet<Str>) -> Result<Resolved, Halt> {
        let rustc_name = extern_name(&dep.package);
        let held = self.prebuilt.iter().filter(|name| **name == rustc_name).count();
        let is_dirty = dirty.contains(&rustc_name);

        match (held, is_dirty, &dep.path) {
            (1, false, _) => Ok(Resolved::Prebuilt(rustc_name)),
            (_, _, Some(dir)) => Ok(Resolved::Tree(dir.clone())),
            (0, _, None) | (1, true, None) => {
                if owner.proc_macro {
                    return Err(Halt::Refused(proc_macro_missing_dep_refusal(
                        owner.name.as_str(),
                        dep.package.as_str(),
                        self.base_health,
                    )));
                }
                let base_note = degraded_base_note(self.base_health);
                Err(Halt::Refused(text!(
                    "`{}` depends on `{}`, which is neither a prebuilt crate of the base layer (`build_status` lists \
                     them as `prebuilt_crates`) nor a path dependency in the tree{base_note}",
                    owner.name,
                    dep.package
                )))
            }
            (versions, _, None) => Err(Halt::Refused(text!(
                "`{}` depends on `{}`, of which the base layer holds {versions} versions a dependency cannot tell \
                 apart: give it a path in the tree to compile it from there",
                owner.name,
                dep.package
            ))),
        }
    }

    /// The crate whose manifest is at `dir`, reading `[dev-dependencies]` when `include_dev_deps` is true.
    fn krate(&self, dir: Option<&TreePath>, include_dev_deps: bool) -> Result<Crate, Halt> {
        let manifest = self.manifest(dir)?;
        let at = shown(dir);
        let Some(package) = manifest.get("package").and_then(Value::as_table) else {
            return Err(Halt::Refused(text!(
                "`{at}{MANIFEST}` has no `[package]`: it is a workspace's, not a crate's"
            )));
        };
        let Some(name) = package.get("name").and_then(Value::as_str) else {
            return Err(Halt::Refused(text!("`{at}{MANIFEST}` names no package")));
        };
        let edition = self.inherited(package, "edition", &at)?.unwrap_or_else(|| text!("2015"));
        let version = self.inherited(package, "version", &at)?.unwrap_or_else(|| text!("0.0.0"));
        let library = manifest.get("lib").and_then(Value::as_table);
        let root_file = match library.and_then(|library| library.get("path")).and_then(Value::as_str) {
            Some(path) => joined(None, path)?.ok_or_else(|| text!("`{at}{MANIFEST}`'s `[lib].path` names no file"))?,
            None => tree_path("src/lib.rs")?,
        };
        let proc_macro = library.and_then(|library| library.get("proc-macro")).and_then(Value::as_bool) == Some(true);
        let features = manifest
            .get("features")
            .and_then(Value::as_table)
            .map(|features| features.iter().map(|(name, on)| (Str::copy_str(name), strings(on))).collect())
            .unwrap_or_default();

        let mut deps = Vec::new();
        let mut tables: Vec<&Table> = manifest.get("dependencies").and_then(Value::as_table).into_iter().collect();
        for (spec, table) in manifest.get("target").and_then(Value::as_table).into_iter().flatten() {
            let holds = target::holds(spec).map_err(|why| text!("`{at}{MANIFEST}`'s `[target.{spec}]`: {why}"))?;
            if holds {
                if let Some(dependencies) = table.get("dependencies").and_then(Value::as_table) {
                    tables.push(dependencies);
                }
            }
        }
        for (key, entry) in tables.into_iter().flatten() {
            deps.push(self.dependency(dir, key, entry, &at)?);
        }

        let mut dev_deps = Vec::new();
        if include_dev_deps {
            let mut dev_tables: Vec<&Table> =
                manifest.get("dev-dependencies").and_then(Value::as_table).into_iter().collect();
            for (spec, table) in manifest.get("target").and_then(Value::as_table).into_iter().flatten() {
                let holds = target::holds(spec).map_err(|why| text!("`{at}{MANIFEST}`'s `[target.{spec}]`: {why}"))?;
                if holds {
                    if let Some(dev_dependencies) = table.get("dev-dependencies").and_then(Value::as_table) {
                        dev_tables.push(dev_dependencies);
                    }
                }
            }
            for (key, entry) in dev_tables.into_iter().flatten() {
                let mut dep = self.dependency(dir, key, entry, &at)?;
                dep.optional = false;
                dev_deps.push(dep);
            }
        }

        let rust_lints = self.rust_lints(&manifest, &at)?;

        Ok(Crate {
            name: Str::copy_str(name),
            edition,
            version,
            root_file,
            proc_macro,
            features,
            deps,
            dev_deps,
            rust_lints,
        })
    }

    /// Rustc lint flags (`-A`, `-W`, `-D`, `-F`, and `--check-cfg`) from `[lints.rust]` or inherited
    /// `[workspace.lints.rust]`, sorted by `(priority, name)` just like Cargo; non-`rust` lint tool tables (such as
    /// `clippy`) are skipped because Sabi invokes `rustc`, not `clippy-driver`.
    fn rust_lints(&self, manifest: &Table, at: &str) -> Result<Vec<Str>, Halt> {
        let Some(lints) = manifest.get("lints").and_then(Value::as_table) else {
            return Ok(Vec::new());
        };
        let inherits = lints.get("workspace").and_then(Value::as_bool) == Some(true);
        if inherits {
            let root = self.manifest(None)?;
            let workspace_lints = root
                .get("workspace")
                .and_then(Value::as_table)
                .and_then(|workspace| workspace.get("lints"))
                .and_then(Value::as_table);
            let Some(workspace_lints) = workspace_lints else {
                return Err(Halt::Refused(text!(
                    "`{at}{MANIFEST}` inherits lints from a workspace that does not set `[workspace.lints]`"
                )));
            };
            let Some(rust_table) = workspace_lints.get("rust").and_then(Value::as_table) else {
                return Ok(Vec::new());
            };
            return parse_rust_lint_flags(rust_table, "");
        }

        let Some(rust_table) = lints.get("rust").and_then(Value::as_table) else {
            return Ok(Vec::new());
        };

        parse_rust_lint_flags(rust_table, at)
    }

    /// The dependency `key` of the manifest at `dir`, as `entry` gives it, its workspace's entry read beneath it when
    /// it inherits one.
    fn dependency(&self, dir: Option<&TreePath>, key: &str, entry: &Value, at: &str) -> Result<Dependency, Halt> {
        let Some(table) = entry.as_table() else {
            return Ok(Dependency {
                key: Str::copy_str(key),
                package: Str::copy_str(key),
                path: None,
                optional: false,
                default_features: true,
                features: Vec::new(),
            });
        };
        let optional = table.get("optional").and_then(Value::as_bool) == Some(true);
        let mut features = table.get("features").map(strings).unwrap_or_default();
        let own_defaults = table.get("default-features").and_then(Value::as_bool);

        // A dependency inherited from the workspace takes its package, path, and features from the root manifest's
        // `[workspace.dependencies]`, its path read from the root.
        let inherits = table.get("workspace").and_then(Value::as_bool) == Some(true);
        if inherits {
            let root = self.manifest(None)?;
            let inherited = root
                .get("workspace")
                .and_then(|workspace| workspace.get("dependencies"))
                .and_then(|dependencies| dependencies.get(key))
                .ok_or_else(|| text!("`{at}{MANIFEST}` inherits `{key}` from a workspace that does not declare it"))?;
            let mut base = self.dependency(None, key, inherited, "")?;
            base.features.append(&mut features);
            base.optional = optional;
            base.default_features = own_defaults.unwrap_or(base.default_features);
            return Ok(base);
        }

        let package = table.get("package").and_then(Value::as_str).unwrap_or(key);
        let path = match table.get("path").and_then(Value::as_str) {
            Some(path) => Some(joined(dir, path).map_err(|why| text!("`{at}{MANIFEST}`'s `{key}`: {why}"))?),
            None => None,
        };

        Ok(Dependency {
            key: Str::copy_str(key),
            package: Str::copy_str(package),
            path,
            optional,
            default_features: own_defaults.unwrap_or(true),
            features,
        })
    }

    /// The text of `package`'s `field`, or of the root manifest's `[workspace.package]` when it inherits it.
    fn inherited(&self, package: &Table, field: &str, at: &str) -> Result<Option<Str>, Halt> {
        let Some(value) = package.get(field) else {
            return Ok(None);
        };
        if let Some(text) = value.as_str() {
            return Ok(Some(Str::copy_str(text)));
        }
        let inherits = value.get("workspace").and_then(Value::as_bool) == Some(true);
        if !inherits {
            return Err(Halt::Refused(text!("`{at}{MANIFEST}`'s `{field}` is neither text nor inherited")));
        }
        let root = self.manifest(None)?;
        let inherited = root
            .get("workspace")
            .and_then(|workspace| workspace.get("package"))
            .and_then(|package| package.get(field))
            .and_then(Value::as_str)
            .ok_or_else(|| text!("`{at}{MANIFEST}` inherits `{field}` from a workspace that does not set it"))?;

        Ok(Some(Str::copy_str(inherited)))
    }

    /// The manifest at `dir`, parsed.
    fn manifest(&self, dir: Option<&TreePath>) -> Result<Table, Halt> {
        let name = Name::parse(MANIFEST).map_err(|error| text!("{MANIFEST}: {error:?}"))?;
        let path = match dir {
            Some(dir) => dir.join(&name).map_err(|error| text!("{dir}/{MANIFEST}: {error:?}"))?,
            None => TreePath::from_name(name),
        };
        let blob = match lookup(self.sources, self.tree, &path) {
            Ok(Some(node)) => match node.readable_blob() {
                Some(blob) => blob,
                None => return Err(Halt::Refused(text!("`{path}` is not a file"))),
            },
            Ok(None) => return Err(Halt::Refused(text!("the tree holds no `{path}`: name a crate's directory"))),
            Err(TreeError::Store(unread)) => return Err(Halt::Read(unread)),
            Err(error) => return Err(Halt::Refused(text!("`{path}`: {error}"))),
        };
        let Blob(bytes) = self.sources.read_blob(blob)?;
        let text = str::from_utf8(&bytes).map_err(|error| text!("`{path}` is not UTF-8: {error}"))?;

        text.parse::<Table>().map_err(|error| Halt::Refused(text!("`{path}` does not parse: {error}")))
    }

    /// Whether the crate at `dir` holds more than [`SMALL_CRATE_SOURCE_FILES`] `.rs` source files beneath its root
    /// file's directory; missing directories count as zero.
    fn is_large_crate(&self, dir: Option<&TreePath>, root_file: &TreePath) -> Result<bool, Halt> {
        let root_parent = root_file.as_str().rsplit_once('/').map(|(parent, _)| parent);
        let start = match root_parent {
            Some(parent) => joined(dir, parent)?,
            None => dir.cloned(),
        };
        let tree_ref = match start {
            Some(path) => match lookup(self.sources, self.tree, &path) {
                Ok(Some(node)) => match node.readable_tree() {
                    Some(tree) => tree,
                    None => return Ok(false),
                },
                Err(TreeError::Store(unread)) => return Err(Halt::Read(unread)),
                Ok(_) | Err(_) => return Ok(false),
            },
            None => self.tree,
        };
        let mut stack = vec![tree_ref];
        let mut count = 0usize;
        while let Some(current) = stack.pop() {
            let tree = self.sources.read_tree(current)?;
            for (name, entry) in &tree.entries {
                match entry {
                    Node::File(_) | Node::Executable(_)
                        if name.as_str().rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("rs")) =>
                    {
                        count += 1;
                        if count > SMALL_CRATE_SOURCE_FILES {
                            return Ok(true);
                        }
                    }
                    Node::Directory(child) => stack.push(*child),
                    Node::Link(link) => match link.target {
                        aethereal_bloomery_tree::LinkTarget::Tree(child) => stack.push(child),
                        aethereal_bloomery_tree::LinkTarget::Blob(_) => {
                            if name.as_str().rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("rs")) {
                                count += 1;
                                if count > SMALL_CRATE_SOURCE_FILES {
                                    return Ok(true);
                                }
                            }
                        }
                    },
                    Node::File(_) | Node::Executable(_) | Node::Symlink(_) => {}
                }
            }
        }

        Ok(false)
    }
}

/// What the seeds `seeds` turn on of `krate`: each feature in turn, the features, optional dependencies (`dep:x`, or a
/// feature of the optional dependency's own name), and dependencies' features (`x/f`, which turns `x` on too, and
/// `x?/f`, which does not) it lists.
fn activate(krate: &Crate, seeds: &BTreeSet<Str>) -> Activated {
    let mut activated = Activated::default();
    let mut weak = Vec::new();
    let mut stack: Vec<Str> = seeds.iter().cloned().collect();
    while let Some(feature) = stack.pop() {
        if !activated.features.insert(feature.clone()) {
            continue;
        }
        let Some(listed) = krate.features.get(&feature) else {
            // A feature no `[features]` entry names is an optional dependency's own, when there is one of its name.
            let is_optional_dep = krate.dep(&feature).is_some_and(|dep| dep.optional);
            if is_optional_dep {
                activated.optional.insert(feature);
            }
            continue;
        };
        for item in listed {
            if let Some(dep) = item.strip_prefix("dep:") {
                activated.optional.insert(Str::copy_str(dep));
            } else if let Some((dep, on)) = item.as_str().split_once('/') {
                if let Some(dep) = dep.strip_suffix('?') {
                    weak.push((Str::copy_str(dep), Str::copy_str(on)));
                } else {
                    activated.optional.insert(Str::copy_str(dep));
                    activated.forwarded.push((Str::copy_str(dep), Str::copy_str(on)));
                }
            } else {
                stack.push(item.clone());
            }
        }
    }
    for (dep, on) in weak {
        let is_required = krate.dep(&dep).is_some_and(|dep| !dep.optional);
        let is_on = activated.optional.contains(&dep);
        if is_required || is_on {
            activated.forwarded.push((dep, on));
        }
    }

    activated
}

/// Active normal dependencies of `krate` under `activated`.
fn active_normal_deps(krate: &Crate, activated: &Activated) -> Vec<Dependency> {
    krate.deps.iter().filter(|dep| !dep.optional || activated.optional.contains(&dep.key)).cloned().collect()
}

/// Merges `krate`'s active normal dependencies with its `wasm32`-filtered `[dev-dependencies]`, combining duplicate
/// keys (matching Cargo) and turning any self dev-dependency into additional features activated on `krate` itself.
fn merge_target_dev_deps(krate: &Crate, activated: &Activated, target_dir: &Dir) -> (Vec<Dependency>, Vec<Str>) {
    let mut merged = active_normal_deps(krate, activated);
    let mut self_features = Vec::new();
    let self_extern = extern_name(&krate.name);

    for dev in &krate.dev_deps {
        let is_self =
            dev.path.as_ref() == Some(target_dir) || (dev.path.is_none() && extern_name(&dev.package) == self_extern);
        if is_self {
            if dev.default_features {
                self_features.push(text!("default"));
            }
            self_features.extend(dev.features.iter().cloned());
            continue;
        }
        let dev_extern = extern_name(&dev.key);
        if let Some(existing) = merged.iter_mut().find(|dep| extern_name(&dep.key) == dev_extern) {
            existing.optional = false;
            existing.default_features |= dev.default_features;
            if existing.path.is_none() {
                existing.path = dev.path.clone();
            }
            for feature in &dev.features {
                if !existing.features.contains(feature) {
                    existing.features.push(feature.clone());
                }
            }
        } else {
            merged.push(dev.clone());
        }
    }

    (merged, self_features)
}

/// Active `feature="..."` cfgs for `krate` under `activated`.
fn feature_cfgs(krate: &Crate, activated: &Activated) -> Vec<Str> {
    activated
        .features
        .iter()
        .filter(|feature| krate.features.contains_key(*feature) || activated.optional.contains(*feature))
        .map(|feature| text!("feature=\"{feature}\""))
        .collect()
}

/// The node of `krate`, standing at `dir`, in `role`, its features `activated` and its dependencies `deps`.
fn node(
    krate: &Crate,
    dir: &Dir,
    role: NodeRole,
    is_large: bool,
    activated: &Activated,
    deps: Vec<CrateDep>,
) -> CrateNode {
    let crate_type = match role {
        NodeRole::GuestTarget => CrateType::Cdylib,
        NodeRole::UnitTestTarget => CrateType::Test,
        NodeRole::Dependency if krate.proc_macro => CrateType::ProcMacro,
        NodeRole::Dependency => CrateType::Rlib,
    };
    let mut cfgs: Vec<Str> = Vec::new();
    if role == NodeRole::GuestTarget {
        cfgs.push(Str::from_static(GUEST_CFG));
    }
    cfgs.extend(feature_cfgs(krate, activated));
    let mut env = vec![
        EnvVar { name: text!("CARGO_PKG_NAME"), value: krate.name.clone() },
        EnvVar { name: text!("CARGO_CRATE_NAME"), value: extern_name(&krate.name) },
        EnvVar { name: text!("CARGO_PKG_VERSION"), value: krate.version.clone() },
    ];
    if matches!(role, NodeRole::GuestTarget | NodeRole::UnitTestTarget) {
        env.push(EnvVar { name: Str::from_static(SABI_EMIT_COST_ENV), value: Str::from_static("1") });
        env.push(EnvVar { name: Str::from_static(SABI_EMIT_ATTENTION_ENV), value: Str::from_static("1") });
    }
    let codegen_units = if is_large {
        LARGE_CRATE_CODEGEN_UNITS
    } else {
        SMALL_CRATE_CODEGEN_UNITS
    };
    let mut extra_args = vec![Str::from_static(codegen_units), Str::from_static(NO_DEBUGINFO)];
    if role == NodeRole::GuestTarget {
        extra_args.push(Str::from_static(STRIP_SYMBOLS));
    }
    extra_args.extend(krate.rust_lints.iter().cloned());

    CrateNode {
        name: krate.name.clone(),
        crate_type,
        edition: krate.edition.clone(),
        source_root: dir.clone(),
        root_file: krate.root_file.clone(),
        cfgs,
        env,
        deps,
        extra_args,
    }
}

/// The target [`CrateNode`] for one integration test (`tests/<name>.rs`) of `lib_crate`.
fn integration_test_node(
    lib_crate: &Crate,
    dir: &Dir,
    test_node_name: &Str,
    root_file: TreePath,
    is_large: bool,
    activated: &Activated,
    deps: Vec<CrateDep>,
) -> CrateNode {
    let cfgs = feature_cfgs(lib_crate, activated);
    let env = vec![
        EnvVar { name: text!("CARGO_PKG_NAME"), value: lib_crate.name.clone() },
        EnvVar { name: text!("CARGO_CRATE_NAME"), value: extern_name(test_node_name) },
        EnvVar { name: text!("CARGO_PKG_VERSION"), value: lib_crate.version.clone() },
        EnvVar { name: Str::from_static(SABI_EMIT_COST_ENV), value: Str::from_static("1") },
        EnvVar { name: Str::from_static(SABI_EMIT_ATTENTION_ENV), value: Str::from_static("1") },
    ];
    let codegen_units = if is_large {
        LARGE_CRATE_CODEGEN_UNITS
    } else {
        SMALL_CRATE_CODEGEN_UNITS
    };
    let mut extra_args = vec![Str::from_static(codegen_units), Str::from_static(NO_DEBUGINFO)];
    extra_args.extend(lib_crate.rust_lints.iter().cloned());

    CrateNode {
        name: test_node_name.clone(),
        crate_type: CrateType::Test,
        edition: lib_crate.edition.clone(),
        source_root: dir.clone(),
        root_file,
        cfgs,
        env,
        deps,
        extra_args,
    }
}

/// Translates a `[lints.rust]` or `[workspace.lints.rust]` table into rustc lint flags ordered by `(priority, name)`.
fn parse_rust_lint_flags(table: &Table, at: &str) -> Result<Vec<Str>, Halt> {
    struct LintEntry<'a> {
        priority: i32,
        name: &'a str,
        flag_prefix: &'static str,
        check_cfgs: Vec<Str>,
    }

    let mut entries: Vec<LintEntry<'_>> = Vec::with_capacity(table.len());
    for (name, value) in table {
        let (level_str, priority, check_cfgs) = match value {
            Value::String(level) => (level.as_str(), 0i32, Vec::new()),
            Value::Table(spec) => {
                let Some(level) = spec.get("level").and_then(Value::as_str) else {
                    return Err(Halt::Refused(text!(
                        "`{at}{MANIFEST}`'s rust lint `{name}` table has no string `level`"
                    )));
                };
                let priority = match spec.get("priority") {
                    Some(raw) => {
                        let Some(raw_int) = raw.as_integer() else {
                            return Err(Halt::Refused(text!(
                                "`{at}{MANIFEST}`'s rust lint `{name}` has a non-integer `priority`"
                            )));
                        };
                        i32::try_from(raw_int).map_err(|_| {
                            Halt::Refused(text!(
                                "`{at}{MANIFEST}`'s rust lint `{name}` priority `{raw_int}` is out of range"
                            ))
                        })?
                    }
                    None => 0,
                };
                let check_cfgs = spec.get("check-cfg").map(strings).unwrap_or_default();
                (level, priority, check_cfgs)
            }
            _ => {
                return Err(Halt::Refused(text!(
                    "`{at}{MANIFEST}`'s rust lint `{name}` must be a level string or inline table"
                )));
            }
        };

        let flag_prefix = match level_str {
            "allow" => "-A",
            "warn" => "-W",
            "deny" => "-D",
            "forbid" => "-F",
            other => {
                return Err(Halt::Refused(text!("`{at}{MANIFEST}`'s rust lint `{name}` has unknown level `{other}`")));
            }
        };

        entries.push(LintEntry { priority, name: name.as_str(), flag_prefix, check_cfgs });
    }

    entries.sort_by(|left, right| left.priority.cmp(&right.priority).then_with(|| left.name.cmp(right.name)));

    let mut flags = Vec::with_capacity(entries.len());
    for entry in entries {
        flags.push(text!("{}{}", entry.flag_prefix, entry.name));
        for cfg in entry.check_cfgs {
            flags.push(text!("--check-cfg={cfg}"));
        }
    }

    Ok(flags)
}

/// The name rustc and a crate's code give `name`: each `-` read as `_`.
fn extern_name(name: &str) -> Str {
    Str::copy_str(&name.replace('-', "_"))
}

/// Each text of the array `value`.
fn strings(value: &Value) -> Vec<Str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(Str::copy_str).collect()
}

/// `dir` as a prefix of a file's path in a message: nothing for the root, `dir/` otherwise.
fn shown(dir: Option<&TreePath>) -> Str {
    dir.map_or_else(Str::default, |dir| text!("{dir}/"))
}

/// The path `text`, which is a valid one.
fn tree_path(text: &str) -> Result<TreePath, Str> {
    TreePath::parse(text).map_err(|error| text!("`{text}` is no path of a tree: {error:?}"))
}

/// The directory `relative` names from `base`: each `.` let go, each `..` stepping out of the last segment.
fn joined(base: Option<&TreePath>, relative: &str) -> Result<Option<TreePath>, Str> {
    let mut segments: Vec<&str> = base.map(|base| base.segments().collect()).unwrap_or_default();
    for segment in relative.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(text!("`{relative}` steps out of the tree's root"));
                }
            }
            segment => segments.push(segment),
        }
    }
    if segments.is_empty() {
        return Ok(None);
    }

    tree_path(&segments.join("/")).map(Some)
}

/// Formats an actionable refusal naming every stale workspace procedural macro crate and instructing a full
/// `cargo xtask pack-sabi-base`.
fn stale_proc_macro_refusal(stale_proc_macros: &BTreeMap<Str, Str>, base_health: &BaseHealth) -> Str {
    let listed: Vec<String> = stale_proc_macros
        .iter()
        .map(|(dir, name)| {
            if dir.is_empty() {
                format!("`{name}`")
            } else {
                format!("`{name}` (`{dir}`)")
            }
        })
        .collect();
    let names = listed.join(", ");
    match base_health {
        BaseHealth::Degraded { detail, .. } => text!(
            "cannot build against stale procedural macro crate(s) {names}: procedural macros cannot be incrementally \
             rebuilt by Sabi and must be prebuilt in the Sabi base bundle ({detail}). Run `cargo xtask pack-sabi-base` \
             to rebuild the base bundle and restart Bloomery."
        ),
        BaseHealth::RepackFailed { detail } => text!(
            "cannot build against modified procedural macro crate(s) {names}: procedural macros cannot be incrementally \
             rebuilt by Sabi and must be prebuilt in the Sabi base bundle (startup self-repack also failed: {detail}). \
             Run `cargo xtask pack-sabi-base` to rebuild the base bundle and restart Bloomery."
        ),
        BaseHealth::Healthy => text!(
            "cannot build against modified procedural macro crate(s) {names}: procedural macros cannot be incrementally \
             rebuilt by Sabi and must be prebuilt in the Sabi base bundle. Run `cargo xtask pack-sabi-base` to refresh \
             the base bundle (or revert changes to those procedural macro crates)."
        ),
    }
}

/// Formats an actionable refusal when a procedural macro crate compiled from the tree hits a missing host-only
/// dependency such as `proc-macro2`, `syn`, or `quote`.
fn proc_macro_missing_dep_refusal(owner: &str, dep: &str, base_health: &BaseHealth) -> Str {
    let base_note = degraded_base_note(base_health);

    text!(
        "procedural macro crate `{owner}` depends on `{dep}`, which is not prebuilt in the Sabi base layer: procedural \
         macros with external dependencies must be prebuilt via `cargo xtask pack-sabi-base`{base_note}"
    )
}

/// Optional suffix appended to planning refusals when startup self-repack left the base layer degraded or failed.
fn degraded_base_note(base_health: &BaseHealth) -> Str {
    match base_health {
        BaseHealth::Healthy => Str::default(),
        BaseHealth::Degraded { detail, .. } => text!(
            "; note: the seeded Sabi base bundle is degraded ({detail}) — run `cargo xtask pack-sabi-base` to refresh"
        ),
        BaseHealth::RepackFailed { detail } => text!(
            "; note: startup Sabi base self-repack failed ({detail}) — run `cargo xtask pack-sabi-base` to refresh"
        ),
    }
}
