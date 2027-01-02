//! The tree operations as pure Bloomery programs (ADR-0064, ADR-0068 §6), behind the `programs` feature.
//!
//! [`ReadFile`], [`ListTree`], [`EditFile`], [`DiffTrees`], and [`SearchTree`] each take a struct naming the tree it
//! works on by [`Ref<Tree>`](aethereal_bloomery_journal::Ref), so a session binds that field to a slot and its model
//! fills the rest (ADR-0069), and each is [`Pure`](aethereal_bloomery_program::Pure), so the driver reuses its result
//! for the same input. A program reads only the trees and blobs its operation walks, through its
//! [`Env`](aethereal_bloomery_program::Env), a level or batch at a time, and keeps outputs within structured line and
//! byte budgets.
//!
//! A path the tree does not hold as asked fails the run with a [`FaultError`] saying why, which a session tells its
//! model as the tool's error.

mod branch;
mod diff;
mod directory;
mod edit;
mod fetched;
mod glob;
mod history;
mod lines;
mod list;
mod patch;
mod read;
mod search;
mod targets;
#[cfg(test)]
mod tests;

pub use branch::BranchName;
pub use diff::{ChangeStatus, DiffFile, DiffTrees, DiffTreesInput, DiffTreesOutput, diff_trees_in};
#[cfg(feature = "vault")]
pub use diff::{diff_trees_in_vault, find_enclosing_crate_dir_in_vault};
pub use directory::DirectoryPath;
#[cfg(feature = "vault")]
pub use edit::edit_files_in_vault;
pub use edit::{EditFile, EditFileInput, EditFileOutput, FileEdit, TextEdit, edit_file_in, find_enclosing_crate_dir};
pub use history::{
    CommitLog, CommitLogInput, CommitLogOutput, CommitSummary, ReadFileAt, ReadFileAtInput, ShowCommit,
    ShowCommitInput, ShowCommitOutput, commit_log_from, commit_ref_from_digest, read_commit_file, show_commit_in,
};
pub use list::{ListTree, ListTreeInput, ListTreeOutput, ListedEntry, list_tree_in};
pub use patch::{UnifiedPatch, unified_diff};
pub use read::{
    FileRead, ReadFile, ReadFileInput, ReadFileOutput, ReadFileResult, ReadMode, read_file_in_tree, read_files_in,
};
#[cfg(feature = "vault")]
pub use search::search_tree_in_vault;
pub use search::{SearchMatch, SearchTree, SearchTreeInput, SearchTreeOutput, TextMatcher};
pub use targets::{GUEST_TRIPLE, GuestTargetResolution, guest_target_spec_holds, resolve_guest_crate_dir};
#[cfg(feature = "vault")]
pub use targets::{
    dir_has_package_manifest_in_vault, find_edited_crate_dirs_in_vault, resolve_guest_crate_dir_in_vault,
};

use crate::{LinkTarget, Node, SymlinkTarget, TreePath};
use aethereal_bloomery_journal::{Blob, Ref, Symbol};
use aethereal_bloomery_program::FaultError;
use aethereal_data::{Plain, Str, text};
use alloc::string::String;
use core::fmt::Display;
use core::str;

/// Maximum blob size examined by text search or patch diffing before treating the file as binary or oversized.
pub(super) const MAX_TEXT_BLOB_BYTES: usize = 1024 * 1024;
/// Number of file blobs fetched per batched journal read during search or diff.
pub(super) const BLOB_BATCH_SIZE: usize = 32;
/// Decode and JSON budget for inspecting or re-encoding a single `Envelope` file.
const ENVELOPE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Compact kind of a tree entry, without raw Merkle hashes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.entry_kind")]
pub enum EntryKind {
    /// A regular file.
    File,
    /// An executable file.
    Executable,
    /// A symbolic link pointing at `target`.
    Symlink {
        /// Where the symbolic link points.
        target: SymlinkTarget,
    },
    /// A directory.
    Directory,
    /// A read-only cross-branch Merkle link.
    Link {
        /// Upstream Journal head mounted at this path.
        head: Symbol,
        /// Optional subpath inside `head`'s root tree.
        source_path: Option<TreePath>,
        /// Whether auto-follow is enabled for this link.
        follow: bool,
    },
}

impl EntryKind {
    /// The compact kind of `node`.
    #[must_use]
    pub(super) fn of(node: &Node) -> Self {
        match node {
            Node::File(_) => Self::File,
            Node::Executable(_) => Self::Executable,
            Node::Symlink(target) => Self::Symlink { target: target.clone() },
            Node::Directory(_) => Self::Directory,
            Node::Link(link) => {
                Self::Link { head: link.head, source_path: link.source_path.clone(), follow: link.follow }
            }
        }
    }
}

/// A failed run, told as `detail`.
fn fault(detail: impl Display) -> FaultError {
    FaultError::new(text!("{detail}"))
}

/// Refuses a call that names a `branch`: a pure program reads the tree it is handed, and no head.
fn no_branch(branch: Option<&BranchName>) -> Result<(), FaultError> {
    branch.map_or(Ok(()), |branch| Err(fault(format_args!("a pure run reads its tree alone, not the branch {branch}"))))
}

/// The node at `path`, refused when there is none.
fn present(path: &TreePath, node: Option<Node>) -> Result<Node, FaultError> {
    node.ok_or_else(|| fault(format_args!("nothing is at {path}")))
}

/// The contents of the file `node` at `path`, refused when it is a directory, a tree link, or a symbolic link.
fn file_contents(path: &TreePath, node: &Node) -> Result<Ref<Blob>, FaultError> {
    match node {
        Node::File(blob) | Node::Executable(blob) => Ok(*blob),
        Node::Link(link) => match link.target {
            LinkTarget::Blob(blob) => Ok(blob),
            LinkTarget::Tree(_) => Err(fault(format_args!("{path} is a linked directory from '{}'", link.head))),
        },
        Node::Directory(_) => Err(fault(format_args!("{path} is a directory"))),
        Node::Symlink(target) => Err(fault(format_args!("{path} is a symbolic link to {target}"))),
    }
}

/// The text of the file at `path` holding `blob`, refused when it is not UTF-8.
fn text_of(path: &TreePath, blob: Blob) -> Result<Str, FaultError> {
    String::from_utf8(blob.0).map(Str::from_owned).map_err(|_| fault(format_args!("{path} is not UTF-8 text")))
}

/// Attempts to view `blob` as UTF-8 text, returning `None` for oversized, binary (containing NUL), or non-UTF-8 blobs.
fn text_blob(blob: &Blob) -> Option<&str> {
    if blob.0.len() > MAX_TEXT_BLOB_BYTES || blob.0.contains(&0) {
        return None;
    }

    str::from_utf8(&blob.0).ok()
}

/// `bytes` as a count a result holds.
fn byte_count(bytes: usize) -> u64 {
    u64::try_from(bytes).unwrap_or(u64::MAX)
}
