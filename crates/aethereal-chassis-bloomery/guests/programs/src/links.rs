//! Consolidated branch & cross-branch Merkle link management program (`manage_git_links`) offered to `Main` sessions
//! (ADR-0068, ADR-0071).

use crate::branch::{CommitWorkspace, CreateBranch, ListBranches, WorkspaceCommitted};
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Ref, Symbol};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::{Tree, TreePath};
use aethereal_bloomery_views::{
    BranchHead, BranchLinks, BranchSnapshot, LinkBranch, LinkRemoved, LinkUpdated, ListLinks, OwnedBranch, SyncLink,
    SyncLinksOutcome, UnlinkBranch,
};
use aethereal_data::{Plain, Str, text};

/// Which branch or cross-branch Merkle link operation `manage_git_links` performs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch.git_link_action")]
pub enum GitLinkAction {
    /// List all Bloomery source heads (`engine/main`, `engine/deployed`, `engine/upstream`, `branch/*`).
    ListBranches,
    /// Create a new `branch/<name>` head at `from`'s commit.
    CreateBranch {
        /// Branch name beneath `branch/` (ASCII without spaces).
        name: Str,
        /// Source head whose commit it starts at (usually `engine/main`).
        from: Str,
    },
    /// Commit the session's current workspace tree onto `branch` (`branch/<name>`, never `engine/main`).
    CommitWorkspace {
        /// Feature branch to commit onto.
        branch: Str,
        /// Commit message describing the change.
        message: Str,
    },
    /// List every cross-branch Merkle link mounted on `branch` alongside its live freshness status.
    ListLinks {
        /// Branch head to inspect.
        branch: Str,
    },
    /// Mount `(head, source_path)` as a read-only cross-branch Merkle link at `local_path` on `branch`.
    Link {
        /// Target branch to update.
        branch: Str,
        /// Local mount path inside `branch`'s tree.
        local_path: TreePath,
        /// Upstream head symbol to mount from.
        head: Str,
        /// Optional subpath inside `head`'s root tree (`None` mounts the entire root).
        source_path: Option<TreePath>,
        /// Whether `Sync { follow_only: true }` auto-advances this link.
        follow: bool,
    },
    /// Advance one (`local_path`) or all (`local_path: None`) stale cross-branch links on `branch`.
    Sync {
        /// Target branch to update.
        branch: Str,
        /// Specific link path to sync, or `None` to sync all stale links.
        local_path: Option<TreePath>,
        /// When `local_path` is `None` and `true`, only advance links with `follow: true`.
        follow_only: bool,
    },
    /// Remove the cross-branch Merkle link at `local_path` on `branch` without touching upstream.
    Unlink {
        /// Target branch to update.
        branch: Str,
        /// Local mount path to remove.
        local_path: TreePath,
    },
}

/// Input of `manage_git_links`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch.manage_git_links_input")]
pub struct ManageGitLinksInput {
    /// Session workspace tree (bound automatically to the session's `workspace` slot for `CommitWorkspace`).
    pub tree: Ref<Tree>,
    /// Unforgeable actor branch ownership (bound automatically to `owned_branch`, hidden from the model).
    pub owned_branch: Ref<OwnedBranch>,
    /// Branch or cross-branch link operation to perform.
    pub action: GitLinkAction,
}

/// Output of `manage_git_links`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch.manage_git_links_output")]
pub enum GitLinkOutput {
    /// Result of `GitLinkAction::ListBranches`.
    Branches(BranchSnapshot),
    /// Result of `GitLinkAction::CreateBranch`.
    BranchCreated(BranchHead),
    /// Result of `GitLinkAction::CommitWorkspace`.
    Committed(WorkspaceCommitted),
    /// Result of `GitLinkAction::ListLinks`.
    Links(BranchLinks),
    /// Result of `GitLinkAction::Link`.
    Linked(LinkUpdated),
    /// Result of `GitLinkAction::Sync`.
    Synced(SyncLinksOutcome),
    /// Result of `GitLinkAction::Unlink`.
    Unlinked(LinkRemoved),
}

/// Consolidated branch and cross-branch Merkle link program (`manage_git_links`) offered to `Main` sessions.
#[derive(Debug, Clone, Copy, Default)]
pub struct ManageGitLinksProgram;

impl Program for ManageGitLinksProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.manage_git_links");
    const DOC: &'static str = "Manage Merkle branches and cross-branch links via `action`: `ListBranches`,                                `CreateBranch { name, from }`, `CommitWorkspace { branch, message }`,                                `ListLinks { branch }`, `Link { branch, local_path, head, source_path, follow }`,                                `Sync { branch, local_path, follow_only }`, or `Unlink { branch, local_path }`.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ManageGitLinksInput;
    type Result = GitLinkOutput;

    async fn run(&self, input: &ManageGitLinksInput, env: &mut Env<Self::Mode>) -> Result<GitLinkOutput, FaultError> {
        let owned = env.read(input.owned_branch).await?;
        let parse_target = |raw: &Str| -> Result<Symbol, FaultError> {
            Symbol::parse(raw.as_str()).map_err(|error| FaultError::new(text!("invalid branch `{raw}`: {error}")))
        };
        let output = match &input.action {
            GitLinkAction::ListBranches => GitLinkOutput::Branches(env.call_typed(&ListBranches).await?),
            GitLinkAction::CreateBranch { name, from } => {
                owned.refuse_create_branch(name.as_str()).map_err(FaultError::new)?;
                let req = CreateBranch { name: name.clone(), from: from.clone(), owned_branch: Some(owned) };
                GitLinkOutput::BranchCreated(env.call_typed(&req).await?)
            }
            GitLinkAction::CommitWorkspace { branch, message } => {
                owned.check_write(parse_target(branch)?).map_err(FaultError::new)?;
                let req = CommitWorkspace {
                    branch: branch.clone(),
                    tree: input.tree,
                    message: message.clone(),
                    owned_branch: Some(owned),
                };
                GitLinkOutput::Committed(env.call_typed(&req).await?)
            }
            GitLinkAction::ListLinks { branch } => {
                let req = ListLinks { branch: branch.clone() };
                GitLinkOutput::Links(env.call_typed(&req).await?)
            }
            GitLinkAction::Link { branch, local_path, head, source_path, follow } => {
                owned.check_write(parse_target(branch)?).map_err(FaultError::new)?;
                let req = LinkBranch {
                    branch: branch.clone(),
                    local_path: local_path.clone(),
                    head: head.clone(),
                    source_path: source_path.clone(),
                    follow: *follow,
                    owned_branch: Some(owned),
                };
                GitLinkOutput::Linked(env.call_typed(&req).await?)
            }
            GitLinkAction::Sync { branch, local_path, follow_only } => {
                owned.check_write(parse_target(branch)?).map_err(FaultError::new)?;
                let req = SyncLink {
                    branch: branch.clone(),
                    local_path: local_path.clone(),
                    follow_only: *follow_only,
                    owned_branch: Some(owned),
                };
                GitLinkOutput::Synced(env.call_typed(&req).await?)
            }
            GitLinkAction::Unlink { branch, local_path } => {
                owned.check_write(parse_target(branch)?).map_err(FaultError::new)?;
                let req =
                    UnlinkBranch { branch: branch.clone(), local_path: local_path.clone(), owned_branch: Some(owned) };
                GitLinkOutput::Unlinked(env.call_typed(&req).await?)
            }
        };

        Ok(output)
    }
}
