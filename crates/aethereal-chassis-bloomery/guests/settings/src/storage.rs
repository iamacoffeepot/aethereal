//! `Settings -> Storage` direct `Files::StatUsage` + `Journal::ReadStats` telemetry, view-model projection, and
//! human-readable byte/count formatting.

use crate::Settings;
use crate::styles::StorageBarTone;
use aethereal_actor::{Answered, Beginning, Fault, Turn};
use aethereal_bloomery_desk_ui::settings::SettingsTab;
use aethereal_bloomery_journal::{ArtifactKindStats, ReadStats, StatsRead, VaultStats};
use aethereal_data::{FilePath, Plain, Str, text};
use aethereal_files::{Mount, StatUsage, UsageStat};
use core::mem;

/// Which Bloomery folder or asset prefix one [`StorageLocationStat`] describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.settings.storage_location_kind")]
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

    /// Logical mount/prefix display path shown in the `Bloomery Folders` card.
    #[must_use]
    pub const fn logical_path(self) -> &'static str {
        match self {
            Self::JournalRoot => "save/journal",
            Self::WasiCache => "cache/wasi",
            Self::ReactorsCache => "cache/reactors",
            Self::SabiAssets => "cache/sabi",
        }
    }

    /// The [`StatUsage`] query sent directly to `Files` for this location.
    #[must_use]
    fn stat_usage_request(self) -> StatUsage {
        match self {
            Self::JournalRoot => StatUsage { mount: Mount::save(), prefix: Some(FilePath::new("journal")) },
            Self::WasiCache => StatUsage { mount: Mount::cache(), prefix: Some(FilePath::new("wasi")) },
            Self::ReactorsCache => StatUsage { mount: Mount::cache(), prefix: Some(FilePath::new("reactors")) },
            Self::SabiAssets => StatUsage { mount: Mount::cache(), prefix: Some(FilePath::new("sabi")) },
        }
    }
}

/// Configuration and disk presence status of one Bloomery folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_location_status")]
pub enum StorageLocationStatus {
    /// Location exists and reported file/byte totals.
    #[default]
    Present,
    /// Location is configured, but nothing has been written beneath it yet.
    NotYetCreated,
    /// Location is unavailable, unlisted, or failed to measure.
    Disabled,
}

/// One Bloomery folder entry reported in [`StorageSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_location_stat")]
pub struct StorageLocationStat {
    pub kind: StorageLocationKind,
    pub status: StorageLocationStatus,
    /// Logical mount/prefix path (`save/journal`, `cache/wasi`, ...) or empty when disabled/unavailable.
    pub path: Str,
    /// File count observed beneath this location.
    pub file_count: u64,
    /// Total bytes beneath this location (`database_bytes + blob_dir_bytes` for `JournalRoot`).
    pub bytes: u64,
    /// For `JournalRoot`: `journal.sqlite` + WAL/SHM/lock bytes (`0` for other locations).
    pub database_bytes: u64,
    /// For `JournalRoot`: out-of-line `blobs/` directory bytes (`0` for other locations).
    pub blob_dir_bytes: u64,
}

/// High-level functional category for journal artifacts/blobs shown in `Settings -> Storage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.settings.blob_category")]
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
#[kind(name = "bloomery.settings.blob_category_stat")]
pub struct BlobCategoryStat {
    pub category: BlobCategory,
    pub count: u64,
    pub bytes: u64,
}

/// Journal log, head, schema, and blob breakdown statistics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.journal_storage_stats")]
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

/// Read-only storage and journal usage snapshot assembled directly by `Desk` from `Files::StatUsage` and
/// `Journal::ReadStats`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_snapshot")]
pub struct StorageSnapshot {
    /// Monotonic refresh counter incremented on each completed measurement.
    pub revision: u64,
    /// Total footprint across all measured Bloomery storage locations in bytes.
    pub total_bytes: u64,
    /// Per-location logical paths, file counts, and byte totals.
    pub locations: Vec<StorageLocationStat>,
    /// Journal entry, head, schema, and blob statistics.
    pub journal: JournalStorageStats,
}

/// Whether `Desk` has completed at least one live storage stats measurement.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_telemetry")]
pub enum StorageTelemetry {
    #[default]
    Unloaded,
    Loaded(Box<StorageSnapshot>),
}

impl StorageTelemetry {
    /// Returns the loaded snapshot when available.
    #[must_use]
    pub const fn snapshot(&self) -> Option<&StorageSnapshot> {
        match self {
            Self::Unloaded => None,
            Self::Loaded(snapshot) => Some(snapshot),
        }
    }
}

/// Ask context for [`ReadStats`] sent directly from `Desk` to `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.reading_storage_journal_stats")]
pub struct ReadingStorageJournalStats {
    pub generation: u64,
}

/// Ask context for [`StatUsage`] sent directly from `Desk` to `Files`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.stating_storage_usage")]
pub struct StatingStorageUsage {
    pub generation: u64,
    pub kind: StorageLocationKind,
}

/// Completion slot for one in-flight `Journal::ReadStats` ask.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.journal_stats_slot")]
pub enum JournalStatsSlot {
    #[default]
    Pending,
    Ready(Box<VaultStats>),
}

/// Completion slot for one in-flight `Files::StatUsage` ask.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.usage_stat_slot")]
pub enum UsageStatSlot {
    #[default]
    Pending,
    Ready(UsageStat),
}

/// Whether another refresh was requested while one batch was already in flight.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_refresh_follow_up")]
pub enum StorageRefreshFollowUp {
    #[default]
    None,
    RefreshAgain,
}

/// Accumulated replies for one direct `Journal::ReadStats` + `Files::StatUsage` refresh batch.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_refresh_batch")]
pub struct StorageRefreshBatch {
    pub generation: u64,
    pub journal_stats: JournalStatsSlot,
    pub journal_usage: UsageStatSlot,
    pub wasi_usage: UsageStatSlot,
    pub reactors_usage: UsageStatSlot,
    pub sabi_usage: UsageStatSlot,
    pub follow_up: StorageRefreshFollowUp,
}

impl StorageRefreshBatch {
    /// Creates an empty collecting batch for `generation`.
    #[must_use]
    pub const fn new(generation: u64) -> Self {
        Self {
            generation,
            journal_stats: JournalStatsSlot::Pending,
            journal_usage: UsageStatSlot::Pending,
            wasi_usage: UsageStatSlot::Pending,
            reactors_usage: UsageStatSlot::Pending,
            sabi_usage: UsageStatSlot::Pending,
            follow_up: StorageRefreshFollowUp::None,
        }
    }

    /// Whether all five direct asks (`ReadStats` + 4 `StatUsage` prefixes) have settled.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        matches!(self.journal_stats, JournalStatsSlot::Ready(_))
            && matches!(self.journal_usage, UsageStatSlot::Ready(_))
            && matches!(self.wasi_usage, UsageStatSlot::Ready(_))
            && matches!(self.reactors_usage, UsageStatSlot::Ready(_))
            && matches!(self.sabi_usage, UsageStatSlot::Ready(_))
    }

    fn record_usage(&mut self, kind: StorageLocationKind, stat: UsageStat) {
        let slot = match kind {
            StorageLocationKind::JournalRoot => &mut self.journal_usage,
            StorageLocationKind::WasiCache => &mut self.wasi_usage,
            StorageLocationKind::ReactorsCache => &mut self.reactors_usage,
            StorageLocationKind::SabiAssets => &mut self.sabi_usage,
        };
        *slot = UsageStatSlot::Ready(stat);
    }

    fn into_snapshot(self, revision: u64) -> Option<(StorageSnapshot, StorageRefreshFollowUp)> {
        match (self.journal_stats, self.journal_usage, self.wasi_usage, self.reactors_usage, self.sabi_usage) {
            (
                JournalStatsSlot::Ready(vault),
                UsageStatSlot::Ready(journal_usage),
                UsageStatSlot::Ready(wasi_usage),
                UsageStatSlot::Ready(reactors_usage),
                UsageStatSlot::Ready(sabi_usage),
            ) => Some((
                build_storage_snapshot(revision, &vault, journal_usage, wasi_usage, reactors_usage, sabi_usage),
                self.follow_up,
            )),
            _ => None,
        }
    }
}

/// Asynchronous refresh lifecycle for `Settings -> Storage`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_refresh_phase")]
pub enum StorageRefreshPhase {
    #[default]
    Idle,
    Collecting(Box<StorageRefreshBatch>),
}

impl StorageRefreshPhase {
    /// Whether a storage stats refresh batch is currently in flight.
    #[must_use]
    pub const fn is_refreshing(&self) -> bool {
        matches!(self, Self::Collecting(_))
    }
}

/// Owned `Settings -> Storage` telemetry and direct refresh state kept on `Desk`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.storage_state")]
pub struct StorageState {
    pub telemetry: StorageTelemetry,
    pub refresh: StorageRefreshPhase,
    pub generation: u64,
    pub revision: u64,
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

fn cache_location_stat(kind: StorageLocationKind, stat: UsageStat) -> StorageLocationStat {
    match stat {
        UsageStat::Found { files, bytes } => StorageLocationStat {
            kind,
            status: StorageLocationStatus::Present,
            path: Str::from_static(kind.logical_path()),
            file_count: files,
            bytes,
            database_bytes: 0,
            blob_dir_bytes: 0,
        },
        UsageStat::Missing => StorageLocationStat {
            kind,
            status: StorageLocationStatus::NotYetCreated,
            path: Str::from_static(kind.logical_path()),
            file_count: 0,
            bytes: 0,
            database_bytes: 0,
            blob_dir_bytes: 0,
        },
        UsageStat::NotListed | UsageStat::Unavailable | UsageStat::Failed => StorageLocationStat {
            kind,
            status: StorageLocationStatus::Disabled,
            path: Str::empty(),
            file_count: 0,
            bytes: 0,
            database_bytes: 0,
            blob_dir_bytes: 0,
        },
    }
}

fn journal_location_stat(vault: &VaultStats, stat: UsageStat) -> StorageLocationStat {
    let vault_bytes = vault.database_bytes.saturating_add(vault.blob_dir_bytes);
    let logical = Str::from_static(StorageLocationKind::JournalRoot.logical_path());

    match stat {
        UsageStat::Found { files, bytes } => {
            let (database_bytes, blob_dir_bytes, total_bytes) = if vault_bytes > 0 {
                (vault.database_bytes, vault.blob_dir_bytes, vault_bytes)
            } else {
                (bytes, 0, bytes)
            };
            StorageLocationStat {
                kind: StorageLocationKind::JournalRoot,
                status: StorageLocationStatus::Present,
                path: logical,
                file_count: files.max(vault.blob_dir_file_count),
                bytes: total_bytes,
                database_bytes,
                blob_dir_bytes,
            }
        }
        UsageStat::Missing => {
            if vault_bytes > 0 {
                StorageLocationStat {
                    kind: StorageLocationKind::JournalRoot,
                    status: StorageLocationStatus::Present,
                    path: logical,
                    file_count: vault.blob_dir_file_count,
                    bytes: vault_bytes,
                    database_bytes: vault.database_bytes,
                    blob_dir_bytes: vault.blob_dir_bytes,
                }
            } else {
                StorageLocationStat {
                    kind: StorageLocationKind::JournalRoot,
                    status: StorageLocationStatus::NotYetCreated,
                    path: logical,
                    file_count: 0,
                    bytes: 0,
                    database_bytes: 0,
                    blob_dir_bytes: 0,
                }
            }
        }
        UsageStat::NotListed | UsageStat::Unavailable | UsageStat::Failed => {
            if vault_bytes > 0 {
                StorageLocationStat {
                    kind: StorageLocationKind::JournalRoot,
                    status: StorageLocationStatus::Present,
                    path: logical,
                    file_count: vault.blob_dir_file_count,
                    bytes: vault_bytes,
                    database_bytes: vault.database_bytes,
                    blob_dir_bytes: vault.blob_dir_bytes,
                }
            } else {
                StorageLocationStat {
                    kind: StorageLocationKind::JournalRoot,
                    status: StorageLocationStatus::Disabled,
                    path: Str::empty(),
                    file_count: 0,
                    bytes: 0,
                    database_bytes: 0,
                    blob_dir_bytes: 0,
                }
            }
        }
    }
}

/// Combines direct `Journal::ReadStats` and `Files::StatUsage` replies into one [`StorageSnapshot`].
#[must_use]
pub fn build_storage_snapshot(
    revision: u64,
    vault: &VaultStats,
    journal_usage: UsageStat,
    wasi_usage: UsageStat,
    reactors_usage: UsageStat,
    sabi_usage: UsageStat,
) -> StorageSnapshot {
    let journal_location = journal_location_stat(vault, journal_usage);
    let wasi = cache_location_stat(StorageLocationKind::WasiCache, wasi_usage);
    let reactors = cache_location_stat(StorageLocationKind::ReactorsCache, reactors_usage);
    let sabi = cache_location_stat(StorageLocationKind::SabiAssets, sabi_usage);

    let total_bytes =
        journal_location.bytes.saturating_add(wasi.bytes).saturating_add(reactors.bytes).saturating_add(sabi.bytes);

    let journal = JournalStorageStats {
        entry_count: vault.entry_count,
        head_seq: vault.head_seq,
        head_count: vault.head_count,
        schema_count: vault.schema_count,
        blob_count: vault.artifact_count,
        blob_bytes: vault.artifact_bytes,
        inline_blob_bytes: vault.inline_artifact_bytes,
        blob_categories: summarize_blob_categories(&vault.artifact_kinds),
    };

    StorageSnapshot { revision, total_bytes, locations: vec![journal_location, wasi, reactors, sabi], journal }
}

/// One colored proportional slice rendered inside the horizontal stacked disk-usage bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StorageBarSegmentItem {
    pub id: u64,
    pub tone: StorageBarTone,
    pub weight: f32,
}

/// One color-coded legend chip below the proportional stacked bar (`Journal SQLite · 18.2 MB · 4%`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageLegendItem {
    pub id: u64,
    pub tone: StorageBarTone,
    pub label: Str,
}

/// One row in the `Blob Breakdown` card with mini horizontal proportion bar weights.
#[derive(Debug, Clone, PartialEq)]
pub struct StorageBlobCategoryItem {
    pub id: u64,
    pub name: Str,
    pub meta: Str,
    pub fill_weight: f32,
    pub remainder_weight: f32,
    pub has_remainder: bool,
}

/// One row in the `Bloomery Folders` card showing logical path, item count, and disk footprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageFolderItem {
    pub id: u64,
    pub label: Str,
    pub stats_line: Str,
    pub path_line: Str,
    pub configured: bool,
}

/// Formats `bytes` into crisp human-readable units (`0 B`, `512 B`, `1.4 KB`, `412.4 MB`, `1.24 GB`, `2.05 TB`).
#[must_use]
pub fn format_bytes(bytes: u64) -> Str {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TIB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;

    if bytes < 1024 {
        return text!("{bytes} B");
    }
    #[allow(clippy::cast_precision_loss, reason = "human-readable display formatting rounds to 1-2 decimal places")]
    let value = bytes as f64;
    if value < MIB {
        text!("{:.1} KB", value / KIB)
    } else if value < GIB {
        text!("{:.1} MB", value / MIB)
    } else if value < TIB {
        text!("{:.2} GB", value / GIB)
    } else {
        text!("{:.2} TB", value / TIB)
    }
}

/// Formats an integer count with comma thousands separators (`1482` -> `"1,482"`).
#[must_use]
pub fn format_count(value: u64) -> Str {
    let raw = text!("{value}");
    let digits = raw.as_str();
    if digits.len() <= 3 {
        return raw;
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.bytes().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(ch));
    }
    Str::from_owned(out)
}

/// Formats `part / total` as a concise percentage (`"<1%"`, `"4%"`, `"100%"`).
#[must_use]
pub fn format_percent(part: u64, total: u64) -> Str {
    if part == 0 || total == 0 {
        return Str::from_static("0%");
    }
    let scaled = part.saturating_mul(100);
    if scaled < total {
        return Str::from_static("<1%");
    }
    let pct = scaled.saturating_add(total / 2) / total;

    text!("{}%", pct.min(100))
}

fn breakdown_buckets(snapshot: &StorageSnapshot) -> [(u64, StorageBarTone, &'static str, u64); 5] {
    let journal = snapshot.locations.iter().find(|loc| loc.kind == StorageLocationKind::JournalRoot);
    let wasi = snapshot.locations.iter().find(|loc| loc.kind == StorageLocationKind::WasiCache);
    let reactors = snapshot.locations.iter().find(|loc| loc.kind == StorageLocationKind::ReactorsCache);
    let sabi = snapshot.locations.iter().find(|loc| loc.kind == StorageLocationKind::SabiAssets);

    let sqlite_bytes = journal.map_or(0, |loc| loc.database_bytes);
    let blobs_bytes = journal.map_or(0, |loc| loc.blob_dir_bytes);
    let wasi_bytes = wasi.map_or(0, |loc| loc.bytes);
    let reactors_bytes = reactors.map_or(0, |loc| loc.bytes);
    let sabi_bytes = sabi.map_or(0, |loc| loc.bytes);

    [
        (1, StorageBarTone::JournalSqlite, "Journal SQLite", sqlite_bytes),
        (2, StorageBarTone::Blobs, "Blobs", blobs_bytes),
        (3, StorageBarTone::WasiCache, "WASI Cache", wasi_bytes),
        (4, StorageBarTone::ReactorsCache, "Reactors Cache", reactors_bytes),
        (5, StorageBarTone::SabiAssets, "Sabi Assets", sabi_bytes),
    ]
}

fn format_folder_stats(loc: &StorageLocationStat) -> (Str, Str, bool) {
    match loc.status {
        StorageLocationStatus::Disabled => {
            (Str::from_static("Disabled / unavailable"), Str::from_static("Not available"), false)
        }
        StorageLocationStatus::NotYetCreated => {
            (Str::from_static("0 files · 0 B (not yet created)"), loc.path.clone(), true)
        }
        StorageLocationStatus::Present => {
            let unit = if loc.file_count == 1 {
                "file"
            } else {
                "files"
            };
            let stats = text!("{} {unit} · {}", format_count(loc.file_count), format_bytes(loc.bytes));
            (stats, loc.path.clone(), true)
        }
    }
}

#[aethereal_ui::events]
impl Settings {
    /// Whether `Settings -> Storage` is the active Settings modal tab.
    #[must_use]
    pub const fn is_settings_tab_storage(&self) -> bool {
        matches!(self.tab, SettingsTab::Storage)
    }

    /// Whether `Desk` has completed at least one live storage stats measurement.
    #[must_use]
    pub const fn has_storage_stats(&self) -> bool {
        matches!(self.storage.telemetry, StorageTelemetry::Loaded(_))
    }

    /// Current loaded storage snapshot, if any.
    #[must_use]
    pub const fn storage_snapshot(&self) -> Option<&StorageSnapshot> {
        self.storage.telemetry.snapshot()
    }

    /// Whether a storage refresh request is currently awaiting replies from `Files` and `Journal`.
    #[must_use]
    pub const fn is_storage_refreshing(&self) -> bool {
        self.storage.refresh.is_refreshing()
    }

    /// Label for the `Settings -> Storage` header Refresh button.
    #[must_use]
    pub const fn storage_refresh_button_label(&self) -> &'static str {
        if self.storage.refresh.is_refreshing() {
            "Refreshing…"
        } else {
            "Refresh"
        }
    }

    /// Quiet loading or placeholder text shown before the first storage snapshot arrives.
    #[must_use]
    pub const fn storage_loading_message(&self) -> &'static str {
        if self.storage.refresh.is_refreshing() {
            "Loading storage stats…"
        } else {
            "No storage telemetry received yet. Click Refresh to inspect Bloomery folders."
        }
    }

    /// Human-readable total on-disk footprint (`"412.4 MB"`).
    #[must_use]
    pub fn storage_total_footprint_label(&self) -> Str {
        let total = self.storage.telemetry.snapshot().map_or(0, |snap| snap.total_bytes);
        format_bytes(total)
    }

    /// Summary caption counting active vs unavailable Bloomery storage locations.
    #[must_use]
    pub fn storage_location_summary_label(&self) -> Str {
        let Some(snapshot) = self.storage.telemetry.snapshot() else {
            return Str::from_static("0 active locations");
        };
        let total = snapshot.locations.len();
        let active = snapshot.locations.iter().filter(|loc| loc.status != StorageLocationStatus::Disabled).count();
        let disabled = total.saturating_sub(active);
        if disabled == 0 {
            text!("{active} active locations")
        } else {
            text!("{active} active · {disabled} unavailable")
        }
    }

    /// Non-zero proportional segments for the horizontal stacked disk-usage bar.
    #[must_use]
    pub fn storage_bar_segments(&self) -> Vec<StorageBarSegmentItem> {
        let Some(snapshot) = self.storage.telemetry.snapshot() else {
            return Vec::new();
        };
        let buckets = breakdown_buckets(snapshot);
        let sum: u64 = buckets.iter().map(|(_, _, _, bytes)| *bytes).sum();
        if sum == 0 {
            return Vec::new();
        }
        #[allow(clippy::cast_precision_loss, reason = "flex grow weight uses relative proportion")]
        let denom = sum as f32;
        buckets
            .into_iter()
            .filter(|(_, _, _, bytes)| *bytes > 0)
            .map(|(id, tone, _, bytes)| {
                #[allow(clippy::cast_precision_loss, reason = "flex grow weight uses relative proportion")]
                let ratio = (bytes as f32 / denom).max(0.01);
                StorageBarSegmentItem { id, tone, weight: ratio }
            })
            .collect()
    }

    /// Color-coded legend entries matching the proportional stacked bar.
    #[must_use]
    pub fn storage_legend_items(&self) -> Vec<StorageLegendItem> {
        let Some(snapshot) = self.storage.telemetry.snapshot() else {
            return Vec::new();
        };
        let buckets = breakdown_buckets(snapshot);
        let total: u64 = buckets.iter().map(|(_, _, _, bytes)| *bytes).sum();
        buckets
            .into_iter()
            .filter(|(_, _, _, bytes)| *bytes > 0 || total == 0)
            .map(|(id, tone, name, bytes)| {
                let label = if total == 0 {
                    text!("{name} · 0 B")
                } else {
                    text!("{name} · {} · {}", format_bytes(bytes), format_percent(bytes, total))
                };
                StorageLegendItem { id, tone, label }
            })
            .collect()
    }

    #[must_use]
    pub fn storage_entries_value(&self) -> Str {
        format_count(self.storage.telemetry.snapshot().map_or(0, |snap| snap.journal.entry_count))
    }

    #[must_use]
    pub fn storage_head_seq_label(&self) -> Str {
        let head_seq = self.storage.telemetry.snapshot().map_or(0, |snap| snap.journal.head_seq);
        text!("seq #{}", format_count(head_seq))
    }

    #[must_use]
    pub fn storage_heads_value(&self) -> Str {
        format_count(u64::from(self.storage.telemetry.snapshot().map_or(0, |snap| snap.journal.head_count)))
    }

    #[must_use]
    pub fn storage_schemas_value(&self) -> Str {
        format_count(u64::from(self.storage.telemetry.snapshot().map_or(0, |snap| snap.journal.schema_count)))
    }

    #[must_use]
    pub fn storage_blobs_count_value(&self) -> Str {
        format_count(self.storage.telemetry.snapshot().map_or(0, |snap| snap.journal.blob_count))
    }

    #[must_use]
    pub fn storage_blobs_bytes_label(&self) -> Str {
        format_bytes(self.storage.telemetry.snapshot().map_or(0, |snap| snap.journal.blob_bytes))
    }

    #[must_use]
    pub fn has_storage_blob_categories(&self) -> bool {
        self.storage.telemetry.snapshot().is_some_and(|snap| !snap.journal.blob_categories.is_empty())
    }

    /// Sorted blob breakdown rows with mini proportion bar weights.
    #[must_use]
    pub fn storage_blob_category_items(&self) -> Vec<StorageBlobCategoryItem> {
        let Some(snapshot) = self.storage.telemetry.snapshot() else {
            return Vec::new();
        };
        let categories = &snapshot.journal.blob_categories;
        let total_bytes: u64 = categories.iter().map(|cat| cat.bytes).sum();
        let max_bytes = categories.iter().map(|cat| cat.bytes).max().unwrap_or(0).max(1);
        #[allow(clippy::cast_precision_loss, reason = "mini proportion bar uses relative ratios")]
        let max_f = max_bytes as f32;

        categories
            .iter()
            .enumerate()
            .map(|(idx, cat)| {
                let unit = if cat.count == 1 {
                    "item"
                } else {
                    "items"
                };
                let pct = format_percent(cat.bytes, total_bytes.max(1));
                let meta = text!("{} {unit} · {} · {pct}", format_count(cat.count), format_bytes(cat.bytes));
                #[allow(clippy::cast_precision_loss, reason = "mini proportion bar uses relative ratios")]
                let fill = (cat.bytes as f32 / max_f).clamp(0.02, 1.0);
                let remainder = (1.0 - fill).max(0.0);
                StorageBlobCategoryItem {
                    id: u64::try_from(idx + 1).unwrap_or(u64::MAX),
                    name: Str::from_static(cat.category.label()),
                    meta,
                    fill_weight: fill,
                    remainder_weight: remainder,
                    has_remainder: remainder > 0.005,
                }
            })
            .collect()
    }

    /// Ordered Bloomery folder rows (`Journal Root`, `WASI Module Cache`, `Reactors Cache`, `Sabi Assets`).
    #[must_use]
    pub fn storage_folder_items(&self) -> Vec<StorageFolderItem> {
        let Some(snapshot) = self.storage.telemetry.snapshot() else {
            return Vec::new();
        };
        snapshot
            .locations
            .iter()
            .enumerate()
            .map(|(idx, loc)| {
                let (stats_line, path_line, configured) = format_folder_stats(loc);
                StorageFolderItem {
                    id: u64::try_from(idx + 1).unwrap_or(u64::MAX),
                    label: Str::from_static(loc.kind.label()),
                    stats_line,
                    path_line,
                    configured,
                }
            })
            .collect()
    }

    /// Switches to `Settings -> Storage` and asks `Journal::ReadStats` and `Files::StatUsage` directly.
    pub fn select_settings_tab_storage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.tab = SettingsTab::Storage;
        self.refresh_storage_stats(turn)
    }

    /// Queries `Journal::ReadStats` and `Files::StatUsage` directly, coalescing overlapping refreshes.
    pub fn refresh_storage_stats(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let StorageRefreshPhase::Collecting(batch) = &mut self.storage.refresh {
            batch.follow_up = StorageRefreshFollowUp::RefreshAgain;
            return Ok(());
        }

        self.storage.generation = self.storage.generation.saturating_add(1);
        let generation = self.storage.generation;
        self.storage.refresh = StorageRefreshPhase::Collecting(Box::new(StorageRefreshBatch::new(generation)));

        if let Some(journal) = self.services.journal.target() {
            turn.to(journal).ask(&ReadStats, &ReadingStorageJournalStats { generation })?;
        } else if let StorageRefreshPhase::Collecting(batch) = &mut self.storage.refresh {
            batch.journal_stats = JournalStatsSlot::Ready(Box::default());
        }
        if let Some(files) = self.services.files.target() {
            for kind in [
                StorageLocationKind::JournalRoot,
                StorageLocationKind::WasiCache,
                StorageLocationKind::ReactorsCache,
                StorageLocationKind::SabiAssets,
            ] {
                turn.to(files).ask(&kind.stat_usage_request(), &StatingStorageUsage { generation, kind })?;
            }
        } else if let StorageRefreshPhase::Collecting(batch) = &mut self.storage.refresh {
            for kind in [
                StorageLocationKind::JournalRoot,
                StorageLocationKind::WasiCache,
                StorageLocationKind::ReactorsCache,
                StorageLocationKind::SabiAssets,
            ] {
                batch.record_usage(kind, UsageStat::NotListed);
            }
        }
        self.try_finish_storage_refresh(turn)
    }

    /// Starts the initial `Journal::ReadStats` + `Files::StatUsage` load from `Settings::begin` when opening
    /// directly onto the Storage tab.
    pub fn start_storage_stats_load(&mut self, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        self.storage.generation = self.storage.generation.saturating_add(1);
        let generation = self.storage.generation;
        self.storage.refresh = StorageRefreshPhase::Collecting(Box::new(StorageRefreshBatch::new(generation)));
        if let Some(journal) = self.services.journal.target() {
            turn.to(journal).ask(&ReadStats, &ReadingStorageJournalStats { generation })?;
        } else if let StorageRefreshPhase::Collecting(batch) = &mut self.storage.refresh {
            batch.journal_stats = JournalStatsSlot::Ready(Box::default());
        }
        if let Some(files) = self.services.files.target() {
            for kind in [
                StorageLocationKind::JournalRoot,
                StorageLocationKind::WasiCache,
                StorageLocationKind::ReactorsCache,
                StorageLocationKind::SabiAssets,
            ] {
                turn.to(files).ask(&kind.stat_usage_request(), &StatingStorageUsage { generation, kind })?;
            }
        } else if let StorageRefreshPhase::Collecting(batch) = &mut self.storage.refresh {
            for kind in [
                StorageLocationKind::JournalRoot,
                StorageLocationKind::WasiCache,
                StorageLocationKind::ReactorsCache,
                StorageLocationKind::SabiAssets,
            ] {
                batch.record_usage(kind, UsageStat::NotListed);
            }
        }
        if matches!(&self.storage.refresh, StorageRefreshPhase::Collecting(batch) if batch.is_complete()) {
            if let StorageRefreshPhase::Collecting(batch) =
                mem::replace(&mut self.storage.refresh, StorageRefreshPhase::Idle)
            {
                let next_revision = self.storage.telemetry.snapshot().map_or(1, |snap| snap.revision.saturating_add(1));
                let vault = match &batch.journal_stats {
                    JournalStatsSlot::Ready(stats) => stats.as_ref(),
                    JournalStatsSlot::Pending => &VaultStats::default(),
                };
                let usage_of = |slot: UsageStatSlot| match slot {
                    UsageStatSlot::Ready(stat) => stat,
                    UsageStatSlot::Pending => UsageStat::NotListed,
                };
                let snapshot = build_storage_snapshot(
                    next_revision,
                    vault,
                    usage_of(batch.journal_usage),
                    usage_of(batch.wasi_usage),
                    usage_of(batch.reactors_usage),
                    usage_of(batch.sabi_usage),
                );
                self.storage.telemetry = StorageTelemetry::Loaded(Box::new(snapshot));
            }
        }

        Ok(())
    }

    /// Records a direct `Journal::ReadStats` answer into the active storage refresh batch.
    pub fn handle_storage_journal_stats(
        &mut self,
        answered: Answered<StatsRead>,
        context: ReadingStorageJournalStats,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stats = match answered {
            Answered::Yes(StatsRead::Read(stats)) => stats,
            Answered::Yes(StatsRead::Failed) | Answered::No(_) => VaultStats::default(),
        };

        if let StorageRefreshPhase::Collecting(batch) = &mut self.storage.refresh {
            if batch.generation == context.generation {
                batch.journal_stats = JournalStatsSlot::Ready(Box::new(stats));
            }
        }
        self.try_finish_storage_refresh(turn)
    }

    /// Records a direct `Files::StatUsage` answer into the active storage refresh batch.
    pub fn handle_storage_usage_stat(
        &mut self,
        answered: Answered<UsageStat>,
        context: StatingStorageUsage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stat = match answered {
            Answered::Yes(stat) => stat,
            Answered::No(_) => UsageStat::Unavailable,
        };

        if let StorageRefreshPhase::Collecting(batch) = &mut self.storage.refresh {
            if batch.generation == context.generation {
                batch.record_usage(context.kind, stat);
            }
        }
        self.try_finish_storage_refresh(turn)
    }

    fn try_finish_storage_refresh(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let complete = matches!(&self.storage.refresh, StorageRefreshPhase::Collecting(batch) if batch.is_complete());
        if !complete {
            return Ok(());
        }

        let StorageRefreshPhase::Collecting(batch) = mem::take(&mut self.storage.refresh) else {
            return Ok(());
        };
        let next_revision = self.storage.revision.saturating_add(1);
        let Some((snapshot, follow_up)) = batch.into_snapshot(next_revision) else {
            return Ok(());
        };

        self.storage.revision = next_revision;
        self.storage.telemetry = StorageTelemetry::Loaded(Box::new(snapshot));

        if follow_up == StorageRefreshFollowUp::RefreshAgain && matches!(self.tab, SettingsTab::Storage) {
            self.refresh_storage_stats(turn)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_and_counts_cover_all_display_scales() {
        // Catches unit boundary off-by-one errors or missing thousands separators in storage readouts.
        assert_eq!(format_bytes(0).as_str(), "0 B");
        assert_eq!(format_bytes(512).as_str(), "512 B");
        assert_eq!(format_bytes(1024).as_str(), "1.0 KB");
        assert_eq!(format_bytes(1536).as_str(), "1.5 KB");
        assert_eq!(format_bytes(412 * 1024 * 1024 + 410 * 1024).as_str(), "412.4 MB");
        assert_eq!(format_bytes(1_331_439_862).as_str(), "1.24 GB");

        assert_eq!(format_count(0).as_str(), "0");
        assert_eq!(format_count(999).as_str(), "999");
        assert_eq!(format_count(1_482).as_str(), "1,482");
        assert_eq!(format_count(1_234_567).as_str(), "1,234,567");

        assert_eq!(format_percent(0, 100).as_str(), "0%");
        assert_eq!(format_percent(1, 1_000).as_str(), "<1%");
        assert_eq!(format_percent(42, 100).as_str(), "42%");
        assert_eq!(format_percent(100, 100).as_str(), "100%");
    }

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
    fn build_storage_snapshot_maps_found_missing_and_unavailable_usage_stats() {
        // Catches mismatched status mapping, dropped vault bytes, or stacked-bar total drift when combining
        // Journal::ReadStats with Files::StatUsage replies.
        let vault = VaultStats {
            entry_count: 42,
            head_seq: 42,
            head_count: 3,
            schema_count: 9,
            artifact_count: 2,
            artifact_bytes: 5_000,
            inline_artifact_bytes: 1_000,
            database_bytes: 8_000,
            blob_dir_bytes: 4_000,
            blob_dir_file_count: 2,
            artifact_kinds: vec![ArtifactKindStats {
                kind_name: Str::from_static("bloomery.tree.tree"),
                count: 2,
                bytes: 5_000,
            }],
        };

        let snapshot = build_storage_snapshot(
            1,
            &vault,
            UsageStat::Found { files: 5, bytes: 12_200 },
            UsageStat::Found { files: 3, bytes: 6_000 },
            UsageStat::Missing,
            UsageStat::Unavailable,
        );

        assert_eq!(snapshot.revision, 1);
        assert_eq!(snapshot.total_bytes, 18_000);
        assert_eq!(snapshot.locations[0].status, StorageLocationStatus::Present);
        assert_eq!(snapshot.locations[0].path.as_str(), "save/journal");
        assert_eq!(snapshot.locations[0].file_count, 5);
        assert_eq!(snapshot.locations[0].bytes, 12_000);
        assert_eq!(snapshot.locations[0].database_bytes, 8_000);
        assert_eq!(snapshot.locations[0].blob_dir_bytes, 4_000);

        assert_eq!(snapshot.locations[1].status, StorageLocationStatus::Present);
        assert_eq!(snapshot.locations[1].path.as_str(), "cache/wasi");
        assert_eq!(snapshot.locations[1].bytes, 6_000);

        assert_eq!(snapshot.locations[2].status, StorageLocationStatus::NotYetCreated);
        assert_eq!(snapshot.locations[2].path.as_str(), "cache/reactors");

        assert_eq!(snapshot.locations[3].status, StorageLocationStatus::Disabled);
        assert!(snapshot.locations[3].path.is_empty());

        let buckets = breakdown_buckets(&snapshot);
        let bucket_sum: u64 = buckets.iter().map(|(_, _, _, bytes)| *bytes).sum();
        assert_eq!(bucket_sum, snapshot.total_bytes, "stacked bar buckets must sum to snapshot.total_bytes");
    }

    #[test]
    fn storage_refresh_batch_waits_for_all_five_direct_replies() {
        // Catches premature completion before every Journal::ReadStats and Files::StatUsage reply lands.
        let mut batch = StorageRefreshBatch::new(7);
        assert!(!batch.is_complete());

        batch.journal_stats = JournalStatsSlot::Ready(Box::default());
        assert!(!batch.is_complete());
        batch.record_usage(StorageLocationKind::JournalRoot, UsageStat::Missing);
        batch.record_usage(StorageLocationKind::WasiCache, UsageStat::Found { files: 1, bytes: 512 });
        batch.record_usage(StorageLocationKind::ReactorsCache, UsageStat::NotListed);
        assert!(!batch.is_complete());

        batch.record_usage(StorageLocationKind::SabiAssets, UsageStat::Failed);
        assert!(batch.is_complete());
    }
}
