//! The crate graph one build compiles, and what makes it one that can be built.

use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Plain, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// What a crate is compiled as when it is the build's target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.crate_type")]
pub enum CrateType {
    /// A Rust library, compiled and packed for the crates that use it.
    Rlib,
    /// A module the engine loads: what a build's target is linked as.
    Cdylib,
    /// A procedural macro, linked as a module the crates that use it run as they are compiled.
    ProcMacro,
    /// A test binary (`rustc --test`), linked as a command module exporting the test harness ABI.
    Test,
}

/// The crate a dependency names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.dep_target")]
pub enum DepTarget {
    /// A crate of the graph, by its name there.
    Workspace(Str),
    /// A prebuilt library of the base layer, by its crate name.
    Prebuilt(Str),
}

/// One dependency of a crate.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.crate_dep")]
pub struct CrateDep {
    /// The name the crate uses it by, as after rustc's `--extern`.
    pub extern_name: Str,
    /// The crate it names.
    pub target: DepTarget,
}

/// One variable of a crate's compile-time environment, which `env!` and `option_env!` read.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.env_var")]
pub struct EnvVar {
    /// Its name: not empty, holding neither `=` nor a NUL.
    pub name: Str,
    /// Its value: holding no NUL.
    pub value: Str,
}

/// One crate of a graph.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.crate_node")]
pub struct CrateNode {
    /// Its name: ASCII letters, digits, `_`, and `-`, which rustc reads as `_`.
    pub name: Str,
    /// What it is compiled as when it is the target. A crate another crate depends on is compiled as a library for it,
    /// whatever it is when it is targeted, and a procedural macro always as itself.
    pub crate_type: CrateType,
    /// Its edition, as after rustc's `--edition`.
    pub edition: Str,
    /// The directory of the build's tree holding its sources: every file beneath it is one, by its path from there.
    /// None for the tree's own root.
    pub source_root: Option<TreePath>,
    /// Its root file, from `source_root`.
    pub root_file: TreePath,
    /// Each as after rustc's `--cfg`, in order.
    pub cfgs: Vec<Str>,
    /// Exactly the variables its `env!` and `option_env!` see.
    pub env: Vec<EnvVar>,
    /// What it depends on.
    pub deps: Vec<CrateDep>,
    /// rustc's flags beyond these: each of `-C`, `-Z`, `-A`, `-W`, `-D`, `-F`, `--cap-lints`, and `--check-cfg` with
    /// its value, as one word (`-Copt-level=2`, `--cap-lints=warn`) or two.
    pub extra_args: Vec<Str>,
}

impl CrateNode {
    /// The name rustc gives the crate: its name with each `-` read as `_`.
    #[must_use]
    pub fn crate_name(&self) -> Str {
        rustc_name(&self.name)
    }

    /// The crates of the graph it depends on, each by its name there.
    pub fn workspace_deps(&self) -> impl Iterator<Item = &Str> {
        self.deps.iter().filter_map(|dep| match &dep.target {
            DepTarget::Workspace(name) => Some(name),
            DepTarget::Prebuilt(_) => None,
        })
    }
}

/// The crates one build compiles, and the one it builds.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.graph")]
pub struct BuildGraph {
    /// The name of the crate the build links: a [`CrateType::Cdylib`] or [`CrateType::Test`].
    pub target: Str,
    /// Every crate, the target among them.
    pub crates: Vec<CrateNode>,
}

/// The crates a build compiles, each by its index in the graph, every one after each crate it depends on and the
/// target last: those the target reaches, and no other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order(Vec<usize>);

impl Order {
    /// The crates' indexes, in the order they are compiled.
    #[must_use]
    pub fn indexes(&self) -> &[usize] {
        &self.0
    }
}

impl BuildGraph {
    /// The crate named `name`.
    #[must_use]
    pub fn node(&self, name: &str) -> Option<&CrateNode> {
        self.crates.iter().find(|node| node.name.as_str() == name)
    }

    /// Checks that the graph can be built, and answers the order its target's crates are compiled in.
    ///
    /// Every crate has a name of its own, rustc's included, and names each extern name once; every crate of the graph a
    /// crate names is in it; no crate depends on itself through any path; and the target is in it, a
    /// [`CrateType::Cdylib`] or [`CrateType::Test`]. A crate the target does not reach is checked as the rest are, and
    /// left out of the order.
    ///
    /// # Errors
    ///
    /// The first [`GraphError`] found.
    pub fn validate(&self) -> Result<Order, GraphError> {
        let indexes = self.indexes()?;
        for node in &self.crates {
            let mut externs = BTreeSet::new();
            for dep in &node.deps {
                if !is_extern_name(&dep.extern_name) {
                    return Err(GraphError::InvalidName(dep.extern_name.clone()));
                }
                if !externs.insert(dep.extern_name.clone()) {
                    let extern_name = dep.extern_name.clone();
                    return Err(GraphError::DuplicateExtern { krate: node.name.clone(), extern_name });
                }
                if let DepTarget::Workspace(name) = &dep.target
                    && !indexes.contains_key(name)
                {
                    return Err(GraphError::MissingDep { krate: node.name.clone(), dep: name.clone() });
                }
            }
        }
        let Some(&target) = indexes.get(&self.target) else {
            return Err(GraphError::MissingTarget(self.target.clone()));
        };
        if !matches!(self.crates[target].crate_type, CrateType::Cdylib | CrateType::Test) {
            return Err(GraphError::TargetNotLinkable(self.target.clone()));
        }

        let sorted = self.sorted(&indexes)?;
        let reached = self.reached(target, &indexes);

        Ok(Order(sorted.into_iter().filter(|index| reached.contains(index)).collect()))
    }

    /// Each crate's index by its name, every name valid and none given twice, rustc's or the graph's.
    fn indexes(&self) -> Result<BTreeMap<Str, usize>, GraphError> {
        let mut indexes = BTreeMap::new();
        let mut rustc_names = BTreeSet::new();
        for (index, node) in self.crates.iter().enumerate() {
            if !is_crate_name(&node.name) {
                return Err(GraphError::InvalidName(node.name.clone()));
            }
            let fresh = indexes.insert(node.name.clone(), index).is_none();
            let rustc_fresh = rustc_names.insert(node.crate_name());
            if !(fresh && rustc_fresh) {
                return Err(GraphError::DuplicateCrate(node.name.clone()));
            }
        }

        Ok(indexes)
    }

    /// Every crate, each after those it depends on (Kahn's order, ties broken by index).
    fn sorted(&self, indexes: &BTreeMap<Str, usize>) -> Result<Vec<usize>, GraphError> {
        let mut waiting: Vec<usize> = vec![0; self.crates.len()];
        let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); self.crates.len()];
        for (index, node) in self.crates.iter().enumerate() {
            for dep in node.workspace_deps() {
                if let Some(&dep) = indexes.get(dep) {
                    waiting[index] += 1;
                    dependents[dep].push(index);
                }
            }
        }
        let mut ready: BTreeSet<usize> = (0..self.crates.len()).filter(|&index| waiting[index] == 0).collect();
        let mut sorted = Vec::with_capacity(self.crates.len());
        while let Some(index) = ready.pop_first() {
            sorted.push(index);
            for &dependent in &dependents[index] {
                waiting[dependent] -= 1;
                if waiting[dependent] == 0 {
                    ready.insert(dependent);
                }
            }
        }

        // A crate still waiting depends on itself through some path.
        if let Some(stuck) = (0..self.crates.len()).find(|&index| waiting[index] > 0) {
            return Err(GraphError::Cycle(self.crates[stuck].name.clone()));
        }

        Ok(sorted)
    }

    /// Every crate `target` reaches through its dependencies, itself among them.
    fn reached(&self, target: usize, indexes: &BTreeMap<Str, usize>) -> BTreeSet<usize> {
        let mut reached = BTreeSet::new();
        let mut stack = vec![target];
        while let Some(index) = stack.pop() {
            if reached.insert(index) {
                stack.extend(self.crates[index].workspace_deps().filter_map(|dep| indexes.get(dep).copied()));
            }
        }

        reached
    }
}

/// The name rustc gives a crate named `name`: each `-` read as `_`.
fn rustc_name(name: &str) -> Str {
    if name.contains('-') {
        return Str::from_owned(name.replace('-', "_"));
    }

    Str::copy_str(name)
}

/// Whether `name` names a crate: not empty, of ASCII letters, digits, `_`, and `-`.
fn is_crate_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Whether `name` is a name a crate may use another by: not empty, of ASCII letters, digits, and `_`.
fn is_extern_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Why a graph cannot be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// A crate or extern name holds what no such name may.
    InvalidName(Str),
    /// Two crates share this name, or the name rustc gives them.
    DuplicateCrate(Str),
    /// No crate has the target's name.
    MissingTarget(Str),
    /// The target is neither a `cdylib` nor a `test` target, and so links no module.
    TargetNotLinkable(Str),
    /// A crate depends on a crate the graph does not hold.
    MissingDep {
        /// The crate that depends on it.
        krate: Str,
        /// The name it depends on.
        dep: Str,
    },
    /// A crate names two dependencies by one extern name.
    DuplicateExtern {
        /// The crate.
        krate: Str,
        /// The name it gives twice.
        extern_name: Str,
    },
    /// This crate depends on itself through some path.
    Cycle(Str),
}

impl GraphError {
    /// The error as text.
    #[must_use]
    pub fn detail(&self) -> Str {
        text!("{self}")
    }
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(f, "`{name}` is not a crate or extern name"),
            Self::DuplicateCrate(name) => write!(f, "two crates are named `{name}`"),
            Self::MissingTarget(name) => write!(f, "the target `{name}` is no crate of the graph"),
            Self::TargetNotLinkable(name) => write!(f, "the target `{name}` is neither a cdylib nor a test target"),
            Self::MissingDep { krate, dep } => write!(f, "`{krate}` depends on `{dep}`, no crate of the graph"),
            Self::DuplicateExtern { krate, extern_name } => {
                write!(f, "`{krate}` names two dependencies `{extern_name}`")
            }
            Self::Cycle(name) => write!(f, "`{name}` depends on itself"),
        }
    }
}

impl Error for GraphError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::node;

    /// A graph of `crates`, building `target`.
    fn graph(target: &'static str, crates: Vec<CrateNode>) -> BuildGraph {
        BuildGraph { target: Str::from_static(target), crates }
    }

    /// The names of the crates `order` holds, in order.
    fn names(graph: &BuildGraph, order: &Order) -> Vec<Str> {
        order.indexes().iter().map(|&index| graph.crates[index].name.clone()).collect()
    }

    #[test]
    fn a_valid_graph_is_ordered_dependencies_first_and_holds_only_what_its_target_reaches() {
        // Catches a crate compiled before one it depends on, whose metadata it would lack, a diamond's shared crate
        // compiled twice, and a crate the target never reaches built for nothing.
        let graph = graph(
            "app",
            vec![
                node("app", CrateType::Cdylib, &["right", "left"]),
                node("unused", CrateType::Rlib, &["base"]),
                node("left", CrateType::Rlib, &["base"]),
                node("right", CrateType::Rlib, &["base"]),
                node("base", CrateType::Rlib, &[]),
            ],
        );

        let order = graph.validate().unwrap_or_else(|error| panic!("the graph is valid: {error}"));
        assert_eq!(names(&graph, &order), [text!("base"), text!("left"), text!("right"), text!("app")]);
    }

    #[test]
    fn a_cycle_a_missing_dependency_and_a_duplicate_crate_are_refused() {
        // Catches a graph whose build would wait forever on itself, name a crate it never compiles, or compile two
        // crates rustc cannot tell apart.
        let cycle = graph(
            "app",
            vec![
                node("app", CrateType::Cdylib, &["a"]),
                node("a", CrateType::Rlib, &["b"]),
                node("b", CrateType::Rlib, &["a"]),
            ],
        );
        assert!(matches!(cycle.validate(), Err(GraphError::Cycle(_))));

        let missing = graph("app", vec![node("app", CrateType::Cdylib, &["gone"])]);
        assert_eq!(missing.validate(), Err(GraphError::MissingDep { krate: text!("app"), dep: text!("gone") }));

        let crates = vec![
            node("app", CrateType::Cdylib, &[]),
            node("lib-a", CrateType::Rlib, &[]),
            node("lib_a", CrateType::Rlib, &[]),
        ];
        let duplicate = graph("app", crates);
        assert_eq!(duplicate.validate(), Err(GraphError::DuplicateCrate(text!("lib_a"))));
    }

    #[test]
    fn a_target_that_links_no_module_or_is_absent_is_refused() {
        // Catches a build that would end with no module to record, or wait on a crate that is not there.
        let library = graph("lib", vec![node("lib", CrateType::Rlib, &[])]);
        assert_eq!(library.validate(), Err(GraphError::TargetNotLinkable(text!("lib"))));

        let absent = graph("app", vec![node("lib", CrateType::Rlib, &[])]);
        assert_eq!(absent.validate(), Err(GraphError::MissingTarget(text!("app"))));
    }

    #[test]
    fn a_test_target_validates_with_its_dependencies_first() {
        // Catches `BuildGraph::validate` rejecting `CrateType::Test` targets or ordering their library deps wrong.
        let test_graph = graph(
            "bakes",
            vec![node("bakes", CrateType::Test, &["ichor_mesh"]), node("ichor_mesh", CrateType::Rlib, &[])],
        );

        let order = test_graph.validate().unwrap_or_else(|error| panic!("test graph is valid: {error}"));

        assert_eq!(names(&test_graph, &order), [text!("ichor_mesh"), text!("bakes")]);
    }
}
