//! What crosses a view's or a reactor's module boundary: what opens a view, folds entries into it, and queries it; what
//! starts a reaction; each step either yields; and what resumes it (ADR-0065, §5).
//!
//! Each is plain data, written to and read from the module's memory. Every artifact handed in is its plain payload, as
//! the journal answers a read: the journal checked its digest and kind as it fetched it. A query and its answer cross
//! as their kind's key and id and their plain bytes, so a host relays them between modules it was never built with,
//! and checks each against the kinds a view's manifest declares.

use crate::{ReactorName, ViewName};
use aethereal_bloomery_journal::{Batch, Entry, ErasedRef, Seq};
use aethereal_data::{KindId, KindKey, Plain, SchemaNodes, Str};
use alloc::vec::Vec;

/// What opening a view in a module answers (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ViewOpened {
    /// The view is open, folded through nothing yet.
    Ready,
    /// It did not open, and why.
    Fault(Str),
}

/// What a view's fold of a batch of entries yields each time it is polled (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ViewFoldStep {
    /// It waits for these artifacts, read in one round, answered by [`ViewFoldResume::Artifacts`] in the same order.
    Read(Vec<ErasedRef>),
    /// It waits for the stored schema of `KindId` so a prior-layout entry can migrate, answered by [`ViewFoldResume::Schema`].
    ReadSchema(KindId),
    /// It folded every entry it was handed.
    Done,
    /// It failed on the entry at `entry`, and what failed: its state no longer folds its entries, so it answers nothing
    /// more.
    Fault {
        /// The position of the entry it failed on.
        entry: Seq,
        /// What failed.
        detail: Str,
    },
}

/// What a suspended view's fold is resumed with (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ViewFoldResume {
    /// The plain bytes of each artifact a [`ViewFoldStep::Read`] asked for, in its order: none for one the journal
    /// lacks.
    Artifacts(Vec<Option<Vec<u8>>>),
    /// The stored schema for a [`ViewFoldStep::ReadSchema`] request, or none if the journal lacks it.
    Schema(Option<SchemaNodes>),
}

/// A query a reaction asks of a view: a query of the view's kind, as its plain bytes (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ViewQueryCall {
    /// The view asked.
    pub view: ViewName,
    /// The key of the query's kind.
    pub kind_key: KindKey,
    /// The id of the query's kind.
    pub kind_id: KindId,
    /// The query's plain bytes.
    pub payload: Vec<u8>,
}

/// What a view answers a query with (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ViewQueryReply {
    /// Its answer, of its answer kind, as plain bytes.
    Answer {
        /// The key of the answer's kind.
        kind_key: KindKey,
        /// The id of the answer's kind.
        kind_id: KindId,
        /// The answer's plain bytes.
        payload: Vec<u8>,
    },
    /// It did not answer, and why.
    Fault(Str),
}

/// What a view answers a snapshot request with (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ViewSnapshotReply {
    /// The view does not keep snapshots, or is not at rest.
    Unavailable,
    /// The view's materialized state as opaque bytes it can later restore from.
    Snapshot(Vec<u8>),
}

/// What a view answers a restore request with (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ViewRestoreReply {
    /// The view restored its state from the snapshot bytes.
    Restored,
    /// The view refused or could not restore the snapshot bytes, and why.
    Fault(Str),
}

/// The start of a reaction: the reactor to run, by its name in the bundle, the entry it reacts to, and its
/// pre-fetched static configuration bytes if any (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ReactorStart {
    /// The reactor's name in its bundle.
    pub name: ReactorName,
    /// The entry it reacts to.
    pub entry: Entry,
    /// Plain bytes of the static config artifact bound on `ReactorRef::config`, if any.
    pub config: Option<Vec<u8>>,
}

/// What a reaction yields each time it is polled (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ReactorStep {
    /// It waits for these artifacts, read in one round, answered by [`ReactorResume::Artifacts`] in the same order.
    Read(Vec<ErasedRef>),
    /// It waits for these queries, asked in one round, answered by [`ReactorResume::Answers`] in the same order.
    Query(Vec<ViewQueryCall>),
    /// It waits for the stored schema of `KindId` so a prior-layout entry can migrate, answered by [`ReactorResume::Schema`].
    ReadSchema(KindId),
    /// It finished: every artifact it staged and every event it emitted, each caused by the entry it reacted to.
    Done {
        /// What it staged and emitted.
        batch: Batch,
    },
    /// It failed, and what failed.
    Fault(Str),
}

/// What a suspended reaction is resumed with (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ReactorResume {
    /// The plain bytes of each artifact a [`ReactorStep::Read`] asked for, in its order: none for one the journal
    /// lacks.
    Artifacts(Vec<Option<Vec<u8>>>),
    /// The reply to each query a [`ReactorStep::Query`] asked, in its order.
    Answers(Vec<ViewQueryReply>),
    /// The stored schema for a [`ReactorStep::ReadSchema`] request, or none if the journal lacks it.
    Schema(Option<SchemaNodes>),
}
