//! `ListTree`: the entries of a directory of a tree, or of everything beneath it.

use super::fault;
use super::fetched::Fetched;
use crate::diff::child;
use crate::{MemoryError, Node, Tree, TreeError, TreePath, TreeRead, list};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
use aethereal_data::Plain;
use alloc::vec::Vec;

/// The directory [`ListTree`] lists.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.list_tree_input")]
pub struct ListTreeInput {
    /// The tree the directory is in.
    pub tree: Ref<Tree>,
    /// Where the directory is, from the tree's root: the root itself for none.
    pub path: Option<TreePath>,
    /// Whether every entry beneath the directory is listed too, or only its own.
    pub recursive: bool,
}

/// A directory's entries, as [`ListTree`] listed them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.list_tree_output")]
pub struct ListTreeOutput {
    /// Each entry, in the order a walk of the tree meets their paths: a directory just before what it holds.
    pub entries: Vec<ListedEntry>,
}

/// One entry of a listing.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ListedEntry {
    /// Where the entry is, from the tree's root.
    pub path: TreePath,
    /// What it is: a file or an executable with its contents, a symbolic link with its target, or a directory.
    pub node: Node,
}

/// Lists the entries of a directory of a tree, or of the tree's root, and, recursive, every entry beneath it
/// (ADR-0068 §6).
///
/// It reads the directories from the root down to the one listed, then, recursive, each level beneath it in one round
/// trip. Nothing at the path, or anything there but a directory, fails the run, saying which.
#[derive(Debug, Clone, Copy, Default)]
pub struct ListTree;

impl Program for ListTree {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.list_tree");
    const DOC: &'static str = "Lists the entries of a directory of the tree, by its path from the tree's root, or of \
                               the root when no path is given: each entry's path from the root, and whether it is a \
                               file, an executable, a symbolic link, or a directory. Recursive, it lists every entry \
                               beneath the directory too.";

    type Mode = Pure;
    type Input = ListTreeInput;
    type Result = ListTreeOutput;

    async fn run(&self, input: &ListTreeInput, env: &mut Env) -> Result<ListTreeOutput, FaultError> {
        let path = input.path.as_ref();
        let mut fetched = Fetched::new();
        fetched.fetch_path(env, input.tree, path).await?;
        let directory = list(&fetched, input.tree, path).map_err(fault)?;
        let mut entries = Vec::new();
        let beneath = listed(path, directory, &mut entries).map_err(fault)?;

        // A shallow listing reads no directory beneath the one it lists.
        let mut level = if input.recursive {
            beneath
        } else {
            Vec::new()
        };
        while !level.is_empty() {
            fetched.fetch_all(env, level.iter().map(|(_, tree)| *tree)).await?;
            let mut next = Vec::new();
            for (path, tree) in level {
                let directory = fetched.read_tree(tree).map_err(fault)?;
                next.extend(listed(Some(&path), directory, &mut entries).map_err(fault)?);
            }
            level = next;
        }
        entries.sort_unstable_by(|one, other| one.path.cmp(&other.path));

        Ok(ListTreeOutput { entries })
    }
}

/// Adds each entry of `directory`, at `path`, to `entries`, and answers with the directories among them.
fn listed(
    path: Option<&TreePath>,
    directory: Tree,
    entries: &mut Vec<ListedEntry>,
) -> Result<Vec<(TreePath, Ref<Tree>)>, TreeError<MemoryError>> {
    let mut directories = Vec::new();
    for (name, node) in directory.entries {
        let path = child(path, &name)?;
        directories.extend(node.directory().map(|tree| (path.clone(), tree)));
        entries.push(ListedEntry { path, node });
    }

    Ok(directories)
}
