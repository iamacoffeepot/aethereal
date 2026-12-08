//! Reading a tree by path: [`lookup`] and [`list`] (ADR-0068).

use crate::spine::{Absent, Walk, walk};
use crate::{Node, Tree, TreeError, TreePath, TreeRead};
use aethereal_bloomery_journal::Ref;

/// The node at `path` in the tree `root`: none when the tree holds nothing there.
///
/// # Errors
///
/// [`TreeError::NotADirectory`] when the path walks through an entry that is not a directory, and
/// [`TreeError::Store`] when a tree cannot be read.
pub fn lookup<S: TreeRead>(store: &S, root: Ref<Tree>, path: &TreePath) -> Result<Option<Node>, TreeError<S::Error>> {
    let Walk::Reached(spine) = walk(store, root, path, Absent::Stop)? else {
        return Ok(None);
    };

    Ok(spine.holder().get(&path.file_name()).cloned())
}

/// The directory at `path` in the tree `root`, or the root itself for no path: its entries are in the canonical order of
/// their names.
///
/// # Errors
///
/// [`TreeError::NotFound`] when nothing is at the path, [`TreeError::NotADirectory`] when what is there, or an entry
/// the path walks through, is not a directory, and [`TreeError::Store`] when a tree cannot be read.
pub fn list<S: TreeRead>(store: &S, root: Ref<Tree>, path: Option<&TreePath>) -> Result<Tree, TreeError<S::Error>> {
    let Some(path) = path else {
        return store.read_tree(root).map_err(TreeError::Store);
    };

    match lookup(store, root, path)? {
        Some(Node::Directory(tree)) => store.read_tree(tree).map_err(TreeError::Store),
        Some(Node::File(_) | Node::Executable(_) | Node::Symlink(_)) => {
            Err(TreeError::NotADirectory { path: path.clone() })
        }
        None => Err(TreeError::NotFound { path: path.clone() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Name;
    use crate::samples::{Sample, file, name, path};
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
}
