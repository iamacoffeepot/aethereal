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
//! The crate knows nothing of what the ledger records, and does no I/O.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod batch;
mod boundary;
mod entry;
mod fold;
pub mod framing;
mod head;
mod leaf;
mod reference;
#[cfg(test)]
mod samples;

pub use batch::{Batch, StagedArtifact, StagedEvent};
pub use boundary::{Citations, Cite, Journaled};
pub use entry::{Cause, Entry, KindSchema, Seq};
pub use fold::{Caused, Causes, FoldError, HeadBinding, Heads};
pub use head::{Head, HeadMoved, Move, Symbol, SymbolError};
pub use leaf::{Blob, Text};
pub use reference::{ErasedRef, Ref};
