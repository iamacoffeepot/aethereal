//! The Git edge (ADR-0068): Git's object names and formats, in pure Rust, apart from the journal's own types.
//!
//! Nothing here runs `git` or touches a disk. [`Sha1`] is FIPS 180-4 SHA-1, and [`GitOid`] the name Git gives an
//! object of an [`ObjectKind`]: the digest of its framed bytes ([`frame_object`]). A tree's body
//! is a list of [`GitTreeEntry`] in Git's tree order ([`encode_tree`], [`decode_tree`], [`git_tree_name_cmp`]), each
//! with one of the four [`GitMode`]s a [`Node`](crate::Node) maps to; a commit's body is a [`GitCommit`] of
//! [`GitSignature`]s ([`encode_commit`], [`decode_commit`]), converted to and from a Bloomery
//! [`Commit`](crate::Commit), and named beside it in a [`NamedCommit`]. What cannot be read is a [`GitObjectError`].
//!
//! [`pack`] reads and writes the packs Git sends objects in, and imports them into and exports them from a store.
//! [`wire`] frames the requests and parses the responses of Git's Smart HTTP protocol that carry them. With the
//! `git-http` feature, `remote` fetches from and pushes to a Git remote over it, through the HTTP capability's client
//! and the journal.

mod names;
mod object;
mod oid;
pub mod pack;
#[cfg(feature = "git-http")]
pub mod remote;
#[cfg(any(test, feature = "scripted"))]
pub mod scripted;
mod sha1;
pub mod wire;

pub use names::{GitNames, NamedCommit};
pub use object::{
    GitCommit, GitIdentity, GitMode, GitObjectError, GitSignature, GitTreeEntry, decode_commit, decode_tree,
    encode_commit, encode_tree, frame_object, git_tree_name_cmp,
};
pub use oid::{GitOid, GitOidError, HEX_LENGTH, ObjectKind};
pub use sha1::{DIGEST_BYTES, Sha1};
