//! The validated text of trees: entry names, paths within a tree, and symlink targets (ADR-0068).
//!
//! Each is a [`BoundedStr`](aethereal_data::BoundedStr) (ADR-0062), checked where it is made and where it is read,
//! never repaired.

mod name;
mod path;
mod symlink;
mod tree_path;
mod wire;

pub use name::{Name, NameError};
pub use path::PathError;
pub use symlink::SymlinkTarget;
pub use tree_path::TreePath;
