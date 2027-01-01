//! Bloomery's build tools (ADR-0071): `plan_crate_graph`, which reads a crate's manifests from a tree and answers the
//! crate graph that builds it as a guest, `request_build`, which journals a [`BuildRequested`] of a crate graph over a
//! tree with the seeded Sabi toolchain and base layer, `build_status`, which reads Bloomery's `BuildView`, and
//! `publish_build`, which deploys a commit: the modules its completed builds linked are published as one group, live,
//! and only then does `engine/deployed` move to it (ADR-0054). Each is the engine's own tool, which Bloomery's runtime
//! serves over the journal and the reactors, and is offered to the desk's agent as a program that calls it through the
//! engine's tools effect, as [`ManageBoardProgram`](crate::ManageBoardProgram) is.
//!
//! [`BuildRequested`]: aethereal_bloomery_build::BuildRequested

use crate::branch::{CommitWorkspace, WorkspaceCommitted};
use crate::deploy::cap_diagnostics;
use crate::submit::{FilePatch, apply_edits_and_resolve_crate_dir, clean_non_empty, crate_dir_leaf};
use aethereal_bloomery_build::{BuildGraph, BuildStatus as SabiBuildStatus};
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Blob, Ref, Seq, Symbol};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, OwnedBranch};
use aethereal_data::{KindName, Plain, Str, text};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// The input of `plan_crate_graph`: plan the build of the crate at `crate_dir` of `tree`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.build_tools.plan_crate_graph")]
#[tool(
    output = BuildGraph,
    doc = "Plans the crate graph that builds the crate at `crate_dir` of `tree` as a guest module, ready to pass to \
           `request_build` as its `graph`: the crate is the target, a `Cdylib` of its manifest's edition (a \
           workspace's inherited from the root `Cargo.toml`), its `source_root` the directory, its `root_file` its \
           `[lib].path` or `src/lib.rs`, compiled with `cfgs` `aethereal_guest` and its default features. Each \
           dependency a `wasm32-unknown-unknown` build takes is resolved against the base layer: an unmodified crate \
           of `prebuilt_crates` is `Prebuilt`, while any prebuilt workspace crate modified relative to the base layer \
           (and its transitive reverse dependents) or any path dependency the base layer does not hold is \
           automatically compiled from the tree as a `Workspace` crate of the graph, with the features its dependents \
           turn on, its own dependencies resolved alike. Refused, naming it, for a dependency neither the base layer \
           nor the tree gives, or one the base layer holds several versions of. Read only.",
)]
pub struct PlanCrateGraph {
    /// The tree the crate's manifests and sources are read from.
    pub tree: Ref<Tree>,
    /// The crate's directory in the tree, holding its `Cargo.toml`: `crates/aethereal-chassis-bloomery/guests/backdrop`
    /// for `VoidBackdrop`, `crates/aethereal-chassis-bloomery/guests/desk` for `Desk`.
    pub crate_dir: Str,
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
#[derive(Debug, Clone, Copy, Default)]
pub struct RequestBuildProgram;

impl Program for RequestBuildProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.request_build");
    const DOC: &'static str = RequestBuild::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = RequestBuild;
    type Result = BuildQueued;

    async fn run(&self, input: &RequestBuild, env: &mut Env<Self::Mode>) -> Result<BuildQueued, FaultError> {
        Ok(env.call_typed(input).await?)
    }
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
#[derive(Debug, Clone, Copy, Default)]
pub struct WaitForBuildProgram;

impl Program for WaitForBuildProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.wait_for_build");
    const DOC: &'static str = WaitForBuild::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = WaitForBuild;
    type Result = BuildSnapshot;

    async fn run(&self, input: &WaitForBuild, env: &mut Env<Self::Mode>) -> Result<BuildSnapshot, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// `build_status`, offered to an agent as a program: it calls the engine's tool, which asks `BuildView`.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildStatusProgram;

impl Program for BuildStatusProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.build_status");
    const DOC: &'static str = BuildStatus::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = BuildStatus;
    type Result = BuildSnapshot;

    async fn run(&self, input: &BuildStatus, env: &mut Env<Self::Mode>) -> Result<BuildSnapshot, FaultError> {
        Ok(env.call_typed(input).await?)
    }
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

/// General pure Sabi `build` program keyed by `(tree_hash, crate)` in `Journal` (`bloomery.build.build`).
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildProgram;

impl Program for BuildProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.build");
    const DOC: &'static str = "Apply inline `edits` (`[]` for none), commit onto `branch` (`\"Owned\"` or `{\"Named\": \"...\"}`), and compile `crate_dir` (`\"AutoDetect\"` or `{\"CrateDir\": \"...\"}`) via Sabi with `timeout` (`\"Default\"` or `{\"Millis\": ...}`). Keyed by `(tree_hash, crate)` in `Journal`: returns an immediate `cached: true` hit with the compiled `.wasm` blob when that exact tree and crate already built cleanly (including after branch reverts), otherwise compiles and waits for completion. Never mutates `engine/main` or enqueues a review patch.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = BuildCrate;
    type Result = BuildCrateOutput;

    async fn run(&self, input: &BuildCrate, env: &mut Env<Self::Mode>) -> Result<BuildCrateOutput, FaultError> {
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
        let inline_edits = (!input.edits.is_empty()).then_some(input.edits.as_slice());
        let (current_tree, edits_applied, crate_dir) =
            apply_edits_and_resolve_crate_dir(input.tree, inline_edits, explicit_crate_dir, owned, env).await?;

        let commit_req = CommitWorkspace {
            branch: branch_str,
            tree: current_tree,
            message: text!("Build {}", crate_dir_leaf(&crate_dir)),
            owned_branch: Some(owned),
        };
        let committed: WorkspaceCommitted = env.call_typed(&commit_req).await?;

        let plan_req = PlanCrateGraph { tree: committed.tree, crate_dir: crate_dir.clone() };
        let graph: BuildGraph = env.call_typed(&plan_req).await?;
        let target = graph.target.clone();

        let cache_query =
            BuildStatus { query: BuildQuery::CompletedForTree { tree: committed.tree, target: target.clone() } };
        let cached_snapshot: BuildSnapshot = env.call_typed(&cache_query).await?;
        if let Some(entry) = cached_snapshot.ended.into_iter().next_back()
            && let SabiBuildStatus::Completed { wasm, cached_steps, ran_steps, diagnostics } = entry.record.status
        {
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

        let build_req = RequestBuild { tree: committed.tree, graph };
        let build = env.call_typed(&build_req).await?.build;
        let timeout_millis = match input.timeout {
            BuildTimeout::Default => None,
            BuildTimeout::Millis(millis) => Some(millis),
        };
        let wait_req = WaitForBuild { build, timeout_millis };
        let snapshot: BuildSnapshot = env.call_typed(&wait_req).await?;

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
}
