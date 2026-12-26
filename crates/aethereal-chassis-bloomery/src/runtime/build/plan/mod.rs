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
use aethereal_bloomery_build::{BuildGraph, CrateDep, CrateNode, CrateType, DepTarget, EnvVar};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_tree::{BlobRead, Name, Node, Tree, TreeError, TreePath, TreeRead, lookup};
use aethereal_data::{Plain, Str, text};
use core::fmt;
use std::collections::{BTreeMap, BTreeSet};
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

/// Plans the graph that builds the crate at `crate_dir` of `tree` (the tree's root when none), resolving dependencies
/// against `prebuilt`, the names of the base layer's prebuilt crates as `build_status` lists them, from what `sources`
/// has read of the tree.
#[must_use]
pub fn plan(sources: &Sources, tree: Ref<Tree>, crate_dir: Option<&TreePath>, prebuilt: &[Str]) -> Planned {
    let planner = Planner { sources, tree, prebuilt };
    match planner.graph(crate_dir) {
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
    /// Each dependency a guest takes.
    deps: Vec<Dependency>,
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
#[derive(Debug, Default)]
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

/// Plans over one tree, with what has been read of it.
struct Planner<'a> {
    sources: &'a Sources,
    tree: Ref<Tree>,
    prebuilt: &'a [Str],
}

impl Planner<'_> {
    /// The graph building the crate at `target`: every crate compiled from the tree is found, then their features
    /// settled, as one dependent's feature can turn on a dependency, until nothing more is turned on.
    fn graph(&self, target: Option<&TreePath>) -> Result<BuildGraph, Halt> {
        let target: Dir = target.cloned();
        let mut order: Vec<Dir> = vec![target.clone()];
        let mut crates: BTreeMap<Dir, Crate> = BTreeMap::from([(target.clone(), self.krate(target.as_ref())?)]);
        let mut seeds: BTreeMap<Dir, BTreeSet<Str>> =
            BTreeMap::from([(target.clone(), BTreeSet::from([text!("default")]))]);
        let mut resolved: BTreeMap<Dir, (Activated, Vec<CrateDep>)> = BTreeMap::new();

        loop {
            let mut changed = false;
            let mut index = 0;
            while let Some(dir) = order.get(index).cloned() {
                index += 1;
                let krate = crates[&dir].clone();
                let activated = activate(&krate, &seeds[&dir]);
                let mut deps = Vec::new();
                for dep in krate.deps.iter().filter(|dep| !dep.optional || activated.optional.contains(&dep.key)) {
                    let extern_name = extern_name(&dep.key);
                    match self.resolve(&krate, dep)? {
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
                                crates.insert(beneath.clone(), self.krate(beneath.as_ref())?);
                                seeds.insert(beneath.clone(), BTreeSet::new());
                                order.push(beneath.clone());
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
                            let seeded = seeds.entry(beneath.clone()).or_default();
                            let before = seeded.len();
                            seeded.extend(wanted);
                            changed |= seeded.len() != before;
                            deps.push(CrateDep {
                                extern_name,
                                target: DepTarget::Workspace(crates[&beneath].name.clone()),
                            });
                        }
                    }
                }
                resolved.insert(dir, (activated, deps));
            }
            if !changed {
                break;
            }
        }

        let mut nodes = Vec::with_capacity(order.len());
        for dir in &order {
            let krate = &crates[dir];
            let Some((activated, deps)) = resolved.remove(dir) else {
                continue;
            };
            let is_large = self.is_large_crate(dir.as_ref(), &krate.root_file)?;
            nodes.push(node(krate, dir, *dir == target, is_large, &activated, deps));
        }
        let graph = BuildGraph { target: crates[&target].name.clone(), crates: nodes };
        graph.validate().map_err(|error| text!("the planned graph cannot be built: {error}"))?;

        Ok(graph)
    }

    /// Where `dep`, a dependency of `owner`, is taken from: the base layer when it holds one crate of its name, the
    /// tree when it is a path dependency the base layer holds none, or several versions, of.
    fn resolve(&self, owner: &Crate, dep: &Dependency) -> Result<Resolved, Halt> {
        let rustc_name = extern_name(&dep.package);
        let held = self.prebuilt.iter().filter(|name| **name == rustc_name).count();

        match (held, &dep.path) {
            (1, _) => Ok(Resolved::Prebuilt(rustc_name)),
            (_, Some(dir)) => Ok(Resolved::Tree(dir.clone())),
            (0, None) => Err(Halt::Refused(text!(
                "`{}` depends on `{}`, which is neither a prebuilt crate of the base layer (`build_status` lists them \
                 as `prebuilt_crates`) nor a path dependency in the tree",
                owner.name,
                dep.package
            ))),
            (versions, None) => Err(Halt::Refused(text!(
                "`{}` depends on `{}`, of which the base layer holds {versions} versions a dependency cannot tell \
                 apart: give it a path in the tree to compile it from there",
                owner.name,
                dep.package
            ))),
        }
    }

    /// The crate whose manifest is at `dir`.
    fn krate(&self, dir: Option<&TreePath>) -> Result<Crate, Halt> {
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

        Ok(Crate { name: Str::copy_str(name), edition, version, root_file, proc_macro, features, deps })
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

/// The node of `krate`, standing at `dir`, its features `activated` and its dependencies `deps`.
fn node(
    krate: &Crate,
    dir: &Dir,
    is_target: bool,
    is_large: bool,
    activated: &Activated,
    deps: Vec<CrateDep>,
) -> CrateNode {
    let crate_type = if is_target {
        CrateType::Cdylib
    } else if krate.proc_macro {
        CrateType::ProcMacro
    } else {
        CrateType::Rlib
    };
    let mut cfgs: Vec<Str> = Vec::new();
    if is_target {
        cfgs.push(Str::from_static(GUEST_CFG));
    }
    // Cargo sets a feature's cfg only for a feature the crate has: one it lists, or an optional dependency's own.
    let features = activated.features.iter().filter(|feature| {
        let is_listed = krate.features.contains_key(*feature);
        let is_optional = activated.optional.contains(*feature);
        is_listed || is_optional
    });
    cfgs.extend(features.map(|feature| text!("feature=\"{feature}\"")));
    let mut env = vec![
        EnvVar { name: text!("CARGO_PKG_NAME"), value: krate.name.clone() },
        EnvVar { name: text!("CARGO_CRATE_NAME"), value: extern_name(&krate.name) },
        EnvVar { name: text!("CARGO_PKG_VERSION"), value: krate.version.clone() },
    ];
    if is_target {
        env.push(EnvVar { name: Str::from_static(SABI_EMIT_COST_ENV), value: Str::from_static("1") });
        env.push(EnvVar { name: Str::from_static(SABI_EMIT_ATTENTION_ENV), value: Str::from_static("1") });
    }
    let codegen_units = if is_large {
        LARGE_CRATE_CODEGEN_UNITS
    } else {
        SMALL_CRATE_CODEGEN_UNITS
    };
    let extra_args = vec![Str::from_static(codegen_units), Str::from_static(NO_DEBUGINFO)];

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
