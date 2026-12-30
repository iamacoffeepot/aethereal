//! The directories a path walks through, from the root down, and the new spine written back up them (ADR-0068).

use crate::link::LinksFollowed;
use crate::{LinkTarget, Name, Node, Tree, TreeError, TreePath, TreeRead, TreeWrite};
use aethereal_bloomery_journal::Ref;
use alloc::vec::Vec;
use core::mem;

/// What a walk does at a directory the path names that the tree does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Absent {
    /// Stops, reporting how deep the walk got.
    Stop,
    /// Goes on into a new, empty directory.
    Create,
}

/// How a walk handles a [`Node::Link`] encountered as an intermediate directory segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkMode {
    /// Descends through tree-targeted links transparently (for read-only navigation).
    Follow,
    /// Refuses to descend through any link with [`TreeError::ReadOnlyLink`] (for mutations).
    Refuse,
}

/// The directories from the root down to the one that holds a path's entry.
pub struct Spine {
    /// Each directory above the holder, with the name of the next one down in it.
    ancestors: Vec<(Tree, Name)>,
    /// The directory that holds the entry.
    holder: Tree,
}

/// Where a walk ended.
pub enum Walk {
    /// At the directory that holds the path's entry.
    Reached(Spine),
    /// At a directory the path names that the tree does not hold, the path's first `depth` segments.
    Absent {
        /// The segments walked, the absent one last.
        depth: usize,
    },
}

/// Walks from `root` to the directory that holds `path`'s entry, through each segment but the last.
///
/// The walk is a loop over the path's segments, at most 512 of a 1024-byte path, holding each directory it passes, and
/// follows at most [`MOST_NESTED_LINKS`](crate::link::MOST_NESTED_LINKS) links.
pub fn walk<S: TreeRead>(
    store: &S,
    root: Ref<Tree>,
    path: &TreePath,
    absent: Absent,
    link_mode: LinkMode,
) -> Result<Walk, TreeError<S::Error>> {
    let mut holder = store.read_tree(root).map_err(TreeError::Store)?;
    let mut ancestors = Vec::new();
    let Some(parent) = path.parent() else {
        return Ok(Walk::Reached(Spine { ancestors, holder }));
    };

    let mut links = LinksFollowed::default();
    for (index, name) in parent.names().enumerate() {
        let child = match holder.get(&name) {
            Some(Node::Directory(tree)) => store.read_tree(*tree).map_err(TreeError::Store)?,
            Some(node @ Node::Link(link)) => match link_mode {
                LinkMode::Refuse => {
                    return Err(TreeError::read_only_link(path.clone(), path.ancestor(index + 1), link.head));
                }
                LinkMode::Follow => match link.target {
                    LinkTarget::Tree(tree) => {
                        links = links.entering(node, &path.ancestor(index + 1))?;
                        store.read_tree(tree).map_err(TreeError::Store)?
                    }
                    LinkTarget::Blob(_) => return Err(TreeError::NotADirectory { path: path.ancestor(index + 1) }),
                },
            },
            None if absent == Absent::Create => Tree::empty(),
            None => return Ok(Walk::Absent { depth: index + 1 }),
            Some(Node::File(_) | Node::Executable(_) | Node::Symlink(_)) => {
                return Err(TreeError::NotADirectory { path: path.ancestor(index + 1) });
            }
        };
        ancestors.push((mem::replace(&mut holder, child), name));
    }

    Ok(Walk::Reached(Spine { ancestors, holder }))
}

impl Spine {
    /// The directory that holds the entry.
    pub const fn holder(&self) -> &Tree {
        &self.holder
    }

    /// The directory that holds the entry, to change before [`Spine::rebuild`].
    pub const fn holder_mut(&mut self) -> &mut Tree {
        &mut self.holder
    }

    /// The spine with each directory left empty, from the holder up, taken out of the one above it: the nearest
    /// directory that still holds an entry, or the root, which stays even empty, becomes the holder. A tree holds no
    /// empty directory but its root, as Git holds none.
    pub fn pruned(mut self) -> Self {
        while self.holder.is_empty() {
            let Some((mut parent, name)) = self.ancestors.pop() else {
                break;
            };
            parent.entries.remove(&name);
            self.holder = parent;
        }

        self
    }

    /// Writes the holder as it now is, then each directory above it pointing at the one below, and returns the new
    /// root: every other entry of every directory keeps its reference.
    pub fn rebuild<S: TreeWrite>(self, store: &mut S) -> Result<Ref<Tree>, TreeError<S::Error>> {
        let mut written = store.write_tree(&self.holder).map_err(TreeError::Store)?;
        for (mut directory, name) in self.ancestors.into_iter().rev() {
            directory.entries.insert(name, Node::Directory(written));
            written = store.write_tree(&directory).map_err(TreeError::Store)?;
        }

        Ok(written)
    }
}
