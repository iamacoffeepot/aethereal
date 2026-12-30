//! `Batch`: events and artifacts written at the journal boundary, ready to append together (ADR-0063).

use crate::{Cause, Citations, Entry, ErasedRef, Journaled, KindSchema, Ref, Seq};
use aethereal_data::{
    Budget, DecodeError, Encode, EncodeError, Kind, KindId, KindKey, Plain, Writer, frame_bytes, framed_digest,
};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// How many bytes a value read back from its plain bytes may allocate for each byte it is written in: a value in memory
/// is larger than its bytes by a bounded factor (a count of 4 bytes stands for a vector of 24, an erased reference of 48
/// is one of 48), and no factor of the journal's types reaches this. A batch's reader and a program's are budgeted by
/// it (ADR-0063, ADR-0064).
pub const BYTES_PER_WRITTEN: usize = 16;

/// Events and artifacts to append in one transaction, each written from its Rust type or checked against its kind's
/// schema (ADR-0063).
///
/// A value staged or emitted from its Rust type, by [`stage`](Self::stage) or [`event`](Self::event), is written across
/// [`Journaled`] once, which gives its bytes and every artifact it cites together; its kind's key, id, name, and schema
/// come from the same type. An artifact whose Rust type the writer was not built with is staged by
/// [`stage_erased`](Self::stage_erased) from its plain bytes, its kind's [`KindSchema`], and what it cites: the schema
/// must describe the kind it names and agree with any the batch already keeps for that kind, the bytes must hold
/// exactly one value of it, and what it cites must be the references the bytes hold, or the batch is left as it was. Either way each kind's schema is kept once however many
/// values of it the batch holds, and every digest is the batch's own, computed from the bytes it keeps: there is no way
/// to add a digest, or bytes not of their kind's layout.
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
        let reference = Ref::from_digest(framed_digest(K::KEY, KindId::of::<K>(), &payload));
        self.artifacts.push(StagedArtifact { reference: reference.erase(), payload, citations });
        self.describe::<K>();
        Ok(reference)
    }

    /// Adds `payload`, the plain bytes of a value of the kind `schema` describes, as an artifact citing `citations`, and
    /// returns the reference to it: an event or artifact added after it may cite it. What a writer stages that holds
    /// the kind's schema and bytes but not its Rust type, as a reactor staging the input of a program it was not built
    /// with does (ADR-0065).
    ///
    /// The batch computes the artifact's digest itself, from its kind's key and id and `payload`, so an artifact staged
    /// here is named exactly as one staged from its Rust type with the same bytes is. `citations` are what the bytes
    /// cite, in the order they hold them, as staging the value from its Rust type cites them: the schema marks each
    /// reference as a link (ADR-0003), so the batch walks `payload` by it and holds each citation to the reference at
    /// its place, a [`Ref`] by its kind's key and digest and an [`ErasedRef`] whole, with none left over. That each
    /// cited artifact is kept, and of the kind it is cited as, the journal checks when it appends the batch, as it does
    /// for any artifact.
    ///
    /// # Errors
    ///
    /// The schema is not consistent with the kind it names, another schema is kept for its kind, `payload` is not
    /// exactly one value of it, or `citations` are not the references it holds in the order it holds them; the batch is
    /// left as it was.
    pub fn stage_erased(
        &mut self,
        schema: KindSchema,
        payload: Vec<u8>,
        citations: Vec<ErasedRef>,
    ) -> Result<ErasedRef, StageErasedError> {
        if !schema.is_consistent() {
            return Err(StageErasedError::InconsistentSchema { kind_id: schema.kind_id });
        }

        let conflicts = self.schemas.get(&schema.kind_id).is_some_and(|kept| *kept != schema);
        if conflicts {
            return Err(StageErasedError::ConflictingSchema { kind_id: schema.kind_id });
        }

        // A step for each value the bytes hold, and every value takes a byte but those of a run stepped over at once,
        // which the same factor a read of them is budgeted by covers.
        let mut budget = Budget::new(payload.len().saturating_add(1).saturating_mul(BYTES_PER_WRITTEN));
        let mut position = 0;
        schema.schema.validate_links(&payload, &mut budget, |kind, written| {
            let Some(citation) = citations.get(position) else {
                return Err(StageErasedError::Citations { position });
            };
            if !citation.is_linked_as(kind, written) {
                return Err(StageErasedError::Citations { position });
            }
            position += 1;

            Ok(())
        })?;

        // A citation past the references the payload holds names an artifact it does not.
        if position != citations.len() {
            return Err(StageErasedError::Citations { position });
        }

        let reference = ErasedRef::from_parts(
            schema.kind_key,
            schema.kind_id,
            framed_digest(schema.kind_key, schema.kind_id, &payload),
        );
        self.artifacts.push(StagedArtifact { reference, payload, citations });
        self.schemas.entry(schema.kind_id).or_insert(schema);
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

    /// Its artifacts, events, and schemas, taken apart: what a vault appends, the schemas in the order of their ids.
    #[must_use]
    pub fn into_parts(self) -> (Vec<StagedArtifact>, Vec<StagedEvent>, Vec<KindSchema>) {
        (self.artifacts, self.events, self.schemas.into_values().collect())
    }

    /// Keeps `K`'s schema, unless the batch has it.
    fn describe<K: Kind>(&mut self) {
        self.schemas.entry(KindId::of::<K>()).or_insert_with(KindSchema::of::<K>);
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

/// Why [`Batch::stage_erased`] refused an artifact (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageErasedError {
    /// The schema does not describe the kind it names: its id is not the one its name and schema make, or its key is
    /// neither its name's nor its id's.
    InconsistentSchema {
        /// The id it names.
        kind_id: KindId,
    },
    /// The batch keeps another schema for the kind the schema names.
    ConflictingSchema {
        /// The id it names.
        kind_id: KindId,
    },
    /// The payload is not exactly one value of the schema.
    Payload(DecodeError),
    /// The citations are not the references the payload holds, in the order it holds them.
    Citations {
        /// The first place, counted in references, where they part: a reference cited otherwise or not at all, or a
        /// citation past every reference the payload holds.
        position: usize,
    },
}

/// A payload that is not one value of its schema.
impl From<DecodeError> for StageErasedError {
    fn from(error: DecodeError) -> Self {
        Self::Payload(error)
    }
}

impl fmt::Display for StageErasedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InconsistentSchema { kind_id } => {
                write!(f, "the schema does not describe the kind {:02x?} it names", kind_id.plain_bytes())
            }
            Self::ConflictingSchema { kind_id } => {
                write!(f, "the batch keeps another schema for the kind {:02x?}", kind_id.plain_bytes())
            }
            Self::Payload(error) => write!(f, "the payload is not a value of its kind: {error}"),
            Self::Citations { position } => {
                write!(f, "the citations are not the references the payload holds, from reference {position}")
            }
        }
    }
}

impl Error for StageErasedError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Payload(error) => Some(error),
            Self::InconsistentSchema { .. } | Self::ConflictingSchema { .. } | Self::Citations { .. } => None,
        }
    }
}

/// An artifact a [`Batch`] holds: its reference, its plain payload, and what it cites (ADR-0063).
///
/// The payload is not framed: the journal's store frames it with the kind's key and id and computes the digest again,
/// so the bytes it keeps are named by what it computed itself.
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

    /// Its framed bytes, as a vault keeps them: its kind's key and id, then its payload.
    #[must_use]
    pub fn framed(&self) -> Vec<u8> {
        frame_bytes(self.reference.kind_key(), self.reference.kind_id(), &self.payload)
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
    use crate::samples::{Count, Linked, Report, erased, reference};
    use crate::{Blob, Head, HeadMoved, Symbol, Text};
    use aethereal_data::{Digest, Kind, Plain, frame_bytes, text, to_bytes};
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
        let text = batch.stage(&Text(text!("hello")))?;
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
        let framed = frame_bytes(Blob::KEY, KindId::of::<Blob>(), &to_bytes(&Blob(vec![1, 2, 3])).unwrap_or_default());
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

    #[test]
    fn an_erased_artifact_is_staged_as_its_typed_value_is() {
        // Catches an erased artifact named by another digest, framed with another kind's id, kept with other citations
        // or another schema, than staging its value from its Rust type gives, so the two name two artifacts.
        let Ok(Built { batch: typed, .. }) = built() else {
            panic!("the batch is built");
        };
        let mut batch = Batch::new();
        let staged: Vec<ErasedRef> = typed
            .artifacts()
            .iter()
            .zip([erased(&Blob(vec![1, 2, 3])), erased(&Text(text!("hello")))])
            .map(|(artifact, (schema, payload, citations))| {
                assert_eq!(batch.stage_erased(schema, payload, citations), Ok(artifact.reference()));
                artifact.reference()
            })
            .collect();
        let (blob, text) = (staged[0].typed::<Blob>(), staged[1].typed::<Text>());
        let (Some(blob), Some(text)) = (blob, text) else {
            panic!("the erased references are of their kinds");
        };
        let (schema, payload, citations) = erased(&Report { blob, notes: vec![text, text] });
        assert_eq!(batch.stage_erased(schema, payload, citations), Ok(typed.artifacts()[2].reference()));

        let framed: Vec<Vec<u8>> = batch.artifacts().iter().map(StagedArtifact::framed).collect();
        let expected: Vec<Vec<u8>> = typed.artifacts().iter().map(StagedArtifact::framed).collect();
        assert_eq!(framed, expected);
        assert_eq!(batch.artifacts(), typed.artifacts());
        let kinds = [KindId::of::<Blob>(), KindId::of::<Text>(), KindId::of::<Report>()];
        let kept: Vec<&KindSchema> = batch.schemas().collect();
        let described: Vec<&KindSchema> = typed.schemas().filter(|schema| kinds.contains(&schema.kind_id)).collect();
        assert_eq!(kept, described);
    }

    #[test]
    fn a_refused_erased_artifact_leaves_the_batch_as_it_was() {
        // Catches a schema kept that does not describe its kind or contradicts the one kept for it, bytes kept that do
        // not read as their kind, and a refusal that keeps part of what it refused.
        use crate::samples::Tally;
        let Ok(Built { mut batch, .. }) = built() else {
            panic!("the batch is built");
        };
        let before = batch.clone();
        let (schema, payload, _) = erased(&Count { value: 3 });
        let renamed = KindSchema { name: Tally::NAME, ..schema.clone() };
        let by_id = KindSchema { kind_key: KindKey::id(schema.kind_id), ..schema.clone() };
        let refusals = [
            (renamed, payload.clone(), StageErasedError::InconsistentSchema { kind_id: schema.kind_id }),
            (by_id, payload.clone(), StageErasedError::ConflictingSchema { kind_id: schema.kind_id }),
            (schema.clone(), payload[..3].to_vec(), StageErasedError::Payload(DecodeError::UnexpectedEnd)),
            (
                schema,
                [payload.as_slice(), &[0]].concat(),
                StageErasedError::Payload(DecodeError::TrailingBytes { count: 1 }),
            ),
        ];
        for (schema, payload, refused) in refusals {
            assert_eq!(batch.stage_erased(schema, payload, Vec::new()), Err(refused));
            assert_eq!(batch, before);
        }
    }

    #[test]
    fn a_kind_keyed_by_its_id_stages_once_described_so() {
        // Catches a consistent schema refused for the key it is described with when the batch keeps none for its kind,
        // so only a kind keyed by its name could be staged erased.
        let (schema, payload, _) = erased(&Count { value: 3 });
        let by_id = KindSchema { kind_key: KindKey::id(schema.kind_id), ..schema };
        let mut batch = Batch::new();
        let staged = batch.stage_erased(by_id.clone(), payload.clone(), Vec::new());
        assert_eq!(staged.map(|reference| reference.kind_key()), Ok(by_id.kind_key));
        assert!(batch.stage_erased(by_id, payload, Vec::new()).is_ok());
        assert_eq!(batch.schemas().count(), 1);
    }

    /// The batch a value staged erased with `citations` instead of what it cites is refused from, unchanged, and the
    /// refusal.
    fn refused(value: &Linked, citations: Vec<ErasedRef>) -> Result<ErasedRef, StageErasedError> {
        let Ok(Built { mut batch, .. }) = built() else {
            panic!("the batch is built");
        };
        let before = batch.clone();
        let (schema, payload, _) = erased(value);
        let staged = batch.stage_erased(schema, payload, citations);
        assert_eq!(batch, before);

        staged
    }

    #[test]
    fn citations_other_than_the_references_the_bytes_hold_are_refused() {
        // Catches a citation list kept unchecked against the bytes: one short or long, out of their order, of another
        // artifact, of another kind than a typed reference names, or another erased reference than the bytes hold,
        // each of which the journal would keep as what the artifact cites.
        use crate::samples::{CountWide, linked};
        let value = linked();
        let (_, _, cited) = erased(&value);
        let last = cited.len() - 1;
        let blob = value.blob;
        let wrong_digest = reference::<Blob>(b"elsewhere").erase();
        let wrong_kind = Ref::<Text>::from_digest(blob.digest()).erase();
        let wrong_layout = Ref::<CountWide>::from_digest(value.erased.digest()).erase();
        let replaced = |position: usize, citation: ErasedRef| {
            let mut citations = cited.clone();
            citations[position] = citation;
            citations
        };
        let mut reordered = cited.clone();
        reordered.swap(0, 1);
        let refusals = [
            (cited[..last].to_vec(), last),
            ([cited.as_slice(), &[blob.erase()]].concat(), cited.len()),
            (reordered, 0),
            (replaced(0, wrong_digest), 0),
            (replaced(0, wrong_kind), 0),
            (replaced(last, wrong_layout), last),
            (Vec::new(), 0),
        ];
        for (citations, position) in refusals {
            assert_eq!(refused(&value, citations), Err(StageErasedError::Citations { position }));
        }
        let (schema, payload, _) = erased(&value);
        assert_eq!(
            Batch::new().stage_erased(schema, payload, cited).map(|staged| staged.kind_id()),
            Ok(KindId::of::<Linked>())
        );
    }

    #[test]
    fn references_in_every_place_stage_erased_as_their_typed_value_does() {
        // Catches a reference the batch's walk passes over or reads out of the order the typed value cites it in: in a
        // fixed array, a sequence, an option, a set, a map's key or value, erased, or one to the kind that holds it.
        use crate::samples::{Chain, linked};
        let chain = Chain { parents: vec![reference(b"root"), reference(b"fork")], depth: 2 };
        let mut typed = Batch::new();
        let mut batch = Batch::new();
        assert!(typed.stage(&linked()).is_ok());
        assert!(typed.stage(&chain).is_ok());
        for (schema, payload, citations) in [erased(&linked()), erased(&chain)] {
            assert!(batch.stage_erased(schema, payload, citations).is_ok());
        }
        assert_eq!(batch, typed);
    }

    #[test]
    fn a_kind_is_laid_out_with_the_kinds_its_references_name() {
        // Catches a reference laid out as its digest alone, so a kind that holds a blob's reference and one that holds a
        // text's in its place are one kind, and an artifact of either reads as the other.
        #[derive(Plain)]
        #[kind(name = "test.journal.pointing")]
        struct AtBlob {
            to: Ref<Blob>,
        }
        #[derive(Plain)]
        #[kind(name = "test.journal.pointing")]
        struct AtText {
            to: Ref<Text>,
        }
        #[derive(Plain)]
        #[kind(name = "test.journal.pointing")]
        struct AtDigest {
            to: Digest,
        }
        assert_ne!(KindId::of::<AtBlob>(), KindId::of::<AtText>());
        assert_ne!(KindId::of::<AtBlob>(), KindId::of::<AtDigest>());
    }

    #[test]
    fn a_kind_that_references_itself_is_described_consistently() {
        // Catches a self-reference laid out otherwise where the journal reads it back from its description than where
        // the program computed its id, so its schema is refused as describing another kind.
        use crate::samples::Chain;
        assert!(KindSchema::of::<Chain>().is_consistent());
        assert!(KindSchema::of::<Linked>().is_consistent());
    }
}
