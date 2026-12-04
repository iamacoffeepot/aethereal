//! The journal's core (ADR-0063): the vocabulary of one append-only ledger of typed events and content-addressed
//! artifacts, and the pure folds over it.
//!
//! An artifact is a kind's plain bytes behind its 8-byte [`KindId`](aethereal_data::KindId), [`framed`](framing), and
//! named by the [`Digest`](aethereal_data::Digest) of those framed bytes. A [`Ref<K>`] names one by its digest, typed
//! by its kind, and an [`ErasedRef`] names one with its kind's key and id beside the digest. Every reference a value
//! holds, at any depth, reports itself to the [`Journaled`] boundary's writer as the value is encoded, so a [`Batch`]
//! collects what each event and artifact cites in the one pass that writes its bytes. [`Blob`] and [`Text`] are the
//! artifacts of raw bytes and UTF-8 text.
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
//! I/O.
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
#[cfg(test)]
extern crate std;

mod batch;
mod boundary;
mod entry;
mod fold;
pub mod framing;
mod head;
#[cfg(feature = "actor")]
mod jobs;
#[cfg(feature = "actor")]
mod journal;
mod leaf;
#[cfg(feature = "actor")]
mod mail;
mod reference;
#[cfg(test)]
mod samples;
#[cfg(feature = "actor")]
mod settings;
#[cfg(feature = "actor")]
mod vault;

pub use batch::{Batch, StagedArtifact, StagedEvent};
pub use boundary::{Citations, Cite, Journaled};
pub use entry::{Cause, Entry, KindSchema, Seq};
pub use fold::{Caused, Causes, FoldError, HeadBinding, Heads};
pub use head::{Head, HeadMoved, Move, Symbol, SymbolError};
#[cfg(feature = "actor")]
pub use journal::{Journal, Unopened};
pub use leaf::{Blob, Text};
#[cfg(feature = "actor")]
pub use mail::{
    Advanced, Append, Appended, ArtifactRead, EntriesRead, GetHead, HeadIs, Listen, ReadArtifact, ReadEntries,
    ReadSchema, SchemaRead, Stage, StagePayload, Staged,
};
pub use reference::{ErasedRef, Ref};
#[cfg(feature = "actor")]
pub use settings::{JournalConfig, JournalSettings};
#[cfg(feature = "actor")]
pub use vault::{
    Decision, EntryPage, Found, Kept, Stored, Unkept, Vault, VaultAppending, VaultDescribing, VaultFetching,
    VaultKeeping, VaultOpening, VaultPaging,
};
