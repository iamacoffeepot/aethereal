//! The journal on the native host (ADR-0063, ADR-0036): a real program, the journal's root asked through the harness,
//! and its vault a real directory, a `SQLite` database beside its artifacts' files, worked on threads of its own.
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use aethereal_actor::Answered;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, Causes, EntriesRead, Entry, GetHead, Head, HeadBinding, HeadIs,
    Heads, Journal, JournalSettings, JournalSync, Journaled, KindSchema, ReadArtifact, ReadEntries, ReadSchema, Ref,
    SchemaRead, Seq, Stage, StagePayload, Staged, Symbol, Text,
};
use aethereal_chassis_headless::Headless;
use aethereal_data::{
    Budget, Digest, Encode, FieldBytes, Kind, KindId, NamedFields, NamedSchema, Plain, Schema, framed_digest,
    from_bytes, text, to_bytes,
};
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Harness, Unheard};
use std::path::PathBuf;
use std::{env, fs, process};

/// A kind of one `u32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.native_journal.count")]
struct Count {
    value: u32,
}

/// `Count` under the same name with another layout: the same kind after a field is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.native_journal.count")]
struct CountWide {
    value: u32,
    extra: u32,
}

/// Another kind of one `u32`, which only a refused append writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.native_journal.tally")]
struct Tally {
    value: u32,
}

/// An artifact that cites a blob and texts.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.native_journal.report")]
struct Report {
    blob: Ref<Blob>,
    notes: Vec<Ref<Text>>,
}

/// The head the tests move.
const LATEST: Symbol = Symbol::new("latest");

/// A directory for one test, named for it, removed when dropped: the journal is kept beneath `journal/`.
struct Dir(PathBuf);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-bloomery-journal-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);

        Self(root)
    }

    /// The journal's settings, kept here, within bounds no test reaches.
    fn settings(&self) -> JournalSettings {
        JournalSettings {
            root: self.0.join("journal").display().to_string(),
            most_artifact_bytes: 1 << 16,
            most_batch_events: 64,
            most_read_entries: 64,
            ..JournalSettings::default()
        }
    }

    /// The file of the artifact `digest` names.
    fn blob(&self, digest: Digest) -> PathBuf {
        let hex = digest.to_string();
        self.0.join("journal").join("blobs").join(&hex[..2]).join(hex)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A program holding the journal, kept in `dir`, built and started.
fn journal(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    Harness::of(Headless::program().root_by::<aethereal_chassis_bloomery::host::NativeJournal>(dir.settings()))
}

/// What the journal answers when asked its head: no answer when it did not open.
fn asked_head(harness: &mut Harness<Headless>) -> Result<Answered<HeadIs>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;

    harness.answer(asked)
}

/// The log's head, as the journal answers it.
fn head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let Answered::Yes(HeadIs { head }) = asked_head(harness)? else {
        panic!("the journal answers its head");
    };

    Ok(head)
}

/// What the journal answers an append of `batch` after `expect_head`.
fn append(harness: &mut Harness<Headless>, expect_head: Seq, batch: &Batch) -> Result<Appended, Unheard> {
    let journal = harness.root::<Journal>();
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(appended) = harness.answer(asked)? else {
        panic!("the journal answers every append");
    };

    Ok(appended)
}

/// The entries after `since`, at most `limit`, and the head, as the journal answers them.
fn entries(harness: &mut Harness<Headless>, since: Seq, limit: u32) -> Result<(Vec<Entry>, Seq), Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since, limit })?;
    let Answered::Yes(EntriesRead::Read { entries, head }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

    Ok((from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?, head))
}

/// What the journal answered a read of an artifact: its kind and payload, or why it was not read.
#[derive(Debug, PartialEq, Eq)]
enum Fetched {
    Found { kind_id: KindId, payload: Vec<u8> },
    Missing,
    Corrupt,
    Failed,
}

/// What the journal answers a read of the artifact `digest`.
fn artifact(harness: &mut Harness<Headless>, digest: Digest) -> Result<Fetched, Unheard> {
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

/// What the journal answers a read of the schema of `kind_id`.
fn schema(harness: &mut Harness<Headless>, kind_id: KindId) -> Result<SchemaRead, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadSchema { kind_id })?;
    let Answered::Yes(read) = harness.answer(asked)? else {
        panic!("the journal answers every read of a schema");
    };

    Ok(read)
}

/// What the journal answers a staging of `payload`.
fn stage(harness: &mut Harness<Headless>, payload: StagePayload) -> Result<Staged, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Stage { payload })?;
    let Answered::Yes(staged) = harness.answer(asked)? else {
        panic!("the journal answers every staging");
    };

    Ok(staged)
}

/// A reference to the artifact of the kind `K` that `digest` names, whatever is kept there.
fn reference<K: Kind>(digest: Digest) -> Ref<K> {
    let Ok(reference) = from_bytes::<Ref<K>>(&digest.bytes(), &mut Budget::new(64)) else {
        panic!("a reference is its digest's bytes");
    };

    reference
}

/// A batch of one blob of `bytes`, a report citing it and a text, and a move of the head `LATEST` to the report,
/// seeded: the report and blob it cites returned beside it.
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

/// A batch of one event, `value`, caused by `cause`.
fn event<K: Kind + Encode<Journaled>>(value: &K, cause: Cause) -> Batch {
    let mut batch = Batch::new();
    assert_eq!(batch.event(value, cause), Ok(()));
    batch
}

/// A batch of one event, a report of `blob` citing `notes`: what it cites is the test's to choose.
fn citing(blob: Ref<Blob>, notes: Vec<Ref<Text>>) -> Batch {
    event(&Report { blob, notes }, Cause::Seed)
}

/// A batch that stages `value` and moves the head `LATEST` of its kind to it, caused by `cause`.
fn moved_to<K: Kind + Encode<Journaled>>(value: &K, cause: Cause) -> (Batch, Ref<K>) {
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
fn what_is_kept_is_read_back_after_a_restart() -> Result<(), Unheard> {
    // Catches a vault that keeps what it is asked only in memory, or loses on reopening an entry's cause, time, or
    // citations, a staged leaf, an artifact staged inline, or the schema an artifact is read by.
    let dir = Dir::new("restart");
    let mut harness = journal(&dir)?;
    let bytes = harness.put(b"raw".to_vec())?;
    let text = harness.put_utf8(String::from("text"))?;
    let Staged::Stored { reference: staged_blob, fresh: true } = stage(&mut harness, StagePayload::Bytes(bytes))?
    else {
        panic!("the bytes are kept");
    };
    let Staged::Stored { reference: staged_text, fresh: true } = stage(&mut harness, StagePayload::Utf8(text))? else {
        panic!("the text is kept");
    };
    let (batch, report, blob) = reported(b"bytes");
    assert_eq!(append(&mut harness, Seq::ZERO, &batch)?, Appended::Committed { first: Seq::new(1), head: Seq::new(1) });
    assert_eq!(
        append(&mut harness, Seq::new(1), &event(&Count { value: 7 }, Cause::Entry(Seq::new(1))))?,
        Appended::Committed { first: Seq::new(2), head: Seq::new(2) }
    );
    assert_eq!(
        append(&mut harness, Seq::new(1), &event(&Count { value: 8 }, Cause::Seed))?,
        Appended::HeadMoved { actual: Seq::new(2) }
    );
    let (before, _) = entries(&mut harness, Seq::ZERO, 8)?;
    drop(harness);

    let mut harness = journal(&dir)?;
    assert_eq!(head(&mut harness)?, Seq::new(2));
    let (after, at) = entries(&mut harness, Seq::ZERO, 8)?;
    assert_eq!((&after, at), (&before, Seq::new(2)));
    let mut heads = Heads::new();
    let mut causes = Causes::new();
    for entry in &after {
        assert_eq!(heads.apply(entry), Ok(()));
        assert_eq!(causes.apply(entry), Ok(()));
    }
    assert_eq!(heads.get(&Head::<Report>::new(LATEST)), HeadBinding::Current(report));
    let effects: Vec<Seq> = causes.caused_by(Seq::new(1)).iter().map(|caused| caused.seq).collect();
    assert_eq!(effects, [Seq::new(2)]);
    assert_eq!(after[0].citations, [report.erase()]);

    assert_eq!(artifact(&mut harness, staged_blob.digest())?, found(&Blob(b"raw".to_vec())));
    assert_eq!(artifact(&mut harness, staged_text.digest())?, found(&Text(text!("text"))));
    assert_eq!(artifact(&mut harness, blob.digest())?, found(&Blob(b"bytes".to_vec())));
    let notes = framed_digest(Text::KEY, KindId::of::<Text>(), &to_bytes(&Text(text!("notes")))?);
    assert_eq!(
        artifact(&mut harness, report.digest())?,
        found(&Report { blob, notes: vec![reference::<Text>(notes)] })
    );
    assert_eq!(schema(&mut harness, KindId::of::<Report>())?, SchemaRead::Found(KindSchema::of::<Report>()));
    assert_eq!(schema(&mut harness, KindId::of::<Blob>())?, SchemaRead::Found(KindSchema::of::<Blob>()));

    Ok(())
}

#[test]
fn a_second_journal_on_the_directory_is_refused_until_the_first_is_gone() -> Result<(), Unheard> {
    // Catches a lock not taken, or taken and never let go, so two writers append over one log, or a journal never
    // reopens its directory once the one before it stopped.
    let dir = Dir::new("lock");
    let mut first = journal(&dir)?;
    assert_eq!(
        append(&mut first, Seq::ZERO, &event(&Count { value: 1 }, Cause::Seed))?,
        Appended::Committed { first: Seq::new(1), head: Seq::new(1) }
    );

    let mut second = journal(&dir)?;
    assert!(matches!(asked_head(&mut second)?, Answered::No(_)));
    drop(second);
    drop(first);

    let mut third = journal(&dir)?;
    assert_eq!(head(&mut third)?, Seq::new(1));

    Ok(())
}

#[test]
fn a_refused_append_leaves_nothing_on_disk_across_a_restart() -> Result<(), Unheard> {
    // Catches a refusal answered for the wrong reason, or after part of the batch was recorded: an entry, an
    // artifact's record, or a schema of a refused append read back once the journal reopens, or a head moved by one.
    let dir = Dir::new("refused");
    let mut harness = journal(&dir)?;
    let (first, _, kept_blob) = reported(b"kept");
    assert!(matches!(append(&mut harness, Seq::ZERO, &first)?, Appended::Committed { .. }));

    let dangling = reference::<Blob>(Digest::of(b"nowhere"));
    let mistyped = reference::<Text>(kept_blob.digest());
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
        (Seq::new(1), event(&Tally { value: 1 }, Cause::Entry(Seq::ZERO)), Appended::InvalidCause { seq: Seq::ZERO }),
        (
            Seq::new(1),
            event(&Tally { value: 1 }, Cause::Entry(Seq::new(2))),
            Appended::InvalidCause { seq: Seq::new(2) },
        ),
    ];
    for (expect_head, batch, refused) in refusals {
        assert_eq!(append(&mut harness, expect_head, &batch)?, refused);
    }
    drop(harness);

    let mut harness = journal(&dir)?;
    assert_eq!(head(&mut harness)?, Seq::new(1));
    assert_eq!(entries(&mut harness, Seq::ZERO, 8)?.0.len(), 1);
    assert_eq!(artifact(&mut harness, stale_blob.digest())?, Fetched::Missing);
    assert_eq!(artifact(&mut harness, dangling_blob.digest())?, Fetched::Missing);
    assert_eq!(schema(&mut harness, KindId::of::<Tally>())?, SchemaRead::Missing);
    assert_eq!(
        append(&mut harness, Seq::new(1), &event(&Count { value: 2 }, Cause::Entry(Seq::new(1))))?,
        Appended::Committed { first: Seq::new(2), head: Seq::new(2) }
    );

    Ok(())
}

#[test]
fn an_artifact_changed_or_gone_on_disk_is_read_corrupt() -> Result<(), Unheard> {
    // Catches a vault whose bytes are trusted as they are read back, so a byte rotted on disk is read as the
    // artifact, and one whose file vanished from beneath its record is read as missing, as one never kept. Also checks
    // that small artifacts stay inline in SQLite without creating a file under `blobs/`, while artifacts above the
    // inline limit spill to `blobs/`.
    let dir = Dir::new("corrupt");
    let mut harness = journal(&dir)?;
    let (small_batch, small_report, small_blob) = reported(b"bytes");
    assert!(matches!(append(&mut harness, Seq::ZERO, &small_batch)?, Appended::Committed { .. }));
    assert_eq!(artifact(&mut harness, small_blob.digest())?, found(&Blob(b"bytes".to_vec())));
    assert!(!dir.blob(small_blob.digest()).exists(), "small blobs live inline in sqlite");
    assert!(!dir.blob(small_report.digest()).exists(), "small reports live inline in sqlite");

    let large_a = vec![0xabu8; 10 << 10];
    let large_b = vec![0xcdu8; 10 << 10];
    let (batch_a, _, ref_a) = reported(&large_a);
    let (batch_b, _, ref_b) = reported(&large_b);
    assert!(matches!(append(&mut harness, Seq::new(1), &batch_a)?, Appended::Committed { .. }));
    assert!(matches!(append(&mut harness, Seq::new(2), &batch_b)?, Appended::Committed { .. }));
    assert_eq!(artifact(&mut harness, ref_a.digest())?, found(&Blob(large_a)));
    assert_eq!(artifact(&mut harness, ref_b.digest())?, found(&Blob(large_b)));

    let file = dir.blob(ref_a.digest());
    let mut rotted = fs::read(&file).unwrap_or_default();
    let last = rotted.len() - 1;
    rotted[last] ^= 1;
    assert!(fs::write(&file, rotted).is_ok(), "the blob is changed behind the journal");
    assert!(fs::remove_file(dir.blob(ref_b.digest())).is_ok(), "the second blob is removed behind the journal");

    assert_eq!(artifact(&mut harness, ref_a.digest())?, Fetched::Corrupt);
    assert_eq!(artifact(&mut harness, ref_b.digest())?, Fetched::Corrupt);

    Ok(())
}

#[test]
fn the_log_is_read_in_pages_after_a_restart() -> Result<(), Unheard> {
    // Catches a page that starts at `since` rather than after it, runs past its limit, or skips an entry at a page's
    // edge, once the log is read back from disk.
    let dir = Dir::new("pages");
    let mut harness = journal(&dir)?;
    for value in 1..=5 {
        let expect_head = Seq::new(u64::from(value) - 1);
        assert!(matches!(
            append(&mut harness, expect_head, &event(&Count { value }, Cause::Seed))?,
            Appended::Committed { .. }
        ));
    }
    drop(harness);

    let mut harness = journal(&dir)?;
    let mut pages = Vec::new();
    let mut since = Seq::ZERO;
    for _ in 0..4 {
        let (page, head) = entries(&mut harness, since, 2)?;
        since = page.last().map_or(since, |entry| entry.seq);
        pages.push((page.iter().map(|entry| entry.seq.value()).collect::<Vec<_>>(), head));
    }

    let at = Seq::new(5);
    assert_eq!(pages, [(vec![1, 2], at), (vec![3, 4], at), (vec![5], at), (Vec::new(), at)]);

    Ok(())
}

#[test]
fn an_artifact_of_an_old_layout_is_read_by_its_recorded_schema_after_a_restart() -> Result<(), Unheard> {
    // Catches a schema whose name or nodes are not read back from disk as they were kept, so an artifact of a layout
    // its type no longer has is not read by its fields' names once the journal reopens.
    let dir = Dir::new("layout");
    let mut harness = journal(&dir)?;
    let (old, was) = moved_to(&Count { value: 41 }, Cause::Seed);
    assert!(matches!(append(&mut harness, Seq::ZERO, &old)?, Appended::Committed { .. }));
    drop(harness);

    let mut harness = journal(&dir)?;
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
    let upgraded = CountWide { value: from_bytes::<u32>(value, &mut Budget::new(0))?, extra: 0 };
    let (new, now) = moved_to(&upgraded, Cause::Entry(Seq::new(1)));
    assert!(matches!(append(&mut harness, Seq::new(1), &new)?, Appended::Committed { .. }));
    drop(harness);

    let mut harness = journal(&dir)?;
    for entry in entries(&mut harness, heads.cursor(), 8)?.0 {
        assert_eq!(heads.apply(&entry), Ok(()));
    }
    assert_eq!(heads.get(&head), HeadBinding::Current(now));
    assert_eq!(artifact(&mut harness, now.digest())?, found(&CountWide { value: 41, extra: 0 }));
    assert_eq!(schema(&mut harness, KindId::of::<CountWide>())?, SchemaRead::Found(KindSchema::of::<CountWide>()));

    Ok(())
}

#[test]
fn an_inline_artifact_changed_or_deleted_in_sqlite_is_read_corrupt() -> Result<(), Unheard> {
    // Catches an inline `artifact_blobs` row whose bytes are trusted without digest verification, or whose missing row
    // is reported as `Missing` instead of `Corrupt` when the `artifacts` record still exists.
    let dir = Dir::new("inline-corrupt");
    let mut harness = journal(&dir)?;
    let (batch, report, blob) = reported(b"small-inline-bytes");
    assert!(matches!(append(&mut harness, Seq::ZERO, &batch)?, Appended::Committed { .. }));
    assert!(!dir.blob(blob.digest()).exists(), "small blob is kept inline");
    assert!(!dir.blob(report.digest()).exists(), "small report is kept inline");
    drop(harness);

    let connection = rusqlite::Connection::open(dir.0.join("journal").join("journal.sqlite"))
        .expect("journal sqlite opens for tamper check");
    let mut bytes: Vec<u8> = connection
        .query_row("SELECT data FROM artifact_blobs WHERE digest = ?1", [&blob.digest().bytes()[..]], |row| row.get(0))
        .expect("inline blob row exists");
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    connection
        .execute(
            "UPDATE artifact_blobs SET data = ?1 WHERE digest = ?2",
            rusqlite::params![bytes, &blob.digest().bytes()[..]],
        )
        .expect("inline blob row updated");
    connection
        .execute("DELETE FROM artifact_blobs WHERE digest = ?1", [&report.digest().bytes()[..]])
        .expect("inline report row deleted");
    drop(connection);

    let mut harness = journal(&dir)?;
    assert_eq!(artifact(&mut harness, blob.digest())?, Fetched::Corrupt);
    assert_eq!(artifact(&mut harness, report.digest())?, Fetched::Corrupt);

    Ok(())
}

#[test]
fn journal_sync_full_commits_small_and_large_artifacts_and_reopens() -> Result<(), Unheard> {
    // Catches a `JournalSync::Full` configuration that fails to open, skips syncing spilled blobs, or loses entries
    // across reopen.
    let dir = Dir::new("sync-full");
    let mut settings = dir.settings();
    settings.sync = JournalSync::Full;

    let large = vec![0x5au8; 10 << 10];
    let (small_batch, small_report, small_blob) = reported(b"strict-small");
    let (large_batch, large_report, large_blob) = reported(&large);

    let mut harness =
        Harness::of(Headless::program().root_by::<aethereal_chassis_bloomery::host::NativeJournal>(settings.clone()))?;
    assert!(matches!(append(&mut harness, Seq::ZERO, &small_batch)?, Appended::Committed { .. }));
    assert!(matches!(append(&mut harness, Seq::new(1), &large_batch)?, Appended::Committed { .. }));
    assert!(!dir.blob(small_blob.digest()).exists(), "small blob stays inline under Full sync");
    assert!(dir.blob(large_blob.digest()).exists(), "large blob spills to blobs/ under Full sync");
    drop(harness);

    let mut harness =
        Harness::of(Headless::program().root_by::<aethereal_chassis_bloomery::host::NativeJournal>(settings))?;
    assert_eq!(head(&mut harness)?, Seq::new(2));
    assert_eq!(artifact(&mut harness, small_blob.digest())?, found(&Blob(b"strict-small".to_vec())));
    assert_eq!(artifact(&mut harness, large_blob.digest())?, found(&Blob(large)));
    assert!(matches!(artifact(&mut harness, small_report.digest())?, Fetched::Found { .. }));
    assert!(matches!(artifact(&mut harness, large_report.digest())?, Fetched::Found { .. }));

    Ok(())
}
