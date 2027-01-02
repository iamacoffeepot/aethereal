//! Bloomery trees and commits (ADR-0068): content-addressed directory trees and annotated head moves over the journal,
//! and the pure operations over them.
//!
//! A [`Tree`] is a canonical map from validated entry [`Name`] to typed [`Node`]: a file or executable citing a
//! [`Blob`](aethereal_bloomery_journal::Blob), a symlink holding its [`SymlinkTarget`] inline, a directory citing
//! another `Tree`, or a read-only cross-branch [`BranchLink`] citing a pinned [`LinkTarget`]. A [`Commit`] names a
//! tree, its parent commits, a message, and an optional author, and publishing one is moving a
//! [`Head<Commit>`](aethereal_bloomery_journal::Head). Every reference either holds is cited as it is written, so a
//! [`Batch`](aethereal_bloomery_journal::Batch) checks them with nothing added here.
//!
//! The operations are pure and generic over a store: [`BlobRead`] and [`BlobWrite`] read and write file contents,
//! [`TreeRead`] and [`TreeWrite`] trees, and [`CommitRead`] and [`CommitWrite`] commits, so a host actor, a tool, and a
//! program guest share one implementation. [`lookup`] and [`list`] navigate a tree (reading transparently through
//! [`Node::Link`]); [`write()`], [`remove`], and [`move_entry`] copy the spine of the path they change while refusing
//! mutations inside read-only links, and [`put_link`] / [`remove_link`] manage links explicitly; [`diff`] walks two
//! trees, skipping equal subtrees without reading them and treating links as atomic leaves; [`merge_trees`] merges two
//! trees three ways from their base, naming every [`MergeConflict`]; and [`is_ancestor`], [`merge_base`], and
//! [`commit_range`], with [`commits_past`], walk commit history. [`MemoryStore`] keeps all three in memory.
//!
//! The `git` feature adds the `git` module: Git's object names and formats in pure Rust, the edge where trees and
//! commits are read from and written to Git, holding every Git type so the core holds none. The `git-http` feature
//! adds `git::remote`, the actors that fetch from and push to Git remotes over Smart HTTP, through the HTTP
//! capability's client and the journal.
//!
//! The `programs` feature adds the `programs` module: `ReadFile`, `ListTree`, `EditFile`, and `DiffTrees`, the
//! operations above as pure Bloomery programs (ADR-0064), which a session offers its model as tools and the driver runs
//! and memoizes, reading each tree through the program's environment.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(any(test, feature = "archive-fs"))]
extern crate std;

#[cfg(feature = "archive")]
pub mod archive;
mod commit;
mod diff;
mod edit;
mod error;
#[cfg(feature = "git")]
pub mod git;
mod history;
pub mod landing;
mod link;
mod merge;
mod mount;
mod navigate;
mod node;
#[cfg(feature = "programs")]
pub mod programs;
#[cfg(test)]
mod samples;
mod spine;
mod store;
mod text;
mod tree;

pub use commit::Commit;
pub use diff::{TreeChange, diff};
pub use edit::{Removed, move_entry, put_link, remove, remove_link, write};
pub use error::TreeError;
pub use history::{commit_range, commits_past, is_ancestor, merge_base};
pub use landing::{LandedBlob, LandedHistory, Landing, LandingError, land, land_tree_and_commits};
pub use link::{BranchLink, LinkTarget, LinksFollowed};
#[cfg(feature = "vault")]
pub use merge::check_merge;
pub use merge::{
    ConflictAction, ConflictKind, ConflictResolution, MergeCheck, MergeConflict, MergeResolutionError, MergeStep,
    Merged, Merging, TreeMerge, crossed, merge_trees, merge_trees_with_resolutions,
};
pub use mount::BranchMount;
pub use navigate::{find_enclosing_link, list, list_links, lookup, lookup_raw, resolve_link_target};
pub use node::Node;
pub use store::{
    BlobRead, BlobWrite, CommitRead, CommitWrite, MemoryError, MemoryStore, TreeCache, TreeRead, TreeWrite,
};
pub use text::{Name, NameError, PathError, SymlinkTarget, TreePath};
pub use tree::Tree;
