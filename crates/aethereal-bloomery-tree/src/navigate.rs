//! Reading a tree by path: [`lookup`], [`lookup_raw`], [`list`], [`list_links`], [`find_enclosing_link`], and
//! [`resolve_link_target`] (ADR-0068).

use crate::diff::child;
use crate::spine::{Absent, LinkMode, Walk, walk};
use crate::{BranchLink, LinkTarget, Node, Tree, TreeError, TreePath, TreeRead};
use aethereal_bloomery_journal::Ref;
use alloc::vec::Vec;

/// The node at `path` in the tree `root`, transparently following tree-targeted [`Node::Link`] segments: none when
/// the tree holds nothing there.
///
/// # Errors
///
/// [`TreeError::NotADirectory`] when the path walks through an entry that is neither a directory nor a tree link,
/// [`TreeError::TooManyLinks`] when it walks through more than 16 links, and [`TreeError::Store`] when a tree cannot be
/// read.
pub fn lookup<S: TreeRead>(store: &S, root: Ref<Tree>, path: &TreePath) -> Result<Option<Node>, TreeError<S::Error>> {
    let Walk::Reached(spine) = walk(store, root, path, Absent::Stop, LinkMode::Follow)? else {
        return Ok(None);
    };

    Ok(spine.holder().get(&path.file_name()).cloned())
}

/// The node at `path` in the local tree `root` without descending through any [`Node::Link`].
///
/// Returns `Ok(None)` when a segment is missing, and [`TreeError::ReadOnlyLink`] when an intermediate segment is a
/// [`Node::Link`].
///
/// # Errors
///
/// [`TreeError::ReadOnlyLink`], [`TreeError::NotADirectory`], or [`TreeError::Store`].
pub fn lookup_raw<S: TreeRead>(
    store: &S,
    root: Ref<Tree>,
    path: &TreePath,
) -> Result<Option<Node>, TreeError<S::Error>> {
    let Walk::Reached(spine) = walk(store, root, path, Absent::Stop, LinkMode::Refuse)? else {
        return Ok(None);
    };

    Ok(spine.holder().get(&path.file_name()).cloned())
}

/// Finds the [`Node::Link`] at or above `path` in `root`, if any, without crossing into linked trees.
///
/// # Errors
///
/// [`TreeError::Store`] when a local directory along `path` cannot be read.
pub fn find_enclosing_link<S: TreeRead>(
    store: &S,
    root: Ref<Tree>,
    path: &TreePath,
) -> Result<Option<(TreePath, BranchLink)>, TreeError<S::Error>> {
    let mut current = store.read_tree(root).map_err(TreeError::Store)?;
    if let Some(parent) = path.parent() {
        for (index, name) in parent.names().enumerate() {
            match current.get(&name) {
                Some(Node::Link(link)) => return Ok(Some((path.ancestor(index + 1), link.clone()))),
                Some(Node::Directory(sub)) => {
                    current = store.read_tree(*sub).map_err(TreeError::Store)?;
                }
                Some(Node::File(_) | Node::Executable(_) | Node::Symlink(_)) | None => return Ok(None),
            }
        }
    }
    if let Some(Node::Link(link)) = current.get(&path.file_name()) {
        return Ok(Some((path.clone(), link.clone())));
    }

    Ok(None)
}

/// The directory at `path` in the tree `root`, or the root itself for no path: its entries are in the canonical order of
/// their names. Tree-targeted [`Node::Link`]s are listed transparently like directories.
///
/// # Errors
///
/// [`TreeError::NotFound`] when nothing is at the path, [`TreeError::NotADirectory`] when what is there, or an entry
/// the path walks through, is not a directory or tree link, [`TreeError::TooManyLinks`] when the path walks through
/// more than 16 links, and [`TreeError::Store`] when a tree cannot be read.
pub fn list<S: TreeRead>(store: &S, root: Ref<Tree>, path: Option<&TreePath>) -> Result<Tree, TreeError<S::Error>> {
    let Some(path) = path else {
        return store.read_tree(root).map_err(TreeError::Store);
    };

    match lookup(store, root, path)? {
        Some(Node::Directory(tree) | Node::Link(BranchLink { target: LinkTarget::Tree(tree), .. })) => {
            store.read_tree(tree).map_err(TreeError::Store)
        }
        Some(
            Node::File(_)
            | Node::Executable(_)
            | Node::Symlink(_)
            | Node::Link(BranchLink { target: LinkTarget::Blob(_), .. }),
        ) => Err(TreeError::NotADirectory { path: path.clone() }),
        None => Err(TreeError::NotFound { path: path.clone() }),
    }
}

/// Lists every [`Node::Link`] owned directly by the tree `root` (and its local subdirectories), in canonical sorted
/// path order, stopping at link boundaries without walking linked subtrees.
///
/// # Errors
///
/// [`TreeError::PathTooLong`] when a directory is nested past 1024 bytes, or [`TreeError::Store`] when a tree cannot
/// be read.
pub fn list_links<S: TreeRead>(store: &S, root: Ref<Tree>) -> Result<Vec<(TreePath, BranchLink)>, TreeError<S::Error>> {
    let mut found = Vec::new();
    let mut stack: Vec<(Option<TreePath>, Ref<Tree>)> = Vec::from([(None, root)]);

    while let Some((prefix, tree_ref)) = stack.pop() {
        let tree = store.read_tree(tree_ref).map_err(TreeError::Store)?;
        let mut subdirs = Vec::new();
        for (name, node) in tree.entries {
            let entry_path = child(prefix.as_ref(), &name)?;
            match node {
                Node::Directory(sub) => subdirs.push((Some(entry_path), sub)),
                Node::Link(link) => found.push((entry_path, link)),
                Node::File(_) | Node::Executable(_) | Node::Symlink(_) => {}
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }

    found.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(found)
}

/// Resolves an optional `source_path` inside an upstream branch's `upstream_root` into a pinned [`LinkTarget`].
///
/// - `source_path: None` mounts the entire upstream branch root as [`LinkTarget::Tree`].
/// - `source_path: Some(path)` resolves `path` (following nested [`Node::Link`]s transparently) into either
///   [`LinkTarget::Tree`] (for a directory or tree link) or [`LinkTarget::Blob`] (for a file, executable, or blob
///   link).
///
/// # Errors
///
/// [`TreeError::NotFound`], [`TreeError::NotADirectory`], [`TreeError::UnsupportedLinkTarget`], or
/// [`TreeError::Store`].
pub fn resolve_link_target<S: TreeRead>(
    store: &S,
    upstream_root: Ref<Tree>,
    source_path: Option<&TreePath>,
) -> Result<LinkTarget, TreeError<S::Error>> {
    let Some(path) = source_path else {
        let _ = store.read_tree(upstream_root).map_err(TreeError::Store)?;
        return Ok(LinkTarget::Tree(upstream_root));
    };

    match lookup(store, upstream_root, path)? {
        Some(Node::Directory(tree)) => Ok(LinkTarget::Tree(tree)),
        Some(Node::File(blob) | Node::Executable(blob)) => Ok(LinkTarget::Blob(blob)),
        Some(Node::Link(nested)) => Ok(nested.target),
        Some(Node::Symlink(_)) => Err(TreeError::UnsupportedLinkTarget { path: path.clone() }),
        None => Err(TreeError::NotFound { path: path.clone() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Sample, blob, directory, file, name, path};
    use crate::{MemoryStore, Name, SymlinkTarget};
    use aethereal_bloomery_journal::Symbol;
    use alloc::vec::Vec;

    /// The names of `tree`'s entries, in order.
    fn names(tree: Tree) -> Vec<Name> {
        tree.entries.into_keys().collect()
    }

    #[test]
    fn lookup_walks_down_and_misses_without_error() {
        // Catches a walk that reads the last segment as a directory, or that reports an absent directory as an error
        // rather than a miss.
        let sample = Sample::new();
        assert_eq!(lookup(&sample.store, sample.root, &path("src/lib.rs")), Ok(Some(file(b"lib"))));
        assert_eq!(lookup(&sample.store, sample.root, &path("src/text")), Ok(Some(Node::Directory(sample.text))));
        assert_eq!(lookup(&sample.store, sample.root, &path("src/main.rs")), Ok(None));
        assert_eq!(lookup(&sample.store, sample.root, &path("absent/lib.rs")), Ok(None));
    }

    #[test]
    fn a_file_in_the_middle_of_a_path_is_named_in_the_error() {
        // Catches a walk that reads through a file as if it were an empty directory, so a typo in a path is a miss,
        // and an error that names the whole path rather than the file it met.
        let sample = Sample::new();
        let error = TreeError::NotADirectory { path: path("README.md") };
        assert_eq!(lookup(&sample.store, sample.root, &path("README.md/x/y")), Err(error.clone()));
        assert_eq!(list(&sample.store, sample.root, Some(&path("README.md"))), Err(error));
    }

    #[test]
    fn list_reads_the_root_or_a_directory_and_refuses_what_is_absent() {
        // Catches a list of an absent directory that reads as an empty one, and a list of a path that reads its
        // parent.
        let sample = Sample::new();
        let listed = list(&sample.store, sample.root, None).map(names);
        assert_eq!(listed, Ok([name("README.md"), name("src")].into()));
        let listed = list(&sample.store, sample.root, Some(&path("src"))).map(names);
        assert_eq!(listed, Ok([name("lib.rs"), name("text")].into()));
        let absent = TreeError::NotFound { path: path("docs") };
        assert_eq!(list(&sample.store, sample.root, Some(&path("docs"))), Err(absent));
    }

    #[test]
    fn lookup_and_list_read_transparently_through_tree_and_blob_links() {
        // Catches a navigation walk that fails to descend into LinkTarget::Tree or exposes a LinkTarget::Blob as a
        // directory, and checks list_links stops at link boundaries without re-walking linked trees.
        let mut store = MemoryStore::new();
        let head = Symbol::new("project/character-atelier");
        let sculpt_blob = blob(b"zephyr-mesh");
        let shader_blob = blob(b"fn fs_main() {}");

        let nested_link = BranchLink {
            target: LinkTarget::Blob(sculpt_blob),
            head: Symbol::new("project/base-meshes"),
            source_path: Some(path("zephyr.sculpt")),
            follow: false,
        };
        let upstream_zephyr = directory(
            &mut store,
            [
                ("zephyr.sculpt", Node::File(sculpt_blob)),
                ("shader.wgsl", Node::File(shader_blob)),
                ("base.sculpt", Node::Link(nested_link)),
            ],
        );
        let upstream_exports = directory(&mut store, [("zephyr", Node::Directory(upstream_zephyr))]);
        let upstream_root = directory(
            &mut store,
            [
                ("exports", Node::Directory(upstream_exports)),
                ("notes.md", file(b"unrelated")),
                ("sym", Node::Symlink(SymlinkTarget::parse("notes.md").expect("valid symlink"))),
            ],
        );

        let root_target = resolve_link_target(&store, upstream_root, None).expect("branch root resolves");
        assert_eq!(root_target, LinkTarget::Tree(upstream_root));
        let sub_target =
            resolve_link_target(&store, upstream_root, Some(&path("exports/zephyr"))).expect("subfolder resolves");
        assert_eq!(sub_target, LinkTarget::Tree(upstream_zephyr));
        let file_target = resolve_link_target(&store, upstream_root, Some(&path("exports/zephyr/zephyr.sculpt")))
            .expect("single file resolves");
        assert_eq!(file_target, LinkTarget::Blob(sculpt_blob));
        let nested_target = resolve_link_target(&store, upstream_root, Some(&path("exports/zephyr/base.sculpt")))
            .expect("nested link resolves");
        assert_eq!(nested_target, LinkTarget::Blob(sculpt_blob));
        assert_eq!(
            resolve_link_target(&store, upstream_root, Some(&path("sym"))),
            Err(TreeError::UnsupportedLinkTarget { path: path("sym") })
        );

        let dir_link = BranchLink { target: sub_target, head, source_path: Some(path("exports/zephyr")), follow: true };
        let file_link = BranchLink {
            target: file_target,
            head,
            source_path: Some(path("exports/zephyr/zephyr.sculpt")),
            follow: false,
        };
        let assets = directory(
            &mut store,
            [("zephyr", Node::Link(dir_link.clone())), ("zephyr.sculpt", Node::Link(file_link.clone()))],
        );
        let world_root =
            directory(&mut store, [("assets", Node::Directory(assets)), ("world.rs", file(b"fn main() {}"))]);

        assert_eq!(lookup(&store, world_root, &path("assets/zephyr/zephyr.sculpt")), Ok(Some(Node::File(sculpt_blob))));
        assert_eq!(lookup(&store, world_root, &path("assets/zephyr/shader.wgsl")), Ok(Some(Node::File(shader_blob))));
        assert_eq!(
            lookup(&store, world_root, &path("assets/zephyr.sculpt")).map(|n| n.and_then(|v| v.readable_blob())),
            Ok(Some(sculpt_blob))
        );
        assert_eq!(
            lookup(&store, world_root, &path("assets/zephyr.sculpt/child")),
            Err(TreeError::NotADirectory { path: path("assets/zephyr.sculpt") })
        );

        let listed = list(&store, world_root, Some(&path("assets/zephyr"))).map(names);
        assert_eq!(listed, Ok([name("base.sculpt"), name("shader.wgsl"), name("zephyr.sculpt")].into()));
        assert_eq!(
            list(&store, world_root, Some(&path("assets/zephyr.sculpt"))),
            Err(TreeError::NotADirectory { path: path("assets/zephyr.sculpt") })
        );

        // `list_links` returns only links owned directly by `world_root`, not `base.sculpt` inside the linked tree.
        let links = list_links(&store, world_root).expect("list_links succeeds");
        assert_eq!(
            links,
            alloc::vec![(path("assets/zephyr"), dir_link.clone()), (path("assets/zephyr.sculpt"), file_link)]
        );
        assert_eq!(
            find_enclosing_link(&store, world_root, &path("assets/zephyr/shader.wgsl")),
            Ok(Some((path("assets/zephyr"), dir_link)))
        );
        assert_eq!(find_enclosing_link(&store, world_root, &path("world.rs")), Ok(None));
    }
}
