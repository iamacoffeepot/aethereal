//! The journal's core (ADR-0063): the vocabulary of one append-only ledger of typed events and content-addressed
//! artifacts, and the pure folds over it.
//!
//! An artifact is a kind's plain bytes behind its [`KindKey`](aethereal_data::KindKey) and
//! [`KindId`](aethereal_data::KindId), [framed](aethereal_data::frame_bytes), and named by the
//! [`Digest`](aethereal_data::Digest) of those framed bytes. A [`Ref<K>`] names one by its digest, typed by its kind,
//! and an [`ErasedRef`] names one with its kind's key and id beside the digest. Every reference a value holds, at any
//! depth, reports itself to the [`Journaled`] boundary's writer as the value is encoded, so a [`Batch`] collects what
//! each event and artifact cites in the one pass that writes its bytes. [`Blob`] and [`Text`] are the artifacts of raw
//! bytes and UTF-8 text.
//!
//! A [`Head<K>`] is a named, mutable pointer to an artifact of kind `K`: moving it is the event [`HeadMoved`], made
//! only from a [`Move<K>`], so a head of one kind never points at another. Each [`Entry`] of the ledger is one event at
//! its [`Seq`], with the [`Cause`] it came from; [`Heads`] folds entries into where each head points, and [`Causes`]
//! into what each entry caused, both from `&Entry` alone.
//!
//! [`Journal`] is the root that keeps the ledger (ADR-0063, §7): an actor asks it at `path::<Journal>(())` to
//! [`Stage`] a leaf artifact, [`Append`] a [`Batch`], or read the log, an artifact, or a kind's schema back, and tells
//! it [`Listen`] to be told [`Advanced`] as the log moves on. Its work is done through the host's [`Vault`], a service
//! a native host serves its jobs (ADR-0034): the crate itself knows nothing of what the ledger records, and does no
//! I/O. An actor that appends keeps a [`Lane`]: its appends sent one at a time and in order, each sent again at the
//! head it moved to while another actor appended beside it. An actor that folds the log keeps a [`Follower`]: each entry
//! handed over once and in order, none past one whose schema is still being read.
//!
//! The root and everything of the actor runtime it needs sit behind the default `actor` feature. Without it the crate
//! is the vocabulary and folds alone, over `aethereal-data`, as a program guest builds it (ADR-0064).

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(feature = "actor"),
    allow(rustdoc::broken_intra_doc_links, reason = "the root and its mail, named above, are the `actor` feature's")
)]

extern crate alloc;
#[cfg(any(test, feature = "memory"))]
extern crate std;

#[cfg(feature = "actor")]
mod actor;
mod batch;
mod boundary;
mod dispatch;
mod entry;
mod fold;
#[cfg(any(test, feature = "harness"))]
pub mod harness;
mod head;
mod ids;
mod leaf;
mod reference;
#[cfg(test)]
mod samples;

#[cfg(feature = "memory")]
pub use actor::memory;
#[cfg(feature = "actor")]
pub use actor::{
    Advanced, Append, Appended, ArtifactCitationsRead, ArtifactKindStats, ArtifactRead, ArtifactStat, ArtifactsRead,
    ArtifactsStat, Decision, EntriesRead, EntryPage, Followed, Follower, Found, GetHead, HeadIs, Journal,
    JournalConfig, JournalSettings, JournalSync, Kept, Landed, Lane, Listen, NextRead, PassedOver, ReadArtifact,
    ReadArtifactCitations, ReadArtifacts, ReadEntries, ReadSchema, ReadStats, SchemaRead, Stage, StagePayload, Staged,
    StatArtifact, StatArtifacts, StatsRead, Stored, StoredStat, Unfoldable, Unfollowed, Unkept, Unopened, Unstaged,
    Vault, VaultAppending, VaultDescribing, VaultFetching, VaultFetchingMany, VaultFuture, VaultKeeping, VaultOpening,
    VaultPaging, VaultReadingStats, VaultStating, VaultStatingMany, VaultStats, VaultTracing, stage_batch,
};
#[cfg(feature = "memory")]
pub use actor::{OverlayBase, OverlayVault};
pub use batch::{BYTES_PER_WRITTEN, Batch, StageErasedError, StagedArtifact, StagedEvent};
pub use boundary::{Citations, Cite, Journaled, decode};
pub use dispatch::{DispatchOutcome, EntryDispatch};
pub use entry::{Cause, Entry, KindSchema, Seq};
pub use fold::{Caused, Causes, FoldError, HeadBinding, Heads};
pub use head::{Head, HeadMoved, Move, Symbol, SymbolError};
pub use ids::{AgentId, AgentSessionId, HeadRef, ProjectId, StageId, SwarmRunId};
pub use leaf::{Blob, Text};
pub use reference::{ErasedRef, Ref};
