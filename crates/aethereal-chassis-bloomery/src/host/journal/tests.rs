//! The vault itself, asked as the journal's jobs ask it, outside any engine (ADR-0063).
#![allow(clippy::disallowed_methods, reason = "a test makes and reads back its directory, outside the engine")]

use super::*;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Decision, ErasedRef, Found, Ref, StoredStat, Text, Unkept};
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{KIND_PREFIX_BYTES, Kind, Plain, text, to_bytes};
use std::error::Error;
use std::fs;

#[test]
fn a_read_before_the_vault_opens_is_refused_and_makes_nothing() {
    // Catches a read asked before the vault opens that makes the journal's directory, or is never answered, and a
    // reader that keeps the refusal it met before the writer opened, so it never reads once the journal is open.
    let scratch = Scratch::new("unopened");
    let root = scratch.path("journal");
    let settings = JournalSettings { root: root.display().to_string(), ..JournalSettings::default() };
    let vault = JournalDirectory::new(&settings);

    let early = pollster::block_on(vault.read_entries(Seq::ZERO, 8)).map(|page| page.head);
    let made_early = root.exists();
    let opened = pollster::block_on(vault.open());
    let read = pollster::block_on(vault.read_entries(Seq::ZERO, 8)).map(|page| (page.entries, page.head));
    drop(vault);

    assert_eq!(early, Err(Unkept));
    assert!(!made_early, "nothing is made before the vault opens");
    assert_eq!(opened, Ok(Seq::ZERO));
    assert_eq!(read, Ok((Vec::new(), Seq::ZERO)));
}

/// An artifact citing a blob and texts, typed, and one erased reference.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.native_vault.shelf")]
struct Shelf {
    blob: Ref<Blob>,
    notes: Vec<Ref<Text>>,
    erased: ErasedRef,
}

/// An artifact citing a shelf, which cites in turn, and a blob.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.native_vault.library")]
struct Library {
    shelf: Ref<Shelf>,
    blob: Ref<Blob>,
}

/// A graph two hops deep, a library citing a shelf citing blobs and texts, appended in one batch with one event: the
/// shelf staged erased, from its bytes, schema, and citations, and the library from its Rust type.
struct Graph {
    batch: Batch,
    library: ErasedRef,
    shelf: ErasedRef,
    leaf: ErasedRef,
    library_cites: Vec<ErasedRef>,
    shelf_cites: Vec<ErasedRef>,
}

impl Graph {
    fn new() -> Result<Self, Box<dyn Error>> {
        let mut batch = Batch::new();
        let blob = batch.stage(&Blob(vec![1, 2, 3]))?;
        let other = batch.stage(&Blob(vec![4]))?;
        let notes = vec![batch.stage(&Text(text!("b")))?, batch.stage(&Text(text!("a")))?];
        let shelf_cites = vec![blob.erase(), notes[0].erase(), notes[1].erase(), other.erase()];
        let shelf = to_bytes(&Shelf { blob, notes, erased: other.erase() })?;
        let shelf = batch.stage_erased(KindSchema::of::<Shelf>(), shelf, shelf_cites.clone())?;
        let typed = shelf.typed::<Shelf>().ok_or("the shelf is staged as its kind")?;
        let library = batch.stage(&Library { shelf: typed, blob: other })?;
        batch.event(&Blob(vec![0]), Cause::Seed)?;

        Ok(Self {
            batch,
            library: library.erase(),
            shelf,
            leaf: blob.erase(),
            library_cites: vec![shelf, other.erase()],
            shelf_cites,
        })
    }
}

/// What `vault` appends of `batch` after `expect_head`.
fn append(vault: &JournalDirectory, expect_head: Seq, batch: Batch) -> Result<Decision, Unkept> {
    let (artifacts, events, schemas) = batch.into_parts();
    pollster::block_on(vault.append(expect_head, 0, events, artifacts, schemas))
}

/// What `vault` reads of what the artifact `reference` names cites.
fn cites(vault: &JournalDirectory, reference: ErasedRef) -> Result<Found<Vec<ErasedRef>>, Unkept> {
    pollster::block_on(vault.read_artifact_citations(reference.digest()))
}

#[test]
fn an_artifact_graph_cites_in_order_after_the_vault_reopens() -> Result<(), Box<dyn Error>> {
    // Catches citations not written to disk with their artifact, read back out of their order or as another
    // artifact's, a staged leaf read as missing rather than citing nothing, and an unknown digest read as citing
    // nothing.
    let scratch = Scratch::new("citations");
    let root = scratch.path("journal");
    let settings = JournalSettings { root: root.display().to_string(), ..JournalSettings::default() };
    let graph = Graph::new()?;
    let text = to_bytes(&Text(text!("staged")))?;
    let (library, shelf, leaf) = (graph.library, graph.shelf, graph.leaf);

    let vault = JournalDirectory::new(&settings);
    let opened = pollster::block_on(vault.open());
    let appended = append(&vault, Seq::ZERO, graph.batch);
    let staged = pollster::block_on(vault.stage(KindSchema::of::<Text>(), text, 0));
    drop(vault);
    let vault = JournalDirectory::new(&settings);
    let reopened = pollster::block_on(vault.open());
    let read = [cites(&vault, library), cites(&vault, shelf), cites(&vault, leaf)];
    let staged_read = staged.map(|kept| pollster::block_on(vault.read_artifact_citations(kept.digest)));
    let unknown = pollster::block_on(vault.read_artifact_citations(Digest::of(b"never")));
    drop(vault);

    assert_eq!(opened, Ok(Seq::ZERO));
    assert_eq!(appended, Ok(Decision::Committed { first: Seq::new(1), head: Seq::new(1) }));
    assert_eq!(reopened, Ok(Seq::new(1)));
    assert_eq!(
        read,
        [Ok(Found::Found(graph.library_cites)), Ok(Found::Found(graph.shelf_cites)), Ok(Found::Found(Vec::new()))]
    );
    assert_eq!(staged_read, Ok(Ok(Found::Found(Vec::new()))));
    assert_eq!(unknown, Ok(Found::Missing));

    Ok(())
}

#[test]
fn an_artifact_appended_again_keeps_its_citations_once() -> Result<(), Box<dyn Error>> {
    // Catches a second append of an artifact already kept that writes its citations again, refused by their key so
    // the append fails, or kept doubled so they read back twice.
    let scratch = Scratch::new("citations-again");
    let root = scratch.path("journal");
    let settings = JournalSettings { root: root.display().to_string(), ..JournalSettings::default() };
    let (first, again) = (Graph::new()?, Graph::new()?);

    let vault = JournalDirectory::new(&settings);
    let opened = pollster::block_on(vault.open());
    let appended = [append(&vault, Seq::ZERO, first.batch), append(&vault, Seq::new(1), again.batch)];
    let read = [cites(&vault, first.library), cites(&vault, first.shelf)];
    drop(vault);

    assert_eq!(opened, Ok(Seq::ZERO));
    assert_eq!(
        appended,
        [
            Ok(Decision::Committed { first: Seq::new(1), head: Seq::new(1) }),
            Ok(Decision::Committed { first: Seq::new(2), head: Seq::new(2) })
        ]
    );
    assert_eq!(read, [Ok(Found::Found(first.library_cites)), Ok(Found::Found(first.shelf_cites))]);

    Ok(())
}

#[test]
fn read_artifacts_returns_inline_file_and_missing_in_order() -> Result<(), Box<dyn Error>> {
    // Catches a batched vault read that drops out-of-line blob files, reorders results, or fails the whole batch when
    // one digest is missing.
    let scratch = Scratch::new("read-artifacts-batch");
    let root = scratch.path("journal");
    let settings = JournalSettings { root: root.display().to_string(), ..JournalSettings::default() };

    let small_payload = to_bytes(&Text(text!("small-inline")))?;
    let large_payload = to_bytes(&Blob(vec![0xAB; 32 * 1024]))?;
    let vault = JournalDirectory::new(&settings);
    assert_eq!(pollster::block_on(vault.open()), Ok(Seq::ZERO));
    let Ok(small) = pollster::block_on(vault.stage(KindSchema::of::<Text>(), small_payload, 0)) else {
        panic!("small artifact stages");
    };
    let Ok(large) = pollster::block_on(vault.stage(KindSchema::of::<Blob>(), large_payload, 0)) else {
        panic!("large artifact stages");
    };
    let missing = Digest::of(b"never-staged");

    let Ok(batch) = pollster::block_on(vault.read_artifacts(vec![large.digest, missing, small.digest])) else {
        panic!("batched read succeeds");
    };
    drop(vault);

    assert_eq!(batch.len(), 3);
    assert!(matches!(&batch[0], Found::Found(stored) if stored.kind_id == KindId::of::<Blob>()));
    assert!(matches!(&batch[1], Found::Missing));
    assert!(matches!(&batch[2], Found::Found(stored) if stored.kind_id == KindId::of::<Text>()));

    Ok(())
}

#[test]
fn artifacts_are_stated_from_their_records_with_no_blob_on_disk() -> Result<(), Box<dyn Error>> {
    // Catches a stat that opens an artifact's file, says its payload's size for its framed one or a time that is not
    // the first it was kept at, or answers a batch out of order or failed by a digest not kept.
    let scratch = Scratch::new("stat-artifacts");
    let root = scratch.path("journal");
    let settings = JournalSettings { root: root.display().to_string(), ..JournalSettings::default() };
    let small_payload = to_bytes(&Text(text!("small-inline")))?;
    let large_payload = to_bytes(&Blob(vec![0xAB; 32 << 10]))?;
    let small_stat = StoredStat {
        kind_key: Text::KEY,
        kind_id: KindId::of::<Text>(),
        framed_bytes: (KIND_PREFIX_BYTES + small_payload.len()) as u64,
        recorded_at_millis: 1_000,
    };
    let large_stat = StoredStat {
        kind_key: Blob::KEY,
        kind_id: KindId::of::<Blob>(),
        framed_bytes: (KIND_PREFIX_BYTES + large_payload.len()) as u64,
        recorded_at_millis: 2_000,
    };

    let vault = JournalDirectory::new(&settings);
    assert_eq!(pollster::block_on(vault.open()), Ok(Seq::ZERO));
    let stage = |schema, payload, recorded_at_millis| {
        pollster::block_on(vault.stage(schema, payload, recorded_at_millis)).map_err(|_| "the artifact stages")
    };
    let small = stage(KindSchema::of::<Text>(), small_payload, 1_000)?.digest;
    let large = stage(KindSchema::of::<Blob>(), large_payload.clone(), 2_000)?.digest;
    assert!(!stage(KindSchema::of::<Blob>(), large_payload, 3_000)?.fresh);
    let missing = Digest::of(b"never-staged");

    fs::remove_dir_all(root.join("blobs"))?;
    let read = pollster::block_on(vault.read_artifact(large));
    let one = pollster::block_on(vault.stat_artifact(large));
    let none = pollster::block_on(vault.stat_artifact(missing));
    let many = pollster::block_on(vault.stat_artifacts(vec![large, missing, small]));
    drop(vault);

    // A file that is gone reads as no bytes, which the journal's job answers corrupt.
    assert!(
        matches!(read, Ok(Found::Found(stored)) if stored.framed.is_empty()),
        "the large artifact's bytes are gone"
    );
    assert_eq!(one, Ok(Found::Found(large_stat)));
    assert_eq!(none, Ok(Found::Missing));
    assert_eq!(many, Ok(vec![Found::Found(large_stat), Found::Missing, Found::Found(small_stat)]));

    Ok(())
}

#[test]
fn sqlite_vault_read_stats_reports_counts_heads_blobs_and_owner_attribution() -> Result<(), Box<dyn Error>> {
    // Catches drift in SQLite storage stats queries: entry count, head count deduplication across HeadMoved moves,
    // inline vs out-of-line blob bytes, and citing-owner kind attribution for raw `Blob` artifacts.
    use aethereal_bloomery_journal::{Head, Symbol};

    let scratch = Scratch::new("stats");
    let root = scratch.path("journal");
    let settings = JournalSettings { root: root.display().to_string(), ..JournalSettings::default() };
    let vault = JournalDirectory::new(&settings);
    assert_eq!(pollster::block_on(vault.open()), Ok(Seq::ZERO));

    let mut batch = Batch::new();
    let small_blob = batch.stage(&Blob(vec![7; 64]))?;
    let large_blob = batch.stage(&Blob(vec![9; 16 << 10]))?;
    let note = batch.stage(&Text(text!("notes")))?;
    let shelf = batch.stage(&Shelf { blob: large_blob, notes: vec![note], erased: small_blob.erase() })?;

    let main_head = Head::<Shelf>::new(Symbol::new("engine/main"));
    let branch_head = Head::<Text>::new(Symbol::new("project/1"));
    batch.event(&main_head.move_to(shelf).into_event(), Cause::Seed)?;
    batch.event(&main_head.move_to(shelf).into_event(), Cause::Seed)?;
    batch.event(&branch_head.move_to(note).into_event(), Cause::Seed)?;

    let decision = append(&vault, Seq::ZERO, batch).map_err(|_| "append failed")?;
    assert!(matches!(decision, Decision::Committed { first, head } if first == Seq::new(1) && head == Seq::new(3)));

    let stats = pollster::block_on(vault.read_stats()).map_err(|_| "read_stats failed")?;
    drop(vault);

    assert_eq!(stats.entry_count, 3);
    assert_eq!(stats.head_seq, 3);
    assert_eq!(stats.head_count, 2, "repeated moves on engine/main deduplicate to 2 distinct heads");
    assert!(stats.schema_count >= 4, "expected Blob, Text, Shelf, and HeadMoved schemas");
    assert_eq!(stats.artifact_count, 4);
    assert!(stats.artifact_bytes > (16 << 10));
    assert!(stats.inline_artifact_bytes > 0, "small artifacts stay inline in artifact_blobs");
    assert!(stats.database_bytes > 0, "journal.sqlite must report non-zero on-disk bytes");
    assert_eq!(stats.blob_dir_file_count, 1, "one >8 KiB blob spilled into blobs/");
    assert!(stats.blob_dir_bytes > (16 << 10), "spilled blob bytes accounted on disk");

    let shelf_bucket = stats
        .artifact_kinds
        .iter()
        .find(|kind| kind.kind_name.as_str() == "test.native_vault.shelf")
        .expect("Shelf and blobs cited by Shelf must appear in artifact_kinds");
    assert_eq!(shelf_bucket.count, 3, "Shelf plus its 2 cited Blobs are attributed to Shelf");
    assert!(shelf_bucket.bytes > (16 << 10));

    Ok(())
}
