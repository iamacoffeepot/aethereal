//! Unit and actor integration tests for [`StorageBridge`] and off-thread folder scanning.
#![allow(clippy::disallowed_methods, reason = "tests stage temporary directories to verify storage byte accounting")]

use super::*;
use aethereal_actor::Answered;
use aethereal_bloomery_journal::{Append, Batch, Blob, Cause, Head, Seq, Symbol, Text};
use aethereal_bloomery_stage::{BlobCategory, ReadStageSnapshot, StageBusCommand};
use aethereal_chassis_headless::Headless;
use aethereal_data::{text, to_bytes};
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Harness, Unheard};
use std::{env, fs, process};

#[test]
fn scan_locations_avoids_double_counting_nested_caches_and_shared_cache_dirs() {
    // Catches double-counting when WASI/Reactors caches live beneath `sabi.programs_dir` or when both caches share one
    // directory path (Bloomery's default).
    let base = env::temp_dir().join(format!("aethereal-storage-scan-{}", process::id()));
    let _ = fs::remove_dir_all(&base);
    let journal_dir = base.join("journal");
    let sabi_dir = base.join("sabi");
    let wasi_dir = sabi_dir.join("cwasm-cache");
    let reactors_dir = sabi_dir.join("reactors-cache");
    fs::create_dir_all(&journal_dir).expect("journal dir");
    fs::create_dir_all(&wasi_dir).expect("wasi dir");
    fs::create_dir_all(&reactors_dir).expect("reactors dir");

    fs::write(sabi_dir.join("analyse.wasm"), vec![1_u8; 2_000]).expect("sabi wasm");
    fs::write(sabi_dir.join("sysroot.bundle"), vec![2_u8; 3_000]).expect("sysroot bundle");
    fs::write(wasi_dir.join("mod.cwasm"), vec![3_u8; 5_000]).expect("wasi cwasm");
    fs::write(reactors_dir.join("view.cwasm"), vec![4_u8; 7_000]).expect("reactors cwasm");

    let req = ScanStorageLocations {
        journal_root: Str::copy_str(&journal_dir.to_string_lossy()),
        wasi_cache_dir: Str::copy_str(&wasi_dir.to_string_lossy()),
        reactors_cache_dir: Str::copy_str(&reactors_dir.to_string_lossy()),
        sabi_toolchain_dir: Str::empty(),
        sabi_programs_dir: Str::copy_str(&sabi_dir.to_string_lossy()),
        sabi_sysroot_bundle: Str::copy_str(&sabi_dir.join("sysroot.bundle").to_string_lossy()),
        sabi_libraries_bundle: Str::empty(),
    };
    let scanned = scan_locations(&req);
    assert_eq!(scanned.wasi.bytes, 5_000);
    assert_eq!(scanned.wasi.file_count, 1);
    assert_eq!(scanned.reactors.bytes, 7_000);
    assert_eq!(scanned.reactors.status, StorageLocationStatus::Present);
    assert_eq!(
        scanned.sabi.bytes, 5_000,
        "Sabi must exclude nested cwasm-cache/reactors-cache and not double-count sysroot.bundle"
    );
    assert_eq!(scanned.sabi.file_count, 2);

    let shared_req = ScanStorageLocations { reactors_cache_dir: req.wasi_cache_dir.clone(), ..req };
    let shared_scanned = scan_locations(&shared_req);
    assert_eq!(shared_scanned.reactors.status, StorageLocationStatus::SharedWithWasi);
    let snapshot = build_storage_snapshot(1, &VaultStats::default(), shared_scanned);
    assert_eq!(
        snapshot.total_bytes,
        12_000 + 5_000,
        "shared WASI/Reactors cache dir must be counted once in total_bytes (not 22_000)"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn storage_bridge_answers_refresh_command_and_publishes_snapshot_to_stage_bus() -> Result<(), Unheard> {
    // Catches broken StageBusCommand::RefreshStorageStats -> StorageBridge -> Journal::ReadStats + StorageScanner ->
    // StageStorageSync -> StageHubSnapshot.storage round-trip.
    let base = env::temp_dir().join(format!("aethereal-storage-bridge-{}", process::id()));
    let _ = fs::remove_dir_all(&base);
    let wasi_dir = base.join("wasi");
    fs::create_dir_all(&wasi_dir).expect("wasi dir");
    fs::write(wasi_dir.join("cached.cwasm"), vec![42_u8; 4_096]).expect("write cwasm");

    let journal_root = base.join("journal").to_string_lossy().into_owned();
    let settings = StorageBridgeSettings {
        journal_root: journal_root.clone(),
        wasi_cache_dir: wasi_dir.to_string_lossy().into_owned(),
        reactors_cache_dir: String::new(),
        sabi_toolchain_dir: String::new(),
        sabi_programs_dir: String::new(),
        sabi_sysroot_bundle: String::new(),
        sabi_libraries_bundle: String::new(),
    };
    let journal_settings = JournalSettings { root: journal_root, ..JournalSettings::default() };

    let program = Headless::program()
        .root_by::<crate::host::NativeJournal>(journal_settings)
        .root::<StageBus>()
        .root_with::<StorageBridge>(settings);
    let mut harness = Harness::of(program)?;
    let journal = harness.root::<Journal>();
    let bus = harness.root::<StageBus>();
    harness.settle();

    let mut batch = Batch::new();
    let note = batch.stage(&Text(text!("hello storage")))?;
    let _blob = batch.stage(&Blob(vec![1_u8; 12 << 10]))?;
    let head_moved = Head::<Text>::new(Symbol::new("engine/main")).move_to(note).into_event();
    batch.event(&head_moved, Cause::Seed)?;
    batch.event(&Blob(vec![0]), Cause::Seed)?;
    let raw_batch = to_bytes(&batch).expect("batch encodes");
    let batch_blob = harness.put(raw_batch)?;
    let appended = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: batch_blob })?;
    let _ = harness.answer(appended)?;
    harness.settle();

    harness.tell(bus, &StageBusCommand::RefreshStorageStats)?;
    harness.settle_blocking();
    let snapshot = harness.wait_until(|h| {
        h.settle_blocking();
        let asked = h.ask(bus, &ReadStageSnapshot)?;
        let Answered::Yes(snap) = h.answer(asked)? else {
            return Ok(None);
        };
        Ok(snap.storage.loaded.then_some(snap))
    })?;
    let storage = &snapshot.storage;
    assert!(storage.loaded, "StorageBridge must publish loaded=true snapshot");
    assert_eq!(storage.revision, 1);
    assert_eq!(storage.journal.entry_count, 2);
    assert_eq!(storage.journal.head_seq, 2);
    assert_eq!(storage.journal.head_count, 1);
    assert_eq!(storage.journal.blob_count, 2);
    assert!(storage.journal.blob_bytes > 256);
    assert!(storage.journal.blob_categories.iter().any(|cat| cat.category == BlobCategory::SourceTreesAndFiles));
    assert!(
        storage.total_bytes > 4_096 + (12 << 10),
        "total_bytes must include SQLite db, spilled blobs, and WASI cache: {}",
        storage.total_bytes
    );

    let reactors = storage
        .locations
        .iter()
        .find(|loc| loc.kind == StorageLocationKind::ReactorsCache)
        .expect("reactors location present");
    assert_eq!(reactors.status, StorageLocationStatus::Disabled);

    let _ = fs::remove_dir_all(&base);
    Ok(())
}
