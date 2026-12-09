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
use aethereal_bloomery_views::{BranchHead, BranchSnapshot};
use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;

/// The input of `list_branches`: nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.list_branches")]
pub struct ListBranches;

impl ToolSpec for ListBranches {
    const NAME: &'static str = "list_branches";
    const DOC: &'static str = "Lists Bloomery's source heads, each with the commit it points at and that commit's \
                               tree: `engine/main`, the canonical source; `engine/upstream`, the source the release \
                               shipped; `engine/deployed`, the source whose code is live; and each `branch/<name>`, \
                               a desk session's own `branch/desk-<session>` among them. Read only.";
    type Input = Self;
    type Output = BranchSnapshot;
}

/// The input of `create_branch`: make `branch/<name>` at the commit `from` points at.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.create_branch")]
pub struct CreateBranch {
    /// The branch's name, beneath `branch/`: ASCII without spaces.
    pub name: Str,
    /// The source head whose commit it starts at: `engine/main` most often.
    pub from: Str,
}

impl ToolSpec for CreateBranch {
    const NAME: &'static str = "create_branch";
    const DOC: &'static str = "Creates the head `branch/<name>` at the commit the source head `from` points at \
                               (`engine/main`, `engine/deployed`, or another `branch/<name>`). Refused when the branch \
                               exists already, or `from` is not set. Answers the new head.";
    type Input = Self;
    type Output = BranchHead;
}

/// The input of `commit_workspace`: commit `tree` onto `branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.commit_workspace")]
pub struct CommitWorkspace {
    /// The branch committed onto, which moves: a `branch/<name>`, never one of the engine's own heads.
    pub branch: Str,
    /// The tree committed: a desk session's workspace.
    pub tree: Ref<Tree>,
    /// What the commit says it changes.
    pub message: Str,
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

impl ToolSpec for CommitWorkspace {
    const NAME: &'static str = "commit_workspace";
    const DOC: &'static str = "Commits the workspace tree onto the branch `branch` (a `branch/<name>`; never                                `engine/main`, `engine/deployed`, or `engine/upstream`) as a commit parented on the                                branch's commit, with `message`, and moves the branch to it, so the tree can be built                                with `request_build` and deployed with `publish_build` targeting the branch in the same                                turn. Answers the branch's `commit` and its `tree`, and whether it `changed`: when the                                branch's commit holds the tree already, nothing is committed and the branch stays.                                Refused when the branch is not set (`create_branch` makes one).";
    type Input = Self;
    type Output = WorkspaceCommitted;
}

/// The input of `merge_branch`: merge the commit `from` points at into the head `into`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.merge_branch")]
pub struct MergeBranch {
    /// The source head merged from.
    pub from: Str,
    /// The head merged into, which moves: `engine/main` or a `branch/<name>`.
    pub into: Str,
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

impl ToolSpec for MergeBranch {
    const NAME: &'static str = "merge_branch";
    const DOC: &'static str = "Merges the commit the source head `from` points at into the head `into` (`engine/main` \
                               or a `branch/<name>`; never `engine/deployed`, which only `publish_build` moves, nor \
                               `engine/upstream`). It fast-forwards when `into`'s commit is in `from`'s history, and \
                               otherwise merges the two trees three ways from their common base into a merge commit, \
                               each side's changes taken where the other left a path alone. Refused, with nothing \
                               moved, when both sides changed a path differently, naming every such path and how they \
                               differ, so all of them can be settled on one side before merging again.";
    type Input = Self;
    type Output = BranchMerged;
}

/// `list_branches`, offered to an agent as a program: it calls the engine's tool, which asks `BranchView`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListBranchesProgram;

impl Program for ListBranchesProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.list_branches");
    const DOC: &'static str = ListBranches::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListBranches;
    type Result = BranchSnapshot;

    async fn run(&self, input: &ListBranches, env: &mut Env<Self::Mode>) -> Result<BranchSnapshot, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// `create_branch`, offered to an agent as a program: it calls the engine's tool, which moves the new head.
#[derive(Debug, Clone, Copy, Default)]
pub struct CreateBranchProgram;

impl Program for CreateBranchProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.create_branch");
    const DOC: &'static str = CreateBranch::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = CreateBranch;
    type Result = BranchHead;

    async fn run(&self, input: &CreateBranch, env: &mut Env<Self::Mode>) -> Result<BranchHead, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// `commit_workspace`, offered to an agent as a program, its tree bound to the workspace: it calls the engine's tool,
/// which commits it and moves the branch.
#[derive(Debug, Clone, Copy, Default)]
pub struct CommitWorkspaceProgram;

impl Program for CommitWorkspaceProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.commit_workspace");
    const DOC: &'static str = CommitWorkspace::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = CommitWorkspace;
    type Result = WorkspaceCommitted;

    async fn run(&self, input: &CommitWorkspace, env: &mut Env<Self::Mode>) -> Result<WorkspaceCommitted, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// `merge_branch`, offered to an agent as a program: it calls the engine's tool, which merges and moves the head.
#[derive(Debug, Clone, Copy, Default)]
pub struct MergeBranchProgram;

impl Program for MergeBranchProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.branch.merge_branch");
    const DOC: &'static str = MergeBranch::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = MergeBranch;
    type Result = BranchMerged;

    async fn run(&self, input: &MergeBranch, env: &mut Env<Self::Mode>) -> Result<BranchMerged, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
