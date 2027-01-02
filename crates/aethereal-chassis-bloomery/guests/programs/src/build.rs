//! Bloomery's build tools (ADR-0071): `plan_crate_graph`, which reads a crate's manifests from a tree and answers the
//! crate graph that builds it as a guest, `request_build`, which journals a [`BuildRequested`] of a crate graph over a
//! tree with the seeded Sabi toolchain and base layer, `build_status`, which reads Bloomery's `BuildView`, and
//! `publish_build`, which deploys a commit: the modules its completed builds linked are published as one group, live,
//! and only then does `engine/deployed` move to it (ADR-0054). Each is the engine's own tool, which Bloomery's runtime
//! serves over the journal and the reactors, and is offered to the desk's agent as a program that calls it through the
//! engine's tools effect, as [`ManageBoardProgram`](crate::ManageBoardProgram) is.
//!
//! [`BuildRequested`]: aethereal_bloomery_build::BuildRequested

use crate::branch::{CommitWorkspace, ListBranches, WorkspaceCommitted};
use crate::deploy::cap_diagnostics;
use aethereal_bloomery_build::{BuildGraph, BuildStatus as SabiBuildStatus};
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest, ToolCallError};
use aethereal_bloomery_journal::{Blob, Ref, Seq, Symbol};
use aethereal_bloomery_program::{Env, FaultError, Sampled, program};
use aethereal_bloomery_tree::programs::{
    EntryKind, FileEdit, GuestTargetResolution, diff_trees_in, find_enclosing_crate_dir, resolve_guest_crate_dir,
};
use aethereal_bloomery_tree::{Commit, Name, Tree, TreePath};
use aethereal_bloomery_views::{BranchSnapshot, BuildQuery, BuildSnapshot, MAIN_SOURCE, OwnedBranch};
use aethereal_data::{KindName, Plain, Str, text};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// What kind of target `plan_crate_graph` plans for a crate.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.plan_mode")]
pub enum PlanMode {
    /// A guest `cdylib` module compiled with `aethereal_guest` and default features.
    #[default]
    Guest,
    /// The crate's library unit tests (`rustc --test` over `[lib].path` / `src/lib.rs`) with target-only `wasm32`
    /// `[dev-dependencies]`.
    UnitTests,
    /// One integration test (`tests/<name>.rs` or `tests/<name>/main.rs`) compiled with `rustc --test` against the
    /// crate's own library (`rlib`) and target-only `wasm32` `[dev-dependencies]`.
    IntegrationTest(Name),
}

/// The input of `plan_crate_graph`: plan the build of the crate at `crate_dir` of `tree`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.build_tools.plan_crate_graph")]
#[tool(
    output = BuildGraph,
    doc = "Plans the crate graph that builds the crate at `crate_dir` of `tree` as a guest module (`Guest`), library \
           unit-test module (`UnitTests`), or integration-test module (`IntegrationTest`), ready to pass to \
           `request_build` as its `graph`. Each dependency a `wasm32-unknown-unknown` build takes (plus target-only \
           `wasm32`-compatible `[dev-dependencies]` for test modes) is resolved against the base layer: an unmodified \
           crate of `prebuilt_crates` is `Prebuilt`, while any prebuilt workspace crate modified relative to the base \
           layer (and its transitive reverse dependents) or any path dependency the base layer does not hold is \
           automatically compiled from the tree as a `Workspace` crate of the graph, with the features its dependents \
           turn on. Refused, naming it, for a dependency neither the base layer nor the tree gives, or one the base \
           layer holds several versions of. Read only.",
)]
pub struct PlanCrateGraph {
    /// The tree the crate's manifests and sources are read from.
    pub tree: Ref<Tree>,
    /// The crate's directory in the tree, holding its `Cargo.toml`: `crates/aethereal-chassis-bloomery/guests/backdrop`
    /// for `VoidBackdrop`, `crates/aethereal-chassis-bloomery/guests/desk` for `Desk`.
    pub crate_dir: Str,
    /// What kind of build target to plan (`Guest`, `UnitTests`, or `IntegrationTest(name)`).
    pub mode: PlanMode,
}

/// The input of `request_build`: build `graph`'s target from `tree`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.build_tools.request_build")]
#[tool(
    output = BuildQueued,
    doc = "Requests a Sabi build of `graph`'s target, a `cdylib`, from the crates' sources in `tree`, with the Sabi \
           toolchain and base layer Bloomery has seeded. `plan_crate_graph` answers the graph of a crate's directory \
           ready to pass here. Answers the `build` it queued, which `build_status` reads: builds run one at a time, in \
           the order requested, each step taken from the journal when it ran before. Deploy a completed build with \
           `publish_build`, targeting the commit of the tree it was built from (`commit_workspace` commits the \
           workspace first).",
)]
pub struct RequestBuild {
    /// The tree the crates' sources are read from: each crate's `source_root` is a directory of it.
    pub tree: Ref<Tree>,
    /// The crates, and the one linked: a `cdylib`.
    pub graph: BuildGraph,
}

/// What `request_build` answers: the build it requested, named by the position of its request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_queued")]
pub struct BuildQueued {
    /// The position of the [`BuildRequested`](aethereal_bloomery_build::BuildRequested), which `build_status` names
    /// the build by.
    pub build: Seq,
}

/// The input of `build_status`: what to read of Bloomery's builds.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.build_tools.build_status")]
#[tool(
    output = BuildSnapshot,
    doc = "Reads Bloomery's Sabi builds: the seeded toolchain and base layer, with the names of the standard library's \
           crates and of the prebuilt crates it holds (`prebuilt_crates`, what a crate may depend on as `Prebuilt`; a \
           name listed twice is two versions, which a dependency cannot name, though crates built against them use \
           them); what is deployed (`engine/deployed`'s commit and tree, the builds and kinds its deploy published, \
           and whether it is `engine/main`); the `active` build, the `queued` ones, and those `ended`, latest first; \
           or chosen builds by their positions. Each holds its request, the tree it builds among it, how many steps it \
           completed, each step that failed, and how it stands: running, completed with its module's `.wasm` and \
           diagnostics, or failed with the crate it failed on and its diagnostics. Read only.",
)]
pub struct BuildStatus {
    /// The builds asked about: an overview, or one build.
    pub query: BuildQuery,
}

/// `request_build`, offered to an agent as a program: it calls the engine's tool, which journals the request.
#[program(
    name = "bloomery.build.request_build",
    effects = CallToolRequest,
    doc = RequestBuild::DOC,
    as = RequestBuildProgram,
)]
pub async fn request_build(input: &RequestBuild, env: &mut Env<_>) -> Result<BuildQueued, FaultError> {
    Ok(env.call_typed(input).await?)
}

/// The input of `wait_for_build`: block until `build` completes or fails, or `timeout_millis` elapses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.build_tools.wait_for_build")]
#[tool(
    output = BuildSnapshot,
    doc = "Waits for a Sabi build requested by `request_build` to complete or fail, returning its `BuildSnapshot` as \
           soon as it settles (with its linked module's `.wasm` or failure diagnostics) without polling across turns. \
           Returns early with the current `Running` snapshot if `timeout_millis` (default `120_000`, max `240_000`) \
           elapses first. Read only.",
)]
pub struct WaitForBuild {
    /// The build to wait on, by the position of its request as `request_build` answered it.
    pub build: Seq,
    /// Maximum milliseconds to wait before returning the build's current status (`1..=240_000`; defaults to `120_000`).
    pub timeout_millis: Option<u32>,
}

/// `wait_for_build`, offered to an agent as a program: it calls the engine's tool, which holds the reply until the
/// build completes, fails, or times out.
#[program(
    name = "bloomery.build.wait_for_build",
    effects = CallToolRequest,
    doc = WaitForBuild::DOC,
    as = WaitForBuildProgram,
)]
pub async fn wait_for_build(input: &WaitForBuild, env: &mut Env<_>) -> Result<BuildSnapshot, FaultError> {
    Ok(env.call_typed(input).await?)
}

/// `build_status`, offered to an agent as a program: it calls the engine's tool, which asks `BuildView`.
#[program(
    name = "bloomery.build.build_status",
    effects = CallToolRequest,
    doc = BuildStatus::DOC,
    as = BuildStatusProgram,
)]
pub async fn build_status(input: &BuildStatus, env: &mut Env<_>) -> Result<BuildSnapshot, FaultError> {
    Ok(env.call_typed(input).await?)
}

/// Which commit a deploy makes live: a source head, read as the commit it points at, or a commit named outright.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.deploy_target")]
pub enum DeployTarget {
    /// The commit a source head points at: `engine/main`, `engine/upstream`, `engine/deployed`, or `branch/<name>`.
    Head(Str),
    /// A commit, an earlier one among them, to snap back to it.
    Commit(Ref<Commit>),
}

/// The input of `publish_build`: deploy `target`, the code of every build of `builds` going live as one.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.build_tools.publish_build")]
#[tool(
    output = BuildPublished,
    doc = "Deploys a commit: the modules of `builds`, each a completed build compiled from the commit's tree, are \
           published as one group, the head of every actor kind they make, the live actors of those kinds moving onto \
           them, and only then does `engine/deployed` move to the commit (and `engine/main` with it when `promote` is \
           set). `target` is a source head (`engine/main`, `branch/<name>`) or a commit: deploying a feature branch \
           previews it live without touching `engine/main`, and deploying `engine/main`'s builds again snaps back to \
           it. With no `builds`, a commit of the release's own tree (`engine/upstream`) deploys the release's own \
           screen modules at once, nothing built: an instant rollback to what shipped. Refused, with nothing moved, \
           for no `builds` and a commit of any other tree; for a build unknown, queued, running, failed, or compiled \
           from another tree than the commit's; for `promote` when the commit's history does not hold `engine/main`'s \
           (merge `engine/main` into the branch first); and for any module the library refuses: one the engine does \
           not run, one that makes no actor kind, or one that drops kinds live actors outside the group rely on, each \
           named.",
)]
pub struct PublishBuild {
    /// The commit deployed: each build must have been compiled from its tree.
    pub target: DeployTarget,
    /// The builds whose modules are published, by the positions of their requests, as `request_build` answered them:
    /// each one completed. None deploys the release's own modules, which only a commit of the release's tree, as
    /// `engine/upstream` is, may: a rollback to what shipped, with nothing built.
    pub builds: Vec<Seq>,
    /// Whether `engine/main` moves to the commit too, with `engine/deployed`: refused unless the commit's history
    /// holds `engine/main`'s, so a promotion never drops a commit of it.
    pub promote: bool,
}

/// What `publish_build` answers: the commit deployed, and each kind whose head its builds' modules now are.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_published")]
pub struct BuildPublished {
    /// The commit `engine/deployed` now points at.
    pub commit: Ref<Commit>,
    /// Its tree, which every build was compiled from.
    pub tree: Ref<Tree>,
    /// The builds whose modules were published: none for a rollback to the release's own.
    pub builds: Vec<Seq>,
    /// Each module's `.wasm`, as the journal keeps it: each build's in the order of `builds`, or the release's screens'.
    pub modules: Vec<Ref<Blob>>,
    /// The number the engine gave the publish.
    pub publish: u64,
    /// Each kind the modules make, sorted, whose head they now are.
    pub kinds: Vec<KindName>,
    /// Whether `engine/main` moved to the commit too.
    pub promoted: bool,
}

/// Branch selection for [`BuildCrate`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_branch")]
pub enum BuildBranch {
    /// Commit and build on this agent's own bound branch.
    #[default]
    Owned,
    /// Commit and build on an explicit named branch symbol (still verified against `owned_branch`).
    Named(Str),
}

/// Crate directory target selection for [`BuildCrate`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_crate_target")]
pub enum BuildCrateTarget {
    /// Auto-infer the crate directory holding `Cargo.toml` from edited files or branch diff.
    #[default]
    AutoDetect,
    /// Build the crate at an explicit workspace-relative directory holding `Cargo.toml`.
    CrateDir(Str),
}

/// Sabi wait timeout for [`BuildCrate`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_timeout")]
pub enum BuildTimeout {
    /// Wait using the runtime default (`120_000` milliseconds).
    #[default]
    Default,
    /// Wait up to this many milliseconds (`1..=240_000`).
    Millis(u32),
}

/// Input of the general pure `build` program: applies inline `edits` (if non-empty), commits onto `branch`, checks
/// `Journal` (`BuildView`) for an existing passing `(tree, target)` build, and otherwise runs Sabi compilation and
/// waits for completion.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_crate")]
pub struct BuildCrate {
    /// Workspace tree to edit, commit, and compile (bound automatically to the session's workspace slot).
    pub tree: Ref<Tree>,
    /// Unforgeable actor branch ownership (bound automatically to `owned_branch`, hidden from the model).
    pub owned_branch: Ref<OwnedBranch>,
    /// Feature branch to commit onto (`"Owned"` or `{"Named": "branch/..."}`).
    pub branch: BuildBranch,
    /// Crate directory target (`"AutoDetect"` or `{"CrateDir": "crates/..."}`).
    pub crate_dir: BuildCrateTarget,
    /// Ordered file edits to apply before committing and building (pass `[]` for no inline edits).
    pub edits: Vec<FilePatch>,
    /// Maximum wait timeout for Sabi (`"Default"` or `{"Millis": 120000}`).
    pub timeout: BuildTimeout,
}

/// Outcome of the general pure `build` program.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_crate_outcome")]
pub enum BuildCrateOutcome {
    /// Crate compiled cleanly (or hit an existing passing `(tree, target)` build in `Journal` in `0`ms).
    Completed {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        target: Str,
        wasm: Ref<Blob>,
        cached: bool,
        cached_steps: u32,
        ran_steps: u32,
        diagnostics: Str,
    },
    /// Sabi compilation failed; inline edits remain in the workspace for retry.
    Failed {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        failed_crate: Str,
        detail: Str,
        diagnostics: Str,
    },
    /// Build target resolution, committing, planning, or queueing was refused before compilation started; any inline
    /// edits remain in `new_tree` (bound back to the workspace slot) so the caller never loses work.
    Refused {
        /// Human-readable reason the build was refused.
        detail: Str,
    },
    /// The build did not finish within `timeout_millis`.
    TimedOut { commit: Ref<Commit>, tree: Ref<Tree>, changed: bool, build: Seq },
}

/// Result of `build`: always returns `new_tree` (bound back to the workspace slot so retries preserve inline edits)
/// alongside `edits_applied`, resolved `crate_dir`, and the [`BuildCrateOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_crate_output")]
pub struct BuildCrateOutput {
    /// Workspace tree after applying any inline `edits` (bound back to the session's workspace slot).
    pub new_tree: Ref<Tree>,
    /// Number of files modified by inline `edits` in this call.
    pub edits_applied: u32,
    /// Resolved crate directory built by Sabi.
    pub crate_dir: Str,
    /// Compilation or cache-hit outcome.
    pub outcome: BuildCrateOutcome,
}

/// Apply inline `edits` (`[]` for none), commit onto `branch` (`Owned` or `Named`), and compile `crate_dir`
/// (`AutoDetect` or `CrateDir`) via Sabi with `timeout` (`Default` or `Millis`). Keyed by `(tree_hash, crate)` in
/// `Journal`: returns an immediate `cached: true` hit with the compiled `.wasm` blob when that exact tree and crate
/// already built cleanly (including after branch reverts), otherwise compiles and waits for completion. Never mutates
/// `engine/main` or enqueues a review patch. Examples:
/// `{"branch":"Owned","crate_dir":"AutoDetect","edits":[],"timeout":"Default"}`;
/// `{"branch":{"Named":"branch/desk-agent-1"},"crate_dir":{"CrateDir":"crates/guests/pong"},"edits":[],"timeout":{"Millis":120000}}`.
#[program(name = "bloomery.build.build", effects = CallToolRequest, as = BuildProgram)]
pub async fn build_crate(input: &BuildCrate, env: &mut Env<_>) -> Result<BuildCrateOutput, FaultError> {
    let owned = env.read(input.owned_branch).await?;
    let branch_str = match &input.branch {
        BuildBranch::Named(explicit) => match clean_non_empty(explicit) {
            Some(clean) => {
                let sym = Symbol::parse(clean.as_str())
                    .map_err(|error| FaultError::new(text!("invalid branch `{clean}`: {error}")))?;
                owned.check_write(sym).map_err(FaultError::new)?;
                clean
            }
            None => Str::copy_str(owned.branch.as_str()),
        },
        BuildBranch::Owned => Str::copy_str(owned.branch.as_str()),
    };

    let explicit_crate_dir = match &input.crate_dir {
        BuildCrateTarget::CrateDir(dir) => Some(dir),
        BuildCrateTarget::AutoDetect => None,
    };
    let pending_edits = input.edits.as_slice();
    let (current_tree, edits_applied) = apply_inline_edits(input.tree, pending_edits, env).await?;

    let crate_dir =
        match resolve_guest_crate_dir_after_edits(current_tree, pending_edits, explicit_crate_dir, owned, env).await {
            Ok(dir) => dir,
            Err(error) => {
                return Ok(refused_build_output(current_tree, edits_applied, Str::default(), error.detail().clone()));
            }
        };

    let commit_req = CommitWorkspace {
        branch: branch_str,
        tree: current_tree,
        message: text!("Build {}", crate_dir_leaf(&crate_dir)),
        owned_branch: Some(owned),
    };
    let committed: WorkspaceCommitted = match env.call_typed(&commit_req).await {
        Ok(committed) => committed,
        Err(ToolCallError::Refused(detail)) => {
            return Ok(refused_build_output(current_tree, edits_applied, crate_dir, detail));
        }
        Err(other) => return Err(other.into()),
    };

    let plan_req = PlanCrateGraph { tree: committed.tree, crate_dir: crate_dir.clone(), mode: PlanMode::Guest };
    let graph: BuildGraph = match env.call_typed(&plan_req).await {
        Ok(graph) => graph,
        Err(ToolCallError::Refused(detail)) => {
            return Ok(refused_build_output(current_tree, edits_applied, crate_dir, detail));
        }
        Err(other) => return Err(other.into()),
    };
    let target = graph.target.clone();

    let cache_query =
        BuildStatus { query: BuildQuery::CompletedForTree { tree: committed.tree, target: target.clone() } };
    let cached_snapshot: BuildSnapshot = match env.call_typed(&cache_query).await {
        Ok(snapshot) => snapshot,
        Err(ToolCallError::Refused(detail)) => {
            return Ok(refused_build_output(current_tree, edits_applied, crate_dir, detail));
        }
        Err(other) => return Err(other.into()),
    };
    if let Some(entry) = cached_snapshot.ended.into_iter().next_back() {
        match entry.record.status {
            SabiBuildStatus::Completed { wasm, cached_steps, ran_steps, diagnostics } => {
                return Ok(BuildCrateOutput {
                    new_tree: current_tree,
                    edits_applied,
                    crate_dir,
                    outcome: BuildCrateOutcome::Completed {
                        commit: committed.commit,
                        tree: committed.tree,
                        changed: committed.changed,
                        build: entry.build,
                        target,
                        wasm,
                        cached: true,
                        cached_steps,
                        ran_steps,
                        diagnostics: cap_diagnostics(diagnostics),
                    },
                });
            }
            SabiBuildStatus::Running | SabiBuildStatus::Failed { .. } => {}
        }
    }

    let build_req = RequestBuild { tree: committed.tree, graph };
    let build = match env.call_typed(&build_req).await {
        Ok(queued) => queued.build,
        Err(ToolCallError::Refused(detail)) => {
            return Ok(refused_build_output(current_tree, edits_applied, crate_dir, detail));
        }
        Err(other) => return Err(other.into()),
    };
    let timeout_millis = match input.timeout {
        BuildTimeout::Default => None,
        BuildTimeout::Millis(millis) => Some(millis),
    };
    let wait_req = WaitForBuild { build, timeout_millis };
    let snapshot: BuildSnapshot = match env.call_typed(&wait_req).await {
        Ok(snapshot) => snapshot,
        Err(ToolCallError::Refused(detail)) => {
            return Ok(refused_build_output(current_tree, edits_applied, crate_dir, detail));
        }
        Err(other) => return Err(other.into()),
    };

    let status = snapshot
        .ended
        .into_iter()
        .chain(snapshot.active)
        .chain(snapshot.queued)
        .find(|entry| entry.build == build)
        .map(|entry| entry.record.status);

    let outcome = match status {
        Some(SabiBuildStatus::Completed { wasm, cached_steps, ran_steps, diagnostics }) => {
            BuildCrateOutcome::Completed {
                commit: committed.commit,
                tree: committed.tree,
                changed: committed.changed,
                build,
                target,
                wasm,
                cached: false,
                cached_steps,
                ran_steps,
                diagnostics: cap_diagnostics(diagnostics),
            }
        }
        Some(SabiBuildStatus::Failed { failed_crate, detail, diagnostics }) => BuildCrateOutcome::Failed {
            commit: committed.commit,
            tree: committed.tree,
            changed: committed.changed,
            build,
            failed_crate,
            detail,
            diagnostics: cap_diagnostics(diagnostics),
        },
        Some(SabiBuildStatus::Running) | None => BuildCrateOutcome::TimedOut {
            commit: committed.commit,
            tree: committed.tree,
            changed: committed.changed,
            build,
        },
    };

    Ok(BuildCrateOutput { new_tree: current_tree, edits_applied, crate_dir, outcome })
}

/// One file edit inside [`BuildCrate`] or [`ApplyTreeEdits`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.file_patch")]
pub struct FilePatch {
    /// Path of the file to edit from the tree's root.
    pub path: TreePath,
    /// Edit operation (`Write`, `Replace`, `ReplaceLines`, `Batch`, `Move`, `Delete`, `WriteEnvelope`, `WriteBytes`).
    pub edit: FileEdit,
}

/// Host `SourceTools` request applying batched file edits over `Vault` and committing the resulting Merkle tree
/// artifacts into `Journal` so subsequent build calls in the same compound turn can read them immediately.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.source_tools.apply_tree_edits")]
#[tool(
    output = TreeEditsApplied,
    doc = "Applies batched file edits onto a Merkle tree directly via the host Vault and commits the new tree \
           artifacts into the Journal.",
)]
pub struct ApplyTreeEdits {
    /// Base workspace tree to apply `edits` onto.
    pub tree: Ref<Tree>,
    /// Ordered file edits to apply.
    pub edits: Vec<FilePatch>,
}

/// Result of [`ApplyTreeEdits`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.source_tools.tree_edits_applied")]
pub struct TreeEditsApplied {
    /// New Merkle tree root after applying `edits`, durably staged in `Journal`.
    pub new_tree: Ref<Tree>,
    /// Number of edits applied.
    pub edits_applied: u32,
    /// Nearest enclosing crate directory containing `Cargo.toml` for the edited files, if found.
    pub inferred_crate_dir: Option<Str>,
}

/// Builds a [`BuildCrateOutput`] carrying [`BuildCrateOutcome::Refused`] while preserving `new_tree` for the
/// session's workspace output binding.
const fn refused_build_output(
    new_tree: Ref<Tree>,
    edits_applied: u32,
    crate_dir: Str,
    detail: Str,
) -> BuildCrateOutput {
    BuildCrateOutput { new_tree, edits_applied, crate_dir, outcome: BuildCrateOutcome::Refused { detail } }
}

/// Applies optional inline `edits` to `tree`, returning `(current_tree, edits_applied)`.
async fn apply_inline_edits(
    tree: Ref<Tree>,
    edits: &[FilePatch],
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<(Ref<Tree>, u32), FaultError> {
    if edits.is_empty() {
        return Ok((tree, 0));
    }
    let apply_req = ApplyTreeEdits { tree, edits: edits.to_vec() };
    let applied: TreeEditsApplied = env.call_typed(&apply_req).await?;

    Ok((applied.new_tree, applied.edits_applied))
}

/// Resolves the guest `cdylib` target `crate_dir` (explicit override, resolved from inline edits, or resolved from the
/// branch diff against `owned.base` / `engine/main`) over `current_tree`.
async fn resolve_guest_crate_dir_after_edits(
    current_tree: Ref<Tree>,
    pending_edits: &[FilePatch],
    explicit_crate_dir: Option<&Str>,
    owned: OwnedBranch,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<Str, FaultError> {
    if let Some(dir) = explicit_crate_dir.and_then(clean_non_empty) {
        return Ok(dir);
    }

    if !pending_edits.is_empty() {
        let edit_paths = collect_edit_paths(pending_edits);
        match resolve_guest_crate_dir(env, current_tree, &edit_paths).await? {
            GuestTargetResolution::Direct(dir) | GuestTargetResolution::ResolvedDownstream { target: dir, .. } => {
                return Ok(dir);
            }
            resolution @ GuestTargetResolution::NoDownstreamGuest { .. } => {
                return resolution.into_target_dir();
            }
            GuestTargetResolution::Ambiguous { .. } | GuestTargetResolution::NoCrateFound => {}
        }
    }

    infer_guest_crate_dir_from_diff(env, current_tree, owned).await
}

/// Collects every path touched by inline `edits` (including move destinations).
fn collect_edit_paths(edits: &[FilePatch]) -> Vec<TreePath> {
    let mut paths = Vec::with_capacity(edits.len());
    for patch in edits {
        paths.push(patch.path.clone());
        if let FileEdit::Move { to } = &patch.edit {
            paths.push(to.clone());
        }
    }

    paths
}

/// Resolves the guest `cdylib` target crate directory from all files changed against `owned.base` / `engine/main`.
async fn infer_guest_crate_dir_from_diff(
    env: &mut Env<Sampled<(CallToolRequest,)>>,
    tree: Ref<Tree>,
    owned: OwnedBranch,
) -> Result<Str, FaultError> {
    let branches: BranchSnapshot = env.call_typed(&ListBranches).await?;
    let base_symbol = owned.base;
    let main_tree = branches
        .heads
        .iter()
        .find(|head| head.head == base_symbol)
        .or_else(|| branches.heads.iter().find(|head| head.head == MAIN_SOURCE.symbol()))
        .map(|head| head.tree);
    let diff = diff_trees_in(env, main_tree, tree, None, Some(false), Some(0), None).await?;
    let changed_paths: Vec<TreePath> =
        diff.files.into_iter().filter(|file| file.kind != EntryKind::Directory).map(|file| file.path).collect();
    let resolution = resolve_guest_crate_dir(env, tree, &changed_paths).await?;

    resolution.into_target_dir()
}

/// Applies optional inline `edits` to `tree` and resolves the target `crate_dir` (explicit, inferred from edits, or
/// inferred from the branch diff against `owned.base` / `engine/main`).
pub async fn apply_edits_and_resolve_crate_dir(
    tree: Ref<Tree>,
    edits: Option<&[FilePatch]>,
    explicit_crate_dir: Option<&Str>,
    owned: OwnedBranch,
    env: &mut Env<Sampled<(CallToolRequest,)>>,
) -> Result<(Ref<Tree>, u32, Str), FaultError> {
    let pending_edits = edits.unwrap_or(&[]);
    let (current_tree, edits_applied, inferred_crate_dir) = if pending_edits.is_empty() {
        (tree, 0, None)
    } else {
        let apply_req = ApplyTreeEdits { tree, edits: pending_edits.to_vec() };
        let applied: TreeEditsApplied = env.call_typed(&apply_req).await?;
        (applied.new_tree, applied.edits_applied, applied.inferred_crate_dir)
    };

    let explicit_or_inferred =
        explicit_crate_dir.and_then(clean_non_empty).or_else(|| inferred_crate_dir.as_ref().and_then(clean_non_empty));
    let crate_dir = match explicit_or_inferred {
        Some(dir) => dir,
        None => infer_crate_dir_from_diff(env, current_tree, owned).await?,
    };

    Ok((current_tree, edits_applied, crate_dir))
}

/// Infers the enclosing crate directory from the first changed file against `owned.base` / `engine/main`.
async fn infer_crate_dir_from_diff(
    env: &mut Env<Sampled<(CallToolRequest,)>>,
    tree: Ref<Tree>,
    owned: OwnedBranch,
) -> Result<Str, FaultError> {
    let branches: BranchSnapshot = env.call_typed(&ListBranches).await?;
    let base_symbol = owned.base;
    let main_tree = branches
        .heads
        .iter()
        .find(|head| head.head == base_symbol)
        .or_else(|| branches.heads.iter().find(|head| head.head == MAIN_SOURCE.symbol()))
        .map(|head| head.tree);
    let diff = diff_trees_in(env, main_tree, tree, None, Some(false), Some(0), None).await?;
    for file in &diff.files {
        if file.kind == EntryKind::Directory {
            continue;
        }
        if let Some(dir) = find_enclosing_crate_dir(env, tree, &file.path).await? {
            return Ok(dir);
        }
    }

    Err(FaultError::new(Str::from_static("could not infer `crate_dir` from edited files: pass `crate_dir` explicitly")))
}

/// Returns a trimmed copy when `value` contains non-whitespace text.
pub fn clean_non_empty(value: &Str) -> Option<Str> {
    let trimmed = value.as_str().trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(Str::copy_str(trimmed))
    }
}

/// Extracts the trailing crate directory name for default commit messages.
pub fn crate_dir_leaf(crate_dir: &Str) -> Str {
    let trimmed = crate_dir.as_str().trim().trim_end_matches('/');
    let leaf = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if leaf.is_empty() {
        Str::from_static("crate")
    } else {
        Str::copy_str(leaf)
    }
}
