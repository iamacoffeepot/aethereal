//! [`NamedCommit`]: a Bloomery commit beside the name Git gives it, which no commit holds of itself (ADR-0068, §5).

use crate::Commit;
use crate::git::GitOid;
use aethereal_bloomery_journal::Ref;
use aethereal_data::Plain;

/// A Bloomery commit and a Git commit of it: the one it was read from, or the one it was written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.named_commit")]
pub struct NamedCommit {
    /// The Bloomery commit.
    pub commit: Ref<Commit>,
    /// The name Git gives the other.
    pub oid: GitOid,
}
