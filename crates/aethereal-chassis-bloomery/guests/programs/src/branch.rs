//! Bloomery's branch tools (ADR-0068, ADR-0071): `list_branches`, which reads Bloomery's `BranchView`,
//! `create_branch`, which makes a `branch/<name>` head at the commit another head points at, `commit_workspace`, which
//! commits a tree onto a `branch/<name>` mid-turn, so it can be built and deployed in the same turn, `merge_branch`,
//! which merges one head's commit into another's three ways (optionally applying explicit [`ConflictResolution`]s),
//! and `sync_branch`, the agent-facing program that commits pending workspace edits onto the session's owned branch,
//! merges `engine/main` (or another source head) into it, reports any conflicts structurally, and rebinds the live
//! workspace to the merged tree.

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Ref, Symbol};
use aethereal_bloomery_program::{FaultError, program};
use aethereal_bloomery_tree::{Commit, ConflictKind, ConflictResolution, Tree, TreePath};
use aethereal_bloomery_views::{BRANCH_PREFIX, BranchHead, BranchSnapshot, MAIN_SOURCE, OwnedBranch, PROJECT_PREFIX};
use aethereal_data::{Plain, Str, text};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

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

/// How `merge_branch` handles unresolved three-way merge conflicts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.merge_conflict_policy")]
pub enum MergeConflictPolicy {
    /// Refuse the tool call with a human-readable error listing every conflicting path (default for host review merges).
    #[default]
    Refuse,
    /// Return [`BranchMerged`] with [`MergeHow::Conflicted`] and structured `conflicts` without moving the target head.
    Report,
}

/// High-level classification of one three-way merge conflict for structured tool outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.merge_conflict_kind")]
pub enum MergeConflictKind {
    /// Both branches replaced the base entry with different contents.
    BothModified,
    /// Neither branch had the path in the base, and both added different entries.
    BothAdded,
    /// The target branch removed the entry while the source branch modified it.
    RemovedByOurs,
    /// The source branch removed the entry while the target branch modified it.
    RemovedByTheirs,
    /// One branch has a directory at this path and the other has a non-directory entry.
    FileAndDirectory,
}

impl MergeConflictKind {
    /// Maps a tree-layer [`ConflictKind`] into its compact structured classification.
    #[must_use]
    pub const fn from_tree_conflict(kind: &ConflictKind) -> Self {
        match kind {
            ConflictKind::BothModified { .. } => Self::BothModified,
            ConflictKind::BothAdded { .. } => Self::BothAdded,
            ConflictKind::RemovedByOurs { .. } => Self::RemovedByOurs,
            ConflictKind::RemovedByTheirs { .. } => Self::RemovedByTheirs,
            ConflictKind::FileAndDirectory { .. } => Self::FileAndDirectory,
        }
    }
}

/// One conflicting path reported by `merge_branch` or `sync_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.merge_conflict_info")]
pub struct MergeConflictInfo {
    /// Path from the tree root that conflicted.
    pub path: TreePath,
    /// How the two branches diverged at `path`.
    pub kind: MergeConflictKind,
}

/// The input of `merge_branch`: merge the commit `from` points at into the head `into`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.merge_branch")]
#[tool(
    output = BranchMerged,
    doc = "Merges the commit the source head `from` points at into the head `into` (`engine/main` or a \
           `branch/<name>`; never `engine/deployed`, which only `publish_build` moves, nor `engine/upstream`). It \
           fast-forwards when `into`'s commit is in `from`'s history, and otherwise merges the two trees three ways \
           from their common base into a merge commit, each side's changes taken where the other left a path alone \
           and applying any explicit `resolutions` to conflicting paths. When unresolved conflicts remain, nothing \
           moves; `conflict_policy` controls whether the call refuses or reports structured `conflicts`.",
)]
pub struct MergeBranch {
    /// The source head merged from.
    pub from: Str,
    /// The head merged into, which moves: `engine/main`, `project/<id>`, or a `branch/<name>`.
    pub into: Str,
    /// Optional actor branch ownership enforced by host `SourceTools` (ADR-0008).
    pub owned_branch: Option<OwnedBranch>,
    /// Explicit resolutions for conflicting paths (`[]` when expecting an automatic merge).
    pub resolutions: Vec<ConflictResolution>,
    /// Whether unresolved conflicts refuse the call (`Refuse`) or return structured `BranchMerged` (`Report`).
    pub conflict_policy: MergeConflictPolicy,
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
    /// Unresolved conflicts remained (returned only when `conflict_policy` is [`MergeConflictPolicy::Report`]):
    /// nothing moved, and [`BranchMerged::conflicts`] lists every unresolved path.
    Conflicted,
}

/// What `merge_branch` answers: the head merged into, as it now stands, how it was merged, and any reported conflicts.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.branch_merged")]
pub struct BranchMerged {
    /// The head merged into.
    pub into: BranchHead,
    /// How.
    pub how: MergeHow,
    /// The commit merged from.
    pub from: Ref<Commit>,
    /// Unresolved conflicts when `how` is [`MergeHow::Conflicted`]; empty otherwise.
    pub conflicts: Vec<MergeConflictInfo>,
}

/// Which source head `sync_branch` merges into the session's owned feature branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.sync_from")]
pub enum SyncFrom {
    /// Sync from canonical `engine/main`.
    #[default]
    EngineMain,
    /// Sync from another named source head (for example `engine/deployed`, `branch/<name>`, or `project/<id>`).
    Head(Str),
}

/// Input of [`SyncBranchProgram`] (`sync_branch`): pulls/merges `from` into the agent's own bound feature branch and
/// updates the live session workspace to the resulting tree.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.sync_branch_input")]
pub struct SyncBranchInput {
    /// Live session workspace tree (bound automatically to the session's workspace slot, hidden from the model).
    pub tree: Ref<Tree>,
    /// Immutable actor branch ownership (bound automatically to `owned_branch`, hidden from the model).
    pub owned_branch: Ref<OwnedBranch>,
    /// Source head to merge from (`"EngineMain"` for `engine/main`, or `{"Head": "branch/..."}`).
    pub from: SyncFrom,
    /// Explicit resolutions for conflicting paths reported on a prior call (`[]` on the initial sync).
    pub resolutions: Vec<ConflictResolution>,
}

/// Outcome status of `sync_branch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.sync_branch_status")]
pub enum SyncBranchStatus {
    /// The owned branch already held `from`'s commit; nothing moved.
    UpToDate,
    /// The owned branch fast-forwarded cleanly to `from`'s commit.
    FastForward,
    /// A three-way merge commit (two parents: owned branch and `from`) landed cleanly on the owned branch.
    Merged,
    /// Unresolved conflicts remain in `conflicts`; nothing was merged and the workspace stayed unchanged.
    Conflicted,
}

/// Output of `sync_branch`: returns the resulting workspace `tree` (bound back to the session's workspace slot)
/// alongside branch state, any remaining conflicts, and next-step guidance.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.sync_branch_output")]
pub struct SyncBranchOutput {
    /// Resulting live workspace tree (bound back to the session's workspace slot).
    pub tree: Ref<Tree>,
    /// How the sync finished (`UpToDate`, `FastForward`, `Merged`, or `Conflicted`).
    pub status: SyncBranchStatus,
    /// The session's own branch that was synced.
    pub branch: Symbol,
    /// The commit `branch` now points at.
    pub commit: Ref<Commit>,
    /// Source head synced from (for example `engine/main`).
    pub from_head: Str,
    /// Commit `from_head` pointed at during the sync.
    pub from_commit: Ref<Commit>,
    /// Whether pending uncommitted workspace edits were committed onto `branch` prior to merging.
    pub workspace_committed: bool,
    /// Unresolved merge conflicts (empty unless `status` is [`SyncBranchStatus::Conflicted`]).
    pub conflicts: Vec<MergeConflictInfo>,
    /// Actionable resolution guidance when `status` is [`SyncBranchStatus::Conflicted`]; empty otherwise.
    pub guidance: Str,
}

/// Pull or merge `from` (`EngineMain` for `engine/main`, or a `Head` branch name) into your own feature branch,
/// committing any pending workspace edits first and rebinding your live workspace to the merged tree. When both sides
/// diverged, returns `status: "Conflicted"` with structured `conflicts` (`path`, `kind`) without merging; inspect both
/// sides with `read_file` and `read_history` (`ReadFileAt`), then re-call with `resolutions` (`KeepOurs`, `TakeTheirs`,
/// `Delete`, or `WriteText`). Examples: `{"from":"EngineMain","resolutions":[]}`;
/// `{"from":"EngineMain","resolutions":[{"path":"src/app.rs","action":{"WriteText":{"content":"fn main() {}"}}}]}`;
/// `{"from":{"Head":"branch/other"},"resolutions":[{"path":"README.md","action":"TakeTheirs"}]}`.
#[program(
    name = "bloomery.branch.sync_branch",
    effects = CallToolRequest,
    as = SyncBranchProgram,
)]
pub async fn sync_branch(input: &SyncBranchInput, env: &mut Env<_>) -> Result<SyncBranchOutput, FaultError> {
    let owned = env.read(input.owned_branch).await?;
    let target = owned.branch;
    owned.check_write(target).map_err(FaultError::new)?;
    let is_writable_branch = target.as_str().starts_with(BRANCH_PREFIX) || target.as_str().starts_with(PROJECT_PREFIX);
    if !is_writable_branch {
        return Err(FaultError::new(text!(
            "`sync_branch` only merges into an owned `{BRANCH_PREFIX}<name>` or `{PROJECT_PREFIX}<id>` branch, not \
             `{target}`"
        )));
    }

    let from_head = match &input.from {
        SyncFrom::EngineMain => Str::copy_str(MAIN_SOURCE.symbol().as_str()),
        SyncFrom::Head(head) => {
            let trimmed = head.as_str().trim();
            if trimmed.is_empty() {
                return Err(FaultError::new(text!("`from` head must not be empty")));
            }
            Str::copy_str(trimmed)
        }
    };

    let target_str = Str::copy_str(target.as_str());
    let committed: WorkspaceCommitted = env
        .call_typed(&CommitWorkspace {
            branch: target_str.clone(),
            tree: input.tree,
            message: text!("checkpoint workspace before syncing `{from_head}`"),
            owned_branch: Some(owned),
        })
        .await?;

    let merged: BranchMerged = env
        .call_typed(&MergeBranch {
            from: from_head.clone(),
            into: target_str,
            owned_branch: Some(owned),
            resolutions: input.resolutions.clone(),
            conflict_policy: MergeConflictPolicy::Report,
        })
        .await?;

    let (status, tree, guidance) = match merged.how {
        MergeHow::UpToDate => (SyncBranchStatus::UpToDate, merged.into.tree, Str::empty()),
        MergeHow::FastForward => (SyncBranchStatus::FastForward, merged.into.tree, Str::empty()),
        MergeHow::Merged => (SyncBranchStatus::Merged, merged.into.tree, Str::empty()),
        MergeHow::Conflicted => (
            SyncBranchStatus::Conflicted,
            input.tree,
            text!(
                "Inspect your version with `read_file` and `{from_head}` with `read_history` \
                 (`{{\"query\":{{\"ReadFileAt\":{{\"revision\":\"{from_head}\",\"path\":\"<path>\"}}}}}}`), then \
                 re-call `sync_branch` with `resolutions` (`KeepOurs`, `TakeTheirs`, `Delete`, or \
                 `{{\"WriteText\":{{\"content\":\"...\"}}}}`)."
            ),
        ),
    };

    Ok(SyncBranchOutput {
        tree,
        status,
        branch: merged.into.head,
        commit: merged.into.commit,
        from_head,
        from_commit: merged.from,
        workspace_committed: committed.changed,
        conflicts: merged.conflicts,
        guidance,
    })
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
#[program(
    name = "bloomery.branch.commit_workspace",
    effects = CallToolRequest,
    doc = CommitWorkspace::DOC,
    as = CommitWorkspaceProgram,
)]
pub async fn commit_workspace(
    input: &CommitWorkspaceInput,
    env: &mut Env<_>,
) -> Result<WorkspaceCommitted, FaultError> {
    let owned = env.read(input.owned_branch).await?;
    let target = Symbol::parse(input.branch.as_str())
        .map_err(|error| FaultError::new(text!("invalid branch `{}`: {error}", input.branch)))?;
    owned.check_write(target).map_err(FaultError::new)?;
    let req = CommitWorkspace {
        branch: input.branch.clone(),
        tree: input.tree,
        message: input.message.clone(),
        owned_branch: Some(owned),
    };
    Ok(env.call_typed(&req).await?)
}
