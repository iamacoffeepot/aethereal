//! The Git edge (ADR-0068): trees and commits imported from and exported to Git repositories.
//!
//! No tree, commit, or journal event holds a Git type: every translation happens here, and packfiles and object
//! storage are left to Git's own plumbing. What is pure text builds on every target: [`GitOid`], the [`GitMode`] of a
//! tree entry, [`parse_ls_tree`] for what `git ls-tree -r -t -z` prints, [`format_mktree`] for what `git mktree -z`
//! reads, and the [`Signature`] and [`git_date`] an exported commit carries.
//!
//! On a native host, the `git` program runs as a subprocess, each argument passed apart and never through a shell:
//! [`import_tree`] and [`import_commit`] read a revision into a store; [`export_tree`], [`export_commit`], and
//! [`export_range`] write trees and commits into a repository, bare or not, through `git hash-object`, `git mktree`,
//! `git commit-tree`, and `git update-ref`; and [`export_diff`] applies the changes between two trees to a checkout.

mod ls_tree;
mod mktree;
mod mode;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod oid;
mod signature;

pub use ls_tree::{LsTreeEntry, LsTreeError, parse_ls_tree};
pub use mktree::format_mktree;
pub use mode::GitMode;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{
    ChangeStatus, ExportCommitOptions, ExportRangeOptions, ExportedChange, ExportedCommit, ExportedRange, GitError,
    ImportedCommit, ImportedTree, export_commit, export_diff, export_range, export_tree, import_commit, import_tree,
};
pub use oid::{GitOid, GitOidError};
pub use signature::{DEFAULT_EMAIL, DEFAULT_NAME, Signature, git_date};
