//! Changing a tree by path: [`write()`], [`remove`], [`move_entry`], [`put_link`], and [`remove_link`] (ADR-0068).
//!
//! Each copies only the spine of the path it changes, the directories from the root down to the one that holds the
//! entry, and writes them back up: every other subtree keeps its reference, so an edit of one file in a large tree
//! writes as many trees as the path is deep. Regular mutations never cross into or overwrite a read-only
//! [`Node::Link`].

use crate::spine::{Absent, LinkMode, Walk, walk};
use crate::{BranchLink, Node, Tree, TreeError, TreePath, TreeWrite, find_enclosing_link, lookup};
use aethereal_bloomery_journal::Ref;

/// What [`remove`] took out, and the tree left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The root of the tree without the entry.
    pub root: Ref<Tree>,
    /// The node the entry held.
    pub node: Node,
}

/// The root of the tree `root` with `node` at `path`, in place of what was there, and every directory the path names
/// made where the tree has none.
///
/// # Errors
///
/// [`TreeError::ReadOnlyLink`] when `path` is at or beneath a [`Node::Link`], [`TreeError::NotADirectory`] when the
/// path walks through an entry that is not a directory, and [`TreeError::Store`] when a tree cannot be read or
/// written.
pub fn write<S: TreeWrite>(
    store: &mut S,
    root: Ref<Tree>,
    path: &TreePath,
    node: Node,
) -> Result<Ref<Tree>, TreeError<S::Error>> {
    let mut spine = match walk(store, root, path, Absent::Create, LinkMode::Refuse)? {
        Walk::Reached(spine) => spine,
        Walk::Absent { depth } => return Err(TreeError::NotFound { path: path.ancestor(depth) }),
    };

    if let Some(Node::Link(link)) = spine.holder().get(&path.file_name()) {
        return Err(TreeError::read_only_link(path.clone(), path.clone(), link.head));
    }

    spine.holder_mut().entries.insert(path.file_name(), node);
    spine.rebuild(store)
}

/// Places or replaces a [`Node::Link`] at `local_path`, making missing local parent directories as needed.
///
/// Refuses to descend through an existing ancestor [`Node::Link`] so a mounted read-only subtree can never be mutated.
///
/// # Errors
///
/// [`TreeError::ReadOnlyLink`] when an ancestor of `local_path` is already a [`Node::Link`],
/// [`TreeError::NotADirectory`] when an ancestor is a file or symlink, and [`TreeError::Store`] when a tree cannot be
/// read or written.
pub fn put_link<S: TreeWrite>(
    store: &mut S,
    root: Ref<Tree>,
    local_path: &TreePath,
    link: BranchLink,
) -> Result<Ref<Tree>, TreeError<S::Error>> {
    let mut spine = match walk(store, root, local_path, Absent::Create, LinkMode::Refuse)? {
        Walk::Reached(spine) => spine,
        Walk::Absent { depth } => return Err(TreeError::NotFound { path: local_path.ancestor(depth) }),
    };

    spine.holder_mut().entries.insert(local_path.file_name(), Node::Link(link));
    spine.rebuild(store)
}

/// Removes the [`Node::Link`] entry at `local_path` without touching the upstream branch, pruning directories left
/// empty just like [`remove`].
///
/// # Errors
///
/// [`TreeError::NotFound`] when nothing is at `local_path`, [`TreeError::NotALink`] when what is at `local_path` is
/// not a [`Node::Link`], [`TreeError::ReadOnlyLink`] when an ancestor of `local_path` is a [`Node::Link`],
/// [`TreeError::NotADirectory`] when an ancestor is not a directory, and [`TreeError::Store`] on store failure.
pub fn remove_link<S: TreeWrite>(
    store: &mut S,
    root: Ref<Tree>,
    local_path: &TreePath,
) -> Result<(Ref<Tree>, BranchLink), TreeError<S::Error>> {
    let mut spine = match walk(store, root, local_path, Absent::Stop, LinkMode::Refuse)? {
        Walk::Reached(spine) => spine,
        Walk::Absent { depth } => return Err(TreeError::NotFound { path: local_path.ancestor(depth) }),
    };

    let name = local_path.file_name();
    match spine.holder().get(&name) {
        Some(Node::Link(_)) => {}
        Some(_) => return Err(TreeError::NotALink { path: local_path.clone() }),
        None => return Err(TreeError::NotFound { path: local_path.clone() }),
    }

    let Some(Node::Link(link)) = spine.holder_mut().entries.remove(name.as_str()) else {
        return Err(TreeError::NotFound { path: local_path.clone() });
    };

    let root = spine.pruned().rebuild(store)?;
    Ok((root, link))
}

/// The root of the tree `root` without the entry at `path`, and the node it held. Each directory the removal leaves
/// empty is removed with it, from the one that held the entry up to the nearest that still holds another: a tree holds
/// no empty directory but its root, which a removal of its last entry leaves as [`Tree::empty`].
///
/// # Errors
///
/// [`TreeError::ReadOnlyLink`] when `path` is at or beneath a [`Node::Link`], [`TreeError::NotFound`] when nothing is
/// at the path, [`TreeError::NotADirectory`] when the path walks through an entry that is not a directory, and
/// [`TreeError::Store`] when a tree cannot be read or written.
pub fn remove<S: TreeWrite>(store: &mut S, root: Ref<Tree>, path: &TreePath) -> Result<Removed, TreeError<S::Error>> {
    let mut spine = match walk(store, root, path, Absent::Stop, LinkMode::Refuse)? {
        Walk::Reached(spine) => spine,
        Walk::Absent { depth } => return Err(TreeError::NotFound { path: path.ancestor(depth) }),
    };

    if let Some(Node::Link(link)) = spine.holder().get(&path.file_name()) {
        return Err(TreeError::read_only_link(path.clone(), path.clone(), link.head));
    }

    let Some(node) = spine.holder_mut().entries.remove(path.file_name().as_str()) else {
        return Err(TreeError::NotFound { path: path.clone() });
    };

    let root = spine.pruned().rebuild(store)?;
    Ok(Removed { root, node })
}

/// The root of the tree `root` with the entry at `from` moved to `to`, making every directory `to` names where the tree
/// has none. A directory moves whole, its tree's reference kept, and each directory the move leaves empty is removed,
/// as [`remove`] removes it.
///
/// # Errors
///
/// [`TreeError::MoveIntoItself`] when `to` is `from` or lies beneath it, [`TreeError::ReadOnlyLink`] when either path
/// is at or beneath a [`Node::Link`], [`TreeError::Exists`] when something is at `to` already, [`TreeError::NotFound`]
/// when nothing is at `from`, [`TreeError::NotADirectory`] when either path walks through an entry that is not a
/// directory, and [`TreeError::Store`] when a tree cannot be read or written.
pub fn move_entry<S: TreeWrite>(
    store: &mut S,
    root: Ref<Tree>,
    from: &TreePath,
    to: &TreePath,
) -> Result<Ref<Tree>, TreeError<S::Error>> {
    if to.starts_with(from) {
        return Err(TreeError::MoveIntoItself { from: from.clone(), to: to.clone() });
    }
    if let Some((link_path, link)) = find_enclosing_link(store, root, from)? {
        return Err(TreeError::read_only_link(from.clone(), link_path, link.head));
    }
    if let Some((link_path, link)) = find_enclosing_link(store, root, to)? {
        return Err(TreeError::read_only_link(to.clone(), link_path, link.head));
    }

    // `to` is neither `from` nor beneath it, so what is at `to` is the same before the entry is taken out as after.
    let existing = lookup(store, root, to)?;
    if existing.is_some() {
        return Err(TreeError::Exists { path: to.clone() });
    }

    let removed = remove(store, root, from)?;
    write(store, removed.root, to, removed.node)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Sample, directory, file, path};
    use crate::{LinkTarget, MemoryError, MemoryStore, TreeRead, list};
    use aethereal_bloomery_journal::Symbol;

    #[test]
    fn a_write_copies_only_its_spine() {
        // Catches a rebuild that rewrites a sibling subtree, or the whole tree, so an edit of one file changes the
        // reference of every directory and a diff after it reads everything.
        let mut sample = Sample::new();
        let Ok(root) = write(&mut sample.store, sample.root, &path("src/main.rs"), file(b"main")) else {
            panic!("the file is written");
        };

        assert_eq!(lookup(&sample.store, root, &path("src/main.rs")), Ok(Some(file(b"main"))));
        assert_eq!(lookup(&sample.store, root, &path("src/text")), Ok(Some(Node::Directory(sample.text))));
        assert_eq!(lookup(&sample.store, root, &path("README.md")), Ok(Some(file(b"readme"))));
        assert_ne!(lookup(&sample.store, root, &path("src")), Ok(Some(Node::Directory(sample.src))));
    }

    #[test]
    fn a_write_and_the_remove_of_the_same_entry_give_back_the_same_root() {
        // Catches a spine rebuilt with something more than the change (a reordered or duplicated entry, a directory
        // written twice, a directory the write made left behind empty), which a content address shows as a different
        // root.
        let mut sample = Sample::new();
        let written = write(&mut sample.store, sample.root, &path("src/text/path.rs"), file(b"path"));
        let Ok(written) = written else {
            panic!("the file is written");
        };
        let removed = remove(&mut sample.store, written, &path("src/text/path.rs"));
        assert_eq!(removed, Ok(Removed { root: sample.root, node: file(b"path") }));

        let written = write(&mut sample.store, sample.root, &path("docs/guide/intro.md"), file(b"intro"));
        let Ok(written) = written else {
            panic!("the file is written");
        };
        let removed = remove(&mut sample.store, written, &path("docs/guide/intro.md"));
        assert_eq!(removed, Ok(Removed { root: sample.root, node: file(b"intro") }));
    }

    #[test]
    fn a_write_makes_the_directories_its_path_names() {
        // Catches a write into an absent directory that fails, or that puts the entry in the nearest directory there
        // is.
        let mut sample = Sample::new();
        let Ok(root) = write(&mut sample.store, sample.root, &path("docs/guide/intro.md"), file(b"intro")) else {
            panic!("the file is written");
        };
        assert_eq!(lookup(&sample.store, root, &path("docs/guide/intro.md")), Ok(Some(file(b"intro"))));
        assert_eq!(lookup(&sample.store, root, &path("intro.md")), Ok(None));
    }

    #[test]
    fn a_write_never_replaces_a_file_on_its_way() {
        // Catches a write that turns a file the path walks through into a directory, losing the file.
        let mut sample = Sample::new();
        let written = write(&mut sample.store, sample.root, &path("README.md/notes"), file(b"notes"));
        assert_eq!(written, Err(TreeError::NotADirectory { path: path("README.md") }));
    }

    #[test]
    fn a_remove_prunes_the_directory_it_empties_and_names_what_is_absent() {
        // Catches a remove that leaves the directory it empties behind, and one of an absent entry that succeeds
        // silently.
        let mut sample = Sample::new();
        let Ok(removed) = remove(&mut sample.store, sample.root, &path("src/text/name.rs")) else {
            panic!("the file is removed");
        };
        assert_eq!(lookup(&sample.store, removed.root, &path("src/text")), Ok(None));
        let listed = list(&sample.store, removed.root, Some(&path("src"))).map(|tree| tree.entries.into_keys().count());
        assert_eq!(listed, Ok(1));

        let absent = remove(&mut sample.store, sample.root, &path("src/main.rs"));
        assert_eq!(absent, Err(TreeError::NotFound { path: path("src/main.rs") }));
        let absent = remove(&mut sample.store, sample.root, &path("docs/guide/intro.md"));
        assert_eq!(absent, Err(TreeError::NotFound { path: path("docs") }));
    }

    #[test]
    fn removing_the_only_file_prunes_every_directory_up_to_the_root() {
        // Catches a prune that stops after the holder, leaving `notes` empty, and one that drops or rewrites the root,
        // so a tree emptied of its last file is not the empty tree.
        let mut store = MemoryStore::new();
        let Ok(empty) = store.write_tree(&Tree::empty()) else {
            panic!("the empty tree is written");
        };
        let Ok(written) = write(&mut store, empty, &path("notes/sub/nested.txt"), file(b"nested")) else {
            panic!("the file is written");
        };
        let removed = remove(&mut store, written, &path("notes/sub/nested.txt"));
        assert_eq!(removed, Ok(Removed { root: empty, node: file(b"nested") }));
    }

    #[test]
    fn removing_a_file_beside_a_sibling_keeps_its_directories() {
        // Catches a prune that reads the holder before the entry is taken out, or that prunes a directory still
        // holding a file.
        let mut store = MemoryStore::new();
        let sub = directory(&mut store, [("a.txt", file(b"a")), ("b.txt", file(b"b"))]);
        let notes = directory(&mut store, [("sub", Node::Directory(sub))]);
        let root = directory(&mut store, [("notes", Node::Directory(notes))]);
        let Ok(removed) = remove(&mut store, root, &path("notes/sub/a.txt")) else {
            panic!("the file is removed");
        };
        assert_eq!(lookup(&store, removed.root, &path("notes/sub/b.txt")), Ok(Some(file(b"b"))));
        let expected = directory(&mut store, [("b.txt", file(b"b"))]);
        let expected = directory(&mut store, [("sub", Node::Directory(expected))]);
        let expected = directory(&mut store, [("notes", Node::Directory(expected))]);
        assert_eq!(removed.root, expected);
    }

    #[test]
    fn a_prune_stops_at_the_first_directory_that_holds_another_entry() {
        // Catches a prune that goes on past a directory with a sibling, losing `notes/other.txt`, or that leaves the
        // emptied `notes/sub` behind.
        let mut store = MemoryStore::new();
        let sub = directory(&mut store, [("nested.txt", file(b"nested"))]);
        let notes = directory(&mut store, [("other.txt", file(b"other")), ("sub", Node::Directory(sub))]);
        let root = directory(&mut store, [("notes", Node::Directory(notes))]);
        let Ok(removed) = remove(&mut store, root, &path("notes/sub/nested.txt")) else {
            panic!("the file is removed");
        };
        let expected = directory(&mut store, [("other.txt", file(b"other"))]);
        let expected = directory(&mut store, [("notes", Node::Directory(expected))]);
        assert_eq!(removed.root, expected);
    }

    #[test]
    fn a_move_prunes_the_directory_it_empties() {
        // Catches a move built on a remove that does not prune, leaving the source's directory behind empty.
        let mut sample = Sample::new();
        let Ok(root) = move_entry(&mut sample.store, sample.root, &path("src/text/name.rs"), &path("name.rs")) else {
            panic!("the file is moved");
        };
        assert_eq!(lookup(&sample.store, root, &path("name.rs")), Ok(Some(file(b"name"))));
        assert_eq!(lookup(&sample.store, root, &path("src/text")), Ok(None));
    }

    #[test]
    fn a_directory_moves_whole() {
        // Catches a move that copies a directory's entries rather than its reference, or leaves the source behind.
        let mut sample = Sample::new();
        let Ok(root) = move_entry(&mut sample.store, sample.root, &path("src/text"), &path("text")) else {
            panic!("the directory is moved");
        };
        assert_eq!(lookup(&sample.store, root, &path("text")), Ok(Some(Node::Directory(sample.text))));
        assert_eq!(lookup(&sample.store, root, &path("src/text")), Ok(None));
    }

    #[test]
    fn a_directory_is_never_moved_into_itself() {
        // Catches a move whose source is taken out before its destination is written, so a directory moved beneath
        // itself is written into a fresh directory and its contents are lost; and a check on bytes, refusing `src` to
        // `srcs`.
        let mut sample = Sample::new();
        for to in ["src", "src/text/src"] {
            let moved = move_entry(&mut sample.store, sample.root, &path("src"), &path(to));
            assert_eq!(moved, Err(TreeError::MoveIntoItself { from: path("src"), to: path(to) }));
        }
        let moved = move_entry(&mut sample.store, sample.root, &path("src"), &path("srcs"));
        let listed = moved.and_then(|root| list(&sample.store, root, Some(&path("srcs"))));
        assert_eq!(listed, sample.store.read_tree(sample.src).map_err(TreeError::<MemoryError>::Store));
    }

    #[test]
    fn a_move_never_overwrites() {
        // Catches a move that replaces what is at its destination, losing it, including a directory that holds the
        // entry moved.
        let mut sample = Sample::new();
        let moved = move_entry(&mut sample.store, sample.root, &path("src/lib.rs"), &path("README.md"));
        assert_eq!(moved, Err(TreeError::Exists { path: path("README.md") }));
        let moved = move_entry(&mut sample.store, sample.root, &path("src/text/name.rs"), &path("src"));
        assert_eq!(moved, Err(TreeError::Exists { path: path("src") }));
    }

    #[test]
    fn mutations_inside_or_over_a_branch_link_are_refused_and_put_and_remove_link_manage_it() {
        // Catches a write, remove, move, or nested put_link that mutates through a read-only cross-branch link, or
        // remove_link deleting a regular file.
        let mut sample = Sample::new();
        let head = Symbol::new("project/character-atelier");
        let upstream_wren = directory(&mut sample.store, [("shader.wgsl", file(b"wgsl"))]);
        let link = BranchLink {
            target: LinkTarget::Tree(upstream_wren),
            head,
            source_path: Some(path("exports/wren")),
            follow: true,
        };

        let linked_root =
            put_link(&mut sample.store, sample.root, &path("assets/wren"), link.clone()).expect("put_link succeeds");

        let write_inside = write(&mut sample.store, linked_root, &path("assets/wren/shader.wgsl"), file(b"hacked"));
        assert_eq!(
            write_inside,
            Err(TreeError::read_only_link(path("assets/wren/shader.wgsl"), path("assets/wren"), head))
        );
        assert_eq!(
            alloc::format!("{}", write_inside.expect_err("write inside link refused")),
            "path 'assets/wren/shader.wgsl' is inside read-only link 'assets/wren' from 'project/character-atelier'"
        );

        let write_over = write(&mut sample.store, linked_root, &path("assets/wren"), file(b"replace"));
        assert_eq!(write_over, Err(TreeError::read_only_link(path("assets/wren"), path("assets/wren"), head)));

        let remove_inside = remove(&mut sample.store, linked_root, &path("assets/wren/shader.wgsl"));
        assert_eq!(
            remove_inside,
            Err(TreeError::read_only_link(path("assets/wren/shader.wgsl"), path("assets/wren"), head))
        );

        let remove_over = remove(&mut sample.store, linked_root, &path("assets/wren"));
        assert_eq!(remove_over, Err(TreeError::read_only_link(path("assets/wren"), path("assets/wren"), head)));

        let move_into = move_entry(&mut sample.store, linked_root, &path("README.md"), &path("assets/wren/README.md"));
        assert_eq!(move_into, Err(TreeError::read_only_link(path("assets/wren/README.md"), path("assets/wren"), head)));

        let nested_put = put_link(&mut sample.store, linked_root, &path("assets/wren/sub"), link.clone());
        assert_eq!(nested_put, Err(TreeError::read_only_link(path("assets/wren/sub"), path("assets/wren"), head)));

        // `remove_link` refuses regular files.
        assert_eq!(
            remove_link(&mut sample.store, linked_root, &path("README.md")),
            Err(TreeError::NotALink { path: path("README.md") })
        );

        // `put_link` updates an existing link in place, and `remove_link` restores the exact original root.
        let updated_wren = directory(&mut sample.store, [("shader.wgsl", file(b"wgsl-v2"))]);
        let updated_link = link.with_target(LinkTarget::Tree(updated_wren));
        let refreshed_root =
            put_link(&mut sample.store, linked_root, &path("assets/wren"), updated_link.clone()).expect("update link");
        assert_eq!(lookup(&sample.store, refreshed_root, &path("assets/wren/shader.wgsl")), Ok(Some(file(b"wgsl-v2"))));

        let (unlinked_root, removed_link) =
            remove_link(&mut sample.store, refreshed_root, &path("assets/wren")).expect("remove_link succeeds");
        assert_eq!(removed_link, updated_link);
        assert_eq!(unlinked_root, sample.root);
    }
}
