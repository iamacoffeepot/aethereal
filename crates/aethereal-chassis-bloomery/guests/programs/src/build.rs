//! Bloomery's build tools (ADR-0071): `request_build`, which journals a [`BuildRequested`] of a crate graph over a tree
//! with the seeded Sabi toolchain and base layer, `build_status`, which reads Bloomery's `BuildView`, and
//! `publish_build`, which publishes the module a completed build linked as the head of every kind it makes, live, so
//! publishing an earlier build rolls back to it (ADR-0054). Each is the
//! engine's own tool, which Bloomery's runtime serves over the journal and the reactors, and is offered to the desk's
//! agent as a program that calls it through the engine's tools effect, as [`BoardScreens`](crate::BoardScreens) is.
//!
//! [`BuildRequested`]: aethereal_bloomery_build::BuildRequested

use aethereal_bloomery_build::BuildGraph;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot};
use aethereal_data::{KindName, Plain};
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_status")]
pub struct BuildStatus {
    /// The builds asked about: an overview, or one build.
    pub query: BuildQuery,
}

impl ToolSpec for BuildStatus {
    const NAME: &'static str = "build_status";
    const DOC: &'static str = "Reads Bloomery's Sabi builds: the seeded toolchain and base layer, the `active` build, \
                               the `queued` ones, and those `ended`, latest first; or one build by its position. Each \
                               holds its request, how many steps it completed, each step that failed, and how it \
                               stands: running, completed with its module's `.wasm` and diagnostics, or failed with \
                               the crate it failed on and its diagnostics. Read only.";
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

/// The input of `publish_build`: publish the module the build `build` linked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.publish_build")]
pub struct PublishBuild {
    /// The build, by the position of its request, as `request_build` answered it: one that completed.
    pub build: Seq,
}

/// What `publish_build` answers: the module published, and each kind whose head it now is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.build_published")]
pub struct BuildPublished {
    /// The build whose module was published.
    pub build: Seq,
    /// The module's `.wasm`, as the journal keeps it.
    pub wasm: Ref<Blob>,
    /// The number the engine gave the publish.
    pub publish: u64,
    /// Each kind the module makes, sorted, whose head it now is.
    pub kinds: Vec<KindName>,
}

impl ToolSpec for PublishBuild {
    const NAME: &'static str = "publish_build";
    const DOC: &'static str = "Publishes the module's `.wasm` a completed build linked as the head of every actor kind \
                               it makes, moving the live actors of those kinds onto it as each agrees to move. \
                               Publishing an earlier build rolls back to its module. Refused for a build that is \
                               unknown, still queued or running, or failed, and for a module the library refuses: one \
                               the engine does not run, one that makes no actor kind, or one that drops kinds live \
                               actors outside it rely on, each named. Answers the publish's number and each kind it \
                               made the head of.";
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
