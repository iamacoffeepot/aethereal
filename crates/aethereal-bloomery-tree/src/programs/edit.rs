//! `EditFile`: a tree with one file written, changed, or removed.

use super::fetched::Fetched;
use super::{byte_count, fault, file_contents, present, text_of};
use crate::store::reference_of;
use crate::{Node, Tree, TreePath, lookup, remove, write};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
use aethereal_data::{Plain, Str, text};
use alloc::string::String;

/// The file [`EditFile`] edits, and how.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.edit_file_input")]
pub struct EditFileInput {
    /// The tree the file is in.
    pub tree: Ref<Tree>,
    /// Where the file is, from the tree's root.
    pub path: TreePath,
    /// What is done to it.
    pub edit: FileEdit,
}

/// What [`EditFile`] does to a file.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum FileEdit {
    /// Writes the file whole, making it, and each directory its path names, where the tree has none.
    Write {
        /// The file's text.
        content: Str,
    },
    /// Replaces text the file holds.
    Replace {
        /// The text replaced: found once in the file, or at least once when every occurrence is replaced.
        old: Str,
        /// The text put in its place.
        new: Str,
        /// Whether every occurrence of `old` is replaced, or its only one.
        replace_all: bool,
    },
    /// Removes the file, and each directory that removal leaves empty, up to the nearest that holds another entry.
    Delete,
}

/// The tree with the file edited.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.edit_file_output")]
pub struct EditFileOutput {
    /// The root of the tree as edited: every subtree off the file's path keeps its reference.
    pub new_tree: Ref<Tree>,
    /// How many bytes the file holds as edited: none once removed.
    pub bytes_written: u64,
}

/// Writes, changes, or removes a file of a tree, making the tree it is in (ADR-0068 §6).
///
/// It reads the directories from the root down to the one holding the file, edits through [`write()`] or [`remove`],
/// and stages the file's new blob and every directory the edit made new. A file written keeps whether it is
/// executable. A directory or a symbolic link at the path, nothing there to change or remove, text to replace found
/// nowhere or, replacing one, more than once, and a file whose path walks through a file fail the run, saying which.
#[derive(Debug, Clone, Copy, Default)]
pub struct EditFile;

impl Program for EditFile {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.edit_file");
    const DOC: &'static str = "Edits a file of the tree, by its path from the tree's root: writes it whole as \
                               `Write` (making it, and its directories, when they are absent), replaces text it holds \
                               as `Replace` (the `old` text must occur exactly once unless `replace_all` is set), or \
                               removes it as `Delete` (and each directory that leaves empty). Fails when the path is a directory or a symbolic link, or the \
                               edit cannot be made as asked.";

    type Mode = Pure;
    type Input = EditFileInput;
    type Result = EditFileOutput;

    async fn run(&self, input: &EditFileInput, env: &mut Env) -> Result<EditFileOutput, FaultError> {
        let path = &input.path;
        let mut fetched = Fetched::new();
        fetched.fetch_path(env, input.tree, path.parent().as_ref()).await?;
        let existing = lookup(&fetched, input.tree, path).map_err(fault)?;

        let (new_tree, bytes_written) = match &input.edit {
            FileEdit::Write { content } => {
                if let Some(node) = &existing {
                    file_contents(path, node)?;
                }
                let blob = Blob(content.as_bytes().to_vec());
                let new_tree = put(env, &mut fetched, input.tree, path, existing.as_ref(), &blob)?;
                (new_tree, byte_count(content.len()))
            }
            FileEdit::Replace { old, new, replace_all } => {
                let node = present(path, existing)?;
                let text = text_of(path, env.read(file_contents(path, &node)?).await?)?;
                let blob = Blob(replaced(path, &text, old, new, *replace_all)?.into_bytes());
                let new_tree = put(env, &mut fetched, input.tree, path, Some(&node), &blob)?;
                (new_tree, byte_count(blob.0.len()))
            }
            FileEdit::Delete => {
                if let Node::Directory(_) = present(path, existing)? {
                    return Err(fault(format_args!("{path} is a directory")));
                }
                (remove(&mut fetched, input.tree, path).map_err(fault)?.root, 0)
            }
        };
        fetched.stage_written(env)?;

        Ok(EditFileOutput { new_tree, bytes_written })
    }
}

/// The root of `tree` with a file of `blob` at `path`, executable when `existing` is, read and written through
/// `fetched`: the blob is staged when the tree changed, for it to cite.
fn put(
    env: &mut Env,
    fetched: &mut Fetched,
    tree: Ref<Tree>,
    path: &TreePath,
    existing: Option<&Node>,
    blob: &Blob,
) -> Result<Ref<Tree>, FaultError> {
    let reference = reference_of(blob).map_err(fault)?;
    let root = write(fetched, tree, path, keeping_mode(existing, reference)).map_err(fault)?;

    // An edit that leaves the file as it was makes no tree new, and the blob, which the journal holds already, would
    // be staged with nothing to cite it: a run's every staged artifact is reached from its result.
    if root != tree {
        env.stage(blob)?;
    }

    Ok(root)
}

/// The file holding `blob`, executable when `existing` is.
const fn keeping_mode(existing: Option<&Node>, blob: Ref<Blob>) -> Node {
    match existing {
        Some(Node::Executable(_)) => Node::Executable(blob),
        _ => Node::File(blob),
    }
}

/// `text`, the file at `path`'s, with `old` replaced by `new`: in its one occurrence, or in each when `replace_all`.
fn replaced(path: &TreePath, text: &str, old: &str, new: &str, replace_all: bool) -> Result<String, FaultError> {
    if old.is_empty() {
        return Err(FaultError::new(text!("the text to replace is empty")));
    }

    match text.matches(old).count() {
        0 => Err(fault(format_args!("{path} does not hold the text to replace"))),
        1 => Ok(text.replacen(old, new, 1)),
        _ if replace_all => Ok(text.replace(old, new)),
        found => Err(fault(format_args!(
            "{path} holds the text to replace {found} times: give more of the text around it, or replace them all"
        ))),
    }
}
