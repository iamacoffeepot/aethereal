//! Mobius trees and commits (ADR-0068): content-addressed directory trees and annotated head moves over the journal,
//! and the pure operations over them.
//!
//! A [`Tree`] is a canonical map from validated entry [`Name`] to typed [`Node`]: a file or executable citing a
//! [`Blob`](aethereal_mobius_journal::Blob), a symlink holding its [`SymlinkTarget`] inline, or a directory citing
//! another `Tree`. A [`Commit`] names a tree, its parent commits, a message, and an optional author, and publishing one
//! is moving a [`Head<Commit>`](aethereal_mobius_journal::Head). Every reference either holds is cited as it is
//! written, so a [`Batch`](aethereal_mobius_journal::Batch) checks them with nothing added here.
//!
//! The operations are pure and generic over a store: [`TreeRead`] and [`TreeWrite`] read and write trees, and
//! [`CommitRead`] reads commits, so a host actor, a tool, and a program guest share one implementation. [`lookup`] and
//! [`list`] navigate a tree; [`write()`], [`remove`], and [`move_entry`] copy the spine of the path they change and keep
//! every other subtree's reference; [`diff`] walks two trees, skipping equal subtrees without reading them; and
//! [`is_ancestor`], [`merge_base`], and [`commit_range`] walk commit history. [`BlobRead`], [`BlobWrite`], and
//! [`CommitWrite`] read and write the rest of what a store holds, and [`MemoryStore`] keeps all of it in memory.
//!
//! With the `git` feature, [`git`] is the edge to Git: its plumbing text is parsed and written on every target, and on
//! native hosts trees and commits are imported from and exported to a repository through the `git` program. Nothing
//! outside that module names a Git type.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
// The tests, and the Git edge on a native host, which runs the `git` program and writes a checkout.
#[cfg(any(test, all(feature = "git", not(target_arch = "wasm32"))))]
extern crate std;

mod commit;
mod diff;
mod edit;
mod error;
#[cfg(feature = "git")]
pub mod git;
mod history;
mod navigate;
mod node;
#[cfg(test)]
mod samples;
mod spine;
mod store;
mod text;
mod tree;

pub use commit::Commit;
pub use diff::{TreeChange, diff};
pub use edit::{Removed, move_entry, remove, write};
pub use error::TreeError;
pub use history::{commit_range, is_ancestor, merge_base};
pub use navigate::{list, lookup};
pub use node::Node;
pub use store::{BlobRead, BlobWrite, CommitRead, CommitWrite, MemoryError, MemoryStore, TreeRead, TreeWrite};
pub use text::{Name, NameError, PathError, SymlinkTarget, TreePath};
pub use tree::Tree;
