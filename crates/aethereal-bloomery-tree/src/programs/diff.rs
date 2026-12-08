//! `DiffTrees`: what changed between two trees.

use super::fault;
use super::fetched::Fetched;
use crate::{Node, Tree, TreeChange, TreeRead, diff};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
use aethereal_data::Plain;
use alloc::vec::Vec;
use core::iter;

/// The two trees [`DiffTrees`] compares.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.diff_trees_input")]
pub struct DiffTreesInput {
    /// The older tree.
    pub base: Ref<Tree>,
    /// The newer tree.
    pub target: Ref<Tree>,
}

/// What changed from one tree to another.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.diff_trees_output")]
pub struct DiffTreesOutput {
    /// Each change, in the canonical order of [`diff`].
    pub changes: Vec<TreeChange>,
}

/// What changed from one tree to another, by [`diff`] (ADR-0068 §6).
///
/// It reads only the directories the diff reads, a level of both trees at a time in one round trip: a subtree both
/// hold by one reference is never read.
#[derive(Debug, Clone, Copy, Default)]
pub struct DiffTrees;

impl Program for DiffTrees {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.diff_trees");
    const DOC: &'static str = "Compares two trees: each path added, modified (its contents, or whether it is a file, an \
                               executable, a symbolic link, or a directory), or removed from the base tree to the \
                               target tree, in the order a walk of the trees meets the paths.";

    type Mode = Pure;
    type Input = DiffTreesInput;
    type Result = DiffTreesOutput;

    async fn run(&self, input: &DiffTreesInput, env: &mut Env) -> Result<DiffTreesOutput, FaultError> {
        let mut fetched = Fetched::new();
        let mut level = Vec::new();
        if input.base != input.target {
            level.push(Pending::Compare(input.base, input.target));
        }

        while !level.is_empty() {
            fetched.fetch_all(env, level.iter().flat_map(Pending::trees)).await?;
            let mut next = Vec::new();
            for pending in level {
                pending.beneath(&fetched, &mut next).map_err(fault)?;
            }
            level = next;
        }

        Ok(DiffTreesOutput { changes: diff(&fetched, input.base, input.target).map_err(fault)? })
    }
}

/// Directories a diff reads, on a level of its walk.
#[derive(Debug, Clone, Copy)]
enum Pending {
    /// Two different directories at one path, compared entry by entry.
    Compare(Ref<Tree>, Ref<Tree>),
    /// A directory only one tree holds at a path, every entry beneath it reported.
    Whole(Ref<Tree>),
}

impl Pending {
    /// The directories it reads.
    fn trees(&self) -> impl Iterator<Item = Ref<Tree>> {
        let (first, second) = match *self {
            Self::Compare(older, newer) => (older, Some(newer)),
            Self::Whole(tree) => (tree, None),
        };

        iter::once(first).chain(second)
    }

    /// Adds to `next` the directories a diff reads beneath it, from `fetched`, which holds its own.
    fn beneath<S: TreeRead>(self, fetched: &S, next: &mut Vec<Self>) -> Result<(), S::Error> {
        let (older, newer) = match self {
            Self::Compare(older, newer) => (fetched.read_tree(older)?, fetched.read_tree(newer)?),
            Self::Whole(tree) => {
                let tree = fetched.read_tree(tree)?;
                next.extend(tree.entries.values().filter_map(Node::directory).map(Self::Whole));
                return Ok(());
            }
        };

        for (name, was) in &older.entries {
            match (was, newer.get(name)) {
                (was, Some(is)) if was == is => {}
                (Node::Directory(from), Some(Node::Directory(to))) => next.push(Self::Compare(*from, *to)),
                // The entry changed kind, or is gone: what is beneath either side's directory is reported whole.
                (was, is) => {
                    next.extend(was.directory().map(Self::Whole));
                    next.extend(is.and_then(Node::directory).map(Self::Whole));
                }
            }
        }
        let added = newer.entries.iter().filter(|(name, _)| older.get(name).is_none());
        next.extend(added.filter_map(|(_, node)| node.directory()).map(Self::Whole));

        Ok(())
    }
}
