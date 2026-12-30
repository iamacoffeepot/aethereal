//! Bloomery's branch tools (ADR-0068, ADR-0071): `list_branches`, which reads Bloomery's `BranchView`,
//! `create_branch`, which makes a `branch/<name>` head at the commit another head points at, `commit_workspace`, which
//! commits a tree onto a `branch/<name>` mid-turn, so it can be built and deployed in the same turn, and
//! `merge_branch`, which merges one head's commit into another's three ways, moving the head merged into only when
//! nothing conflicts. Each
//! is the engine's own tool, served over the journal and the reactors, and offered to the desk's agent as a program
//! that calls it through the engine's tools effect, as the build's tools are.

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Ref, Symbol};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{BranchHead, BranchSnapshot, OwnedBranch};
use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;

/// The input of `list_branches`: nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.list_branches")]
#[tool(
    output = BranchSnapshot,
    doc = "Lists Bloomery's source heads, each with the commit it points at and that commit's tree: `engine/main`, the \
           canonical source; `engine/upstream`, the source the release shipped; `engine/deployed`, the source whose \
           code is live; and each `branch/<name>`, a desk session's own `branch/desk-<session>` among them. Read only.",
)]
pub struct ListBranches;

/// The input of `create_branch`: make `branch/<name>` at the commit `from` points at.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.create_branch")]
#[tool(
    output = BranchHead,
    doc = "Creates the head `branch/<name>` at the commit the source head `from` points at (`engine/main`, \
           `engine/deployed`, or another `branch/<name>`). Refused when the branch exists already, or `from` is not \
           set. Answers the new head.",
)]
pub struct CreateBranch {
    /// The branch's name, beneath `branch/`: ASCII without spaces.
    pub name: Str,
    /// The source head whose commit it starts at: `engine/main` or `project/<id>`.
    pub from: Str,
    /// Optional actor branch ownership enforced by host `SourceTools` (ADR-0008).
    pub owned_branch: Option<OwnedBranch>,
}

/// The input of `commit_workspace`: commit `tree` onto `branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.commit_workspace")]
#[tool(
    output = WorkspaceCommitted,
    doc = "Commits the workspace tree onto the branch `branch` (a `branch/<name>`; never `engine/main`, \
           `engine/deployed`, or `engine/upstream`) as a commit parented on the branch's commit, with `message`, and \
           moves the branch to it, so the tree can be built with `request_build` and deployed with `publish_build` \
           targeting the branch in the same turn. Answers the branch's `commit` and its `tree`, and whether it \
           `changed`: when the branch's commit holds the tree already, nothing is committed and the branch stays. \
           Refused when the branch is not set (`create_branch` makes one).",
)]
pub struct CommitWorkspace {
    /// The branch committed onto, which moves: a `branch/<name>`, never one of the engine's own heads.
    pub branch: Str,
    /// The tree committed: a desk session's workspace.
    pub tree: Ref<Tree>,
    /// What the commit says it changes.
    pub message: Str,
    /// Optional actor branch ownership enforced by host `SourceTools` (ADR-0008).
    pub owned_branch: Option<OwnedBranch>,
}

/// What `commit_workspace` answers: the branch, the commit it points at, that commit's tree, and whether a commit was
/// made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.workspace_committed")]
pub struct WorkspaceCommitted {
    /// The branch committed onto.
    pub head: Symbol,
    /// The commit the branch points at: the new one, or, when nothing changed, the one it pointed at already.
    pub commit: Ref<Commit>,
    /// The commit's tree, the one committed: what `request_build` builds and `publish_build` deploys.
    pub tree: Ref<Tree>,
    /// Whether a commit was made: none is when the branch's commit holds the tree already.
    pub changed: bool,
}

/// The input of `merge_branch`: merge the commit `from` points at into the head `into`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.merge_branch")]
#[tool(
    output = BranchMerged,
    doc = "Merges the commit the source head `from` points at into the head `into` (`engine/main` or a \
           `branch/<name>`; never `engine/deployed`, which only `publish_build` moves, nor `engine/upstream`). It \
           fast-forwards when `into`'s commit is in `from`'s history, and otherwise merges the two trees three ways \
           from their common base into a merge commit, each side's changes taken where the other left a path alone. \
           Refused, with nothing moved, when both sides changed a path differently, naming every such path and how \
           they differ, so all of them can be settled on one side before merging again.",
)]
pub struct MergeBranch {
    /// The source head merged from.
    pub from: Str,
    /// The head merged into, which moves: `engine/main`, `project/<id>`, or a `branch/<name>`.
    pub into: Str,
    /// Optional actor branch ownership enforced by host `SourceTools` (ADR-0008).
    pub owned_branch: Option<OwnedBranch>,
}

/// How `merge_branch` merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum MergeHow {
    /// `into`'s history held `from`'s commit already: nothing moved.
    UpToDate,
    /// `from`'s history held `into`'s commit: `into` moved to `from`'s commit.
    FastForward,
    /// The two histories forked: a merge commit of both, `into`'s commit its first parent, was made of their trees
    /// merged three ways from their base.
    Merged,
}

/// What `merge_branch` answers: the head merged into, as it now stands, and how it was merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.branch_merged")]
pub struct BranchMerged {
    /// The head merged into.
    pub into: BranchHead,
    /// How.
    pub how: MergeHow,
    /// The commit merged from.
    pub from: Ref<Commit>,
}

/// Input of [`CommitWorkspaceProgram`] offered to fenced Swarm workers: both `tree` and `owned_branch` are bound to
/// hidden session slots so the worker can only commit to its own branch (ADR-0008).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.commit_workspace_input")]
pub struct CommitWorkspaceInput {
    /// Branch committed onto (must match `owned_branch.branch`).
    pub branch: Str,
    /// Workspace tree committed (bound automatically to the session's workspace slot).
    pub tree: Ref<Tree>,
    /// Immutable actor branch ownership (bound automatically to `owned_branch`).
    pub owned_branch: Ref<OwnedBranch>,
    /// Commit message describing the change.
    pub message: Str,
}

/// `commit_workspace`, offered to swarm fenced workers as a program, with `tree` and `owned_branch` bound to hidden
/// session slots.
#[derive(Debug, Clone, Copy, Default)]
pub struct CommitWorkspaceProgram;

impl Program for CommitWorkspaceProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.commit_workspace");
    const DOC: &'static str = CommitWorkspace::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = CommitWorkspaceInput;
    type Result = WorkspaceCommitted;

    async fn run(
        &self,
        input: &CommitWorkspaceInput,
        env: &mut Env<Self::Mode>,
    ) -> Result<WorkspaceCommitted, FaultError> {
        let owned = env.read(input.owned_branch).await?;
        let target = Symbol::parse(input.branch.as_str())
            .map_err(|error| FaultError::new(aethereal_data::text!("invalid branch `{}`: {error}", input.branch)))?;
        owned.check_write(target).map_err(FaultError::new)?;
        let req = CommitWorkspace {
            branch: input.branch.clone(),
            tree: input.tree,
            message: input.message.clone(),
            owned_branch: Some(owned),
        };
        Ok(env.call_typed(&req).await?)
    }
}
