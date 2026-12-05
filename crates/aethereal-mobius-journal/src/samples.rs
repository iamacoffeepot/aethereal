//! Kinds and values the tests share.

use crate::{Blob, Cause, Entry, Journaled, Ref, Text};
use aethereal_data::{Digest, Encode, Kind, KindId, Plain, Writer};
use alloc::collections::BTreeMap;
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

/// A reference to a `K` whose digest is that of `label`: a reference a test names, to no stored artifact.
pub fn reference<K>(label: &[u8]) -> Ref<K> {
    Ref::from_digest(Digest::of(label))
}

/// The entry at `seq` of `event`, caused by `cause`, as the journal records it.
pub fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K, cause: Cause) -> Entry {
    let mut citations = Vec::new();
    let mut out = Writer::<Journaled>::new(crate::Citations::new(&mut citations));
    assert_eq!(event.encode(&mut out), Ok(()));
    let payload = out.into_bytes();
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
