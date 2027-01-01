//! [`NamedCommit`]: a Bloomery commit beside the name Git gives it, which no commit holds of itself, and [`GitNames`],
//! those of one sync, as the journal keeps them (ADR-0068, §5).

use crate::Commit;
use crate::git::GitOid;
use aethereal_bloomery_journal::Ref;
use aethereal_data::Plain;
use alloc::vec::Vec;

/// A Bloomery commit and a Git commit of it: the one it was read from, or the one it was written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.named_commit")]
pub struct NamedCommit {
    /// The Bloomery commit.
    pub commit: Ref<Commit>,
    /// The name Git gives the other.
    pub oid: GitOid,
}

/// Commits and their Git names: kept in the journal, those one sync with a remote gave or took, which a later pull reads
/// those Git commits back as and a later push names them by.
///
/// There is one for each commit of a history, so between actors they cross as a blob of their plain bytes, and never in
/// mail, which an engine reads no more than so many bytes of.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.names")]
pub struct GitNames {
    /// Each commit, and its Git name.
    pub commits: Vec<NamedCommit>,
}
