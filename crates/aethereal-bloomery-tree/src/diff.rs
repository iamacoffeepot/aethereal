//! `diff`: what changed between two trees (ADR-0068).

use crate::{Name, Node, Tree, TreeError, TreePath, TreeRead};
use aethereal_bloomery_journal::Ref;
use aethereal_data::Plain;
use alloc::boxed::Box;
use alloc::collections::btree_map;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::iter::Peekable;

/// The entries of a directory, one name at a time, as a diff walks two side by side.
type Entries = Peekable<btree_map::IntoIter<Name, Node>>;

/// One change between two trees, at a path (ADR-0068).
///
/// It is plain data, so a program's result holds a diff's changes as they are.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum TreeChange {
    /// An entry only the newer tree holds.
    Added {
        /// Where it is.
        path: TreePath,
        /// What it is.
        node: Node,
    },
    /// An entry both trees hold, as different nodes that are not both directories.
    Modified {
        /// Where it is.
        path: TreePath,
        /// What it was.
        from: Node,
        /// What it is.
        to: Node,
    },
    /// An entry only the older tree holds.
    Removed {
        /// Where it was.
        path: TreePath,
        /// What it was.
        node: Node,
    },
}

impl TreeChange {
    /// Where the change is.
    #[must_use]
    pub const fn path(&self) -> &TreePath {
        match self {
            Self::Added { path, .. } | Self::Modified { path, .. } | Self::Removed { path, .. } => path,
        }
    }
}

/// Which side of a diff a directory only one tree holds is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// Only the newer tree holds it: each entry beneath it is added.
    Added,
    /// Only the older tree holds it: each entry beneath it is removed.
    Removed,
}

/// What is left to do, on the diff's work stack.
enum Work {
    /// Reports a change.
    Report(Box<TreeChange>),
    /// Compares two different directories at a path: the root when it has none.
    Compare { path: Option<TreePath>, from: Ref<Tree>, to: Ref<Tree> },
    /// Reports every entry beneath a directory only one tree holds.
    Expand { path: TreePath, tree: Ref<Tree>, side: Side },
}

/// What changed from the tree `from` to the tree `to`, in the canonical order of their paths.
///
/// Two directories with the same reference hold the same entries, so they are passed over without being read: a diff
/// reads only the directories on the paths of what changed. Two directories at a path with different references are
/// compared entry by entry and are not reported themselves. An entry only one tree holds is reported, and when it is a
/// directory, so is every entry beneath it. An entry that changes between a directory and anything else is reported
/// as [`TreeChange::Modified`], then every entry beneath the directory as added or removed.
///
/// The walk keeps its own stack, so its depth is bounded by memory and by the 1024 bytes of a path, not by the call
/// stack.
///
/// # Errors
///
/// [`TreeError::PathTooLong`] when a tree is nested past where a path can name, and [`TreeError::Store`] when a tree
/// cannot be read.
pub fn diff<S: TreeRead>(store: &S, from: Ref<Tree>, to: Ref<Tree>) -> Result<Vec<TreeChange>, TreeError<S::Error>> {
    let mut changes = Vec::new();
    let mut stack = Vec::new();
    if from != to {
        stack.push(Work::Compare { path: None, from, to });
    }

    while let Some(work) = stack.pop() {
        let found = match work {
            Work::Report(change) => {
                changes.push(*change);
                continue;
            }
            Work::Compare { path, from, to } => compare(store, path.as_ref(), from, to)?,
            Work::Expand { path, tree, side } => expand(store, &path, tree, side)?,
        };
        // Pushed last to first, so the first is done next, and everything beneath it before its next sibling.
        stack.extend(found.into_iter().rev());
    }

    Ok(changes)
}

/// The work of comparing the directories `from` and `to` at `path`, entry by entry, in the order of their names.
fn compare<S: TreeRead>(
    store: &S,
    path: Option<&TreePath>,
    from: Ref<Tree>,
    to: Ref<Tree>,
) -> Result<Vec<Work>, TreeError<S::Error>> {
    let from = store.read_tree(from).map_err(TreeError::Store)?;
    let to = store.read_tree(to).map_err(TreeError::Store)?;
    let mut older = from.entries.into_iter().peekable();
    let mut newer = to.entries.into_iter().peekable();
    let mut found = Vec::new();

    while let Some(step) = next_step(&mut older, &mut newer) {
        match step {
            Step::Older(name, node) => one_side(&mut found, child(path, &name)?, node, Side::Removed),
            Step::Newer(name, node) => one_side(&mut found, child(path, &name)?, node, Side::Added),
            Step::Both(_, was, is) if was == is => {}
            Step::Both(name, was, is) => both_sides(&mut found, child(path, &name)?, was, is),
        }
    }

    Ok(found)
}

/// The next name of a walk of two directories' entries side by side.
enum Step {
    /// A name only the older directory holds.
    Older(Name, Node),
    /// A name only the newer directory holds.
    Newer(Name, Node),
    /// A name both hold, with the older node, then the newer.
    Both(Name, Node, Node),
}

/// The lesser of the next names of `older` and `newer`, taken from whichever holds it: none when both are done.
fn next_step(older: &mut Entries, newer: &mut Entries) -> Option<Step> {
    let Some((older_name, _)) = older.peek() else {
        return newer.next().map(|(name, node)| Step::Newer(name, node));
    };
    let Some((newer_name, _)) = newer.peek() else {
        return older.next().map(|(name, node)| Step::Older(name, node));
    };

    match older_name.cmp(newer_name) {
        Ordering::Less => older.next().map(|(name, node)| Step::Older(name, node)),
        Ordering::Greater => newer.next().map(|(name, node)| Step::Newer(name, node)),
        Ordering::Equal => {
            let (name, was) = older.next()?;
            let (_, is) = newer.next()?;
            Some(Step::Both(name, was, is))
        }
    }
}

/// The work for an entry at `path` only one tree holds: its report, then what is beneath it.
fn one_side(found: &mut Vec<Work>, path: TreePath, node: Node, side: Side) {
    let beneath = node.directory().map(|tree| Work::Expand { path: path.clone(), tree, side });
    let change = match side {
        Side::Added => TreeChange::Added { path, node },
        Side::Removed => TreeChange::Removed { path, node },
    };
    found.push(Work::Report(Box::new(change)));
    found.extend(beneath);
}

/// The work for an entry at `path` both trees hold as different nodes.
fn both_sides(found: &mut Vec<Work>, path: TreePath, was: Node, is: Node) {
    if let Some((from, to)) = was.directory().zip(is.directory()) {
        found.push(Work::Compare { path: Some(path), from, to });
        return;
    }

    // At most one side is a directory: the entry changed kind, so what was beneath the directory is gone, or what is
    // beneath it is new.
    let removed = was.directory().map(|tree| Work::Expand { path: path.clone(), tree, side: Side::Removed });
    let added = is.directory().map(|tree| Work::Expand { path: path.clone(), tree, side: Side::Added });
    found.push(Work::Report(Box::new(TreeChange::Modified { path, from: was, to: is })));
    found.extend(removed);
    found.extend(added);
}

/// The work of reporting every entry of the directory `tree` at `path`, and beneath it, as on `side`.
fn expand<S: TreeRead>(
    store: &S,
    path: &TreePath,
    tree: Ref<Tree>,
    side: Side,
) -> Result<Vec<Work>, TreeError<S::Error>> {
    let tree = store.read_tree(tree).map_err(TreeError::Store)?;
    let mut found = Vec::new();
    for (name, node) in tree.entries {
        one_side(&mut found, child(Some(path), &name)?, node, side);
    }

    Ok(found)
}

/// The path of the entry `name` in the directory at `path`, or in the root for none.
pub fn child<E>(path: Option<&TreePath>, name: &Name) -> Result<TreePath, TreeError<E>> {
    let Some(path) = path else {
        return Ok(TreePath::from_name(name.clone()));
    };

    path.join(name).map_err(|_| TreeError::PathTooLong { length: path.len() + 1 + name.len() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Sample, directory, file, path};
    use crate::{MemoryError, MemoryStore, SymlinkTarget, write};
    use alloc::vec;

    /// A store that holds everything `inner` does but `hidden`, which it fails to read.
    struct Hiding<'a> {
        inner: &'a MemoryStore,
        hidden: Ref<Tree>,
    }

    impl TreeRead for Hiding<'_> {
        type Error = MemoryError;

        fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, MemoryError> {
            if tree == self.hidden {
                return Err(MemoryError::Missing { digest: tree.digest() });
            }

            self.inner.read_tree(tree)
        }
    }

    fn written(store: &mut MemoryStore, root: Ref<Tree>, at: &str, node: Node) -> Ref<Tree> {
        let Ok(root) = write(store, root, &path(at), node) else {
            panic!("{at} is written");
        };
        root
    }

    #[test]
    fn an_unchanged_subtree_is_never_read() {
        // Catches a diff that compares equal subtrees entry by entry, so a one-file change reads the whole tree; the
        // store fails any read of the subtree both sides share.
        let mut sample = Sample::new();
        let changed = written(&mut sample.store, sample.root, "src/lib.rs", file(b"lib, changed"));
        let hiding = Hiding { inner: &sample.store, hidden: sample.text };

        let modified = TreeChange::Modified { path: path("src/lib.rs"), from: file(b"lib"), to: file(b"lib, changed") };
        assert_eq!(diff(&hiding, sample.root, changed), Ok(vec![modified]));
        assert_eq!(diff(&Hiding { inner: &sample.store, hidden: sample.root }, sample.root, sample.root), Ok(vec![]));
    }

    #[test]
    fn changes_come_in_the_order_a_walk_meets_their_paths() {
        // Catches changes emitted as each directory is finished rather than as it is entered, or sorted as bytes, so
        // `a.txt` comes between `a` and what is beneath it.
        let mut store = MemoryStore::new();
        let empty = directory(&mut store, []);
        let inner = directory(&mut store, [("b", file(b"b"))]);
        let older = directory(&mut store, [("z", file(b"z"))]);
        let newer = directory(
            &mut store,
            [("a", Node::Directory(inner)), ("a.txt", file(b"a.txt")), ("e", Node::Directory(empty))],
        );

        let changes = diff(&store, older, newer).unwrap_or_default();
        let paths: Vec<&TreePath> = changes.iter().map(TreeChange::path).collect();
        assert_eq!(paths, [&path("a"), &path("a/b"), &path("a.txt"), &path("e"), &path("z")]);
    }

    #[test]
    fn a_directory_replaced_by_a_file_reports_what_it_held() {
        // Catches a replacement reported as one change alone, so a checkout applying it keeps the directory's files,
        // or one reported as a removal and an addition at the same path in either order.
        let mut sample = Sample::new();
        let Ok(target) = SymlinkTarget::parse("../README.md") else {
            panic!("a relative target is a target");
        };
        let link = Node::Symlink(target);
        let replaced = written(&mut sample.store, sample.root, "src/text", link.clone());

        let forward = vec![
            TreeChange::Modified { path: path("src/text"), from: Node::Directory(sample.text), to: link.clone() },
            TreeChange::Removed { path: path("src/text/name.rs"), node: file(b"name") },
        ];
        assert_eq!(diff(&sample.store, sample.root, replaced), Ok(forward));
        let back = vec![
            TreeChange::Modified { path: path("src/text"), from: link, to: Node::Directory(sample.text) },
            TreeChange::Added { path: path("src/text/name.rs"), node: file(b"name") },
        ];
        assert_eq!(diff(&sample.store, replaced, sample.root), Ok(back));
    }

    #[test]
    fn a_removed_directory_reports_every_entry_beneath_it() {
        // Catches an expansion that stops one level down.
        let sample = Sample::new();
        let mut store = sample.store.clone();
        let empty = directory(&mut store, []);
        let removed = vec![
            TreeChange::Removed { path: path("README.md"), node: file(b"readme") },
            TreeChange::Removed { path: path("src"), node: Node::Directory(sample.src) },
            TreeChange::Removed { path: path("src/lib.rs"), node: file(b"lib") },
            TreeChange::Removed { path: path("src/text"), node: Node::Directory(sample.text) },
            TreeChange::Removed { path: path("src/text/name.rs"), node: file(b"name") },
        ];
        assert_eq!(diff(&store, sample.root, empty), Ok(removed));
    }

    #[test]
    fn a_branch_link_diffs_as_one_atomic_entry_without_reading_its_target_tree() {
        // Catches a diff that expands a linked subtree into hundreds of file diffs instead of reporting one atomic
        // link addition, modification, or removal.
        use crate::{BranchLink, LinkTarget, lookup, put_link};
        use aethereal_bloomery_journal::Symbol;

        let mut sample = Sample::new();
        let head = Symbol::new("project/character-atelier");
        let pack_v1 = directory(&mut sample.store, [("a.sculpt", file(b"v1-a")), ("b.wgsl", file(b"v1-b"))]);
        let pack_v2 = directory(&mut sample.store, [("a.sculpt", file(b"v2-a")), ("b.wgsl", file(b"v2-b"))]);

        let link_v1 = BranchLink {
            target: LinkTarget::Tree(pack_v1),
            head,
            source_path: Some(path("exports/wren")),
            follow: true,
        };
        let link_v2 = link_v1.with_target(LinkTarget::Tree(pack_v2));

        let with_v1 = put_link(&mut sample.store, sample.root, &path("assets/wren"), link_v1.clone()).expect("link v1");
        let with_v2 = put_link(&mut sample.store, with_v1, &path("assets/wren"), link_v2.clone()).expect("link v2");

        // Hide `pack_v1` to prove `diff` never even reads the linked subtree when adding or modifying the link.
        let hiding = Hiding { inner: &sample.store, hidden: pack_v1 };
        assert_eq!(
            diff(&hiding, sample.root, with_v1),
            Ok(vec![
                TreeChange::Added {
                    path: path("assets"),
                    node: lookup(&sample.store, with_v1, &path("assets")).expect("lookup").expect("assets"),
                },
                TreeChange::Added { path: path("assets/wren"), node: Node::Link(link_v1.clone()) },
            ])
        );
        assert_eq!(
            diff(&hiding, with_v1, with_v2),
            Ok(vec![TreeChange::Modified {
                path: path("assets/wren"),
                from: Node::Link(link_v1),
                to: Node::Link(link_v2),
            }])
        );
    }
}
