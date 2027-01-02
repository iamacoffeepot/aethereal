//! Direct Bloomery storage and journal statistics root ([`Storage`]) wired directly to [`Journal`] and an
//! off-thread blocking folder scanner (`StorageScanner`) without `StageBus` or `Journal::Listen`.

#[cfg(feature = "host")]
mod host;
#[cfg(feature = "host")]
mod scan;

#[cfg(feature = "host")]
pub use host::{StorageScanner, StorageScannerConfig, StorageSettings, build_storage_snapshot};
#[cfg(feature = "host")]
pub use scan::scan_locations;

use aethereal_actor::{ActorRef, Speaks, Subscribers, Top, actor};
use aethereal_bloomery_journal::{ArtifactKindStats, VaultStats};
use aethereal_data::{Bound, Plain, Str};
use alloc::boxed::Box;
use alloc::vec::Vec;

#[cfg(feature = "host")]
use aethereal_actor::{Answered, Beginning, Ended, Fault, Turn};
#[cfg(feature = "host")]
use aethereal_bloomery_journal::{Journal, StatsRead};

/// Which Bloomery folder or asset bundle one [`StorageLocationStat`] describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.ops.storage_location_kind")]
pub enum StorageLocationKind {
    JournalRoot,
    WasiCache,
    ReactorsCache,
    SabiAssets,
}

impl StorageLocationKind {
    /// Human-readable display label shown in `Settings -> Storage`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::JournalRoot => "Journal Root",
            Self::WasiCache => "WASI Module Cache",
            Self::ReactorsCache => "Reactors Cache",
            Self::SabiAssets => "Sabi Assets",
        }
    }
}

/// Configuration and disk presence status of one Bloomery folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage_location_status")]
pub enum StorageLocationStatus {
    /// Path is configured and exists on disk.
    #[default]
    Present,
    /// Path is configured, but nothing has been written there yet.
    NotYetCreated,
    /// Location shares the exact same cache directory as [`StorageLocationKind::WasiCache`] (avoiding double-counting).
    SharedWithWasi,
    /// Location is disabled or running in-memory (`""` / unconfigured).
    Disabled,
}

/// One Bloomery folder or bundle entry reported in [`StorageSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage_location_stat")]
pub struct StorageLocationStat {
    pub kind: StorageLocationKind,
    pub status: StorageLocationStatus,
    /// Resolved path on disk (empty when disabled/in-memory).
    pub path: Str,
    /// File count observed beneath this location.
    pub file_count: u64,
    /// Total on-disk bytes beneath this location (`database_bytes + blob_dir_bytes` for `JournalRoot`).
    pub bytes: u64,
    /// For `JournalRoot`: `journal.sqlite` + WAL/SHM/lock bytes (`0` for other locations).
    pub database_bytes: u64,
    /// For `JournalRoot`: out-of-line `blobs/` directory bytes (`0` for other locations).
    pub blob_dir_bytes: u64,
}

/// High-level functional category for journal artifacts/blobs shown in `Settings -> Storage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.ops.blob_category")]
pub enum BlobCategory {
    SourceTreesAndFiles,
    CompiledWasmBuilds,
    VisualArtifacts,
    Audio,
    Other,
}

impl BlobCategory {
    /// Human-readable label shown in the Blob Breakdown card.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SourceTreesAndFiles => "Source Trees & Files",
            Self::CompiledWasmBuilds => "Compiled Wasm Builds",
            Self::VisualArtifacts => "Visual Artifacts",
            Self::Audio => "Audio",
            Self::Other => "Other",
        }
    }
}

/// One category aggregate in the journal blob breakdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.blob_category_stat")]
pub struct BlobCategoryStat {
    pub category: BlobCategory,
    pub count: u64,
    pub bytes: u64,
}

/// Journal log, head, schema, and blob breakdown statistics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.journal_storage_stats")]
pub struct JournalStorageStats {
    pub entry_count: u64,
    pub head_seq: u64,
    pub head_count: u32,
    pub schema_count: u32,
    pub blob_count: u64,
    pub blob_bytes: u64,
    pub inline_blob_bytes: u64,
    pub blob_categories: Vec<BlobCategoryStat>,
}

/// Read-only storage and journal usage snapshot pushed directly from [`Storage`] to subscribed UIs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage_snapshot")]
pub struct StorageSnapshot {
    /// Whether the host has delivered at least one live storage stats measurement.
    pub loaded: bool,
    /// Monotonic refresh counter incremented on each completed measurement.
    pub revision: u64,
    /// Unique on-disk footprint across all Bloomery storage locations in bytes.
    pub total_bytes: u64,
    /// Per-location paths, file counts, and byte totals.
    pub locations: Vec<StorageLocationStat>,
    /// Journal entry, head, schema, and blob statistics.
    pub journal: JournalStorageStats,
}

/// Subscribes the sender to [`StorageSnapshot`] deliveries from [`Storage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.subscribe_storage")]
pub struct SubscribeStorage;

/// Unsubscribes the sender from [`StorageSnapshot`] deliveries on [`Storage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.unsubscribe_storage")]
pub struct UnsubscribeStorage;

/// Requests an on-demand off-thread scan of Bloomery storage folders and `Journal::ReadStats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.refresh_storage")]
pub struct RefreshStorage;

/// Configured Bloomery paths inspected by [`Storage`] and its blocking scanner.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.scan_storage_locations")]
pub struct ScanStorageLocations {
    pub journal_root: Str,
    pub wasi_cache_dir: Str,
    pub reactors_cache_dir: Str,
    pub sabi_toolchain_dir: Str,
    pub sabi_programs_dir: Str,
    pub sabi_sysroot_bundle: Str,
    pub sabi_libraries_bundle: Str,
}

/// Measured on-disk folder totals returned by the off-thread blocking folder scanner.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage_locations_scanned")]
pub struct StorageLocationsScanned {
    pub journal_root_path: Str,
    pub journal_exists: bool,
    pub journal_extra_files: u64,
    pub wasi: StorageLocationStat,
    pub reactors: StorageLocationStat,
    pub sabi: StorageLocationStat,
}

impl Default for StorageLocationsScanned {
    fn default() -> Self {
        Self {
            journal_root_path: Str::empty(),
            journal_exists: false,
            journal_extra_files: 0,
            wasi: disabled_location(StorageLocationKind::WasiCache),
            reactors: disabled_location(StorageLocationKind::ReactorsCache),
            sabi: disabled_location(StorageLocationKind::SabiAssets),
        }
    }
}

/// Constructs a disabled zero-byte [`StorageLocationStat`] placeholder for `kind`.
#[must_use]
pub const fn disabled_location(kind: StorageLocationKind) -> StorageLocationStat {
    StorageLocationStat {
        kind,
        status: StorageLocationStatus::Disabled,
        path: Str::empty(),
        file_count: 0,
        bytes: 0,
        database_bytes: 0,
        blob_dir_bytes: 0,
    }
}

/// Actor startup configuration for [`Storage`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage.config")]
pub struct StorageConfig {
    pub locations: ScanStorageLocations,
}

/// Ask context for `Journal::ReadStats` sent by [`Storage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.reading_journal_stats")]
pub struct ReadingJournalStats;

/// Ask context for folder scanning sent by [`Storage`] to `StorageScanner`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.scanning_locations")]
pub struct ScanningLocations;

/// Whether another [`RefreshStorage`] arrived while a scan was already in flight.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage.refresh_follow_up")]
enum RefreshFollowUp {
    #[default]
    None,
    Again,
}

/// In-flight state of an asynchronous storage stats refresh (zero `Option<T>` fields).
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage.refresh_phase")]
enum RefreshPhase {
    #[default]
    Idle,
    AwaitingBoth {
        follow_up: RefreshFollowUp,
    },
    AwaitingLocations {
        journal: Box<VaultStats>,
        follow_up: RefreshFollowUp,
    },
    AwaitingJournal {
        locations: Box<StorageLocationsScanned>,
        follow_up: RefreshFollowUp,
    },
}

/// Guest-addressable host root actor collecting read-only disk and journal statistics off the step thread strictly on
/// demand ([`RefreshStorage`]) and pushing [`StorageSnapshot`] directly to subscribers (`path::<Storage>(())`), with
/// zero `StageBus` coupling and zero `Journal::Listen`.
#[aethereal_data::kind(name = "bloomery.ops.storage", erase(without = "host"))]
#[derive(Bound)]
pub struct Storage {
    locations: ScanStorageLocations,
    scanner: ActorRef<StorageScanner>,
    subscribers: Subscribers<(StorageSnapshot,)>,
    phase: RefreshPhase,
    revision: u64,
}

#[cfg(feature = "host")]
impl Storage {
    /// Number of currently attached UI subscribers.
    #[must_use]
    pub fn subscriber_count(&self) -> usize {
        self.subscribers.references().len()
    }

    /// Monotonic refresh revision completed so far (`0` when no scan has run yet).
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }
}

#[actor(parent = Top, depends(Journal), spawns(StorageScanner), run(with = "host"))]
impl Storage {
    fn begin(config: StorageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[tell]
    fn subscribe(
        &mut self,
        _: SubscribeStorage,
        turn: &mut Turn<'_, Self, Speaks<(StorageSnapshot,)>>,
    ) -> Result<(), Fault> {
        self.handle_subscribe(turn);
        Ok(())
    }

    #[tell]
    fn unsubscribe(&mut self, _: UnsubscribeStorage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_unsubscribe(turn);
        Ok(())
    }

    #[tell]
    fn refresh(&mut self, _: RefreshStorage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_refresh(turn)
    }

    #[ended]
    fn subscriber_ended(&mut self, ended: Ended) {
        self.handle_subscriber_ended(&ended);
    }

    #[answer]
    fn on_journal_stats(
        &mut self,
        answered: (Answered<StatsRead>, ReadingJournalStats),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_journal_stats(answered, turn)
    }

    #[answer]
    fn on_locations_scanned(
        &mut self,
        answered: (Answered<StorageLocationsScanned>, ScanningLocations),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_locations_scanned(answered, turn)
    }
}

/// Maps a recorded journal artifact kind name (or citing owner kind name) into its [`BlobCategory`].
#[must_use]
pub fn classify_blob_category(kind_name: &str) -> BlobCategory {
    let lower = kind_name.to_ascii_lowercase();
    if lower.starts_with("bloomery.tree.") || lower == "bloomery.journal.text" {
        return BlobCategory::SourceTreesAndFiles;
    }
    if lower.starts_with("bloomery.build.")
        || lower.starts_with("bloomery.program.")
        || lower.starts_with("bloomery.reactor.")
        || lower.starts_with("bloomery.release.")
    {
        return BlobCategory::CompiledWasmBuilds;
    }
    if lower.contains("audio") || lower.contains("sound") || lower.contains("wav") {
        return BlobCategory::Audio;
    }
    if lower.starts_with("ichor.")
        || lower.contains("visual")
        || lower.contains("screenshot")
        || lower.contains("capture")
        || lower.contains("image")
        || lower.contains("frame")
    {
        return BlobCategory::VisualArtifacts;
    }

    BlobCategory::Other
}

/// Aggregates per-kind journal artifact stats into typed [`BlobCategoryStat`] rows sorted descending by bytes.
#[must_use]
pub fn summarize_blob_categories(kinds: &[ArtifactKindStats]) -> Vec<BlobCategoryStat> {
    let mut totals = [
        (BlobCategory::SourceTreesAndFiles, 0_u64, 0_u64),
        (BlobCategory::CompiledWasmBuilds, 0_u64, 0_u64),
        (BlobCategory::VisualArtifacts, 0_u64, 0_u64),
        (BlobCategory::Audio, 0_u64, 0_u64),
        (BlobCategory::Other, 0_u64, 0_u64),
    ];

    for kind in kinds {
        let idx = match classify_blob_category(kind.kind_name.as_str()) {
            BlobCategory::SourceTreesAndFiles => 0,
            BlobCategory::CompiledWasmBuilds => 1,
            BlobCategory::VisualArtifacts => 2,
            BlobCategory::Audio => 3,
            BlobCategory::Other => 4,
        };
        totals[idx].1 = totals[idx].1.saturating_add(kind.count);
        totals[idx].2 = totals[idx].2.saturating_add(kind.bytes);
    }

    let mut categories: Vec<BlobCategoryStat> = totals
        .into_iter()
        .filter(|(_, count, bytes)| *count > 0 || *bytes > 0)
        .map(|(category, count, bytes)| BlobCategoryStat { category, count, bytes })
        .collect();
    categories.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.category.cmp(&b.category)));

    categories
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::KindId;
    use alloc::vec;

    #[test]
    fn summarize_blob_categories_groups_kinds_and_sorts_by_bytes_descending() {
        // Catches misclassified Bloomery artifact kinds or unsorted blob breakdown rows.
        let input = vec![
            ArtifactKindStats { kind_name: Str::from_static("bloomery.tree.tree"), count: 12, bytes: 4_000 },
            ArtifactKindStats { kind_name: Str::from_static("bloomery.journal.text"), count: 3, bytes: 1_000 },
            ArtifactKindStats { kind_name: Str::from_static("bloomery.build.completed"), count: 2, bytes: 90_000 },
            ArtifactKindStats { kind_name: Str::from_static("bloomery.swarm.visual_round"), count: 4, bytes: 32_000 },
            ArtifactKindStats { kind_name: Str::from_static("bloomery.review.audio_clip"), count: 1, bytes: 18_000 },
            ArtifactKindStats { kind_name: Str::from_static("bloomery.journal.blob"), count: 2, bytes: 500 },
        ];

        let summary = summarize_blob_categories(&input);
        assert_eq!(summary.len(), 5);
        assert_eq!(
            summary[0],
            BlobCategoryStat { category: BlobCategory::CompiledWasmBuilds, count: 2, bytes: 90_000 }
        );
        assert_eq!(summary[1], BlobCategoryStat { category: BlobCategory::VisualArtifacts, count: 4, bytes: 32_000 });
        assert_eq!(summary[2], BlobCategoryStat { category: BlobCategory::Audio, count: 1, bytes: 18_000 });
        assert_eq!(
            summary[3],
            BlobCategoryStat { category: BlobCategory::SourceTreesAndFiles, count: 15, bytes: 5_000 }
        );
        assert_eq!(summary[4], BlobCategoryStat { category: BlobCategory::Other, count: 2, bytes: 500 });
    }

    #[test]
    fn storage_kind_is_identical_with_and_without_host() {
        // Tripwire: catches a feature-gated field drifting `Storage` or `StorageConfig` KindId between host and guest
        // builds.
        let actor_id = u64::from_le_bytes(KindId::of::<Storage>().plain_bytes());
        let config_id = u64::from_le_bytes(KindId::of::<StorageConfig>().plain_bytes());
        assert_eq!(actor_id, 0x4bcc_f6f8_aa9b_d49e);
        assert_eq!(config_id, 0x5b1e_3086_1417_5bc1);
    }
}
