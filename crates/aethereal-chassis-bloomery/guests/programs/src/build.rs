//! Bloomery's build tools (ADR-0071): `request_build`, which journals a [`BuildRequested`] of a crate graph over a tree
//! with the seeded Sabi toolchain and base layer, `build_status`, which reads Bloomery's `BuildView`, and
//! `publish_build`, which deploys a commit: the modules its completed builds linked are published as one group, live,
//! and only then does `engine/deployed` move to it (ADR-0054). Each is the engine's own tool, which Bloomery's runtime serves over the journal and the reactors, and is offered to the desk's
//! agent as a program that calls it through the engine's tools effect, as [`BoardScreens`](crate::BoardScreens) is.
//!
//! [`BuildRequested`]: aethereal_bloomery_build::BuildRequested

use aethereal_bloomery_build::BuildGraph;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot};
use aethereal_data::{KindName, Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// The input of `request_build`: build `graph`'s target from `tree`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.request_build")]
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

impl ToolSpec for RequestBuild {
    const NAME: &'static str = "request_build";
    const DOC: &'static str = "Requests a Sabi build of `graph`'s target, a `cdylib`, from the crates' sources in \
                               `tree`, with the Sabi toolchain and base layer Bloomery has seeded. Answers the \
                               `build` it queued, which `build_status` reads: builds run one at a time, in the order \
                               requested, each step taken from the journal when it ran before.";
    type Input = Self;
    type Output = BuildQueued;
}

/// The input of `build_status`: what to read of Bloomery's builds.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_status")]
pub struct BuildStatus {
    /// The builds asked about: an overview, or one build.
    pub query: BuildQuery,
}

impl ToolSpec for BuildStatus {
    const NAME: &'static str = "build_status";
    const DOC: &'static str = "Reads Bloomery's Sabi builds: the seeded toolchain and base layer, with the names of the \
                               standard library's crates and of the prebuilt crates it holds (`prebuilt_crates`, what \
                               a crate may depend on as `Prebuilt`; a name listed twice is two versions, which a \
                               dependency cannot name, though crates built against them use them); what is deployed (`engine/deployed`'s commit and \
                               tree, the builds and kinds its deploy published, and whether it is `engine/main`); the \
                               `active` build, the `queued` ones, and those `ended`, latest first; or chosen builds by \
                               their positions. Each holds its request, the tree it builds among it, how many steps \
                               it completed, each step that failed, and how it stands: running, completed with its \
                               module's `.wasm` and diagnostics, or failed with the crate it failed on and its \
                               diagnostics. Read only.";
    type Input = Self;
    type Output = BuildSnapshot;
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
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.publish_build")]
pub struct PublishBuild {
    /// The commit deployed: each build must have been compiled from its tree.
    pub target: DeployTarget,
    /// The builds whose modules are published, by the positions of their requests, as `request_build` answered them:
    /// each one completed.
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
    /// The builds whose modules were published.
    pub builds: Vec<Seq>,
    /// Each build's module's `.wasm`, as the journal keeps it, in the order of `builds`.
    pub modules: Vec<Ref<Blob>>,
    /// The number the engine gave the publish.
    pub publish: u64,
    /// Each kind the modules make, sorted, whose head they now are.
    pub kinds: Vec<KindName>,
    /// Whether `engine/main` moved to the commit too.
    pub promoted: bool,
}

impl ToolSpec for PublishBuild {
    const NAME: &'static str = "publish_build";
    const DOC: &'static str = "Deploys a commit: the modules of `builds`, each a completed build compiled from the \
                               commit's tree, are published as one group, the head of every actor kind they make, the \
                               live actors of those kinds moving onto them, and only then does `engine/deployed` move \
                               to the commit (and `engine/main` with it when `promote` is set). `target` is a source \
                               head (`engine/main`, `branch/<name>`) or a commit: deploying a feature branch previews \
                               it live without touching `engine/main`, and deploying `engine/main`'s builds again snaps \
                               back to it. Refused, with nothing moved, for a build unknown, queued, running, failed, \
                               or compiled from another tree than the commit's; for `promote` when the commit's \
                               history does not hold `engine/main`'s (merge `engine/main` into the branch first); and \
                               for any module the library refuses: one the engine does not run, one that makes no \
                               actor kind, or one that drops kinds live actors outside the group rely on, each named.";
    type Input = Self;
    type Output = BuildPublished;
}

/// `publish_build`, offered to an agent as a program: it calls the engine's tool, which publishes through the library.
#[derive(Debug, Clone, Copy, Default)]
pub struct PublishBuildProgram;

impl Program for PublishBuildProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.publish_build");
    const DOC: &'static str = PublishBuild::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = PublishBuild;
    type Result = BuildPublished;

    async fn run(&self, input: &PublishBuild, env: &mut Env<Self::Mode>) -> Result<BuildPublished, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
