//! `EditFile`: a tree with one file written, changed, moved, or removed.

use super::fetched::Fetched;
use super::lines::{apply_batch, count_lines, replace_lines};
use super::{byte_count, fault, file_contents, present, text_of};
use crate::store::reference_of;
use crate::{MemoryError, Node, Tree, TreeError, TreePath, find_enclosing_link, lookup, remove, write};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramMode, ProgramName, Pure};
use aethereal_data::{Plain, Str, text};
use alloc::string::String;
use alloc::vec::Vec;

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

/// One in-file text transformation used inside [`FileEdit::Batch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.text_edit")]
pub enum TextEdit {
    /// Replaces text the file holds.
    Replace {
        /// The text replaced: found once in the file, or at least once when every occurrence is replaced.
        old: Str,
        /// The text put in its place.
        new: Str,
        /// Whether every occurrence of `old` is replaced, or its only one.
        replace_all: bool,
    },
    /// Replaces 1-indexed inclusive lines `start_line..=end_line` with `content` (or inserts before `start_line` when
    /// `end_line + 1 == start_line`; empty `content` deletes the line range).
    ReplaceLines {
        /// First 1-indexed line to replace (or insertion point when `end_line + 1 == start_line`).
        start_line: u32,
        /// Last 1-indexed line to replace, inclusive (`start_line - 1` to insert without replacing).
        end_line: u32,
        /// Replacement text (lines without `"{line} | "` prefixes).
        content: Str,
    },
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
    /// Replaces 1-indexed inclusive lines `start_line..=end_line` with `content` (or inserts before `start_line` when
    /// `end_line + 1 == start_line`; empty `content` deletes the line range).
    ReplaceLines {
        /// First 1-indexed line to replace (or insertion point when `end_line + 1 == start_line`).
        start_line: u32,
        /// Last 1-indexed line to replace, inclusive (`start_line - 1` to insert without replacing).
        end_line: u32,
        /// Replacement text (lines without `"{line} | "` prefixes).
        content: Str,
    },
    /// Applies multiple text edits to the file in one pass: non-overlapping `ReplaceLines` edits are applied against
    /// the original line numbers first, then `Replace` edits in order.
    Batch {
        /// The edits to apply.
        edits: Vec<TextEdit>,
    },
    /// Moves or renames the file or symbolic link to `to` without reading its blob, preserving executable mode and
    /// pruning directories left empty at `path`.
    Move {
        /// Destination path from the tree's root.
        to: TreePath,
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
    /// How many bytes the file holds as edited (`0` for `Delete` and zero-read `Move`).
    pub bytes_written: u64,
    /// Total number of lines in the file as edited (`0` for `Delete` and zero-read `Move`).
    pub total_lines: u32,
}

/// Writes, changes, moves, or removes a file of a tree, making the tree it is in (ADR-0068 §6).
///
/// It reads only the directories along the edited path(s), edits through [`write()`] or [`remove`], and stages the new
/// blob (when rewritten) and every directory the edit made new. A rewritten or moved file keeps whether it is
/// executable. A directory at the path, a missing file, invalid line ranges, overlapping batch line edits, text to
/// replace found nowhere or ambiguously without `replace_all`, or walking through a file fail the run, saying which.
#[derive(Debug, Clone, Copy, Default)]
pub struct EditFile;

impl Program for EditFile {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.edit_file");
    const DOC: &'static str = "Edits a file of the tree, by its path from the tree's root: `Write` writes it whole \
                               (making missing directories); `Replace` replaces unique `old` text (or all occurrences \
                               with `replace_all`); `ReplaceLines` replaces 1-indexed inclusive `start_line..=end_line` \
                               (pass `end_line = start_line - 1` to insert before `start_line`, or empty `content` to \
                               delete lines); `Batch` applies multiple `ReplaceLines`/`Replace` edits in one call \
                               (non-overlapping `ReplaceLines` use original line numbers); `Move` renames a file or \
                               symlink to `to` without reading its contents; `Delete` removes it and prunes empty \
                               directories. Pass `edit` as a JSON object (never a JSON-encoded string), e.g. \
                               `{\"Replace\":{\"old\":\"...\",\"new\":\"...\",\"replace_all\":false}}` or \
                               `{\"Batch\":{\"edits\":[{\"Replace\":{\"old\":\"...\",\"new\":\"...\",\"replace_all\":false}}]}}`, \
                               or the bare string `\"Delete\"`.";

    type Mode = Pure;
    type Input = EditFileInput;
    type Result = EditFileOutput;

    async fn run(&self, input: &EditFileInput, env: &mut Env) -> Result<EditFileOutput, FaultError> {
        edit_file_in(env, input).await
    }
}

/// Applies one [`EditFileInput`] against any [`ProgramMode`] environment so composite programs (such as
/// cadence-steered edits) reuse the exact same tree mutation logic without duplicating file-edit semantics.
///
/// # Errors
///
/// As [`EditFile`].
pub async fn edit_file_in<M: ProgramMode>(
    env: &mut Env<M>,
    input: &EditFileInput,
) -> Result<EditFileOutput, FaultError> {
    let path = &input.path;
    let mut fetched = Fetched::new();
    fetched.fetch_path(env, input.tree, path.parent().as_ref()).await?;
    if let Some((link_path, link)) = find_enclosing_link(&fetched, input.tree, path).map_err(fault)? {
        let error = TreeError::<MemoryError>::read_only_link(path.clone(), link_path, link.head);
        return Err(fault(error));
    }
    let existing = lookup(&fetched, input.tree, path).map_err(fault)?;

    let (new_tree, bytes_written, total_lines) = match &input.edit {
        FileEdit::Write { content } => {
            if let Some(node) = &existing {
                file_contents(path, node)?;
            }
            let lines = count_lines(content);
            let blob = Blob(content.as_bytes().to_vec());
            let new_tree = put(env, &mut fetched, input.tree, path, existing.as_ref(), &blob)?;
            (new_tree, byte_count(content.len()), lines)
        }
        FileEdit::Replace { old, new, replace_all } => {
            let node = present(path, existing)?;
            let text = text_of(path, env.read(file_contents(path, &node)?).await?)?;
            let updated = replaced(path, &text, old, new, *replace_all)?;
            let lines = count_lines(&updated);
            let blob = Blob(updated.into_bytes());
            let new_tree = put(env, &mut fetched, input.tree, path, Some(&node), &blob)?;
            (new_tree, byte_count(blob.0.len()), lines)
        }
        FileEdit::ReplaceLines { start_line, end_line, content } => {
            let node = present(path, existing)?;
            let text = text_of(path, env.read(file_contents(path, &node)?).await?)?;
            let updated = replace_lines(path, &text, *start_line, *end_line, content)?;
            let lines = count_lines(&updated);
            let blob = Blob(updated.into_bytes());
            let new_tree = put(env, &mut fetched, input.tree, path, Some(&node), &blob)?;
            (new_tree, byte_count(blob.0.len()), lines)
        }
        FileEdit::Batch { edits } => {
            let node = present(path, existing)?;
            let text = text_of(path, env.read(file_contents(path, &node)?).await?)?;
            let updated = apply_batch(path, &text, edits)?;
            let lines = count_lines(&updated);
            let blob = Blob(updated.into_bytes());
            let new_tree = put(env, &mut fetched, input.tree, path, Some(&node), &blob)?;
            (new_tree, byte_count(blob.0.len()), lines)
        }
        FileEdit::Move { to } => {
            let node = present(path, existing)?;
            if let Node::Directory(_) = node {
                return Err(fault(format_args!("{path} is a directory")));
            }
            if to == path {
                return Ok(EditFileOutput { new_tree: input.tree, bytes_written: 0, total_lines: 0 });
            }
            fetched.fetch_path(env, input.tree, to.parent().as_ref()).await?;
            if let Some((link_path, link)) = find_enclosing_link(&fetched, input.tree, to).map_err(fault)? {
                let error = TreeError::<MemoryError>::read_only_link(to.clone(), link_path, link.head);
                return Err(fault(error));
            }
            if let Some(Node::Directory(_)) = lookup(&fetched, input.tree, to).map_err(fault)? {
                return Err(fault(format_args!("{to} is a directory")));
            }
            let moved = write(&mut fetched, input.tree, to, node).map_err(fault)?;
            let pruned = remove(&mut fetched, moved, path).map_err(fault)?.root;
            (pruned, 0, 0)
        }
        FileEdit::Delete => {
            if let Node::Directory(_) = present(path, existing)? {
                return Err(fault(format_args!("{path} is a directory")));
            }
            (remove(&mut fetched, input.tree, path).map_err(fault)?.root, 0, 0)
        }
    };
    fetched.stage_written(env, new_tree)?;

    Ok(EditFileOutput { new_tree, bytes_written, total_lines })
}

/// Walks upward from `path` in `tree` and returns the nearest ancestor directory containing a `Cargo.toml` file.
///
/// Returns `Ok(None)` when `path` is outside any crate manifest or when the enclosing manifest sits at the tree root.
///
/// # Errors
///
/// When reading a directory along `path` fails.
pub async fn find_enclosing_crate_dir<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    path: &TreePath,
) -> Result<Option<Str>, FaultError> {
    let mut fetched = Fetched::new();
    let mut cursor = path.parent();
    while let Some(dir) = cursor {
        fetched.fetch_path(env, tree, Some(&dir)).await?;
        let manifest = TreePath::from_text(text!("{}/Cargo.toml", dir.as_str())).map_err(fault)?;
        if let Some(Node::File(_) | Node::Executable(_)) = lookup(&fetched, tree, &manifest).map_err(fault)? {
            return Ok(Some(Str::copy_str(dir.as_str())));
        }
        cursor = dir.parent();
    }

    Ok(None)
}

/// The root of `tree` with a file of `blob` at `path`, executable when `existing` is, read and written through
/// `fetched`: the blob is staged when the tree changed, for it to cite.
fn put<M: ProgramMode>(
    env: &mut Env<M>,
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
pub(super) fn replaced(
    path: &TreePath,
    text: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<String, FaultError> {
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
