//! What an actor asks the journal, and what it is answered (ADR-0063).
//!
//! Every kind here crosses actor mail: bytes travel as a blob, [`Bytes`], and text as a blob of text, [`Utf8`]
//! (ADR-0042, ADR-0062). A [`Batch`](crate::Batch), a page of entries, and an artifact's citations are plain data packed into one blob.

use crate::{ErasedRef, KindSchema, Seq, VaultStats};
use aethereal_actor::{Bytes, Utf8};
use aethereal_data::{Bound, Digest, KindId, KindKey, Plain};
use alloc::vec::Vec;

/// What the log's head is: asked of [`Journal`](crate::Journal), and answered a [`HeadIs`] from what it holds, with no
/// work of its host's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.get_head")]
pub struct GetHead;

/// The log's head: the position of its last entry, `Seq::ZERO` when it holds none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.head_is")]
pub struct HeadIs {
    /// The position of the last entry.
    pub head: Seq,
}

/// Keep `payload` as an artifact, ahead of the append that cites it: asked of [`Journal`](crate::Journal), and
/// answered a [`Staged`]. Raw bytes are kept as a [`Blob`](crate::Blob) and text as a [`Text`](crate::Text): leaves,
/// which cite nothing, so what is kept here never holds a citation no append checked.
#[derive(Bound)]
#[kind(name = "bloomery.journal.stage")]
pub struct Stage {
    /// What to keep.
    pub payload: StagePayload,
}

/// What a [`Stage`] keeps.
#[derive(Bound)]
#[kind(name = "bloomery.journal.stage_payload")]
pub enum StagePayload {
    /// Raw bytes, kept as a [`Blob`](crate::Blob).
    Bytes(Bytes),
    /// UTF-8 text, kept as a [`Text`](crate::Text).
    Utf8(Utf8),
}

/// What became of a [`Stage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.staged")]
pub enum Staged {
    /// The artifact is kept: cite it as [`reference`](Self::Stored::reference) names it, typed with
    /// [`ErasedRef::typed`].
    Stored {
        /// The reference to it, with its kind.
        reference: ErasedRef,
        /// Whether the journal did not keep it before.
        fresh: bool,
    },
    /// The artifact's plain bytes, the payload and its count, hold more than the journal's `most_artifact_bytes`.
    TooLarge,
    /// The host serves no vault, or could not keep it.
    Failed,
}

/// Append the events and artifacts of a [`Batch`](crate::Batch), packed as plain data in `batch`, after the entry
/// `expect_head`: asked of [`Journal`](crate::Journal), and answered an [`Appended`]. Appends are done one at a time, in
/// the order asked, each whole or not at all.
#[derive(Bound)]
#[kind(name = "bloomery.journal.append")]
pub struct Append {
    /// The log's head the batch was built against: the append is refused when it has moved.
    pub expect_head: Seq,
    /// The batch's plain bytes.
    pub batch: Bytes,
}

/// What became of an [`Append`]: committed whole, or refused whole with nothing kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.appended")]
pub enum Appended {
    /// Every event is an entry, from `first` to `head`, and every artifact is kept.
    Committed {
        /// The position of the first entry appended.
        first: Seq,
        /// The log's head now.
        head: Seq,
    },
    /// The log's head is not the one expected.
    HeadMoved {
        /// The log's head.
        actual: Seq,
    },
    /// An event or artifact cites an artifact neither kept nor in the batch.
    DanglingRef {
        /// The reference cited.
        target: ErasedRef,
    },
    /// An event or artifact cites an artifact kept as another kind.
    KindMismatch {
        /// The reference cited.
        target: ErasedRef,
        /// The kind it is kept as.
        actual: KindId,
    },
    /// An event names as its cause an entry not already in the log.
    InvalidCause {
        /// The position named.
        seq: Seq,
    },
    /// The batch holds more events than the journal's `most_batch_events`, or an artifact whose plain bytes hold more
    /// than its `most_artifact_bytes`.
    TooLarge,
    /// The batch's bytes are not a batch: they do not read as one, hold no event, name an artifact by a digest that is
    /// not its bytes', or write a kind they hold no schema of, or one whose schema does not describe it.
    Malformed,
    /// The host serves no vault, or could not append.
    Failed,
}

/// Read at most `limit` entries after `since`: asked of [`Journal`](crate::Journal), and answered an [`EntriesRead`].
/// The journal reads at most its `most_read_entries`, whatever `limit` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.read_entries")]
pub struct ReadEntries {
    /// The position after which the entries begin: `Seq::ZERO` for the first.
    pub since: Seq,
    /// The most entries to read.
    pub limit: u32,
}

/// What became of a [`ReadEntries`].
#[derive(Bound)]
#[kind(name = "bloomery.journal.entries_read")]
pub enum EntriesRead {
    /// The entries read, in order, a `Vec<Entry>` packed as plain data: none past the head.
    Read {
        /// The entries' plain bytes.
        entries: Bytes,
        /// The log's head as they were read.
        head: Seq,
    },
    /// The host serves no vault, or could not read it, or the page was larger than the engine's budget for blobs.
    Failed,
}

/// Read the artifact `digest` names: asked of [`Journal`](crate::Journal), and answered an [`ArtifactRead`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.read_artifact")]
pub struct ReadArtifact {
    /// The digest of its framed bytes.
    pub digest: Digest,
}

/// What became of a [`ReadArtifact`].
#[derive(Bound)]
#[kind(name = "bloomery.journal.artifact_read")]
pub enum ArtifactRead {
    /// The artifact, its bytes checked against its digest and its kind as they were read.
    Found {
        /// The key of its kind.
        kind_key: KindKey,
        /// The id of its kind, the layout its payload is written in.
        kind_id: KindId,
        /// Its plain bytes.
        payload: Bytes,
    },
    /// The journal keeps no artifact of that digest.
    Missing,
    /// The bytes kept are not the artifact: their digest or their kind is not the one recorded.
    Corrupt,
    /// The host serves no vault, or could not read it, or the artifact was larger than the engine's budget for blobs.
    Failed,
}

/// Read every artifact in `digests` in one batch: asked of [`Journal`](crate::Journal), and answered an
/// [`ArtifactsRead`] with one [`ArtifactRead`] per digest in the order asked.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.read_artifacts")]
pub struct ReadArtifacts {
    /// The digests of the artifacts' framed bytes, in order.
    pub digests: Vec<Digest>,
}

/// What became of a [`ReadArtifacts`].
#[derive(Bound)]
#[kind(name = "bloomery.journal.artifacts_read")]
pub enum ArtifactsRead {
    /// One [`ArtifactRead`] per requested digest, in the order asked.
    Read { items: Vec<ArtifactRead> },
    /// The host serves no vault, or the batch could not be read or fit in the engine's budget for blobs.
    Failed,
}

/// Say what kind the artifact `digest` names is of, how large it is, and when it was kept, without reading it: asked
/// of [`Journal`](crate::Journal), and answered an [`ArtifactStat`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.stat_artifact")]
pub struct StatArtifact {
    /// The digest of its framed bytes.
    pub digest: Digest,
}

/// What became of a [`StatArtifact`]: what the journal recorded of the artifact as it kept it. No byte of the artifact
/// is read, so none is checked: one whose bytes rotted is found here, and corrupt only to a [`ReadArtifact`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.artifact_stat")]
pub enum ArtifactStat {
    /// The artifact is kept.
    Found {
        /// The key of its kind.
        kind_key: KindKey,
        /// The id of its kind, the layout its payload is written in.
        kind_id: KindId,
        /// How many plain bytes it holds, as many as the payload a [`ReadArtifact`] answers.
        payload_bytes: u64,
        /// When the journal first kept it, in milliseconds after the Unix epoch: kept again, it says the same.
        recorded_at_millis: u64,
    },
    /// The journal keeps no artifact of that digest.
    Missing,
    /// The host serves no vault, or could not read what it recorded, or recorded fewer bytes than any artifact holds.
    Failed,
}

/// Say of every artifact in `digests`, in one batch, what a [`StatArtifact`] says of one: asked of
/// [`Journal`](crate::Journal), and answered an [`ArtifactsStat`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.stat_artifacts")]
pub struct StatArtifacts {
    /// The digests of the artifacts' framed bytes, in order.
    pub digests: Vec<Digest>,
}

/// What became of a [`StatArtifacts`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.artifacts_stat")]
pub enum ArtifactsStat {
    /// One [`ArtifactStat`] per requested digest, in the order asked.
    Read { items: Vec<ArtifactStat> },
    /// The host serves no vault, or the batch could not be read.
    Failed,
}

/// Read what the artifact `digest` names cites: asked of [`Journal`](crate::Journal), and answered an
/// [`ArtifactCitationsRead`]. A reader that walks the graph of artifacts asks it for each, without reading the artifact
/// or holding its kind's Rust type or schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.read_artifact_citations")]
pub struct ReadArtifactCitations {
    /// The digest of its framed bytes.
    pub digest: Digest,
}

/// What became of a [`ReadArtifactCitations`].
#[derive(Bound)]
#[kind(name = "bloomery.journal.artifact_citations_read")]
pub enum ArtifactCitationsRead {
    /// The artifact is kept, and cites these.
    Found {
        /// The references it cites, in the order its bytes hold them, a `Vec<ErasedRef>` packed as plain data: none
        /// for a leaf, as every staged artifact is.
        citations: Bytes,
    },
    /// The journal keeps no artifact of that digest.
    Missing,
    /// The host serves no vault, or could not read it, or the citations were larger than the engine's budget for blobs.
    Failed,
}

/// Read the schema of the kind `kind_id`: asked of [`Journal`](crate::Journal), and answered a [`SchemaRead`], with
/// which bytes written in a layout no type in the program has any longer are read by their fields' names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.read_schema")]
pub struct ReadSchema {
    /// The kind's id.
    pub kind_id: KindId,
}

/// What became of a [`ReadSchema`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.schema_read")]
pub enum SchemaRead {
    /// The kind's name and schema.
    Found(KindSchema),
    /// The journal keeps no kind of that id.
    Missing,
    /// The host serves no vault, or could not read it.
    Failed,
}

/// Send me an [`Advanced`] each time the log moves on: told to [`Journal`](crate::Journal) by an actor that takes
/// `Advanced`, which it watches, letting it go once it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.listen")]
pub struct Listen;

/// The log has moved on: an append committed, and `head` is its head now. Told to each actor that sent a [`Listen`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.advanced")]
pub struct Advanced {
    /// The log's head.
    pub head: Seq,
}

/// Read aggregate storage and content statistics: asked of [`Journal`](crate::Journal), and answered a [`StatsRead`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.read_stats")]
pub struct ReadStats;

/// What became of a [`ReadStats`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.stats_read")]
pub enum StatsRead {
    /// Snapshot of journal counts and on-disk storage footprint.
    Read(VaultStats),
    /// The host serves no vault, or could not read its statistics.
    Failed,
}
