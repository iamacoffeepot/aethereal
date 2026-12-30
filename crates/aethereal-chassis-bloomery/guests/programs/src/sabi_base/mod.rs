//! `describe_sabi_base`: the crates packed for guests to build against, in one call (ADR-0071).
//!
//! The seed manifest `crates/aethereal-bloomery-sabi-base/Cargo.toml` names a few crates, and `cargo xtask
//! pack-sabi-base` packs whatever they reach: the UI, the renderer, and most others come in through the desk. So the
//! program follows the path dependencies from the seed's manifest down, a level of crates to a round of reads, rather
//! than list the seed's own entries.

mod manifest;

use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
use aethereal_bloomery_tree::{Node, Tree, TreePath};
use aethereal_data::{Plain, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::iter;
use core::str;
use manifest::{Manifest, PathDependency};

/// The directory of the crate whose manifest seeds the packed crates, name by name from the root of the tree a run is
/// given.
const SEED: [&str; 2] = ["crates", "aethereal-bloomery-sabi-base"];

/// The manifest every crate's directory holds.
const MANIFEST: &str = "Cargo.toml";

/// The directory a guest's own is made in, name by name from the root of the tree.
const GUESTS: [&str; 3] = ["crates", "aethereal-chassis-bloomery", "guests"];

/// What the crates are used with: the manifest, the module's exports, and the project's entry.
const WIRING: &str = "Cargo.toml: `[lib] crate-type = [\"cdylib\", \"rlib\"]`, then any `dependency` line as is from \
                      `crates/aethereal-chassis-bloomery/guests/<slug>/`. lib.rs: one `#[cfg(aethereal_guest)] \
                      aethereal_actor::guest!(MyScreen, HelperA);` naming every actor the guest spawns. bloom.toml: \
                      `id`, `title`, `version`, `crate_dir = \".\"`, and `[entry]` with `pin_name`, `actor_kind` (the \
                      `#[kind(name = \"…\")]` of the screen `CorkBoard` pins, never a helper's), and `layer = \
                      \"board\"`. `guests/pong/` is a whole example.";

/// The input of `describe_sabi_base`: the tree whose manifests are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_base.input")]
pub struct DescribeSabiBaseInput {
    /// The tree the workspace is in.
    pub tree: Ref<Tree>,
}

/// One crate a guest may depend on without compiling it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_base.packed_crate")]
pub struct PackedCrate {
    /// The package's name.
    pub name: Str,
    /// The crate's directory, from the tree's root.
    pub path: TreePath,
    /// What the crate is for, as its manifest describes it.
    pub purpose: Str,
    /// The `[dependencies]` line a guest under `crates/aethereal-chassis-bloomery/guests/<slug>/` takes it with.
    pub dependency: Str,
}

/// What `describe_sabi_base` answers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_base.output")]
pub struct DescribeSabiBaseOutput {
    /// The packed crates, in the order of their paths.
    pub crates: Vec<PackedCrate>,
    /// How a guest's `Cargo.toml`, `guest!`, and `bloom.toml` are written.
    pub wiring: Str,
}

/// Lists the workspace crates packed for guests, each with its purpose and the dependency line that names it.
///
/// It leaves out procedural macros, which a guest never names, and a crate reached only through an optional
/// dependency, as whether that is packed hangs on features: a crate it lists is packed. A manifest the tree does not
/// hold fails the run, naming it.
#[derive(Debug, Clone, Copy, Default)]
pub struct DescribeSabiBaseProgram;

impl Program for DescribeSabiBaseProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.describe_sabi_base");
    const DOC: &'static str = "Lists every workspace crate pre-packed for `wasm32` guests (UI, Lattice, Render, \
                               Ichor, Audio, Data, Math, Stage, and the rest), each with its `path`, its `purpose`, \
                               and the `Cargo.toml` `dependency` line a guest names it by, plus how `guest!(...)` \
                               and `bloom.toml` are written. Call it once before creating a guest crate, instead of \
                               searching the tree for crates. Read only.";

    type Mode = Pure;
    type Input = DescribeSabiBaseInput;
    type Result = DescribeSabiBaseOutput;

    async fn run(&self, input: &DescribeSabiBaseInput, env: &mut Env) -> Result<DescribeSabiBaseOutput, FaultError> {
        let crates = packed_crates(env, input.tree).await?;

        Ok(DescribeSabiBaseOutput { crates, wiring: Str::from_static(WIRING) })
    }
}

/// A crate the walk reached, and the line a guest depends on it with.
struct Reached {
    directory: TreePath,
    dependency: Str,
}

/// Every crate the seed's manifest reaches in the tree `root`, but itself and procedural macros.
async fn packed_crates(env: &mut Env, root: Ref<Tree>) -> Result<Vec<PackedCrate>, FaultError> {
    let seed = SEED.join("/");
    let seed = TreePath::parse(&seed).map_err(|error| FaultError::new(text!("{seed}: {error}")))?;
    let mut manifests = Manifests::new(root);
    let mut seen = BTreeSet::from([seed.clone()]);
    let mut packed = BTreeMap::new();

    let mut level = Vec::new();
    for manifest in manifests.read(env, &[&seed]).await? {
        level.extend(reached_from(&seed, &manifest, &mut seen)?);
    }

    while !level.is_empty() {
        let directories: Vec<&TreePath> = level.iter().map(|reached| &reached.directory).collect();
        let read = manifests.read(env, &directories).await?;

        let mut next = Vec::new();
        for (Reached { directory, dependency }, manifest) in level.into_iter().zip(read) {
            // A procedural macro runs in the compiler, so neither it nor what it depends on is built for a guest.
            if manifest.is_proc_macro {
                continue;
            }

            next.extend(reached_from(&directory, &manifest, &mut seen)?);
            let Manifest { name, description: purpose, .. } = manifest;
            packed.insert(directory.clone(), PackedCrate { name, path: directory, purpose, dependency });
        }
        level = next;
    }

    Ok(packed.into_values().collect())
}

/// The crates the manifest of the crate in `directory` depends on that are not in `seen` yet, which they are put in.
fn reached_from(
    directory: &TreePath,
    manifest: &Manifest,
    seen: &mut BTreeSet<TreePath>,
) -> Result<Vec<Reached>, FaultError> {
    let mut reached = Vec::new();
    for dependency in &manifest.dependencies {
        let found = joined(directory, &dependency.path)?;
        if seen.insert(found.clone()) {
            let line = dependency_line(&found, dependency);
            reached.push(Reached { directory: found, dependency: line });
        }
    }

    Ok(reached)
}

/// The directory `relative` leads to from `directory`, refused when it leaves the tree.
fn joined(directory: &TreePath, relative: &str) -> Result<TreePath, FaultError> {
    let refused =
        || FaultError::new(text!("{directory}/{MANIFEST} depends on `{relative}`, which is outside the tree"));
    let mut names: Vec<&str> = directory.segments().collect();
    for name in relative.split('/') {
        match name {
            "" | "." => {}
            ".." => {
                names.pop().ok_or_else(refused)?;
            }
            name => names.push(name),
        }
    }

    TreePath::parse(&names.join("/")).map_err(|_| refused())
}

/// How `directory` is written from the directory of a guest, one name below [`GUESTS`].
fn from_a_guest(directory: &TreePath) -> String {
    let shared = directory.segments().zip(GUESTS).take_while(|(name, guests)| name == guests).count();
    let up = iter::repeat_n("..", GUESTS.len() + 1 - shared);
    let names: Vec<&str> = up.chain(directory.segments().skip(shared)).collect();

    names.join("/")
}

/// The `[dependencies]` line a guest takes the crate in `directory` with, its features those `declared` turns on.
fn dependency_line(directory: &TreePath, declared: &PathDependency) -> Str {
    let path = from_a_guest(directory);
    let mut line = String::new();
    let _ = write!(line, "{} = {{ path = \"{path}\"", declared.name);
    if !declared.default_features {
        line.push_str(", default-features = false");
    }
    if !declared.features.is_empty() {
        let features: Vec<Str> = declared.features.iter().map(|feature| text!("\"{feature}\"")).collect();
        let _ = write!(line, ", features = [{}]", features.join(", "));
    }
    line.push_str(" }");

    Str::from_owned(line)
}

/// The manifests of the crates of one tree, read with each directory on the way to them read once.
struct Manifests {
    root: Ref<Tree>,
    trees: BTreeMap<Ref<Tree>, Tree>,
}

impl Manifests {
    /// The manifests of the tree `root`, none read yet.
    const fn new(root: Ref<Tree>) -> Self {
        Self { root, trees: BTreeMap::new() }
    }

    /// The manifest of the crate in each of `directories`, in their order. The directories are walked side by side, so
    /// it takes a round trip for each level of them however many there are, and one for the manifests.
    async fn read(&mut self, env: &mut Env, directories: &[&TreePath]) -> Result<Vec<Manifest>, FaultError> {
        let mut paths: Vec<_> = directories.iter().map(|directory| directory.segments()).collect();
        let mut reached = vec![self.root; directories.len()];
        let deepest = directories.iter().map(|directory| directory.segments().count()).max().unwrap_or(0);
        for _ in 0..deepest {
            self.fetch(env, &reached).await?;
            for ((path, tree), directory) in paths.iter_mut().zip(&mut reached).zip(directories) {
                if let Some(name) = path.next() {
                    *tree = self.entry(*tree, name).and_then(Node::readable_tree).ok_or_else(|| absent(directory))?;
                }
            }
        }

        self.fetch(env, &reached).await?;
        let mut blobs: Vec<Ref<Blob>> = Vec::with_capacity(directories.len());
        for (tree, directory) in reached.iter().zip(directories) {
            let blob = self.entry(*tree, MANIFEST).and_then(Node::readable_blob).ok_or_else(|| absent(directory))?;
            blobs.push(blob);
        }

        let mut manifests = Vec::with_capacity(directories.len());
        for (blob, directory) in env.read_all(&blobs).await.into_iter().zip(directories) {
            let Blob(bytes) = blob?;
            let source = str::from_utf8(&bytes)
                .map_err(|_| FaultError::new(text!("{directory}/{MANIFEST} is not UTF-8 text")))?;
            manifests.push(Manifest::parse(source));
        }

        Ok(manifests)
    }

    /// Reads each of `trees` not read already, all in one round trip.
    async fn fetch(&mut self, env: &mut Env, trees: &[Ref<Tree>]) -> Result<(), FaultError> {
        let unread: BTreeSet<Ref<Tree>> = trees.iter().copied().filter(|tree| !self.trees.contains_key(tree)).collect();
        if unread.is_empty() {
            return Ok(());
        }

        let unread: Vec<Ref<Tree>> = unread.into_iter().collect();
        let read = env.read_all(&unread).await;
        for (reference, tree) in unread.into_iter().zip(read) {
            self.trees.insert(reference, tree?);
        }

        Ok(())
    }

    /// The entry `name` of the directory `tree`, when it is read and holds one.
    fn entry(&self, tree: Ref<Tree>, name: &str) -> Option<&Node> {
        self.trees.get(&tree).and_then(|tree| tree.get(name))
    }
}

/// The fault of a crate whose manifest the tree does not hold.
fn absent(directory: &TreePath) -> FaultError {
    FaultError::new(text!("nothing is at {directory}/{MANIFEST}, which the packed crates' manifests lead to"))
}
