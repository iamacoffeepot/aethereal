//! Changing a tree by path: [`write()`], [`remove`], and [`move_entry`] (ADR-0068).
//!
//! Each copies only the spine of the path it changes, the directories from the root down to the one that holds the
//! entry, and writes them back up: every other subtree keeps its reference, so an edit of one file in a large tree
//! writes as many trees as the path is deep.

use crate::spine::{Absent, Walk, walk};
use crate::{Node, Tree, TreeError, TreePath, TreeWrite, lookup};
use aethereal_mobius_journal::Ref;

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
/// [`TreeError::NotADirectory`] when the path walks through an entry that is not a directory, which is never replaced,
/// and [`TreeError::Store`] when a tree cannot be read or written.
pub fn write<S: TreeWrite>(
    store: &mut S,
    root: Ref<Tree>,
    path: &TreePath,
    node: Node,
) -> Result<Ref<Tree>, TreeError<S::Error>> {
    let mut spine = match walk(store, root, path, Absent::Create)? {
        Walk::Reached(spine) => spine,
        Walk::Absent { depth } => return Err(TreeError::NotFound { path: path.ancestor(depth) }),
    };

    spine.holder_mut().entries.insert(path.file_name(), node);
    spine.rebuild(store)
}

/// The root of the tree `root` without the entry at `path`, and the node it held. The directory that held it stays,
/// though it is left empty.
///
/// # Errors
///
/// [`TreeError::NotFound`] when nothing is at the path, [`TreeError::NotADirectory`] when the path walks through an
/// entry that is not a directory, and [`TreeError::Store`] when a tree cannot be read or written.
pub fn remove<S: TreeWrite>(store: &mut S, root: Ref<Tree>, path: &TreePath) -> Result<Removed, TreeError<S::Error>> {
    let mut spine = match walk(store, root, path, Absent::Stop)? {
        Walk::Reached(spine) => spine,
        Walk::Absent { depth } => return Err(TreeError::NotFound { path: path.ancestor(depth) }),
    };

    let Some(node) = spine.holder_mut().entries.remove(path.file_name().as_str()) else {
        return Err(TreeError::NotFound { path: path.clone() });
    };

    let root = spine.rebuild(store)?;
    Ok(Removed { root, node })
}

/// The root of the tree `root` with the entry at `from` moved to `to`, making every directory `to` names where the tree
/// has none. A directory moves whole, its tree's reference kept.
///
/// # Errors
///
/// [`TreeError::MoveIntoItself`] when `to` is `from` or lies beneath it, [`TreeError::Exists`] when something is at
/// `to` already, [`TreeError::NotFound`] when nothing is at `from`, [`TreeError::NotADirectory`] when either path walks
/// through an entry that is not a directory, and [`TreeError::Store`] when a tree cannot be read or written.
pub fn move_entry<S: TreeWrite>(
    store: &mut S,
    root: Ref<Tree>,
    from: &TreePath,
    to: &TreePath,
) -> Result<Ref<Tree>, TreeError<S::Error>> {
    if to.starts_with(from) {
        return Err(TreeError::MoveIntoItself { from: from.clone(), to: to.clone() });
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
    use crate::samples::{Sample, file, path};
    use crate::{MemoryError, TreeRead, list};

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
        // written twice), which a content address shows as a different root.
        let mut sample = Sample::new();
        let written = write(&mut sample.store, sample.root, &path("src/text/path.rs"), file(b"path"));
        let Ok(written) = written else {
            panic!("the file is written");
        };
        let removed = remove(&mut sample.store, written, &path("src/text/path.rs"));
        assert_eq!(removed, Ok(Removed { root: sample.root, node: file(b"path") }));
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
    fn a_remove_leaves_its_directory_and_names_what_is_absent() {
        // Catches a remove that prunes the directory it empties, and one of an absent entry that succeeds silently.
        let mut sample = Sample::new();
        let Ok(removed) = remove(&mut sample.store, sample.root, &path("src/text/name.rs")) else {
            panic!("the file is removed");
        };
        assert_eq!(list(&sample.store, removed.root, Some(&path("src/text"))), Ok(Tree::empty()));

        let absent = remove(&mut sample.store, sample.root, &path("src/main.rs"));
        assert_eq!(absent, Err(TreeError::NotFound { path: path("src/main.rs") }));
        let absent = remove(&mut sample.store, sample.root, &path("docs/guide/intro.md"));
        assert_eq!(absent, Err(TreeError::NotFound { path: path("docs") }));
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
}
