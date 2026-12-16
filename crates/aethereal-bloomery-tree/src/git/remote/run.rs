//! What a fetch and a push run share: what each keeps for an ask it makes, and how a step of one stops (ADR-0068, §5).

use super::GitRemoteError;
use crate::{Commit, Tree};
use aethereal_actor::Fault;
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Digest, EncodeError, Plain};
use alloc::vec::Vec;

/// What a run keeps for the connect it asks of `Http`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.dialing")]
pub struct GitDialing;

/// What a run keeps for a request it asks of its client: the phase it is in says which.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.requesting")]
pub struct GitRequesting;

/// What a fetch keeps for a blob it asks the journal to stage: the reference it is to be kept under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.staging")]
pub struct GitStaging {
    /// The blob's reference, as the import named it.
    pub blob: Ref<Blob>,
}

/// What a fetch keeps for the journal's head it asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.heading")]
pub struct GitHeading;

/// What a fetch keeps for the append it asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.appending")]
pub struct GitAppending;

/// One artifact a push asks the journal to read: which, and as what.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.reading")]
pub enum GitReading {
    /// A commit of the history.
    Commit(Ref<Commit>),
    /// A tree of a commit pushed.
    Tree(Ref<Tree>),
    /// A file of a tree pushed.
    Blob(Ref<Blob>),
}

impl GitReading {
    /// The journal digest of the artifact this reading asks for.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        match self {
            Self::Commit(reference) => reference.digest(),
            Self::Tree(reference) => reference.digest(),
            Self::Blob(reference) => reference.digest(),
        }
    }
}

/// What a push keeps for a batched read of artifacts: each requested artifact in the same order as
/// `ReadArtifacts::digests`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.reading_batch")]
pub struct GitReadingBatch {
    /// The artifacts requested in this batch, in request order.
    pub items: Vec<GitReading>,
}

/// Why a step of a run stopped: the fetch or push failed, answered with why, or the run faulted.
pub(super) enum Halt {
    /// The fetch or push failed, as this says.
    Failed(GitRemoteError),
    /// The run faulted: it ends, and its root answers for it.
    Fault(Fault),
}

impl From<GitRemoteError> for Halt {
    fn from(error: GitRemoteError) -> Self {
        Self::Failed(error)
    }
}

impl From<Fault> for Halt {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl From<EncodeError> for Halt {
    fn from(error: EncodeError) -> Self {
        Self::Fault(Fault::from(error))
    }
}
