//! Kinds and values the tests share.

use crate::{Blob, Cause, Entry, ErasedRef, Journaled, KindSchema, Ref, Text};
use aethereal_data::{Digest, Encode, Kind, KindId, Plain, Writer};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// A kind of one `u32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.count")]
pub struct Count {
    pub value: u32,
}

/// `Count` under the same name with another layout: the same kind after a field is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.count")]
pub struct CountWide {
    pub value: u32,
    pub extra: u32,
}

/// Another kind of one `u32`: the same payload as a `Count`, another kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.tally")]
pub struct Tally {
    pub value: u32,
}

/// An artifact that cites a blob and texts.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.report")]
pub struct Report {
    pub blob: Ref<Blob>,
    pub notes: Vec<Ref<Text>>,
}

/// References at every depth: in options in a sequence, as a map's values, and erased in a head move.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.nested")]
pub struct Nested {
    pub counts: Vec<Option<Ref<Count>>>,
    pub tallies: BTreeMap<u32, Ref<Tally>>,
    pub moved: crate::HeadMoved,
}

/// References in every place a value holds one, typed and erased: fixed and counted, optional, a set's elements, and a
/// map's keys and values, among bytes that are none, the erased reference last.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.linked")]
pub struct Linked {
    pub blob: Ref<Blob>,
    pub pair: [Ref<Text>; 2],
    pub count: u32,
    pub texts: Vec<Ref<Text>>,
    pub maybe: Option<Ref<Blob>>,
    pub absent: Option<Ref<Blob>>,
    pub set: BTreeSet<Ref<Text>>,
    pub map: BTreeMap<Ref<Blob>, Ref<Text>>,
    pub erased: ErasedRef,
}

/// A value holding references in every place, to artifacts named by labels: none of them stored.
pub fn linked() -> Linked {
    Linked {
        blob: reference(b"blob"),
        pair: [reference(b"first"), reference(b"second")],
        count: 7,
        texts: alloc::vec![reference(b"third"), reference(b"first")],
        maybe: Some(reference(b"maybe")),
        absent: None,
        set: BTreeSet::from([reference(b"one"), reference(b"two"), reference(b"three")]),
        map: BTreeMap::from([(reference(b"key"), reference(b"value")), (reference(b"other"), reference(b"value"))]),
        erased: reference::<Count>(b"count").erase(),
    }
}

/// A kind that holds references to its own kind: its shape names its key, never its own shape, so it is laid out.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.chain")]
pub struct Chain {
    pub parents: Vec<Ref<Self>>,
    pub depth: u32,
}

/// A reference to a `K` whose digest is that of `label`: a reference a test names, to no stored artifact.
pub fn reference<K>(label: &[u8]) -> Ref<K> {
    Ref::from_digest(Digest::of(label))
}

/// The entry at `seq` of `event`, caused by `cause`, as the journal records it.
pub fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K, cause: Cause) -> Entry {
    let (payload, citations) = journaled(event);
    Entry {
        seq: crate::Seq::new(seq),
        kind_key: K::KEY,
        kind_id: KindId::of::<K>(),
        cause,
        recorded_at_millis: 0,
        payload,
        citations,
    }
}

/// `value`'s plain bytes written at [`Journaled`], and what it cites, in the order it cites them.
fn journaled<K: Encode<Journaled>>(value: &K) -> (Vec<u8>, Vec<ErasedRef>) {
    let mut citations = Vec::new();
    let mut out = Writer::<Journaled>::new(crate::Citations::new(&mut citations));
    assert_eq!(value.encode(&mut out), Ok(()));
    (out.into_bytes(), citations)
}

/// `value`'s kind's schema, its plain bytes, and what it cites: what a writer without its Rust type stages it from.
pub fn erased<K: Kind + Encode<Journaled>>(value: &K) -> (KindSchema, Vec<u8>, Vec<ErasedRef>) {
    let (payload, citations) = journaled(value);
    (KindSchema::of::<K>(), payload, citations)
}
