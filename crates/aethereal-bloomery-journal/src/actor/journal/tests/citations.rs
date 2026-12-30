//! What the journal answers a read of what an artifact cites: kept with it as an append keeps it, in the order its bytes
//! hold the references, once however often it is kept (ADR-0063).

use super::*;
use crate::{KindSchema, StagedArtifact, StagedEvent, VaultAppending, VaultDescribing, VaultFetching};
use crate::{
    VaultFetchingMany, VaultFuture, VaultKeeping, VaultOpening, VaultPaging, VaultStating, VaultStatingMany,
    VaultTracing,
};

/// What the journal answered a read of what an artifact cites.
#[derive(Debug, PartialEq, Eq)]
enum Traced {
    Found(Vec<ErasedRef>),
    Missing,
    Failed,
}

/// What the journal answers a read of what the artifact `digest` cites.
fn citations(harness: &mut Harness<Desk>, digest: Digest) -> Result<Traced, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifactCitations { digest })?;
    let answered = harness.answer(asked)?;
    traced(harness, answered)
}

/// What the journal answered, `answered`, its citations read out of their blob.
fn traced(harness: &mut Harness<Desk>, answered: Answered<ArtifactCitationsRead>) -> Result<Traced, Unheard> {
    let traced = match answered {
        Answered::Yes(ArtifactCitationsRead::Found { citations }) => {
            let bytes = harness.read(&citations).map(<[u8]>::to_vec).unwrap_or_default();
            Traced::Found(from_bytes::<Vec<ErasedRef>>(&bytes, &mut Budget::new(1 << 20))?)
        }
        Answered::Yes(ArtifactCitationsRead::Missing) => Traced::Missing,
        Answered::Yes(ArtifactCitationsRead::Failed) => Traced::Failed,
        Answered::No(why) => panic!("the journal answers every read of citations: {why:?}"),
    };

    Ok(traced)
}

/// The artifacts of a graph two hops deep: a [`Linked`] citing blobs and texts, typed, and a report that cites a blob
/// and texts in turn, erased.
struct Graph {
    linked: Linked,
    report: Report,
}

impl Graph {
    /// The graph, staged in a batch with one event: the linked value staged erased, from its bytes, schema, and
    /// citations, when `erased_value`, and from its Rust type otherwise.
    fn staged(erased_value: bool) -> Result<(Batch, Self), EncodeError> {
        let mut batch = Batch::new();
        let (first, second) = (batch.stage(&Blob(vec![1]))?, batch.stage(&Blob(vec![2]))?);
        let texts =
            [batch.stage(&Text(text!("one")))?, batch.stage(&Text(text!("two")))?, batch.stage(&Text(text!("three")))?];
        let report = Report { blob: second, notes: vec![texts[2], texts[0]] };
        let cited = batch.stage(&report)?;
        let linked = Linked {
            blob: first,
            pair: [texts[1], texts[0]],
            count: 3,
            texts: vec![texts[2], texts[2]],
            maybe: Some(second),
            absent: None,
            set: texts.into_iter().collect(),
            map: [(second, texts[1]), (first, texts[2])].into_iter().collect(),
            erased: cited.erase(),
        };
        if erased_value {
            let (schema, payload, citations) = erased(&linked);
            let staged = batch.stage_erased(schema, payload, citations);
            assert!(staged.is_ok(), "the value stages erased: {staged:?}");
        } else {
            batch.stage(&linked)?;
        }
        batch.event(&Count { value: 1 }, Cause::Seed)?;

        Ok((batch, Self { linked, report }))
    }

    /// The digest of `value`'s artifact.
    fn digest<K: Kind + Plain>(value: &K) -> Result<Digest, EncodeError> {
        Ok(framed_digest(K::KEY, KindId::of::<K>(), &to_bytes(value)?))
    }

    /// What the linked value cites, field by field in the order it is written: a set and a map in their keys' order,
    /// each key before its value, and the absent reference not at all.
    fn linked_citations(&self) -> Vec<ErasedRef> {
        let Linked { blob, pair, texts, maybe, set, map, erased, .. } = &self.linked;
        let mut cited = vec![blob.erase(), pair[0].erase(), pair[1].erase()];
        cited.extend(texts.iter().map(|text| text.erase()));
        cited.extend(maybe.iter().map(|blob| blob.erase()));
        cited.extend(set.iter().map(|text| text.erase()));
        cited.extend(map.iter().flat_map(|(blob, text)| [blob.erase(), text.erase()]));
        cited.push(*erased);
        cited
    }

    /// What the report cites: its blob, then its notes.
    fn report_citations(&self) -> Vec<ErasedRef> {
        let mut cited = vec![self.report.blob.erase()];
        cited.extend(self.report.notes.iter().map(|note| note.erase()));
        cited
    }
}

#[test]
fn an_artifact_graph_reads_back_what_each_artifact_cites_in_order_once() -> Result<(), Unheard> {
    // Catches citations not kept with their artifact, kept out of the order its bytes hold them, kept as the citations
    // of another artifact in the batch, or kept again, doubled, when an append keeps an artifact already kept; and a
    // leaf answered missing rather than citing nothing.
    let (Ok((typed, graph)), Ok((erased, _))) = (Graph::staged(false), Graph::staged(true)) else {
        panic!("the batches are built");
    };
    let (linked, report) = (Graph::digest(&graph.linked)?, Graph::digest(&graph.report)?);
    let leaf = graph.report.blob.digest();
    let mut harness = over(Memory::default(), roomy())?;

    assert!(matches!(append(&mut harness, Seq::ZERO, &typed)?, Appended::Committed { .. }));
    let first = [citations(&mut harness, linked)?, citations(&mut harness, report)?, citations(&mut harness, leaf)?];
    assert!(matches!(append(&mut harness, Seq::new(1), &erased)?, Appended::Committed { .. }));
    let again = [citations(&mut harness, linked)?, citations(&mut harness, report)?, citations(&mut harness, leaf)?];

    let expected =
        [Traced::Found(graph.linked_citations()), Traced::Found(graph.report_citations()), Traced::Found(Vec::new())];
    assert_eq!(first, expected);
    assert_eq!(again, expected);

    Ok(())
}

#[test]
fn a_staged_leaf_cites_nothing_and_an_unknown_digest_is_missing() -> Result<(), Unheard> {
    // Catches a staged leaf the read finds no artifact for, as citations are kept only by an append, and a digest no
    // artifact has answered as one that cites nothing.
    let mut harness = over(Memory::default(), roomy())?;
    let bytes = harness.put(b"raw".to_vec())?;
    let text = harness.put_utf8(String::from("text"))?;
    let Staged::Stored { reference: blob, .. } = stage(&mut harness, StagePayload::Bytes(bytes))? else {
        panic!("the bytes are kept");
    };
    let Staged::Stored { reference: note, .. } = stage(&mut harness, StagePayload::Utf8(text))? else {
        panic!("the text is kept");
    };

    assert_eq!(citations(&mut harness, blob.digest())?, Traced::Found(Vec::new()));
    assert_eq!(citations(&mut harness, note.digest())?, Traced::Found(Vec::new()));
    assert_eq!(citations(&mut harness, reference::<Blob>(b"never").digest())?, Traced::Missing);

    Ok(())
}

/// A vault that opens on an empty log, but whose host cannot reach its storage for anything else, as [`Broken`]
/// cannot.
pub struct Unreadable;

impl Vault for Unreadable {
    fn open(&self) -> VaultOpening<'_> {
        VaultFuture::ready(Ok(Seq::ZERO))
    }

    fn stage(&self, schema: KindSchema, payload: Vec<u8>, recorded_at_millis: u64) -> VaultKeeping<'_> {
        Broken.stage(schema, payload, recorded_at_millis)
    }

    fn append(
        &self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: Vec<StagedArtifact>,
        schemas: Vec<KindSchema>,
    ) -> VaultAppending<'_> {
        Broken.append(expect_head, recorded_at_millis, events, artifacts, schemas)
    }

    fn read_entries(&self, since: Seq, limit: u32) -> VaultPaging<'_> {
        Broken.read_entries(since, limit)
    }

    fn read_artifact(&self, digest: Digest) -> VaultFetching<'_> {
        Broken.read_artifact(digest)
    }

    fn read_artifacts(&self, digests: Vec<Digest>) -> VaultFetchingMany<'_> {
        Broken.read_artifacts(digests)
    }

    fn stat_artifact(&self, digest: Digest) -> VaultStating<'_> {
        Broken.stat_artifact(digest)
    }

    fn stat_artifacts(&self, digests: Vec<Digest>) -> VaultStatingMany<'_> {
        Broken.stat_artifacts(digests)
    }

    fn read_artifact_citations(&self, digest: Digest) -> VaultTracing<'_> {
        Broken.read_artifact_citations(digest)
    }

    fn read_schema(&self, kind_id: KindId) -> VaultDescribing<'_> {
        Broken.read_schema(kind_id)
    }
}

#[test]
fn a_vault_that_cannot_read_fails_the_read_of_citations() -> Result<(), Unheard> {
    // Catches a failed read answered as missing, or as an artifact that cites nothing.
    let mut harness = over(Unreadable, roomy())?;

    assert_eq!(citations(&mut harness, reference::<Blob>(b"anything").digest())?, Traced::Failed);

    Ok(())
}

#[test]
fn a_read_of_citations_asked_while_the_vault_opens_is_answered_once_it_has() -> Result<(), Unheard> {
    // Catches a read of citations dropped while the journal opens, or answered before its vault is open, as missing.
    let payload = to_bytes(&Blob(b"raw".to_vec()))?;
    let digest = framed_digest(Blob::KEY, KindId::of::<Blob>(), &payload);
    let stored = Stored {
        kind_key: Blob::KEY,
        kind_id: KindId::of::<Blob>(),
        framed: frame_bytes(Blob::KEY, KindId::of::<Blob>(), &payload),
    };
    let runner = Arc::new(Holding::over(Memory::rotted(digest, stored), vec![KindId::of::<Open>()]));
    let mut harness = running(Arc::clone(&runner), roomy())?;
    let journal = harness.root::<Journal>();

    let asked_kept = harness.ask(journal, &ReadArtifactCitations { digest })?;
    let asked_unknown =
        harness.ask(journal, &ReadArtifactCitations { digest: reference::<Blob>(b"never").digest() })?;
    harness.settle();
    assert_eq!(harness.rest(), []);
    runner.let_go_first();

    let (kept, unknown) = harness.answers((asked_kept, asked_unknown))?;
    assert_eq!(
        (traced(&mut harness, kept)?, traced(&mut harness, unknown)?),
        (Traced::Found(Vec::new()), Traced::Missing)
    );

    Ok(())
}
