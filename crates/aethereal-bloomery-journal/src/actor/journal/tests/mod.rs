//! The journal's root, on a desk whose jobs run inline over an in-memory vault, but those the test holds back to let go
//! in its own time (ADR-0036, ADR-0063).

mod citations;
mod stats;

use super::*;
use crate::actor::jobs::{Commit, Open, Page};
use crate::actor::memory::{Broken, Memory};
use crate::samples::{Count, CountWide, Linked, Report, erased, reference};
use crate::{
    Batch, Blob, Cause, Causes, Entry, ErasedRef, Head, HeadBinding, Heads, JournalSettings, KindSchema, Ref, Stored,
    Symbol, Text, Vault,
};
use aethereal_actor::{JobId, JobType, Service, Services, WallTime, path};
use aethereal_data::{
    Budget, Encode, EncodeError, FieldBytes, KIND_PREFIX_BYTES, Kind, NamedFields, NamedSchema, Plain, Schema, Str,
    frame_bytes, framed_digest, from_bytes, text, to_bytes,
};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Jobs, Taken, Unbuilt};
use std::collections::VecDeque;
use std::string::String;
use std::sync::{Arc, Mutex, PoisonError};
use std::vec;

desk!(
    /// A desk that keeps nothing: its jobs are run by the runner the test sets on its engine.
    struct Desk(());
);

/// The root begun as a host begins it, its vault served by the runner the test sets.
impl Bootstrap<Desk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}

/// The wall time every step of a test carries: what an append records its entries at.
const NOW: WallTime = WallTime::from_millis(1_700_000_000_000);

/// Bounds no test reaches but those that test them.
fn roomy() -> JournalSettings {
    JournalSettings {
        most_artifact_bytes: 1 << 16,
        most_batch_events: 64,
        most_read_entries: 64,
        ..JournalSettings::default()
    }
}

/// Runs every job inline as it is handed out, over a vault, but those of the kinds it holds, which it keeps in the order
/// handed until the test lets the first go: so the test sees what is in flight, and decides when it finishes. A runner
/// is handed jobs through `&self`, so what it holds is behind a lock of its own; what it holds is reported only as the
/// seam itself is the subject: how many of a job the journal has in flight at once.
struct Holding {
    inline: Inline,
    holds: Vec<KindId>,
    held: Mutex<VecDeque<(JobId, JobType, Taken)>>,
}

impl Holding {
    /// Runs jobs over `vault`, holding those of `holds`' kinds.
    fn over(vault: impl Vault, holds: Vec<KindId>) -> Self {
        let services = Service::<dyn Vault>::of(Arc::new(vault)).added_to(Services::none());

        Self { inline: Inline::new(Arc::new(services)), holds, held: Mutex::default() }
    }

    /// How many jobs it holds.
    fn count(&self) -> usize {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Runs the job it was handed first of those it holds.
    fn let_go_first(&self) {
        let first = self.held.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
        let Some((id, of, job)) = first else {
            panic!("a job is held");
        };
        self.inline.start(id, of, job);
    }
}

impl Jobs for Holding {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        if !self.holds.contains(&of.kind()) {
            self.inline.start(id, of, job);
            return;
        }
        self.held.lock().unwrap_or_else(PoisonError::into_inner).push_back((id, of, job));
    }

    fn stop(&self, _: JobId) {}

    fn most(&self) -> usize {
        usize::MAX
    }
}

/// A harness running `Journal` with `settings` over `runner`, at [`NOW`].
fn running(runner: Arc<Holding>, settings: JournalSettings) -> Result<Harness<Desk>, Unheard> {
    let program = Desk::program().with_cycle::<()>().root_with::<Journal>(settings);
    let mut harness = Harness::of(program)?;
    harness.set_wall_time(NOW);
    Steps::engine(harness.host()).set_jobs(runner);

    Ok(harness)
}

/// A harness running `Journal` over `vault`, holding nothing back.
fn over(vault: impl Vault, settings: JournalSettings) -> Result<Harness<Desk>, Unheard> {
    running(Arc::new(Holding::over(vault, Vec::new())), settings)
}

/// The log's head, as the journal answers it.
fn head(harness: &mut Harness<Desk>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("the journal answers its head");
    };

    Ok(head)
}

/// What the journal answers an append of `batch` after `expect_head`.
fn append(harness: &mut Harness<Desk>, expect_head: Seq, batch: &Batch) -> Result<Appended, Unheard> {
    let journal = harness.root::<Journal>();
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(appended) = harness.answer(asked)? else {
        panic!("the journal answers every append");
    };

    Ok(appended)
}

/// The entries after `since`, at most `limit`, and the head, as the journal answers them.
fn entries(harness: &mut Harness<Desk>, since: Seq, limit: u32) -> Result<(Vec<Entry>, Seq), Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since, limit })?;
    let Answered::Yes(EntriesRead::Read { entries, head }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

    Ok((from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?, head))
}

/// What the journal answered a read of the artifact `digest`: its kind and payload, or why it was not read.
#[derive(Debug, PartialEq, Eq)]
enum Fetched {
    Found { kind_id: KindId, payload: Vec<u8> },
    Missing,
    Corrupt,
    Failed,
}

/// What the journal answers a read of the artifact `digest`.
fn artifact(harness: &mut Harness<Desk>, digest: Digest) -> Result<Fetched, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest })?;
    let fetched = match harness.answer(asked)? {
        Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) => {
            Fetched::Found { kind_id, payload: harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default() }
        }
        Answered::Yes(ArtifactRead::Missing) => Fetched::Missing,
        Answered::Yes(ArtifactRead::Corrupt) => Fetched::Corrupt,
        Answered::Yes(ArtifactRead::Failed) => Fetched::Failed,
        Answered::No(why) => panic!("the journal answers every read of an artifact: {why:?}"),
    };

    Ok(fetched)
}

/// The fetch of `value` as it was kept: its kind and its plain bytes.
fn found<K: Kind + Plain>(value: &K) -> Fetched {
    Fetched::Found { kind_id: KindId::of::<K>(), payload: to_bytes(value).unwrap_or_default() }
}

/// What the journal answers a staging of `payload`.
fn stage(harness: &mut Harness<Desk>, payload: StagePayload) -> Result<Staged, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Stage { payload })?;
    let Answered::Yes(staged) = harness.answer(asked)? else {
        panic!("the journal answers every staging");
    };

    Ok(staged)
}

/// A batch of one blob of `bytes`, a report citing it and a text, and a move of the head `latest` to the report, seeded:
/// the report and blob it cites returned beside it.
fn reported(bytes: &[u8]) -> (Batch, Ref<Report>, Ref<Blob>) {
    let mut batch = Batch::new();
    let staged = batch.stage(&Blob(bytes.to_vec())).and_then(|blob| {
        let text = batch.stage(&Text(text!("notes")))?;
        let report = batch.stage(&Report { blob, notes: vec![text] })?;
        batch.event(&Head::<Report>::new(LATEST).move_to(report).into_event(), Cause::Seed)?;

        Ok((report, blob))
    });
    let Ok((report, blob)) = staged else {
        panic!("the batch is built");
    };

    (batch, report, blob)
}

/// The head the tests move.
const LATEST: Symbol = Symbol::new("latest");

/// A batch of one event, `count`, caused by `cause`.
fn counted(count: u32, cause: Cause) -> Batch {
    let mut batch = Batch::new();
    assert_eq!(batch.event(&Count { value: count }, cause), Ok(()));
    batch
}

/// A batch that stages a blob of `bytes` zero bytes, and one event citing it.
fn blobbed(bytes: usize) -> Batch {
    let mut batch = Batch::new();
    let built = batch
        .stage(&Blob(vec![0; bytes]))
        .and_then(|blob| batch.event(&Report { blob, notes: Vec::new() }, Cause::Seed));
    assert_eq!(built, Ok(()));
    batch
}

/// A batch of one event, a report of `blob` citing `notes`: what it cites is the test's to choose.
fn citing(blob: Ref<Blob>, notes: Vec<Ref<Text>>) -> Batch {
    let mut batch = Batch::new();
    assert_eq!(batch.event(&Report { blob, notes }, Cause::Seed), Ok(()));
    batch
}

#[test]
fn an_append_commits_its_artifacts_and_entries_and_moves_the_head() -> Result<(), Unheard> {
    // Catches an append that loses an artifact staged inline, an entry's citations, or its time; entries numbered
    // other than from the head expected; and a head the journal answers from before the append.
    let mut harness = over(Memory::default(), roomy())?;
    let (batch, report, blob) = reported(b"bytes");

    assert_eq!(head(&mut harness)?, Seq::ZERO);
    assert_eq!(append(&mut harness, Seq::ZERO, &batch)?, Appended::Committed { first: Seq::new(1), head: Seq::new(1) });
    assert_eq!(
        append(&mut harness, Seq::new(1), &counted(7, Cause::Entry(Seq::new(1))))?,
        Appended::Committed { first: Seq::new(2), head: Seq::new(2) }
    );
    assert_eq!(head(&mut harness)?, Seq::new(2));

    let (read, at) = entries(&mut harness, Seq::ZERO, 8)?;
    assert_eq!(at, Seq::new(2));
    let seqs: Vec<(Seq, Cause, u64)> =
        read.iter().map(|entry| (entry.seq, entry.cause, entry.recorded_at_millis)).collect();
    assert_eq!(
        seqs,
        [(Seq::new(1), Cause::Seed, NOW.millis()), (Seq::new(2), Cause::Entry(Seq::new(1)), NOW.millis())]
    );
    assert_eq!(read[0].citations, [report.erase()]);
    assert_eq!(artifact(&mut harness, blob.digest())?, found(&Blob(b"bytes".to_vec())));
    assert_eq!(
        artifact(&mut harness, report.digest())?,
        Fetched::Found {
            kind_id: KindId::of::<Report>(),
            payload: to_bytes(&Report { blob, notes: vec![Ref::from_digest(text_digest(text!("notes")))] })?
        }
    );

    Ok(())
}

/// The digest of the text artifact of `text`.
fn text_digest(text: Str) -> Digest {
    framed_digest(Text::KEY, KindId::of::<Text>(), &to_bytes(&Text(text)).unwrap_or_default())
}

#[test]
fn a_refused_append_keeps_nothing() -> Result<(), Unheard> {
    // Catches a refusal answered for the wrong reason, a check run after part of the batch was kept, so an artifact or
    // an entry of a refused append is read back, and a head moved by one.
    let mut harness = over(Memory::default(), roomy())?;
    let (first, _, kept_blob) = reported(b"kept");
    assert!(matches!(append(&mut harness, Seq::ZERO, &first)?, Appended::Committed { .. }));

    let dangling = reference::<Blob>(b"nowhere");
    let mistyped = Ref::<Text>::from_digest(kept_blob.digest());
    let (stale, _, stale_blob) = reported(b"stale");
    let (with_dangling, _, dangling_blob) = {
        let (mut batch, report, blob) = reported(b"dangling");
        assert_eq!(batch.event(&Report { blob: dangling, notes: Vec::new() }, Cause::Seed), Ok(()));
        (batch, report, blob)
    };
    let refusals = [
        (Seq::ZERO, stale, Appended::HeadMoved { actual: Seq::new(1) }),
        (Seq::new(1), with_dangling, Appended::DanglingRef { target: dangling.erase() }),
        (
            Seq::new(1),
            citing(kept_blob, vec![mistyped]),
            Appended::KindMismatch { target: mistyped.erase(), actual: KindId::of::<Blob>() },
        ),
        (Seq::new(1), counted(1, Cause::Entry(Seq::ZERO)), Appended::InvalidCause { seq: Seq::ZERO }),
        (Seq::new(1), counted(1, Cause::Entry(Seq::new(2))), Appended::InvalidCause { seq: Seq::new(2) }),
    ];
    for (expect_head, batch, refused) in refusals {
        assert_eq!(append(&mut harness, expect_head, &batch)?, refused);
    }

    assert_eq!(head(&mut harness)?, Seq::new(1));
    assert_eq!(entries(&mut harness, Seq::ZERO, 8)?.0.len(), 1);
    assert_eq!(artifact(&mut harness, stale_blob.digest())?, Fetched::Missing);
    assert_eq!(artifact(&mut harness, dangling_blob.digest())?, Fetched::Missing);

    Ok(())
}

/// A batch that stages a report erased, from `report`'s bytes, kind's schema, and what it cites, and moves the head
/// `latest` to it: the reference returned beside it.
fn erased_report(report: &Report) -> (Batch, ErasedRef) {
    let mut batch = Batch::new();
    let (schema, payload, citations) = erased(report);
    let Ok(staged) = batch.stage_erased(schema, payload, citations) else {
        panic!("the report is one of its kind");
    };
    let Some(typed) = staged.typed::<Report>() else {
        panic!("the report is staged as its kind");
    };
    assert_eq!(batch.event(&Head::<Report>::new(LATEST).move_to(typed).into_event(), Cause::Seed), Ok(()));

    (batch, staged)
}

#[test]
fn an_erased_artifact_commits_and_its_citations_are_held_as_a_typed_ones_are() -> Result<(), Unheard> {
    // Catches an erased artifact the journal refuses, or keeps under another digest or kind than its typed value's, and
    // its citations, which the batch held to its bytes, let through unchecked: one of nothing kept, or of another kind
    // than what is kept.
    let mut harness = over(Memory::default(), roomy())?;
    let (kept, _, blob) = reported(b"kept");
    assert!(matches!(append(&mut harness, Seq::ZERO, &kept)?, Appended::Committed { .. }));

    let dangling = reference::<Blob>(b"nowhere");
    let mistyped = Ref::<Text>::from_digest(blob.digest());
    let refusals = [
        (Report { blob: dangling, notes: Vec::new() }, Appended::DanglingRef { target: dangling.erase() }),
        (
            Report { blob, notes: vec![mistyped] },
            Appended::KindMismatch { target: mistyped.erase(), actual: KindId::of::<Blob>() },
        ),
    ];
    for (report, refused) in refusals {
        let (batch, staged) = erased_report(&report);
        assert_eq!(append(&mut harness, Seq::new(1), &batch)?, refused);
        assert_eq!(artifact(&mut harness, staged.digest())?, Fetched::Missing);
    }

    let report = Report { blob, notes: Vec::new() };
    let (batch, staged) = erased_report(&report);
    assert!(matches!(append(&mut harness, Seq::new(1), &batch)?, Appended::Committed { .. }));
    assert_eq!(
        staged.typed::<Report>().map(|typed| typed.digest()),
        Some(framed_digest(Report::KEY, KindId::of::<Report>(), &to_bytes(&report)?))
    );
    assert_eq!(artifact(&mut harness, staged.digest())?, found(&report));

    Ok(())
}

/// A batch that stages the artifacts a [`Linked`] cites, then the value holding them, from its Rust type or, when
/// `erased_value`, from its bytes, schema, and citations, and records one event: the value beside it.
fn linking(erased_value: bool) -> Result<(Batch, Linked), EncodeError> {
    let mut batch = Batch::new();
    let (first, second) = (batch.stage(&Blob(vec![1]))?, batch.stage(&Blob(vec![2]))?);
    let texts =
        [batch.stage(&Text(text!("one")))?, batch.stage(&Text(text!("two")))?, batch.stage(&Text(text!("three")))?];
    let count = batch.stage(&Count { value: 1 })?;
    let value = Linked {
        blob: first,
        pair: [texts[0], texts[1]],
        count: 3,
        texts: vec![texts[2], texts[0]],
        maybe: Some(second),
        absent: None,
        set: texts.into_iter().collect(),
        map: [(first, texts[1]), (second, texts[2])].into_iter().collect(),
        erased: count.erase(),
    };
    if erased_value {
        let (schema, payload, citations) = erased(&value);
        let staged = batch.stage_erased(schema, payload, citations);
        assert!(staged.is_ok(), "the value stages erased: {staged:?}");
    } else {
        batch.stage(&value)?;
    }
    batch.event(&Count { value: 2 }, Cause::Seed)?;

    Ok((batch, value))
}

#[test]
fn an_erased_artifact_holding_references_everywhere_commits_as_its_typed_value_does() -> Result<(), Unheard> {
    // Catches a reference the batch's check passes over or holds out of order, so a value staged erased is refused or
    // kept with other citations than its typed staging gives: in a fixed array, a sequence, an option, a set, a map's
    // key or value, or erased, each kept and cited in one batch.
    let (Ok((typed, value)), Ok((batch, _))) = (linking(false), linking(true)) else {
        panic!("the batches are built");
    };
    assert_eq!(batch, typed);

    let mut harness = over(Memory::default(), roomy())?;
    let appended = append(&mut harness, Seq::ZERO, &batch)?;
    assert!(matches!(appended, Appended::Committed { .. }), "{appended:?}");
    let digest = framed_digest(Linked::KEY, KindId::of::<Linked>(), &to_bytes(&value)?);
    assert_eq!(artifact(&mut harness, digest)?, found(&value));

    Ok(())
}

#[test]
fn an_append_that_cites_its_own_cause_in_the_log_commits() -> Result<(), Unheard> {
    // Catches a cause check off by one at the head expected, which refuses the entry the batch was built after.
    let mut harness = over(Memory::default(), roomy())?;
    assert!(matches!(append(&mut harness, Seq::ZERO, &counted(1, Cause::Seed))?, Appended::Committed { .. }));
    assert!(matches!(
        append(&mut harness, Seq::new(1), &counted(2, Cause::Entry(Seq::new(1))))?,
        Appended::Committed { .. }
    ));

    Ok(())
}

#[test]
fn appends_run_one_at_a_time_in_the_order_asked() -> Result<(), Unheard> {
    // Catches two appends in flight at once, which a host's threads may race so both pass the head check, and an append
    // queued behind another run out of order, or never.
    let runner = Arc::new(Holding::over(Memory::default(), vec![KindId::of::<Commit>()]));
    let mut harness = running(Arc::clone(&runner), roomy())?;
    let journal = harness.root::<Journal>();
    let mut asked = Vec::new();
    for (expect_head, count) in [(Seq::ZERO, 1), (Seq::ZERO, 2), (Seq::new(1), 3)] {
        let batch = harness.put(to_bytes(&counted(count, Cause::Seed))?)?;
        asked.push(harness.ask(journal, &Append { expect_head, batch })?);
    }

    let mut in_flight = Vec::new();
    for _ in 0..3 {
        harness.settle();
        in_flight.push(runner.count());
        runner.let_go_first();
    }
    harness.settle();

    assert_eq!(in_flight, [1, 1, 1]);
    assert_eq!(
        harness.answers(asked)?,
        [
            Answered::Yes(Appended::Committed { first: Seq::new(1), head: Seq::new(1) }),
            Answered::Yes(Appended::HeadMoved { actual: Seq::new(1) }),
            Answered::Yes(Appended::Committed { first: Seq::new(2), head: Seq::new(2) }),
        ]
    );

    Ok(())
}

#[test]
fn what_is_asked_while_the_vault_opens_waits_for_it_and_reads_the_head_it_found() -> Result<(), Unheard> {
    // Catches a request answered before the vault is open, from a head of zero rather than the one the vault holds, or
    // one dropped as the journal opens.
    let written = vec![counted(1, Cause::Seed), counted(2, Cause::Seed)]
        .into_iter()
        .zip(1..)
        .flat_map(|(batch, seq)| batch.into_parts().1.into_iter().map(move |event| event.into_entry(Seq::new(seq), 0)))
        .collect();
    let runner = Arc::new(Holding::over(Memory::holding(written), vec![KindId::of::<Open>()]));
    let mut harness = running(Arc::clone(&runner), roomy())?;
    let journal = harness.root::<Journal>();

    let asked_head = harness.ask(journal, &GetHead)?;
    let asked_append = {
        let batch = harness.put(to_bytes(&counted(3, Cause::Entry(Seq::new(2))))?)?;
        harness.ask(journal, &Append { expect_head: Seq::new(2), batch })?
    };
    harness.settle();
    assert_eq!(harness.rest(), []);
    runner.let_go_first();

    let answers = harness.answers((asked_head, asked_append))?;
    assert_eq!(
        answers,
        (
            Answered::Yes(HeadIs { head: Seq::new(2) }),
            Answered::Yes(Appended::Committed { first: Seq::new(3), head: Seq::new(3) })
        )
    );

    Ok(())
}

#[test]
fn a_vault_that_does_not_open_fails_the_journal() -> Result<(), Unheard> {
    // Catches a journal that opens on a failed vault at head zero, and then appends over a log it never read.
    let mut harness = over(Broken, roomy())?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;

    assert!(matches!(harness.answer(asked)?, Answered::No(_)));

    Ok(())
}

#[test]
fn staged_bytes_and_text_are_kept_once_and_read_back() -> Result<(), Unheard> {
    // Catches bytes and text kept as the wrong leaf kind, a reference that is not the address of its framed bytes,
    // and a second staging of the same bytes answered fresh.
    let mut harness = over(Memory::default(), roomy())?;
    let bytes = harness.put(b"raw".to_vec())?;
    let again = harness.put(b"raw".to_vec())?;
    let text = harness.put_utf8(String::from("text"))?;

    let Staged::Stored { reference: blob, fresh: true } = stage(&mut harness, StagePayload::Bytes(bytes))? else {
        panic!("the bytes are kept");
    };
    let Staged::Stored { reference: kept, fresh: false } = stage(&mut harness, StagePayload::Bytes(again))? else {
        panic!("the same bytes are kept once");
    };
    let Staged::Stored { reference: note, fresh: true } = stage(&mut harness, StagePayload::Utf8(text))? else {
        panic!("the text is kept");
    };

    assert_eq!(kept, blob);
    assert_eq!(
        blob.typed::<Blob>().map(|blob| blob.digest()),
        Some(framed_digest(Blob::KEY, KindId::of::<Blob>(), &to_bytes(&Blob(b"raw".to_vec()))?))
    );
    assert_eq!(note.typed::<Text>().map(|note| note.digest()), Some(text_digest(text!("text"))));
    assert_eq!(artifact(&mut harness, blob.digest())?, found(&Blob(b"raw".to_vec())));
    assert_eq!(artifact(&mut harness, note.digest())?, found(&Text(text!("text"))));
    assert_eq!(artifact(&mut harness, reference::<Blob>(b"never").digest())?, Fetched::Missing);

    Ok(())
}

#[test]
fn a_staged_artifact_is_cited_by_a_later_append() -> Result<(), Unheard> {
    // Catches a staging kept where an append's citation check does not look, so what was staged dangles.
    let mut harness = over(Memory::default(), roomy())?;
    let bytes = harness.put(b"raw".to_vec())?;
    let Staged::Stored { reference, .. } = stage(&mut harness, StagePayload::Bytes(bytes))? else {
        panic!("the bytes are kept");
    };
    let Some(blob) = reference.typed::<Blob>() else {
        panic!("bytes are kept as a blob");
    };

    assert!(matches!(append(&mut harness, Seq::ZERO, &citing(blob, Vec::new()))?, Appended::Committed { .. }));

    Ok(())
}

#[test]
fn an_artifact_whose_bytes_changed_on_the_vault_is_corrupt() -> Result<(), Unheard> {
    // Catches a read that trusts the vault's bytes, so rotted bytes or another kind's are read as the artifact.
    let payload = to_bytes(&Blob(b"raw".to_vec()))?;
    let digest = framed_digest(Blob::KEY, KindId::of::<Blob>(), &payload);
    let mut rotted = frame_bytes(Blob::KEY, KindId::of::<Blob>(), &payload);
    rotted[KIND_PREFIX_BYTES + 4] ^= 1;
    let blob = Stored { kind_key: Blob::KEY, kind_id: KindId::of::<Blob>(), framed: rotted };
    let retyped = Stored {
        kind_key: Text::KEY,
        kind_id: KindId::of::<Text>(),
        framed: frame_bytes(Blob::KEY, KindId::of::<Blob>(), &payload),
    };

    for stored in [blob, retyped] {
        let mut harness = over(Memory::rotted(digest, stored), roomy())?;
        assert_eq!(artifact(&mut harness, digest)?, Fetched::Corrupt);
    }

    Ok(())
}

#[test]
fn bounds_refuse_what_is_too_large_and_cap_a_read() -> Result<(), Unheard> {
    // Catches a staging or an artifact appended past `most_artifact_bytes`, a batch past `most_batch_events`, and a
    // read that answers more entries than `most_read_entries`, whatever it asked.
    // A blob of 8 bytes is 12 written: its count, then its bytes.
    let tight = JournalSettings { most_artifact_bytes: 12, most_batch_events: 2, most_read_entries: 2, ..roomy() };
    let mut harness = over(Memory::default(), tight)?;
    let large = harness.put(vec![0; 9])?;
    let fits = harness.put(vec![0; 8])?;

    assert_eq!(stage(&mut harness, StagePayload::Bytes(large))?, Staged::TooLarge);
    assert!(matches!(stage(&mut harness, StagePayload::Bytes(fits))?, Staged::Stored { .. }));
    assert_eq!(append(&mut harness, Seq::ZERO, &blobbed(9))?, Appended::TooLarge);
    assert!(matches!(append(&mut harness, Seq::ZERO, &blobbed(8))?, Appended::Committed { .. }));
    let mut three = counted(1, Cause::Seed);
    for count in [2, 3] {
        assert_eq!(three.event(&Count { value: count }, Cause::Seed), Ok(()));
    }
    assert_eq!(append(&mut harness, Seq::new(1), &three)?, Appended::TooLarge);
    for (expect_head, count) in [(1, 2), (2, 3)] {
        assert!(matches!(
            append(&mut harness, Seq::new(expect_head), &counted(count, Cause::Seed))?,
            Appended::Committed { .. }
        ));
    }

    let (read, head) = entries(&mut harness, Seq::ZERO, 10)?;
    assert_eq!((read.len(), head), (2, Seq::new(3)));

    Ok(())
}

#[test]
fn pages_of_the_log_fold_into_heads_and_causes() -> Result<(), Unheard> {
    // Catches a page that skips or repeats the entry at its edge, so a fold of pages read one after another refuses
    // one or loses one, and a page past the head that is not empty.
    let mut harness = over(Memory::default(), roomy())?;
    let (batch, report, _) = reported(b"bytes");
    assert!(matches!(append(&mut harness, Seq::ZERO, &batch)?, Appended::Committed { .. }));
    for (expect_head, cause) in [(1, Cause::Entry(Seq::new(1))), (2, Cause::Seed), (3, Cause::Entry(Seq::new(2)))] {
        assert!(matches!(append(&mut harness, Seq::new(expect_head), &counted(9, cause))?, Appended::Committed { .. }));
    }

    let mut heads = Heads::new();
    let mut causes = Causes::new();
    loop {
        let (page, head) = entries(&mut harness, heads.cursor(), 2)?;
        assert_eq!(head, Seq::new(4));
        if page.is_empty() {
            break;
        }
        for entry in &page {
            assert_eq!(heads.apply(entry), Ok(()));
            assert_eq!(causes.apply(entry), Ok(()));
        }
    }

    assert_eq!((heads.cursor(), causes.cursor()), (Seq::new(4), Seq::new(4)));
    assert_eq!(heads.get(&Head::<Report>::new(LATEST)), HeadBinding::Current(report));
    let seeds: Vec<Seq> = causes.seeds().iter().map(|caused| caused.seq).collect();
    assert_eq!(seeds, [Seq::new(1), Seq::new(3)]);
    assert_eq!(causes.caused_by(Seq::new(2)).iter().map(|caused| caused.seq).collect::<Vec<_>>(), [Seq::new(4)]);

    Ok(())
}

/// What the journal answers a read of the schema of `kind_id`.
fn schema(harness: &mut Harness<Desk>, kind_id: KindId) -> Result<SchemaRead, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadSchema { kind_id })?;
    let Answered::Yes(read) = harness.answer(asked)? else {
        panic!("the journal answers every read of a schema");
    };

    Ok(read)
}

/// A batch that stages `value` and moves the head `LATEST` of its kind to it, caused by `cause`.
fn moved_to<K: Kind + Encode<crate::Journaled>>(value: &K, cause: Cause) -> (Batch, Ref<K>) {
    let mut batch = Batch::new();
    let moved = batch.stage(value).and_then(|target| {
        batch.event(&Head::<K>::new(LATEST).move_to(target).into_event(), cause)?;
        Ok(target)
    });
    let Ok(target) = moved else {
        panic!("the batch is built");
    };

    (batch, target)
}

#[test]
fn an_artifact_of_an_old_layout_is_read_by_its_recorded_schema() -> Result<(), Unheard> {
    // Catches a head lost when its kind gains a field, a schema not kept with the artifact that needs it, and one kept
    // that does not read the old bytes by their fields' names.
    let mut harness = over(Memory::default(), roomy())?;
    let (old, was) = moved_to(&Count { value: 41 }, Cause::Seed);
    assert!(matches!(append(&mut harness, Seq::ZERO, &old)?, Appended::Committed { .. }));

    let mut heads = Heads::new();
    for entry in entries(&mut harness, Seq::ZERO, 8)?.0 {
        assert_eq!(heads.apply(&entry), Ok(()));
    }
    let head = Head::<CountWide>::new(LATEST);
    let HeadBinding::PriorLayout(prior) = heads.get(&head) else {
        panic!("the head is bound in the old layout");
    };
    assert_eq!(prior, was.erase());

    let Fetched::Found { kind_id, payload } = artifact(&mut harness, prior.digest())? else {
        panic!("the old artifact is read");
    };
    let SchemaRead::Found(recorded) = schema(&mut harness, kind_id)? else {
        panic!("the old layout's schema is kept");
    };
    assert_eq!(recorded, KindSchema::of::<Count>());
    let named = NamedSchema::of(&recorded.schema);
    let Ok(fields) = NamedFields::of(&named, &payload) else {
        panic!("the old bytes are read by their schema");
    };
    let FieldBytes::Same(value) = fields.field("value", &u32::SHAPE) else {
        panic!("the old layout holds `value`");
    };
    let value = from_bytes::<u32>(value, &mut Budget::new(0))?;
    let upgraded = CountWide { value, extra: 0 };
    assert_eq!(schema(&mut harness, KindId::of::<CountWide>())?, SchemaRead::Missing);

    let (new, now) = moved_to(&upgraded, Cause::Entry(Seq::new(1)));
    assert!(matches!(append(&mut harness, Seq::new(1), &new)?, Appended::Committed { .. }));
    for entry in entries(&mut harness, heads.cursor(), 8)?.0 {
        assert_eq!(heads.apply(&entry), Ok(()));
    }
    assert_eq!(heads.get(&head), HeadBinding::Current(now));
    assert_eq!(artifact(&mut harness, now.digest())?, found(&CountWide { value: 41, extra: 0 }));

    Ok(())
}

/// An actor that listens to the journal from its beginning, and keeps each head it is told.
#[derive(Bound)]
#[kind(name = "test.journal.listener")]
struct Listener {
    heads: Vec<Seq>,
}

/// What a [`Listener`] is made from: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.journal.listener_config")]
struct ListenerConfig;

#[actor(depends(Journal))]
impl Listener {
    fn begin(_: ListenerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;

        Ok(Self { heads: Vec::new() })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn advanced(&mut self, Advanced { head }: Advanced) -> Result<(), Fault> {
        self.heads.push(head);

        Ok(())
    }
}

#[test]
fn listeners_are_told_each_commit_and_nothing_else() -> Result<(), Unheard> {
    // Catches a commit no listener is told of, so a view waits on a log that has moved; a refused append told as one
    // that moved it; and a listener told twice of one append.
    let mut harness = over(Memory::default(), roomy())?;
    harness.add_root::<Listener>(&(), ListenerConfig)?;
    harness.settle();
    let listener = harness.root::<Listener>();

    assert!(matches!(append(&mut harness, Seq::ZERO, &counted(1, Cause::Seed))?, Appended::Committed { .. }));
    assert_eq!(append(&mut harness, Seq::ZERO, &counted(2, Cause::Seed))?, Appended::HeadMoved { actual: Seq::new(1) });
    assert!(matches!(append(&mut harness, Seq::new(1), &counted(3, Cause::Seed))?, Appended::Committed { .. }));
    harness.settle();

    assert_eq!(harness.state(listener)?.heads, [Seq::new(1), Seq::new(2)]);

    Ok(())
}

#[test]
fn tail_cache_serves_live_reads_inline_and_falls_back_for_cold_history() -> Result<(), Unheard> {
    // Catches a tail cache that still spawns `Page` jobs for live followers, or returns truncated history instead of
    // falling back to the vault when `since` predates the cached tail window.
    let holding = Arc::new(Holding::over(Memory::default(), vec![KindId::of::<Page>()]));
    let mut harness = running(Arc::clone(&holding), roomy())?;

    for value in 1..=3 {
        let expect_head = Seq::new(u64::from(value) - 1);
        assert!(matches!(append(&mut harness, expect_head, &counted(value, Cause::Seed))?, Appended::Committed { .. }));
    }

    let (all, head) = entries(&mut harness, Seq::ZERO, 8)?;
    assert_eq!(head, Seq::new(3));
    assert_eq!(all.iter().map(|entry| entry.seq.value()).collect::<Vec<_>>(), [1, 2, 3]);
    let (mid, head) = entries(&mut harness, Seq::new(1), 1)?;
    assert_eq!(head, Seq::new(3));
    assert_eq!(mid.iter().map(|entry| entry.seq.value()).collect::<Vec<_>>(), [2]);
    let (at_head, head) = entries(&mut harness, Seq::new(3), 8)?;
    assert_eq!(head, Seq::new(3));
    assert!(at_head.is_empty());
    assert_eq!(holding.count(), 0, "live reads and at-head reads never dispatch a Page job");
    drop(harness);

    // Reopen over a vault pre-populated with entries 1..=3: tail cache starts empty at head 3.
    let holding = Arc::new(Holding::over(Memory::holding(all), vec![KindId::of::<Page>()]));
    let mut harness = running(Arc::clone(&holding), roomy())?;

    let (at_head, head) = entries(&mut harness, Seq::new(3), 8)?;
    assert_eq!(head, Seq::new(3));
    assert!(at_head.is_empty());
    assert_eq!(holding.count(), 0, "at-head reads answer inline even when tail cache is empty");

    let journal = harness.root::<Journal>();
    let cold_ask = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 8 })?;
    harness.settle();
    assert_eq!(holding.count(), 1, "cold historical read dispatches a Page job");
    holding.let_go_first();
    let Answered::Yes(EntriesRead::Read { entries: cold_bytes, head }) = harness.answer(cold_ask)? else {
        panic!("cold read answers after Page completes");
    };
    let cold = from_bytes::<Vec<Entry>>(harness.read(&cold_bytes).unwrap_or_default(), &mut Budget::new(1 << 20))?;
    assert_eq!(head, Seq::new(3));
    assert_eq!(cold.iter().map(|entry| entry.seq.value()).collect::<Vec<_>>(), [1, 2, 3]);

    // Appending entry 4 warms [4..=4]: live read from 3 hits cache, older read from 2 falls back to Page.
    assert!(matches!(append(&mut harness, Seq::new(3), &counted(4, Cause::Seed))?, Appended::Committed { .. }));
    let (live, head) = entries(&mut harness, Seq::new(3), 8)?;
    assert_eq!(head, Seq::new(4));
    assert_eq!(live.iter().map(|entry| entry.seq.value()).collect::<Vec<_>>(), [4]);
    assert_eq!(holding.count(), 0, "newly committed entry is served from tail cache");

    let older_ask = harness.ask(journal, &ReadEntries { since: Seq::new(2), limit: 8 })?;
    harness.settle();
    assert_eq!(holding.count(), 1, "read predating the cached window falls back to Page");
    holding.let_go_first();
    let Answered::Yes(EntriesRead::Read { entries: older_bytes, head }) = harness.answer(older_ask)? else {
        panic!("older read answers after Page completes");
    };
    let older = from_bytes::<Vec<Entry>>(harness.read(&older_bytes).unwrap_or_default(), &mut Budget::new(1 << 20))?;
    assert_eq!(head, Seq::new(4));
    assert_eq!(older.iter().map(|entry| entry.seq.value()).collect::<Vec<_>>(), [3, 4]);

    Ok(())
}
