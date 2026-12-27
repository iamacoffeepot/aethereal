//! Git's object formats (ADR-0068): the framing every object is hashed and stored in, the binary body of a tree, and
//! the text body of a commit, each read strictly and written canonically.

mod commit;
mod error;
mod frame;
mod mode;
mod signature;
mod tree;

pub use commit::{GitCommit, decode_commit, encode_commit};
pub use error::GitObjectError;
pub(in crate::git) use frame::ObjectHeader;
pub use frame::{frame_object, unframe_object};
pub use mode::GitMode;
pub use signature::{GitIdentity, GitSignature};
pub use tree::{GitTreeEntry, decode_tree, encode_tree, git_tree_name_cmp};
