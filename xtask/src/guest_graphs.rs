//! No guest's crate graph turns on a crate's `host` feature, or reaches the substrate (ADR-0001, ADR-0006).
//!
//! Checked in xtask's suite beside [`crate::kind_names`], as a change to any manifest can add the edge.
//!
//! A guest is built for wasm32 apart from the workspace, which excludes it (`guests/…`), or, as Bloomery's backdrop,
//! by its own build script as a member of it that builds itself, and runs inside its host's instance: what it links of a capability crate is that crate's kinds and the actor types it addresses, never what
//! runs them. A crate gates what runs behind its `host` feature, its runnable actors among it (`#[actor(run(with =
//! "host"))]`), so a guest that turned `host` on would link the GPU, the agents, or the stack it can never open, and
//! the substrate is the engine a guest's host is. Neither builds into a guest whatever else changes.
//!
//! The walk reads the manifests themselves, as a guest has no lockfile in the tree and resolving one would write it:
//! from each guest's manifest, every path dependency of the wasm32 build (its `[dependencies]` and those of each
//! `[target.…]` table that holds for wasm32, never its dev- or build-dependencies, which are built for the machine),
//! with the features each edge turns on, its `default` unless `default-features = false`, and those each feature
//! turns on in turn: another of its crate's, an optional dependency (`dep:x`, or the dependency's own name), or a
//! dependency's feature (`x/feature`, which turns `x` on, and `x?/feature`, which does not). A dependency outside the
//! repository is not walked: nothing outside it names a feature of the repository's crates.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// The feature no guest's graph turns on, of any crate.
const HOST: &str = "host";

/// The seed of the libraries a guest is built over, which links into guests whatever it reaches (ADR-0071).
const SABI_BASE: &str = "crates/aethereal-bloomery-sabi-base";

/// The crate no guest's graph reaches.
const SUBSTRATE: &str = "aethereal-substrate";

#[test]
fn no_guest_turns_on_host_or_reaches_the_substrate() {
    // Catches a guest, or a crate it depends on, that turns on a capability crate's `host` feature, or depends on the
    // substrate: the guest would link what only its host runs, and fail to build for wasm32 or carry it dead.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut guests = guests(&workspace);
    guests.push(workspace.join(SABI_BASE));
    let mut found = Vec::new();
    for guest in &guests {
        let graph = Graph::of(guest, &workspace);
        let name = guest.strip_prefix(&workspace).unwrap_or(guest).display().to_string();
        found.extend(graph.hosting().into_iter().map(|reached| format!("{name}: `{reached}` turns on `{HOST}`")));
        if graph.reaches(SUBSTRATE) {
            found.push(format!("{name}: reaches `{SUBSTRATE}`"));
        }
    }

    assert!(!guests.is_empty(), "the workspace excludes its guests, which this walks");
    assert!(found.is_empty(), "guests that link what only a host runs:\n{}", found.join("\n"));
}

#[test]
fn a_guest_s_graph_holds_the_features_its_edges_turn_on() {
    // Catches a walk that reads no edge or no feature, which would pass every guest: the views guest turns on the
    // reactor crate's `guest` feature and none of its defaults, which a walk that read nothing could not find.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let views = workspace.join("crates/aethereal-chassis-bloomery/guests/views");
    let graph = Graph::of(&views, &workspace);
    let reactor = graph.features("aethereal-bloomery-reactor");

    assert!(reactor.is_some_and(|features| features.contains("guest")), "the views guest turns on `guest`");
    assert!(reactor.is_some_and(|features| !features.contains("default")), "and not the reactor's defaults");
}

#[test]
fn the_sabi_base_holds_the_desk_s_libraries_and_ichor_s() {
    // Catches a crate dropped from the seed's manifest: the bundle still packs and reads back, and a guest that names
    // the crate is refused only when Bloomery next builds one.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let graph = Graph::of(&workspace.join(SABI_BASE), &workspace);
    let named = [
        "aethereal-bloomery-desk",
        "aethereal-ichor-asset",
        "aethereal-ichor-mesh",
        "aethereal-ichor-render",
        "aethereal-ichor-rig",
        "aethereal-ichor-sdf",
        "aethereal-ichor-viewer",
    ];
    let missing: Vec<&str> = named.into_iter().filter(|name| !graph.reaches(name)).collect();

    assert!(missing.is_empty(), "the seed does not reach {missing:?}");
}

/// The directory of each guest: each path the root manifest's `exclude` or `members` lists under a `guests` directory.
pub fn guests(workspace: &Path) -> Vec<PathBuf> {
    let root = manifest(workspace);
    let listed = |key: &str| {
        root.get("workspace")
            .and_then(|workspace| workspace.get(key))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let excluded = listed("exclude");
    assert!(!excluded.is_empty(), "the root manifest excludes its guests from the workspace");

    excluded
        .iter()
        .chain(&listed("members"))
        .filter_map(Value::as_str)
        .filter(|path| path.contains("/guests/"))
        .map(|path| workspace.join(path))
        .collect()
}

/// A guest's wasm32 graph: each crate of the repository it reaches, by name, with the features turned on of it.
struct Graph {
    reached: BTreeMap<String, Reached>,
}

/// One crate the graph reaches: its directory, its manifest, and the features turned on of it.
struct Reached {
    manifest: Table,
    features: BTreeSet<String>,
    /// Its optional dependencies turned on, by the name it gives each.
    optional: BTreeSet<String>,
}

/// One feature to turn on, of the crate in `directory`, or that crate reached with no feature.
struct Turn {
    directory: PathBuf,
    feature: Option<String>,
}

impl Graph {
    /// The graph of the guest in `guest`, its workspace's dependencies read from `workspace`'s root manifest.
    fn of(guest: &Path, workspace: &Path) -> Self {
        let inherited = workspace_dependencies(workspace);
        let mut graph = Self { reached: BTreeMap::new() };
        let mut by_directory: BTreeMap<PathBuf, String> = BTreeMap::new();
        // An explicit work stack, as the graph is as deep as the crates make it.
        let mut stack = vec![Turn { directory: guest.to_path_buf(), feature: Some(String::from("default")) }];
        while let Some(Turn { directory, feature }) = stack.pop() {
            let directory = canonical(&directory);
            let name = by_directory.entry(directory.clone()).or_insert_with(|| package_name(&directory)).clone();
            let first = !graph.reached.contains_key(&name);
            let reached = graph.reached.entry(name).or_insert_with(|| Reached {
                manifest: manifest(&directory),
                features: BTreeSet::new(),
                optional: BTreeSet::new(),
            });
            let mut next = Vec::new();
            if first {
                next.extend(reached.edges(&directory, &inherited, |dependency| !dependency.optional));
            }
            if let Some(feature) = feature
                && reached.features.insert(feature.clone())
            {
                next.extend(reached.turn_on(&feature, &directory, &inherited));
            }
            stack.extend(next);
        }

        graph
    }

    /// Each crate the graph turns `host` on of.
    fn hosting(&self) -> Vec<String> {
        self.reached
            .iter()
            .filter(|(_, reached)| reached.features.contains(HOST))
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Whether the graph reaches the crate `name`.
    fn reaches(&self, name: &str) -> bool {
        self.reached.contains_key(name)
    }

    /// The features turned on of the crate `name`, when the graph reaches it.
    fn features(&self, name: &str) -> Option<&BTreeSet<String>> {
        self.reached.get(name).map(|reached| &reached.features)
    }
}

/// One dependency of a crate's wasm32 build, as its manifest writes it.
struct Dependency {
    /// The name the crate gives it, which its features name it by.
    key: String,
    /// Its directory, for a path dependency.
    directory: Option<PathBuf>,
    optional: bool,
    default_features: bool,
    features: Vec<String>,
}

impl Reached {
    /// The turns of each dependency `admits` lets through, of the crate in `directory`: each reached, with its
    /// `default` unless the edge turns it off, and each feature the edge names.
    fn edges(&self, directory: &Path, inherited: &Table, admits: impl Fn(&Dependency) -> bool) -> Vec<Turn> {
        dependencies(&self.manifest, directory, inherited)
            .into_iter()
            .filter(|dependency| admits(dependency))
            .flat_map(|dependency| dependency.turns())
            .collect()
    }

    /// The turns `feature` of the crate in `directory` makes: each entry of its list, or the optional dependency it
    /// names when it is one.
    fn turn_on(&mut self, feature: &str, directory: &Path, inherited: &Table) -> Vec<Turn> {
        let listed = self.manifest.get("features").and_then(|features| features.get(feature)).and_then(Value::as_array);
        let Some(listed) = listed else {
            // A feature no list names is an optional dependency's own name, or `default` left unwritten.
            return self.turn_on_dependency(feature, None, directory, inherited);
        };
        let entries: Vec<String> = listed.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        let mut turns = Vec::new();
        for entry in entries {
            if let Some(dependency) = entry.strip_prefix("dep:") {
                turns.extend(self.turn_on_dependency(dependency, None, directory, inherited));
            } else if let Some((dependency, feature)) = entry.split_once("?/") {
                // `x?/feature` turns the feature on only of a dependency something else turns on.
                let is_on = self.optional.contains(dependency) || !self.is_optional(dependency, directory, inherited);
                if is_on {
                    turns.extend(self.turn_on_dependency(dependency, Some(feature), directory, inherited));
                }
            } else if let Some((dependency, feature)) = entry.split_once('/') {
                turns.extend(self.turn_on_dependency(dependency, Some(feature), directory, inherited));
            } else {
                turns.push(Turn { directory: directory.to_path_buf(), feature: Some(entry) });
            }
        }

        turns
    }

    /// The turns of the dependency the crate in `directory` names `key`, turned on, with `feature` of it: none when it
    /// names no dependency of the wasm32 build, or one outside the repository.
    fn turn_on_dependency(
        &mut self,
        key: &str,
        feature: Option<&str>,
        directory: &Path,
        inherited: &Table,
    ) -> Vec<Turn> {
        let found =
            dependencies(&self.manifest, directory, inherited).into_iter().find(|dependency| dependency.key == key);
        let Some(dependency) = found else {
            return Vec::new();
        };
        let mut turns = Vec::new();
        if dependency.optional && self.optional.insert(dependency.key.clone()) {
            turns.extend(dependency.turns());
        }
        if let (Some(feature), Some(at)) = (feature, &dependency.directory) {
            turns.push(Turn { directory: at.clone(), feature: Some(feature.to_owned()) });
        }

        turns
    }

    /// Whether the crate in `directory` names `key` as an optional dependency.
    fn is_optional(&self, key: &str, directory: &Path, inherited: &Table) -> bool {
        dependencies(&self.manifest, directory, inherited)
            .iter()
            .any(|dependency| dependency.key == key && dependency.optional)
    }
}

impl Dependency {
    /// The turns its edge makes: the crate reached, its `default` unless turned off, and each feature it names.
    fn turns(&self) -> Vec<Turn> {
        let Some(directory) = &self.directory else {
            return Vec::new();
        };
        let mut turns = vec![Turn { directory: directory.clone(), feature: None }];
        if self.default_features {
            turns.push(Turn { directory: directory.clone(), feature: Some(String::from("default")) });
        }
        turns.extend(
            self.features.iter().map(|feature| Turn { directory: directory.clone(), feature: Some(feature.clone()) }),
        );

        turns
    }
}

/// Each dependency of the wasm32 build of the crate whose manifest is `manifest`, in `directory`: its
/// `[dependencies]`, and those of each `[target.…]` table that holds for wasm32.
fn dependencies(manifest: &Table, directory: &Path, inherited: &Table) -> Vec<Dependency> {
    let targets = manifest.get("target").and_then(Value::as_table).into_iter().flatten();
    let wasm32 = targets
        .filter(|(condition, _)| holds_for_wasm32(condition))
        .filter_map(|(_, target)| target.get("dependencies").and_then(Value::as_table));

    manifest
        .get("dependencies")
        .and_then(Value::as_table)
        .into_iter()
        .chain(wasm32)
        .flat_map(|table| table.iter().map(|(key, written)| dependency(key, written, directory, inherited)))
        .collect()
}

/// The dependency `key` written as `written`, in the manifest in `directory`, its workspace's entry read from
/// `inherited` when it inherits one.
fn dependency(key: &str, written: &Value, directory: &Path, inherited: &Table) -> Dependency {
    let mut dependency = Dependency {
        key: key.to_owned(),
        directory: None,
        optional: false,
        default_features: true,
        features: Vec::new(),
    };
    let Some(table) = written.as_table() else {
        return dependency;
    };
    let inherits = table.get("workspace").and_then(Value::as_bool).unwrap_or(false);
    let entry = inherits.then(|| inherited.get(key)).flatten().and_then(Value::as_table);
    for source in entry.into_iter().chain([table]) {
        if let Some(path) = source.get("path").and_then(Value::as_str) {
            let base = if inherits && !table.contains_key("path") {
                workspace_of(directory)
            } else {
                directory.to_path_buf()
            };
            dependency.directory = Some(base.join(path));
        }
        if let Some(default_features) = source.get("default-features").and_then(Value::as_bool) {
            dependency.default_features = default_features;
        }
        if let Some(optional) = source.get("optional").and_then(Value::as_bool) {
            dependency.optional = optional;
        }
        let features = source.get("features").and_then(Value::as_array).into_iter().flatten();
        dependency.features.extend(features.filter_map(Value::as_str).map(str::to_owned));
    }

    dependency
}

/// Whether the `[target.…]` table `condition` holds for wasm32: a `cfg` that names `target_arch = "wasm32"` holds,
/// one that negates it does not, and any other is taken to hold, as a guard reads too much rather than too little.
fn holds_for_wasm32(condition: &str) -> bool {
    let condition: String = condition.chars().filter(|character| !character.is_whitespace()).collect();

    !condition.contains("not(target_arch=\"wasm32\")")
}

/// The workspace root above the crate in `directory`: the nearest directory above it whose manifest is a workspace's.
fn workspace_of(directory: &Path) -> PathBuf {
    let mut at = directory.to_path_buf();
    while at.pop() {
        let is_workspace = fs::read_to_string(at.join("Cargo.toml")).is_ok_and(|text| text.contains("[workspace]"));
        if is_workspace {
            return at;
        }
    }

    panic!("{} is in a workspace", directory.display());
}

/// The `[workspace.dependencies]` of the root manifest in `workspace`.
fn workspace_dependencies(workspace: &Path) -> Table {
    let root = manifest(workspace);
    let dependencies =
        root.get("workspace").and_then(|workspace| workspace.get("dependencies")).and_then(Value::as_table);

    dependencies.cloned().unwrap_or_default()
}

/// The manifest in `directory`, parsed.
fn manifest(directory: &Path) -> Table {
    let path = directory.join("Cargo.toml");
    let Ok(text) = fs::read_to_string(&path) else {
        panic!("{} is read", path.display());
    };
    let Ok(table) = text.parse::<Table>() else {
        panic!("{} parses", path.display());
    };

    table
}

/// The name of the package whose manifest is in `directory`.
fn package_name(directory: &Path) -> String {
    let manifest = manifest(directory);
    let name = manifest.get("package").and_then(|package| package.get("name")).and_then(Value::as_str);
    let Some(name) = name else {
        panic!("{} names its package", directory.display());
    };

    name.to_owned()
}

/// `directory` with its `..` read, so one crate reached by two paths is one.
fn canonical(directory: &Path) -> PathBuf {
    fs::canonicalize(directory).unwrap_or_else(|_| directory.to_path_buf())
}
