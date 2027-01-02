//! The journal as a test uses it: its head, its log, an append, and an artifact, each asked of the
//! [`Journal`] of the harness's engine and answered with what it holds (ADR-0036, ADR-0063).
//!
//! Each fails its test where the journal does not do as asked: a batch refused, a log or an artifact not read, and a
//! value that does not decode as its kind. What a test of a refusal asks is [`append`], which answers with whatever the
//! journal did.

use crate::{
    Append, Appended, ArtifactRead, BYTES_PER_WRITTEN, Batch, Cause, EntriesRead, Entry, ErasedRef, GetHead, HeadIs,
    Journal, Journaled, ReadArtifact, ReadEntries, Ref, Seq, decode,
};
use aethereal_actor::Answered;
use aethereal_data::{Budget, Decode, Kind, KindId, from_bytes, to_bytes};
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use alloc::vec::Vec;

/// How many entries each page of [`log`] asks for.
const PAGE_ENTRIES: u32 = 64;

/// Where the entries of a batch [`commit`] appended stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Committed {
    /// The position of its first entry.
    pub first: Seq,
    /// The position of its last, the log's head as it was appended.
    pub head: Seq,
}

/// The log's head.
///
/// # Errors
///
/// When the engine's budget is spent before the journal answers.
///
/// # Panics
///
/// When the journal does not answer.
pub fn head(harness: &mut Harness<impl Steps>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let answered = harness.answer(asked)?;
    let Answered::Yes(HeadIs { head }) = answered else {
        panic!("the journal answers its head, not {answered:?}");
    };

    Ok(head)
}

/// What the journal answers an append of `batch` after `expect_head`.
///
/// # Errors
///
/// When `batch` does not encode, or the engine's budget is spent before the journal answers.
///
/// # Panics
///
/// When the journal does not answer.
pub fn append(harness: &mut Harness<impl Steps>, expect_head: Seq, batch: &Batch) -> Result<Appended, Unheard> {
    let journal = harness.root::<Journal>();
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let answered = harness.answer(asked)?;
    let Answered::Yes(appended) = answered else {
        panic!("the journal answers every append, not {answered:?}");
    };

    Ok(appended)
}

/// Appends `batch` at the log's head, again at the head it moved to while an actor of the engine appended beside it,
/// and answers with where its entries stand.
///
/// # Errors
///
/// As [`append`].
///
/// # Panics
///
/// When the journal refuses the batch.
pub fn commit(harness: &mut Harness<impl Steps>, batch: &Batch) -> Result<Committed, Unheard> {
    loop {
        let expect_head = head(harness)?;
        match append(harness, expect_head, batch)? {
            Appended::Committed { first, head } => return Ok(Committed { first, head }),
            Appended::HeadMoved { .. } => {}
            refused => panic!("the journal commits the batch, not {refused:?}"),
        }
    }
}

/// The entries after `since`, at most `limit`, and the log's head, as the journal answers one read of them.
///
/// # Errors
///
/// When the engine's budget is spent before the journal answers, or what it answers is no page of entries.
///
/// # Panics
///
/// When the journal does not read them.
pub fn page(harness: &mut Harness<impl Steps>, since: Seq, limit: u32) -> Result<(Vec<Entry>, Seq), Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since, limit })?;
    let (entries, head) = match harness.answer(asked)? {
        Answered::Yes(EntriesRead::Read { entries, head }) => (entries, head),
        Answered::Yes(EntriesRead::Failed) => panic!("the journal reads its log after {since:?}: the read failed"),
        Answered::No(why) => panic!("the journal reads its log after {since:?}: it was not answered, {why:?}"),
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();
    let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));

    Ok((from_bytes(&bytes, &mut budget)?, head))
}

/// Every entry of the log.
///
/// # Errors
///
/// As [`page`].
///
/// # Panics
///
/// As [`log_after`].
pub fn log(harness: &mut Harness<impl Steps>) -> Result<Vec<Entry>, Unheard> {
    log_after(harness, Seq::ZERO)
}

/// Every entry of the log after `since`, page by page to its head.
///
/// # Errors
///
/// As [`page`].
///
/// # Panics
///
/// When the journal does not read them, or answers a page that stops short of its head with nothing on it.
pub fn log_after(harness: &mut Harness<impl Steps>, since: Seq) -> Result<Vec<Entry>, Unheard> {
    let mut entries: Vec<Entry> = Vec::new();
    loop {
        let reached = entries.last().map_or(since, |entry| entry.seq);
        let (page, head) = page(harness, reached, PAGE_ENTRIES)?;
        let arrived = page.last().map_or(reached, |entry| entry.seq);
        entries.extend(page);
        if arrived >= head {
            return Ok(entries);
        }

        assert!(arrived > reached, "the journal reads past {reached:?}, to its head {head:?}");
    }
}

/// The artifact `reference` names, as the journal keeps it.
///
/// # Errors
///
/// When the engine's budget is spent before the journal answers, or the artifact does not decode.
///
/// # Panics
///
/// When the journal does not keep it, or keeps it as another kind.
pub fn artifact<K: Kind + Decode<Journaled>>(
    harness: &mut Harness<impl Steps>,
    reference: Ref<K>,
) -> Result<K, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let (kind_key, kind_id, payload) = match harness.answer(asked)? {
        Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload }) => (kind_key, kind_id, payload),
        Answered::Yes(ArtifactRead::Missing) => panic!("the journal keeps {reference:?}: it is missing"),
        Answered::Yes(ArtifactRead::Corrupt) => panic!("the journal keeps {reference:?}: it is corrupt"),
        Answered::Yes(ArtifactRead::Failed) => panic!("the journal keeps {reference:?}: the read failed"),
        Answered::No(why) => panic!("the journal keeps {reference:?}: it was not answered, {why:?}"),
    };
    assert_eq!((kind_key, kind_id), (K::KEY, KindId::of::<K>()), "the artifact is kept as its reference's kind");
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(decode(&bytes)?)
}

/// The artifact `reference` names, as [`artifact`] reads it, where the reference is to a `K`.
///
/// # Errors
///
/// As [`artifact`].
///
/// # Panics
///
/// As [`artifact`], and when the reference is to another kind.
pub fn artifact_of<K: Kind + Decode<Journaled>>(
    harness: &mut Harness<impl Steps>,
    reference: ErasedRef,
) -> Result<K, Unheard> {
    let Some(reference) = reference.typed() else {
        panic!("{reference:?} is to a {:?}", K::KEY);
    };

    artifact(harness, reference)
}

/// The events of `K` in `entries`, each with its position and cause.
///
/// # Panics
///
/// When one does not decode: an event in the log by `K`'s name is a `K`.
#[must_use]
pub fn events<K: Kind + Decode<Journaled>>(entries: &[Entry]) -> Vec<(Seq, Cause, K)> {
    entries
        .iter()
        .filter(|entry| entry.kind_key == K::KEY)
        .map(|entry| {
            let event = decode(&entry.payload).unwrap_or_else(|error| panic!("{:?} decodes: {error}", entry.seq));
            (entry.seq, entry.cause, event)
        })
        .collect()
}
