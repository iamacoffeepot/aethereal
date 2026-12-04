//! `Batch`: events and artifacts written at the journal boundary, ready to append together (ADR-0063).

use crate::{Cause, Citations, Entry, ErasedRef, Journaled, KindSchema, Ref, Seq, framing};
use aethereal_data::{Encode, EncodeError, Kind, KindId, KindKey, Plain, Writer};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Events and artifacts to append in one transaction, each written from its Rust type (ADR-0063).
///
/// Every value is written across [`Journaled`] once, which gives its bytes and every artifact it cites together; its
/// kind's key, id, name, and schema come from the same type, and each kind's schema is kept once however many values
/// of it the batch holds. There is no way to add bytes or a digest the batch did not write itself.
///
/// It is plain data, so it travels to the journal packed in one blob: what arrives there is checked again, as bytes
/// from anywhere are, before anything of it is kept.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
pub struct Batch {
    artifacts: Vec<StagedArtifact>,
    events: Vec<StagedEvent>,
    schemas: BTreeMap<KindId, KindSchema>,
}

impl Batch {
    /// An empty batch.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `value` as an artifact, and returns the reference to it: an event or artifact added after it may cite it.
    pub fn stage<K: Kind + Encode<Journaled>>(&mut self, value: &K) -> Result<Ref<K>, EncodeError> {
        let (payload, citations) = journaled(value)?;
        let reference = Ref::from_digest(framing::address(KindId::of::<K>(), &payload));
        self.artifacts.push(StagedArtifact { reference: reference.erase(), payload, citations });
        self.describe::<K>();
        Ok(reference)
    }

    /// Adds `value` as an event, caused by `cause`.
    pub fn event<K: Kind + Encode<Journaled>>(&mut self, value: &K, cause: Cause) -> Result<(), EncodeError> {
        let (payload, citations) = journaled(value)?;
        self.events.push(StagedEvent { kind_key: K::KEY, kind_id: KindId::of::<K>(), cause, payload, citations });
        self.describe::<K>();
        Ok(())
    }

    /// The artifacts, in the order they were staged.
    #[must_use]
    pub fn artifacts(&self) -> &[StagedArtifact] {
        &self.artifacts
    }

    /// The events, in the order they were added.
    #[must_use]
    pub fn events(&self) -> &[StagedEvent] {
        &self.events
    }

    /// The schema of each kind the batch writes, once each, in the order of their ids.
    pub fn schemas(&self) -> impl Iterator<Item = &KindSchema> {
        self.schemas.values()
    }

    /// Its artifacts, events, and schemas, taken apart.
    #[cfg(feature = "actor")]
    pub(crate) fn into_parts(self) -> (Vec<StagedArtifact>, Vec<StagedEvent>, Vec<KindSchema>) {
        (self.artifacts, self.events, self.schemas.into_values().collect())
    }

    /// Keeps `K`'s schema, unless the batch has it.
    fn describe<K: Kind>(&mut self) {
        self.schemas.entry(KindId::of::<K>()).or_insert_with(KindSchema::of::<K>);
    }
}

/// Batches a test builds as no honest caller can: of parts it chose, to check that what reads one refuses them.
#[cfg(all(test, feature = "actor"))]
impl Batch {
    /// The batch of `artifacts`, `events`, and `schemas`, as they are.
    pub(crate) fn from_parts(
        artifacts: Vec<StagedArtifact>,
        events: Vec<StagedEvent>,
        schemas: Vec<KindSchema>,
    ) -> Self {
        let schemas = schemas.into_iter().map(|schema| (schema.kind_id, schema)).collect();

        Self { artifacts, events, schemas }
    }
}

#[cfg(all(test, feature = "actor"))]
impl StagedArtifact {
    /// An artifact of `payload` named `reference`, whatever its bytes' digest, citing nothing.
    pub(crate) const fn forged(reference: ErasedRef, payload: Vec<u8>) -> Self {
        Self { reference, payload, citations: Vec::new() }
    }
}

/// `value`'s bytes written at [`Journaled`], and what it cites, in the order it cites them.
fn journaled<K: Encode<Journaled>>(value: &K) -> Result<(Vec<u8>, Vec<ErasedRef>), EncodeError> {
    let mut citations = Vec::new();
    let mut out = Writer::<Journaled>::new(Citations::new(&mut citations));
    value.encode(&mut out)?;
    let payload = out.into_bytes();
    Ok((payload, citations))
}

/// An artifact a [`Batch`] holds: its reference, its plain payload, and what it cites (ADR-0063).
///
/// The payload is not framed: the journal's store frames it with the kind's id and computes the digest again, so the
/// bytes it keeps are named by what it computed itself.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct StagedArtifact {
    reference: ErasedRef,
    payload: Vec<u8>,
    citations: Vec<ErasedRef>,
}

impl StagedArtifact {
    /// The reference to it, with its kind.
    #[must_use]
    pub const fn reference(&self) -> ErasedRef {
        self.reference
    }

    /// Its plain bytes.
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// The artifacts it refers to, in the order its bytes hold them.
    #[must_use]
    pub fn citations(&self) -> &[ErasedRef] {
        &self.citations
    }

    /// Its framed bytes, as a vault keeps them: its kind's id, then its payload.
    #[must_use]
    pub fn framed(&self) -> Vec<u8> {
        framing::frame(self.reference.kind_id(), &self.payload)
    }
}

/// An event a [`Batch`] holds: its kind, its cause, its plain payload, and what it cites (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct StagedEvent {
    kind_key: KindKey,
    kind_id: KindId,
    cause: Cause,
    payload: Vec<u8>,
    citations: Vec<ErasedRef>,
}

impl StagedEvent {
    /// The key of its kind.
    #[must_use]
    pub const fn kind_key(&self) -> KindKey {
        self.kind_key
    }

    /// The id of its kind.
    #[must_use]
    pub const fn kind_id(&self) -> KindId {
        self.kind_id
    }

    /// What caused it.
    #[must_use]
    pub const fn cause(&self) -> Cause {
        self.cause
    }

    /// Its plain bytes.
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    /// The artifacts it refers to, in the order its bytes hold them.
    #[must_use]
    pub fn citations(&self) -> &[ErasedRef] {
        &self.citations
    }

    /// The entry it is once appended at `seq`, recorded at `recorded_at_millis`.
    #[must_use]
    pub fn into_entry(self, seq: Seq, recorded_at_millis: u64) -> Entry {
        let Self { kind_key, kind_id, cause, payload, citations } = self;

        Entry { seq, kind_key, kind_id, cause, recorded_at_millis, payload, citations }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Count, Report};
    use crate::{Blob, Head, HeadMoved, Symbol, Text, framing};
    use aethereal_data::{Digest, Kind, to_bytes};
    use alloc::string::String;
    use alloc::vec;

    /// A built batch, with the references its staging returned.
    struct Built {
        batch: Batch,
        blob: Ref<Blob>,
        text: Ref<Text>,
        report: Ref<Report>,
    }

    /// A batch that stages a blob and a text, cites both from a report artifact, and moves a head to the report.
    fn built() -> Result<Built, EncodeError> {
        let mut batch = Batch::new();
        let blob = batch.stage(&Blob(vec![1, 2, 3]))?;
        let text = batch.stage(&Text(String::from("hello")))?;
        let report = batch.stage(&Report { blob, notes: vec![text, text] })?;
        batch.event(&Head::<Report>::new(Symbol::new("latest")).move_to(report).into_event(), Cause::Seed)?;
        batch.event(&Count { value: 1 }, Cause::Entry(Seq::new(4)))?;
        Ok(Built { batch, blob, text, report })
    }

    #[test]
    fn a_staged_reference_is_the_address_of_its_framed_bytes() {
        // Catches a reference computed from the payload alone, or framed with another kind's id, so the store's
        // digest of the same artifact names another file.
        let Ok(Built { batch, blob, .. }) = built() else {
            panic!("the batch is built");
        };
        let framed = framing::frame(KindId::of::<Blob>(), &to_bytes(&Blob(vec![1, 2, 3])).unwrap_or_default());
        assert_eq!(blob.digest(), Digest::of(&framed));
        assert_eq!(batch.artifacts()[0].reference(), blob.erase());
    }

    #[test]
    fn an_event_cites_what_the_batch_staged() {
        // Catches citations lost between the boundary and the staged value, or kept from one value into the next.
        let Ok(Built { batch, blob, text, report }) = built() else {
            panic!("the batch is built");
        };
        let cited: Vec<&[ErasedRef]> = batch.artifacts().iter().map(StagedArtifact::citations).collect();
        assert_eq!(cited, [&[][..], &[], &[blob.erase(), text.erase(), text.erase()]]);
        let cited: Vec<&[ErasedRef]> = batch.events().iter().map(StagedEvent::citations).collect();
        assert_eq!(cited, [&[report.erase()][..], &[]]);
    }

    #[test]
    fn an_event_keeps_its_kind_cause_and_bytes() {
        // Catches an event staged with another value's kind or cause, or bytes that are not its plain bytes.
        let Ok(Built { batch, report, .. }) = built() else {
            panic!("the batch is built");
        };
        let moved = HeadMoved { symbol: Symbol::new("latest"), to: report.erase() };
        let event = &batch.events()[0];
        assert_eq!(
            (event.kind_key(), event.kind_id(), event.cause()),
            (HeadMoved::KEY, KindId::of::<HeadMoved>(), Cause::Seed)
        );
        assert_eq!(to_bytes(&moved).as_deref(), Ok(event.payload()));
        assert_eq!(batch.events()[1].cause(), Cause::Entry(Seq::new(4)));
    }

    #[test]
    fn each_kind_is_described_once() {
        // Catches a schema kept for every value of a kind, or one missed for a kind only staged or only an event.
        let Ok(Built { mut batch, .. }) = built() else {
            panic!("the batch is built");
        };
        assert!(batch.stage(&Blob(vec![4])).is_ok());
        let mut described: Vec<KindId> = batch.schemas().map(|schema| schema.kind_id).collect();
        let mut expected = vec![
            KindId::of::<Blob>(),
            KindId::of::<Text>(),
            KindId::of::<Report>(),
            KindId::of::<HeadMoved>(),
            KindId::of::<Count>(),
        ];
        described.sort();
        expected.sort();
        assert_eq!(described, expected);
        let blob = batch.schemas().find(|schema| schema.kind_id == KindId::of::<Blob>());
        assert_eq!(blob.map(|schema| (schema.kind_key, &schema.name)), Some((Blob::KEY, &Blob::NAME)));
    }
}
