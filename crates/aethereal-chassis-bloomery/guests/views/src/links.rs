//! Cross-branch Merkle link tool specifications and snapshots (`link_branch`, `sync_link`, `unlink_branch`,
//! `list_links`) shared across the runtime host, genesis program bundle, and Desk UI (ADR-0068).

use crate::branch::OwnedBranch;
use aethereal_bloomery_journal::{Ref, Symbol};
use aethereal_bloomery_tree::{BranchLink, Commit, LinkTarget, Tree, TreePath};
use aethereal_data::{Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec::Vec;

/// Live freshness status of one [`BranchLink`] compared against its upstream head's current Merkle hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.link_status")]
pub enum LinkStatus {
    /// Pinned `target` matches the upstream `(head, source_path)`'s current Merkle hash.
    UpToDate,
    /// Upstream `(head, source_path)` has a different Merkle hash ready to sync.
    UpdateAvailable {
        /// Current Merkle target on the upstream head.
        upstream_target: LinkTarget,
    },
    /// Either the upstream `head` is unset or `source_path` is missing or unsupported on that head.
    UpstreamMissing,
}

/// One mounted cross-branch link and its live freshness status.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.listed_link")]
pub struct ListedLink {
    /// Local mount path inside the branch's tree.
    pub local_path: TreePath,
    /// Mounted link metadata and currently pinned Merkle target.
    pub link: BranchLink,
    /// Live freshness status against the upstream head.
    pub status: LinkStatus,
}

/// Every [`BranchLink`] mounted on a branch, paired with its live freshness status.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.branch_links")]
pub struct BranchLinks {
    /// Branch head inspected.
    pub branch: Symbol,
    /// Root tree of the branch's head commit.
    pub tree: Ref<Tree>,
    /// Mounted cross-branch links in canonical path order.
    pub links: Vec<ListedLink>,
}

/// Input of `list_links`: list all cross-branch links on `branch` with live Merkle freshness status.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.list_links")]
#[tool(
    output = BranchLinks,
    doc = "Lists every cross-branch Merkle link mounted on `branch` alongside its live \
           freshness                                status (`UpToDate`, `UpdateAvailable`, or `UpstreamMissing`) by \
           comparing each link's                                pinned target hash against the upstream head's current \
           Merkle hash. Read only.",
)]
pub struct ListLinks {
    /// Source branch head to inspect (e.g. `project/world-director`, `branch/desk-1`, `engine/main`).
    pub branch: Str,
}

/// Input of `link_branch`: mount `(head, source_path)` as a read-only cross-branch Merkle link at `local_path` on
/// `branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.link_branch")]
#[tool(
    output = LinkUpdated,
    doc = "Mounts an upstream branch root (`source_path: null`), subdirectory, or single file \
           from                                `head` as a read-only cross-branch Merkle link at `local_path` on \
           `branch`                                (`branch/<name>` or `project/<id>`), and commits the updated tree \
           atomically. Calling                                again at the same `local_path` replaces or updates the \
           link metadata (including `follow`).",
)]
pub struct LinkBranch {
    /// Target branch to update (`branch/<name>` or `project/<id>`).
    pub branch: Str,
    /// Local mount path inside `branch`'s tree (e.g. `assets/wren` or `assets/wren.sculpt`).
    pub local_path: TreePath,
    /// Upstream Journal head symbol to mount from (e.g. `project/character-atelier`).
    pub head: Str,
    /// Optional subpath inside `head`'s root tree (`None` mounts the entire branch root).
    pub source_path: Option<TreePath>,
    /// `true` = auto-advance on `sync_link` with `follow_only: true`; `false` = stay pinned until explicit update.
    pub follow: bool,
    /// Optional actor branch ownership enforced by host `SourceTools` (Bloomery ADR-0008).
    pub owned_branch: Option<OwnedBranch>,
}

/// Result of `link_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.link_updated")]
pub struct LinkUpdated {
    /// Branch updated.
    pub branch: Symbol,
    /// Head commit of `branch` after the operation.
    pub commit: Ref<Commit>,
    /// Root tree of `branch` after the operation.
    pub tree: Ref<Tree>,
    /// Local mount path of the link.
    pub local_path: TreePath,
    /// Resulting link entry placed in `tree`.
    pub link: BranchLink,
    /// Whether a new commit was written (`false` when an identical link was already present).
    pub changed: bool,
}

/// Input of `sync_link`: advance one or all stale cross-branch links on `branch` whose upstream Merkle hash changed.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.sync_link")]
#[tool(
    output = SyncLinksOutcome,
    doc = "Syncs one (`local_path`) or all (`local_path: null`) cross-branch links on `branch` \
           by                                comparing each link's pinned target against the upstream head's current \
           Merkle hash.                                Unchanged hashes are a zero-op (no commit written). Set \
           `follow_only: true` with                                `local_path: null` to auto-advance only `follow: \
           true` links.",
)]
pub struct SyncLink {
    /// Target branch to update (`branch/<name>` or `project/<id>`).
    pub branch: Str,
    /// Specific link path to sync, or `None` to sync all stale links on `branch`.
    pub local_path: Option<TreePath>,
    /// When `local_path` is `None` and `follow_only` is `true`, only advance links with `follow: true`.
    pub follow_only: bool,
    /// Optional actor branch ownership enforced by host `SourceTools` (Bloomery ADR-0008).
    pub owned_branch: Option<OwnedBranch>,
}

/// One link whose pinned target advanced during `sync_link`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.synced_link")]
pub struct SyncedLink {
    /// Local mount path of the updated link.
    pub local_path: TreePath,
    /// Upstream head mounted by the link.
    pub head: Symbol,
    /// Target reference before syncing.
    pub previous_target: LinkTarget,
    /// Target reference after syncing.
    pub new_target: LinkTarget,
}

/// Result of `sync_link`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.sync_links_outcome")]
pub struct SyncLinksOutcome {
    /// Branch checked/updated.
    pub branch: Symbol,
    /// Head commit of `branch` after syncing.
    pub commit: Ref<Commit>,
    /// Root tree of `branch` after syncing.
    pub tree: Ref<Tree>,
    /// Links whose Merkle target actually changed and were updated.
    pub updated: Vec<SyncedLink>,
    /// Links whose upstream Merkle hash matched `link.target` (zero-op).
    pub unchanged: Vec<TreePath>,
    /// Links whose upstream head or `source_path` was missing (skipped during bulk sync).
    pub missing: Vec<TreePath>,
    /// `true` iff at least one link target changed and a new commit was appended.
    pub changed: bool,
}

/// Input of `unlink_branch`: remove the cross-branch link at `local_path` on `branch` without touching upstream.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.branch_tools.unlink_branch")]
#[tool(
    output = LinkRemoved,
    doc = "Removes the cross-branch Merkle link at `local_path` on `branch` without touching \
           the                                upstream branch, pruning directories left empty and committing the \
           updated tree.",
)]
pub struct UnlinkBranch {
    /// Target branch to update (`branch/<name>` or `project/<id>`).
    pub branch: Str,
    /// Local mount path of the [`BranchLink`] to remove.
    pub local_path: TreePath,
    /// Optional actor branch ownership enforced by host `SourceTools` (Bloomery ADR-0008).
    pub owned_branch: Option<OwnedBranch>,
}

/// Result of `unlink_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_tools.link_removed")]
pub struct LinkRemoved {
    /// Branch updated.
    pub branch: Symbol,
    /// Head commit of `branch` after unlinking.
    pub commit: Ref<Commit>,
    /// Root tree of `branch` after unlinking.
    pub tree: Ref<Tree>,
    /// Local mount path that was unlinked.
    pub local_path: TreePath,
    /// The link entry removed from `branch`.
    pub removed: BranchLink,
}
