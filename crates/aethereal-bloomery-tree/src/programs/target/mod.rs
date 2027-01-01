//! Manifest-based guest `cdylib` target resolution shared between Bloomery WASM programs and native host jobs.
//!
//! When an agent edits a shared library crate (an `rlib` whose `[lib].crate-type` does not declare `"cdylib"`) and
//! invokes `build` or `send_patch` with `AutoDetect`, compiling the edited library crate itself as a `cdylib` produces
//! a `.wasm` with no actor, stage, agent, or program exports. [`resolve_guest_crate_dir`] (over [`Env`]) and
//! [`resolve_guest_crate_dir_in_vault`] (over [`Vault`](aethereal_bloomery_journal::Vault)) inspect the edited crate
//! manifests and, when no edited crate is itself a `cdylib`, traverse the enclosing Cargo workspace dependency graph
//! (honoring `[workspace.dependencies]`, `wasm32`-applicable `[target.<spec>.dependencies]`, and default/explicit
//! feature activation) to resolve the downstream `cdylib` guest target cleanly.

mod cfg;
mod manifest;

pub use cfg::{GUEST_TRIPLE, guest_target_spec_holds};

use super::fetched::Fetched;
use super::glob::matches_glob;
use super::text_blob;
use crate::{LinkTarget, Node, Tree, TreePath};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, ProgramMode};
use aethereal_data::{Plain, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use manifest::{
    CrateDepSpec, DepPackage, DepSource, ParsedManifest, RelativePath, WorkspaceDep, parse_manifest,
    resolve_relative_path,
};

#[cfg(feature = "vault")]
use aethereal_bloomery_journal::{Found, Stored, Vault};
#[cfg(feature = "vault")]
use aethereal_data::{Budget, Digest, Kind, KindId, from_bytes, verify_framed};

/// Manifest file name at the root of a Cargo crate or workspace.
const MANIFEST_NAME: &str = "Cargo.toml";

/// Decode budget when reading tree and manifest blobs directly from a host `Vault`.
#[cfg(feature = "vault")]
const VAULT_DECODE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Result of resolving edited workspace file paths to a guest `cdylib` crate directory.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.guest_target_resolution")]
pub enum GuestTargetResolution {
    /// An edited crate itself declares `"cdylib"` in `[lib].crate-type`.
    Direct(Str),
    /// The edited library crate(s) resolve uniquely to a single downstream `cdylib` guest crate.
    ResolvedDownstream {
        /// Primary edited library crate directory.
        edited: Str,
        /// Unique downstream workspace `cdylib` guest crate directory.
        target: Str,
    },
    /// Multiple `cdylib` guest crates match the edited files.
    Ambiguous {
        /// Primary edited crate directory.
        edited: Str,
        /// Deterministically sorted candidate `cdylib` crate directories.
        candidates: Vec<Str>,
    },
    /// The edited library crate(s) have no downstream `cdylib` guest crate in the workspace.
    NoDownstreamGuest {
        /// Primary edited library crate directory.
        edited: Str,
    },
    /// None of the changed file paths sit inside a crate containing a `[package]` manifest.
    NoCrateFound,
}

impl GuestTargetResolution {
    /// Returns the uniquely resolved `cdylib` crate directory, or a diagnostic explaining why the caller must specify
    /// `crate_dir` explicitly.
    ///
    /// # Errors
    ///
    /// When the target is ambiguous, has no downstream `cdylib` guest, or no changed file belongs to a crate.
    pub fn into_target_dir(self) -> Result<Str, FaultError> {
        match self {
            Self::Direct(dir) | Self::ResolvedDownstream { target: dir, .. } => Ok(dir),
            Self::Ambiguous { edited, candidates } => {
                let list = join_str_list(&candidates);
                Err(FaultError::new(text!(
                    "multiple guest cdylib targets match `{edited}` ({list}); pass `crate_dir` explicitly"
                )))
            }
            Self::NoDownstreamGuest { edited } => Err(FaultError::new(text!(
                "edited crate `{edited}` is a library crate with no downstream workspace cdylib guest; \
                 pass `crate_dir` explicitly or use `run_tests` to test it directly"
            ))),
            Self::NoCrateFound => Err(FaultError::new(Str::from_static(
                "could not infer `crate_dir` from edited files: pass `crate_dir` explicitly",
            ))),
        }
    }
}

/// Resolves changed file `paths` in `tree` to a guest `cdylib` crate directory through a program [`Env`].
///
/// # Errors
///
/// When reading trees or manifest blobs from `env` fails.
pub async fn resolve_guest_crate_dir<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    paths: &[TreePath],
) -> Result<GuestTargetResolution, FaultError> {
    let mut source = EnvSource::new(env, tree);

    resolve_with_source(&mut source, paths).await
}

/// Resolves changed file `paths` in `root` to a guest `cdylib` crate directory directly over a host [`Vault`].
///
/// # Errors
///
/// When reading trees or manifest blobs from `vault` fails.
#[cfg(feature = "vault")]
pub async fn resolve_guest_crate_dir_in_vault(
    vault: &dyn Vault,
    root: Ref<Tree>,
    paths: &[TreePath],
) -> Result<GuestTargetResolution, FaultError> {
    let mut source = VaultSource::new(vault, root);

    resolve_with_source(&mut source, paths).await
}

/// Finds all unique workspace-relative package crate directories enclosing `paths` in `root` over a host [`Vault`].
///
/// Returned directories are sorted deterministically and only include directories whose `Cargo.toml` declares
/// `[package]`. When no subdirectory manifest encloses `paths`, checks whether the tree root itself declares
/// `[package]` and returns `vec![Str::empty()]` when it does.
///
/// # Errors
///
/// When reading trees or manifest blobs from `vault` fails.
#[cfg(feature = "vault")]
pub async fn find_edited_crate_dirs_in_vault(
    vault: &dyn Vault,
    root: Ref<Tree>,
    paths: &[TreePath],
) -> Result<Vec<Str>, FaultError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut source = VaultSource::new(vault, root);
    let crates = find_enclosing_crates(&mut source, paths).await?;
    if !crates.is_empty() {
        return Ok(crates.into_keys().collect());
    }
    let root_dir = Str::empty();
    let root_manifests = read_manifests_batch(&mut source, core::slice::from_ref(&root_dir)).await?;
    if root_manifests.get(&root_dir).is_some_and(|manifest| manifest.has_package) {
        return Ok(vec![root_dir]);
    }

    Ok(Vec::new())
}

/// Returns whether `dir` inside `root` contains a `Cargo.toml` declaring `[package]` over a host [`Vault`].
///
/// # Errors
///
/// When reading trees or manifest blobs from `vault` fails.
#[cfg(feature = "vault")]
pub async fn dir_has_package_manifest_in_vault(
    vault: &dyn Vault,
    root: Ref<Tree>,
    dir: &str,
) -> Result<bool, FaultError> {
    let trimmed = dir.trim().trim_matches('/');
    let normalized = if trimmed == "." {
        Str::empty()
    } else {
        Str::copy_str(trimmed)
    };
    let mut source = VaultSource::new(vault, root);
    let manifests = read_manifests_batch(&mut source, core::slice::from_ref(&normalized)).await?;

    Ok(manifests.get(&normalized).is_some_and(|manifest| manifest.has_package))
}

/// Enclosing Cargo workspace root discovered above an edited library crate.
enum WorkspaceRoot {
    /// Workspace root manifest found at `dir` (empty string when at the tree root).
    Found { dir: Str, manifest: ParsedManifest },
    /// No ancestor `Cargo.toml` declared `[workspace].members`.
    Absent,
}

/// Minimal batched read interface shared by [`EnvSource`] and [`VaultSource`].
trait ManifestSource {
    /// Root tree reference being inspected.
    fn root(&self) -> Ref<Tree>;

    /// Cached directory tree for `reference`, when already fetched.
    fn cached_tree(&self, reference: Ref<Tree>) -> Option<&Tree>;

    /// Fetches all `refs` not yet in the cache.
    async fn fetch_trees(&mut self, refs: &[Ref<Tree>]) -> Result<(), FaultError>;

    /// Fetches all `refs` and returns their blobs keyed by reference.
    async fn fetch_blobs(&mut self, refs: &[Ref<Blob>]) -> Result<BTreeMap<Ref<Blob>, Blob>, FaultError>;
}

/// [`ManifestSource`] backed by a program [`Env`], using batched `read_all` round trips.
struct EnvSource<'env, M: ProgramMode> {
    env: &'env mut Env<M>,
    root: Ref<Tree>,
    fetched: Fetched,
    blobs: BTreeMap<Ref<Blob>, Blob>,
}

impl<'env, M: ProgramMode> EnvSource<'env, M> {
    fn new(env: &'env mut Env<M>, root: Ref<Tree>) -> Self {
        Self { env, root, fetched: Fetched::new(), blobs: BTreeMap::new() }
    }
}

impl<M: ProgramMode> ManifestSource for EnvSource<'_, M> {
    fn root(&self) -> Ref<Tree> {
        self.root
    }

    fn cached_tree(&self, reference: Ref<Tree>) -> Option<&Tree> {
        self.fetched.get(reference)
    }

    async fn fetch_trees(&mut self, refs: &[Ref<Tree>]) -> Result<(), FaultError> {
        self.fetched.fetch_all(self.env, refs.iter().copied()).await
    }

    async fn fetch_blobs(&mut self, refs: &[Ref<Blob>]) -> Result<BTreeMap<Ref<Blob>, Blob>, FaultError> {
        let mut unread: Vec<Ref<Blob>> =
            refs.iter().copied().filter(|reference| !self.blobs.contains_key(reference)).collect();
        unread.sort_unstable();
        unread.dedup();
        if !unread.is_empty() {
            let loaded = self.env.read_all(&unread).await;
            for (reference, blob) in unread.into_iter().zip(loaded) {
                self.blobs.insert(reference, blob?);
            }
        }

        let mut out = BTreeMap::new();
        for reference in refs {
            if let Some(blob) = self.blobs.get(reference) {
                out.insert(*reference, blob.clone());
            }
        }

        Ok(out)
    }
}

/// [`ManifestSource`] backed by a host [`Vault`].
#[cfg(feature = "vault")]
struct VaultSource<'vault> {
    vault: &'vault dyn Vault,
    root: Ref<Tree>,
    trees: BTreeMap<Ref<Tree>, Tree>,
    blobs: BTreeMap<Ref<Blob>, Blob>,
}

#[cfg(feature = "vault")]
impl<'vault> VaultSource<'vault> {
    const fn new(vault: &'vault dyn Vault, root: Ref<Tree>) -> Self {
        Self { vault, root, trees: BTreeMap::new(), blobs: BTreeMap::new() }
    }
}

#[cfg(feature = "vault")]
impl ManifestSource for VaultSource<'_> {
    fn root(&self) -> Ref<Tree> {
        self.root
    }

    fn cached_tree(&self, reference: Ref<Tree>) -> Option<&Tree> {
        self.trees.get(&reference)
    }

    async fn fetch_trees(&mut self, refs: &[Ref<Tree>]) -> Result<(), FaultError> {
        for &reference in refs {
            if self.trees.contains_key(&reference) {
                continue;
            }
            let found = self
                .vault
                .read_artifact(reference.digest())
                .await
                .map_err(|_| FaultError::new(text!("vault read error for {}", reference.digest())))?;
            let tree: Tree = decode_vault_entry(reference.digest(), found)?;
            self.trees.insert(reference, tree);
        }

        Ok(())
    }

    async fn fetch_blobs(&mut self, refs: &[Ref<Blob>]) -> Result<BTreeMap<Ref<Blob>, Blob>, FaultError> {
        for &reference in refs {
            if self.blobs.contains_key(&reference) {
                continue;
            }
            let found = self
                .vault
                .read_artifact(reference.digest())
                .await
                .map_err(|_| FaultError::new(text!("vault read error for {}", reference.digest())))?;
            let blob: Blob = decode_vault_entry(reference.digest(), found)?;
            self.blobs.insert(reference, blob);
        }

        let mut out = BTreeMap::new();
        for reference in refs {
            if let Some(blob) = self.blobs.get(reference) {
                out.insert(*reference, blob.clone());
            }
        }

        Ok(out)
    }
}

/// Decodes one framed artifact returned by a host [`Vault`].
#[cfg(feature = "vault")]
fn decode_vault_entry<T: Kind + Plain>(digest: Digest, found: Found<Stored>) -> Result<T, FaultError> {
    let stored = match found {
        Found::Found(stored) => stored,
        Found::Missing => return Err(FaultError::new(text!("missing artifact {digest} in vault"))),
    };
    let payload = verify_framed(&stored.framed, digest, T::KEY, KindId::of::<T>())
        .map_err(|_| FaultError::new(text!("corrupt or mismatched artifact {digest} in vault")))?;

    from_bytes::<T>(payload, &mut Budget::new(VAULT_DECODE_BUDGET_BYTES))
        .map_err(|error| FaultError::new(text!("failed to decode vault artifact {digest}: {error}")))
}

/// Shared resolution driver running over either [`EnvSource`] or [`VaultSource`].
async fn resolve_with_source<S: ManifestSource>(
    source: &mut S,
    paths: &[TreePath],
) -> Result<GuestTargetResolution, FaultError> {
    if paths.is_empty() {
        return Ok(GuestTargetResolution::NoCrateFound);
    }

    let edited_crates = find_enclosing_crates(source, paths).await?;
    if edited_crates.is_empty() {
        return Ok(GuestTargetResolution::NoCrateFound);
    }

    let mut direct_cdylibs = Vec::new();
    let mut edited_libs = Vec::new();
    for (dir, manifest) in &edited_crates {
        if manifest.is_cdylib {
            direct_cdylibs.push(dir.clone());
        } else {
            edited_libs.push(dir.clone());
        }
    }

    if direct_cdylibs.len() == 1 {
        return Ok(GuestTargetResolution::Direct(direct_cdylibs.remove(0)));
    }
    if direct_cdylibs.len() > 1 {
        let edited = direct_cdylibs[0].clone();
        return Ok(GuestTargetResolution::Ambiguous { edited, candidates: direct_cdylibs });
    }

    let primary_edited = edited_libs[0].clone();
    let WorkspaceRoot::Found { dir: ws_dir, manifest: ws_manifest } =
        find_enclosing_workspace(source, primary_edited.as_str()).await?
    else {
        return Ok(GuestTargetResolution::NoDownstreamGuest { edited: primary_edited });
    };

    let member_dirs = expand_workspace_members(
        source,
        ws_dir.as_str(),
        &ws_manifest.workspace_members,
        &ws_manifest.workspace_exclude,
    )
    .await?;
    let member_manifests = read_manifests_batch(source, &member_dirs).await?;
    let guest_reach = compute_guest_reachability(ws_dir.as_str(), &ws_manifest.workspace_deps, &member_manifests);

    Ok(select_downstream_resolution(&edited_libs, &guest_reach))
}

/// Finds all unique enclosing package crates (`[package]` manifests strictly below tree root) for `paths`.
async fn find_enclosing_crates<S: ManifestSource>(
    source: &mut S,
    paths: &[TreePath],
) -> Result<BTreeMap<Str, ParsedManifest>, FaultError> {
    let mut candidate_dirs = BTreeSet::new();
    for path in paths {
        let mut cursor = path.parent();
        while let Some(dir) = cursor {
            candidate_dirs.insert(Str::copy_str(dir.as_str()));
            cursor = dir.parent();
        }
    }

    let dirs: Vec<Str> = candidate_dirs.into_iter().collect();
    let manifests = read_manifests_batch(source, &dirs).await?;

    let mut enclosing = BTreeMap::new();
    for path in paths {
        let mut cursor = path.parent();
        while let Some(dir) = cursor {
            let key = Str::copy_str(dir.as_str());
            if let Some(manifest) = manifests.get(&key) {
                if manifest.has_package {
                    enclosing.entry(key).or_insert_with(|| manifest.clone());
                    break;
                }
            }
            cursor = dir.parent();
        }
    }

    Ok(enclosing)
}

/// Walks upward from `crate_dir`'s parent through tree root to find the nearest manifest declaring `[workspace].members`.
async fn find_enclosing_workspace<S: ManifestSource>(
    source: &mut S,
    crate_dir: &str,
) -> Result<WorkspaceRoot, FaultError> {
    let mut ancestors = Vec::new();
    let mut current = crate_dir;
    while let Some((parent, _)) = current.rsplit_once('/') {
        ancestors.push(Str::copy_str(parent));
        current = parent;
    }
    ancestors.push(Str::empty());

    let manifests = read_manifests_batch(source, &ancestors).await?;
    for dir in ancestors {
        if let Some(manifest) = manifests.get(&dir) {
            if !manifest.workspace_members.is_empty() {
                return Ok(WorkspaceRoot::Found { dir, manifest: manifest.clone() });
            }
        }
    }

    Ok(WorkspaceRoot::Absent)
}

/// Expands `[workspace].members` entries (literal paths and segment globs) relative to `ws_dir`, filtering `exclude`.
async fn expand_workspace_members<S: ManifestSource>(
    source: &mut S,
    ws_dir: &str,
    members: &[Str],
    exclude: &[Str],
) -> Result<Vec<Str>, FaultError> {
    let mut resolved = BTreeSet::new();
    let mut glob_patterns = Vec::new();

    for member in members {
        let trimmed = member.as_str().trim().trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        if has_glob_meta(trimmed) {
            glob_patterns.push(trimmed);
            continue;
        }
        if let RelativePath::Resolved(dir) = resolve_relative_path(ws_dir, trimmed) {
            if !dir.is_empty() {
                resolved.insert(dir);
            }
        }
    }

    for pattern in glob_patterns {
        let expanded = expand_glob_pattern(source, ws_dir, pattern).await?;
        for dir in expanded {
            resolved.insert(dir);
        }
    }

    let excluded_patterns = normalize_excludes(ws_dir, exclude);
    let out: Vec<Str> = resolved.into_iter().filter(|dir| !is_excluded(dir.as_str(), &excluded_patterns)).collect();

    Ok(out)
}

/// Expands a single glob workspace member pattern (such as `crates/*`) against directory entries in `source`.
async fn expand_glob_pattern<S: ManifestSource>(
    source: &mut S,
    ws_dir: &str,
    pattern: &str,
) -> Result<Vec<Str>, FaultError> {
    let ws_str = Str::copy_str(ws_dir);
    fetch_dir_paths(source, core::slice::from_ref(&ws_str)).await?;
    let Some(start_tree) = lookup_dir_tree(source, ws_dir) else {
        return Ok(Vec::new());
    };

    let mut frontier: Vec<(Str, Ref<Tree>)> = vec![(ws_str, start_tree)];
    for segment in pattern.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        let mut next_frontier = Vec::new();
        let mut to_fetch = Vec::new();

        for (prefix, tree_ref) in frontier {
            let Some(tree) = source.cached_tree(tree_ref) else {
                continue;
            };
            if has_glob_meta(segment) {
                for (name, node) in &tree.entries {
                    let Some(child_tree) = node.readable_tree() else {
                        continue;
                    };
                    if !matches_glob(segment, name.as_str()) {
                        continue;
                    }
                    let child_path = join_dir_segment(prefix.as_str(), name.as_str());
                    to_fetch.push(child_tree);
                    next_frontier.push((child_path, child_tree));
                }
            } else if let Some(child_tree) = tree.get(segment).and_then(Node::readable_tree) {
                let child_path = join_dir_segment(prefix.as_str(), segment);
                to_fetch.push(child_tree);
                next_frontier.push((child_path, child_tree));
            }
        }

        if !to_fetch.is_empty() {
            source.fetch_trees(&to_fetch).await?;
        }
        frontier = next_frontier;
    }

    Ok(frontier.into_iter().map(|(dir, _)| dir).filter(|dir| !dir.is_empty()).collect())
}

/// Normalizes `[workspace].exclude` entries relative to `ws_dir`.
fn normalize_excludes(ws_dir: &str, exclude: &[Str]) -> Vec<Str> {
    let mut out = Vec::new();
    for entry in exclude {
        let trimmed = entry.as_str().trim().trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        if has_glob_meta(trimmed) {
            out.push(join_dir_segment(ws_dir, trimmed));
        } else if let RelativePath::Resolved(dir) = resolve_relative_path(ws_dir, trimmed) {
            if !dir.is_empty() {
                out.push(dir);
            }
        }
    }

    out
}

/// Whether `dir` matches any entry of `excluded` (exact path, descendant path, or glob match).
fn is_excluded(dir: &str, excluded: &[Str]) -> bool {
    for pattern in excluded {
        let pat = pattern.as_str();
        if has_glob_meta(pat) {
            if matches_glob(pat, dir) {
                return true;
            }
        } else if dir == pat {
            return true;
        } else if let Some(rest) = dir.strip_prefix(pat) {
            if rest.starts_with('/') {
                return true;
            }
        }
    }

    false
}

/// Whether `segment` contains glob wildcard syntax.
fn has_glob_meta(segment: &str) -> bool {
    segment.contains('*') || segment.contains('?') || segment.contains('[')
}

/// Joins a tree-relative directory prefix and one child segment.
fn join_dir_segment(prefix: &str, segment: &str) -> Str {
    if prefix.is_empty() {
        Str::copy_str(segment)
    } else {
        text!("{prefix}/{segment}")
    }
}

/// Batch-fetches directory trees along all `dirs` level by level so WASM programs need only one round trip per depth.
async fn fetch_dir_paths<S: ManifestSource>(source: &mut S, dirs: &[Str]) -> Result<(), FaultError> {
    let root = source.root();
    source.fetch_trees(&[root]).await?;

    let segmented: Vec<Vec<&str>> =
        dirs.iter().map(|dir| dir.as_str().split('/').filter(|seg| !seg.is_empty()).collect()).collect();
    let max_depth = segmented.iter().map(Vec::len).max().unwrap_or(0);

    for depth in 0..max_depth {
        let mut next_level = Vec::new();
        for segments in &segmented {
            if depth >= segments.len() {
                continue;
            }
            let Some(parent_ref) = walk_cached_prefix(source, &segments[..depth]) else {
                continue;
            };
            let Some(parent_tree) = source.cached_tree(parent_ref) else {
                continue;
            };
            if let Some(child_tree) = parent_tree.get(segments[depth]).and_then(Node::readable_tree) {
                next_level.push(child_tree);
            }
        }
        if !next_level.is_empty() {
            source.fetch_trees(&next_level).await?;
        }
    }

    Ok(())
}

/// Walks `segments` through already-cached trees starting from `source.root()`.
fn walk_cached_prefix<S: ManifestSource>(source: &S, segments: &[&str]) -> Option<Ref<Tree>> {
    let mut current = source.root();
    for segment in segments {
        let tree = source.cached_tree(current)?;
        current = tree.get(segment).and_then(Node::readable_tree)?;
    }

    Some(current)
}

/// Looks up the cached directory tree for `dir` (empty string for tree root).
fn lookup_dir_tree<S: ManifestSource>(source: &S, dir: &str) -> Option<Ref<Tree>> {
    let segments: Vec<&str> = dir.split('/').filter(|seg| !seg.is_empty()).collect();

    walk_cached_prefix(source, &segments)
}

/// Batch-reads and parses `Cargo.toml` for every directory in `dirs` that holds one.
async fn read_manifests_batch<S: ManifestSource>(
    source: &mut S,
    dirs: &[Str],
) -> Result<BTreeMap<Str, ParsedManifest>, FaultError> {
    if dirs.is_empty() {
        return Ok(BTreeMap::new());
    }

    fetch_dir_paths(source, dirs).await?;

    let mut dir_to_blob = Vec::new();
    let mut blob_refs = Vec::new();
    for dir in dirs {
        let Some(tree_ref) = lookup_dir_tree(source, dir.as_str()) else {
            continue;
        };
        let Some(tree) = source.cached_tree(tree_ref) else {
            continue;
        };
        let Some(node) = tree.get(MANIFEST_NAME) else {
            continue;
        };
        let Some(blob_ref) = readable_blob(node) else {
            continue;
        };
        dir_to_blob.push((dir.clone(), blob_ref));
        blob_refs.push(blob_ref);
    }

    if blob_refs.is_empty() {
        return Ok(BTreeMap::new());
    }

    let blobs = source.fetch_blobs(&blob_refs).await?;
    let mut parsed = BTreeMap::new();
    for (dir, blob_ref) in dir_to_blob {
        let Some(blob) = blobs.get(&blob_ref) else {
            continue;
        };
        let Some(content) = text_blob(blob) else {
            continue;
        };
        parsed.insert(dir, parse_manifest(content));
    }

    Ok(parsed)
}

/// Extracts a readable blob reference from regular files, executables, and blob links.
const fn readable_blob(node: &Node) -> Option<Ref<Blob>> {
    match node {
        Node::File(blob) | Node::Executable(blob) => Some(*blob),
        Node::Link(link) => match link.target {
            LinkTarget::Blob(blob) => Some(blob),
            LinkTarget::Tree(_) => None,
        },
        Node::Directory(_) | Node::Symlink(_) => None,
    }
}

/// Computes, for every workspace `cdylib` member, the set of workspace crate directories transitively compiled when
/// building that guest with its default features.
fn compute_guest_reachability(
    ws_dir: &str,
    ws_deps: &BTreeMap<Str, WorkspaceDep>,
    manifests: &BTreeMap<Str, ParsedManifest>,
) -> BTreeMap<Str, BTreeSet<Str>> {
    let mut guest_reach = BTreeMap::new();
    for (member_dir, manifest) in manifests {
        if !manifest.is_cdylib {
            continue;
        }
        let reachable = reachable_crates_for_guest(member_dir, ws_dir, ws_deps, manifests);
        guest_reach.insert(member_dir.clone(), reachable);
    }

    guest_reach
}

/// Worklist item while propagating active features from a `cdylib` guest through local workspace dependencies.
struct FeatureVisit {
    crate_dir: Str,
    enable_default: bool,
    extra_features: Vec<Str>,
}

/// Returns all workspace crate directories reachable from `guest_dir` under `PlanMode::Guest` default feature rules.
fn reachable_crates_for_guest(
    guest_dir: &Str,
    ws_dir: &str,
    ws_deps: &BTreeMap<Str, WorkspaceDep>,
    manifests: &BTreeMap<Str, ParsedManifest>,
) -> BTreeSet<Str> {
    let mut visited_crates = BTreeSet::new();
    let mut active_features: BTreeMap<Str, BTreeSet<Str>> = BTreeMap::new();
    let mut enabled_optional_deps: BTreeMap<Str, BTreeSet<Str>> = BTreeMap::new();
    let mut queue =
        vec![FeatureVisit { crate_dir: guest_dir.clone(), enable_default: true, extra_features: Vec::new() }];
    visited_crates.insert(guest_dir.clone());

    while let Some(visit) = queue.pop() {
        let Some(manifest) = manifests.get(&visit.crate_dir) else {
            continue;
        };
        let dep_extra = expand_crate_features(
            &visit,
            manifest,
            active_features.entry(visit.crate_dir.clone()).or_default(),
            enabled_optional_deps.entry(visit.crate_dir.clone()).or_default(),
        );
        let active_opt = enabled_optional_deps.get(&visit.crate_dir);

        for (dep_name, dep) in &manifest.deps {
            if dep.optional && !active_opt.is_some_and(|set| set.contains(dep_name)) {
                continue;
            }
            let Some((target_dir, dep_default_features)) =
                resolve_dep_target(visit.crate_dir.as_str(), ws_dir, ws_deps, dep)
            else {
                continue;
            };

            let is_new = visited_crates.insert(target_dir.clone());
            let mut requested = dep.features.clone();
            if let Some(propagated) = dep_extra.get(dep_name) {
                for feat in propagated {
                    if !requested.contains(feat) {
                        requested.push(feat.clone());
                    }
                }
            }

            let target_active = active_features.entry(target_dir.clone()).or_default();
            let unseen_features: Vec<Str> =
                requested.into_iter().filter(|feat| !target_active.contains(feat)).collect();
            let target_has_default = manifests.get(&target_dir).is_some_and(|m| m.features.contains_key("default"));
            let needs_default = dep_default_features && target_has_default && !target_active.contains("default");

            if is_new || !unseen_features.is_empty() || needs_default {
                queue.push(FeatureVisit {
                    crate_dir: target_dir,
                    enable_default: dep_default_features,
                    extra_features: unseen_features,
                });
            }
        }
    }

    visited_crates
}

/// Expands newly activated features on one crate, recording enabled optional deps and returning `dep/feature` forwards.
fn expand_crate_features(
    visit: &FeatureVisit,
    manifest: &ParsedManifest,
    active_features: &mut BTreeSet<Str>,
    enabled_optional: &mut BTreeSet<Str>,
) -> BTreeMap<Str, Vec<Str>> {
    let mut dep_extra: BTreeMap<Str, Vec<Str>> = BTreeMap::new();
    let mut work: Vec<Str> = visit.extra_features.clone();
    if visit.enable_default && manifest.features.contains_key("default") && !active_features.contains("default") {
        work.push(Str::from_static("default"));
    }

    while let Some(feat) = work.pop() {
        if !active_features.insert(feat.clone()) {
            continue;
        }
        let Some(items) = manifest.features.get(&feat) else {
            if manifest.deps.contains_key(&feat) {
                enabled_optional.insert(feat);
            }
            continue;
        };

        for item in items {
            let entry = item.as_str();
            if let Some(dep_name) = entry.strip_prefix("dep:") {
                enabled_optional.insert(Str::copy_str(dep_name));
                continue;
            }
            if let Some((raw_dep, dep_feat)) = entry.split_once('/') {
                let (dep_name, weak) = match raw_dep.strip_suffix('?') {
                    Some(stripped) => (stripped, true),
                    None => (raw_dep, false),
                };
                let dep_key = Str::copy_str(dep_name);
                if !weak && manifest.deps.contains_key(&dep_key) {
                    enabled_optional.insert(dep_key.clone());
                }
                dep_extra.entry(dep_key).or_default().push(Str::copy_str(dep_feat));
                continue;
            }
            if manifest.deps.contains_key(item) {
                enabled_optional.insert(item.clone());
            }
            if manifest.features.contains_key(item) {
                work.push(item.clone());
            }
        }
    }

    dep_extra
}

/// Resolves a crate dependency's target directory and effective `default_features` flag.
fn resolve_dep_target(
    crate_dir: &str,
    ws_dir: &str,
    ws_deps: &BTreeMap<Str, WorkspaceDep>,
    dep: &CrateDepSpec,
) -> Option<(Str, bool)> {
    match &dep.source {
        DepSource::External => None,
        DepSource::Path(rel) => match resolve_relative_path(crate_dir, rel.as_str()) {
            RelativePath::Resolved(dir) if !dir.is_empty() => Some((dir, dep.default_features)),
            RelativePath::Resolved(_) | RelativePath::EscapesRoot => None,
        },
        DepSource::Workspace(key) => {
            let ws_entry = ws_deps.get(key).or_else(|| match &dep.package {
                DepPackage::Renamed(pkg) => ws_deps.get(pkg),
                DepPackage::Inherited => None,
            })?;
            if ws_entry.path.is_empty() {
                return None;
            }
            let effective_default = dep.default_features && ws_entry.default_features;
            match resolve_relative_path(ws_dir, ws_entry.path.as_str()) {
                RelativePath::Resolved(dir) if !dir.is_empty() => Some((dir, effective_default)),
                RelativePath::Resolved(_) | RelativePath::EscapesRoot => None,
            }
        }
    }
}

/// Selects the downstream `cdylib` target(s) for one or more edited library crates.
fn select_downstream_resolution(
    edited_libs: &[Str],
    guest_reach: &BTreeMap<Str, BTreeSet<Str>>,
) -> GuestTargetResolution {
    let primary = edited_libs[0].clone();
    let intersection: Vec<Str> = guest_reach
        .iter()
        .filter(|(_, reachable)| edited_libs.iter().all(|lib| reachable.contains(lib)))
        .map(|(guest, _)| guest.clone())
        .collect();

    let candidates = if intersection.is_empty() {
        guest_reach
            .iter()
            .filter(|(_, reachable)| edited_libs.iter().any(|lib| reachable.contains(lib)))
            .map(|(guest, _)| guest.clone())
            .collect()
    } else {
        intersection
    };

    match candidates.len() {
        0 => GuestTargetResolution::NoDownstreamGuest { edited: primary },
        1 => GuestTargetResolution::ResolvedDownstream { edited: primary, target: candidates[0].clone() },
        _ => GuestTargetResolution::Ambiguous { edited: primary, candidates },
    }
}

/// Formats sorted crate directory candidates as a comma-separated list.
fn join_str_list(items: &[Str]) -> Str {
    let mut out = String::new();
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str(item.as_str());
    }

    Str::from_owned(out)
}
