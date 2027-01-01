//! Merkle-tree watch scopes, content digests, and coalescing reload phases for live branch watching in
//! [`ViewerBridge`](super::ViewerBridge).

use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_stage::ViewerTargetKind;
use aethereal_bloomery_tree::{BranchLink, Commit, LinkTarget, Node, TreePath};
use aethereal_data::{Digest, Plain};

/// Which Merkle node in a branch commit tree determines whether an open viewer target changed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.watch_scope")]
pub(super) enum WatchScope {
    /// Watch the node at this path (`Blob` for a single file, `Tree` for a directory or enclosing bundle directory).
    Path(TreePath),
    /// Watch the branch root `Tree` (used when an asset bundle manifest sits at repository root).
    RootTree,
}

/// Content digest of the watched file or enclosing bundle directory in a branch commit tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.watched_digest")]
pub(super) enum WatchedDigest {
    /// Content digest of a single file blob (or blob link).
    Blob(Digest),
    /// Content digest of a directory `Tree` (bundle directory, directory link, or root tree).
    Tree(Digest),
    /// Content digest of an inline symlink target string.
    Symlink(Digest),
    /// The watched path is absent in the commit tree.
    Missing,
    /// Fallback when the branch head has no `Commit` artifact recorded in `Journal`.
    Unresolved(Seq),
}

/// Coalescing state for asynchronous branch-head Merkle digest checks on one open file tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer_bridge.reload_phase")]
pub(super) enum ReloadPhase {
    /// No branch-update digest check is currently in flight.
    #[default]
    Idle,
    /// Walking `commit` to check whether the watched Merkle digest changed.
    Checking { revision: Seq, commit: Ref<Commit> },
    /// A digest check is in flight, and a newer branch commit arrived meanwhile; re-check once the current walk settles.
    CheckingWithPending { revision: Seq, commit: Ref<Commit>, pending_revision: Seq, pending_commit: Ref<Commit> },
}

/// Returns whether `path` names a bundle manifest file (`ichor.asset.bin`) whose sibling files belong to the same
/// enclosing bundle directory.
#[must_use]
fn is_bundle_manifest(path: &TreePath) -> bool {
    path.file_name().as_str() == aethereal_ichor_asset::MANIFEST_FILE
}

/// Computes the Merkle [`WatchScope`] for an opened file or bundle directory.
///
/// Bundle manifests (`ichor.asset.bin`) watch their enclosing directory `Tree` so edits to any sibling slot (`form.bin`,
/// `rig.bin`, `likeness.bin`, `materials.bin`, `*.sculpt`, or nested files) change the watched `Ref<Tree>` digest in
/// one comparison while edits outside that directory leave the digest identical.
#[must_use]
pub(super) fn watch_scope_for(path: &TreePath, kind: ViewerTargetKind) -> WatchScope {
    match kind {
        ViewerTargetKind::Directory => WatchScope::Path(path.clone()),
        ViewerTargetKind::File if is_bundle_manifest(path) => {
            path.parent().map_or(WatchScope::RootTree, WatchScope::Path)
        }
        ViewerTargetKind::File => WatchScope::Path(path.clone()),
    }
}

/// Extracts the [`WatchedDigest`] of a resolved tree [`Node`].
#[must_use]
pub(super) fn node_digest(node: &Node) -> WatchedDigest {
    match node {
        Node::File(blob) | Node::Executable(blob) | Node::Link(BranchLink { target: LinkTarget::Blob(blob), .. }) => {
            WatchedDigest::Blob(blob.digest())
        }
        Node::Directory(tree) | Node::Link(BranchLink { target: LinkTarget::Tree(tree), .. }) => {
            WatchedDigest::Tree(tree.digest())
        }
        Node::Symlink(target) => WatchedDigest::Symlink(Digest::of(target.as_str().as_bytes())),
    }
}

#[cfg(test)]
mod tests {
    use super::{WatchScope, WatchedDigest, node_digest, watch_scope_for};
    use aethereal_bloomery_journal::{Batch, Blob, Symbol};
    use aethereal_bloomery_stage::ViewerTargetKind;
    use aethereal_bloomery_tree::{BranchLink, LinkTarget, Node, SymlinkTarget, Tree, TreePath};
    use aethereal_data::Digest;

    #[test]
    fn watch_scope_targets_enclosing_directory_for_bundle_manifests_and_file_for_sculpts() {
        let nested_manifest = TreePath::parse("characters/figure/ichor.asset.bin").expect("valid path");
        assert_eq!(
            watch_scope_for(&nested_manifest, ViewerTargetKind::File),
            WatchScope::Path(TreePath::parse("characters/figure").expect("parent"))
        );

        let root_manifest = TreePath::parse("ichor.asset.bin").expect("valid path");
        assert_eq!(watch_scope_for(&root_manifest, ViewerTargetKind::File), WatchScope::RootTree);

        let bundle_dir = TreePath::parse("characters/figure").expect("valid dir");
        assert_eq!(watch_scope_for(&bundle_dir, ViewerTargetKind::Directory), WatchScope::Path(bundle_dir));

        let sculpt = TreePath::parse("characters/figure/head.sculpt").expect("valid sculpt");
        assert_eq!(watch_scope_for(&sculpt, ViewerTargetKind::File), WatchScope::Path(sculpt));
    }

    #[test]
    fn node_digest_distinguishes_files_directories_links_and_symlinks() {
        let mut batch = Batch::new();
        let blob_ref = batch.stage(&Blob(b"blob-v1".to_vec())).expect("stage blob");
        let tree_ref = batch.stage(&Tree::empty()).expect("stage tree");
        let link_blob = BranchLink {
            head: Symbol::new("branch/upstream"),
            source_path: None,
            target: LinkTarget::Blob(blob_ref),
            follow: false,
        };
        let link_tree = BranchLink {
            head: Symbol::new("branch/upstream"),
            source_path: None,
            target: LinkTarget::Tree(tree_ref),
            follow: true,
        };
        let symlink = SymlinkTarget::parse("../head.sculpt").expect("valid symlink");

        assert_eq!(node_digest(&Node::File(blob_ref)), WatchedDigest::Blob(blob_ref.digest()));
        assert_eq!(node_digest(&Node::Executable(blob_ref)), WatchedDigest::Blob(blob_ref.digest()));
        assert_eq!(node_digest(&Node::Link(link_blob)), WatchedDigest::Blob(blob_ref.digest()));
        assert_eq!(node_digest(&Node::Directory(tree_ref)), WatchedDigest::Tree(tree_ref.digest()));
        assert_eq!(node_digest(&Node::Link(link_tree)), WatchedDigest::Tree(tree_ref.digest()));
        assert_eq!(node_digest(&Node::Symlink(symlink)), WatchedDigest::Symlink(Digest::of(b"../head.sculpt")));
    }
}
