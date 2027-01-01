//! `Fetched`: the trees a run has read through its environment, as the store the tree operations run over, and the
//! trees they wrote, to stage.

use crate::store::reference_of;
use crate::{MemoryError, Node, Tree, TreePath, TreeRead, TreeWrite};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_program::{Env, FaultError, ProgramMode};
use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// The trees a run has read, by reference, and those an operation over them wrote that the journal does not hold.
///
/// An operation reads only what was fetched ahead of it: a read of any other tree fails, as
/// [`MemoryError::Missing`].
#[derive(Debug, Default)]
pub struct Fetched {
    trees: BTreeMap<Ref<Tree>, Tree>,
    written: BTreeSet<Ref<Tree>>,
}

impl Fetched {
    /// Nothing read yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The cached directory for `tree`, when already fetched.
    pub fn get(&self, tree: Ref<Tree>) -> Option<&Tree> {
        self.trees.get(&tree)
    }

    /// The tree `tree`, read through `env` unless it was already.
    pub async fn fetch<M: ProgramMode>(&mut self, env: &mut Env<M>, tree: Ref<Tree>) -> Result<&Tree, FaultError> {
        let fetched = match self.trees.entry(tree) {
            Entry::Occupied(occupied) => occupied.into_mut(),
            Entry::Vacant(vacant) => vacant.insert(env.read(tree).await?),
        };

        Ok(fetched)
    }

    /// Reads each of `trees` not read already through `env`, all in one round trip.
    pub async fn fetch_all<M: ProgramMode>(
        &mut self,
        env: &mut Env<M>,
        trees: impl IntoIterator<Item = Ref<Tree>>,
    ) -> Result<(), FaultError> {
        let mut unread: Vec<Ref<Tree>> = trees.into_iter().filter(|tree| !self.trees.contains_key(tree)).collect();
        unread.sort_unstable();
        unread.dedup();
        if unread.is_empty() {
            return Ok(());
        }

        let read = env.read_all(&unread).await;
        for (reference, tree) in unread.into_iter().zip(read) {
            self.trees.insert(reference, tree?);
        }

        Ok(())
    }

    /// Reads `root`, and each directory `path` walks through from it as far as the tree holds them: the directory the
    /// path ends at among them, when it is one.
    pub async fn fetch_path<M: ProgramMode>(
        &mut self,
        env: &mut Env<M>,
        root: Ref<Tree>,
        path: Option<&TreePath>,
    ) -> Result<(), FaultError> {
        let mut names = path.into_iter().flat_map(TreePath::names);
        let mut next = Some(root);
        while let Some(tree) = next {
            let fetched = self.fetch(env, tree).await?;
            next = names.next().and_then(|name| fetched.get(&name).and_then(Node::readable_tree));
        }

        Ok(())
    }

    /// Stages every newly written tree reachable from `root`, children before parents, so no intermediate tree is left
    /// orphaned in the staged batch.
    pub fn stage_written<M: ProgramMode>(self, env: &mut Env<M>, root: Ref<Tree>) -> Result<(), FaultError> {
        if !self.written.contains(&root) {
            return Ok(());
        }

        let mut order: Vec<Ref<Tree>> = Vec::new();
        let mut visited: BTreeSet<Ref<Tree>> = BTreeSet::new();
        let mut stack: Vec<(Ref<Tree>, bool)> = alloc::vec![(root, false)];

        while let Some((current, expanded)) = stack.pop() {
            if expanded {
                order.push(current);
                continue;
            }
            if !visited.insert(current) {
                continue;
            }
            stack.push((current, true));
            if let Some(tree) = self.trees.get(&current) {
                for node in tree.entries.values() {
                    if let Some(child) = node.directory()
                        && self.written.contains(&child)
                    {
                        stack.push((child, false));
                    }
                }
            }
        }

        for reference in order {
            if let Some(tree) = self.trees.get(&reference) {
                env.stage(tree)?;
            }
        }

        Ok(())
    }
}

impl TreeRead for Fetched {
    type Error = MemoryError;

    fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, MemoryError> {
        self.trees.get(&tree).cloned().ok_or_else(|| MemoryError::Missing { digest: tree.digest() })
    }
}

impl TreeWrite for Fetched {
    fn write_tree(&mut self, tree: &Tree) -> Result<Ref<Tree>, MemoryError> {
        let reference = reference_of(tree)?;
        if let Entry::Vacant(vacant) = self.trees.entry(reference) {
            vacant.insert(tree.clone());
            self.written.insert(reference);
        }

        Ok(reference)
    }
}
