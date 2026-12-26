//! Bloomery's cross-branch Merkle link programs (ADR-0068): `list_links`, `link_branch`, `sync_link`, and
//! `unlink_branch`, each forwarding to [`SourceTools`] through the engine's tools effect.

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_views::{
    BranchLinks, LinkBranch, LinkRemoved, LinkUpdated, ListLinks, SyncLink, SyncLinksOutcome, UnlinkBranch,
};
use aethereal_tools::ToolSpec;

/// `list_links`, offered to an agent as a program.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListLinksProgram;

impl Program for ListLinksProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.list_links");
    const DOC: &'static str = ListLinks::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListLinks;
    type Result = BranchLinks;

    async fn run(&self, input: &ListLinks, env: &mut Env<Self::Mode>) -> Result<BranchLinks, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// `link_branch`, offered to an agent as a program.
#[derive(Debug, Clone, Copy, Default)]
pub struct LinkBranchProgram;

impl Program for LinkBranchProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.link_branch");
    const DOC: &'static str = LinkBranch::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = LinkBranch;
    type Result = LinkUpdated;

    async fn run(&self, input: &LinkBranch, env: &mut Env<Self::Mode>) -> Result<LinkUpdated, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// `sync_link`, offered to an agent as a program.
#[derive(Debug, Clone, Copy, Default)]
pub struct SyncLinkProgram;

impl Program for SyncLinkProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.sync_link");
    const DOC: &'static str = SyncLink::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SyncLink;
    type Result = SyncLinksOutcome;

    async fn run(&self, input: &SyncLink, env: &mut Env<Self::Mode>) -> Result<SyncLinksOutcome, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// `unlink_branch`, offered to an agent as a program.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnlinkBranchProgram;

impl Program for UnlinkBranchProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.unlink_branch");
    const DOC: &'static str = UnlinkBranch::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = UnlinkBranch;
    type Result = LinkRemoved;

    async fn run(&self, input: &UnlinkBranch, env: &mut Env<Self::Mode>) -> Result<LinkRemoved, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
