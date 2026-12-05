//! The Git edge on a native host: the `git` program run as a subprocess, and a checkout written (ADR-0068).
//!
//! Every invocation names its repository with `-C`, passes each argument apart with no shell between, and drops the
//! variables that would point Git at another repository (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, and the
//! like), so a caller running inside a Git hook still reaches the repository it named. Exported commits carry their
//! author, committer, and dates in Git's own variables, never the ambient user's identity, and are never signed.

mod cat_file;
#[allow(
    clippy::disallowed_methods,
    reason = "a checkout is a host directory a native tool writes, with links and modes `Files` (ADR-0032) has no verb for"
)]
mod checkout;
mod command;
mod error;
mod export;
mod import;
#[cfg(all(test, unix))]
#[allow(
    clippy::disallowed_methods,
    reason = "the tests set up and read back real repositories and checkouts on the host's disk, outside the engine"
)]
mod tests;

pub use checkout::{ChangeStatus, ExportedChange, export_diff};
pub use error::GitError;
pub use export::{
    ExportCommitOptions, ExportRangeOptions, ExportedCommit, ExportedRange, export_commit, export_range, export_tree,
};
pub use import::{ImportedCommit, ImportedTree, import_commit, import_tree};

use crate::TreeRead;

/// The error of a store, which every trait it is read and written through shares.
type StoreError<S> = <S as TreeRead>::Error;
