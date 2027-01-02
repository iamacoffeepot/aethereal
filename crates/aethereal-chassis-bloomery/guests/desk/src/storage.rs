//! `Settings -> Storage` view-model projection, human-readable byte/count formatting, and direct [`Storage`]
//! subscription and refresh command wiring.

use crate::Desk;
use crate::desk_state::SettingsTab;
use crate::styles::StorageBarTone;
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_ops::{
    RefreshStorage, Storage, StorageLocationKind, StorageLocationStat, StorageLocationStatus, StorageSnapshot,
    SubscribeStorage, UnsubscribeStorage,
};
use aethereal_data::{Str, text};

/// Direct subscription lifecycle against host [`Storage`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StorageSubscription {
    #[default]
    Unsubscribed,
    Subscribed,
}

/// Ephemeral live storage stats and direct [`Storage`] subscription state owned by [`Desk`].
#[derive(Debug, Default)]
pub struct StorageWorkbenchState {
    pub snapshot: StorageSnapshot,
    pub subscription: StorageSubscription,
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

/// One row in the `Bloomery Folders` card showing resolved path, item count, and disk footprint.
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
    let reactors_bytes = reactors.map_or(0, |loc| {
        if loc.status == StorageLocationStatus::SharedWithWasi {
            0
        } else {
            loc.bytes
        }
    });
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
            (Str::from_static("Disabled / in-memory"), Str::from_static("Not configured"), false)
        }
        StorageLocationStatus::SharedWithWasi => (
            Str::from_static("Shared with WASI Cache"),
            if loc.path.is_empty() {
                Str::from_static("Shared cache path")
            } else {
                loc.path.clone()
            },
            true,
        ),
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

impl Desk {
    /// Subscribes directly to [`Storage`] when `Settings -> Storage` opens.
    pub fn subscribe_storage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() || self.drawer_cache.storage.subscription == StorageSubscription::Subscribed {
            return Ok(());
        }

        self.drawer_cache.storage.subscription = StorageSubscription::Subscribed;
        turn.to(path::<Storage>(())).send(&SubscribeStorage)?;
        Ok(())
    }

    /// Unsubscribes from [`Storage`] when the Settings modal closes.
    pub fn unsubscribe_storage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() || self.drawer_cache.storage.subscription == StorageSubscription::Unsubscribed {
            return Ok(());
        }

        self.drawer_cache.storage.subscription = StorageSubscription::Unsubscribed;
        turn.to(path::<Storage>(())).send(&UnsubscribeStorage)?;
        Ok(())
    }

    /// Applies one direct [`StorageSnapshot`] pushed by [`Storage`] and settles pending refresh state.
    pub fn on_storage_snapshot(&mut self, snapshot: StorageSnapshot) {
        let prev_loaded = self.drawer_cache.storage.snapshot.loaded;
        self.drawer_cache.storage.snapshot = snapshot;
        self.storage_refresh.reconcile(
            prev_loaded,
            self.drawer_cache.storage.snapshot.loaded,
            self.drawer_cache.storage.snapshot.revision,
        );
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Whether `Settings -> Storage` is the active Settings modal tab.
    #[must_use]
    pub const fn is_settings_tab_storage(&self) -> bool {
        matches!(self.settings_tab, SettingsTab::Storage)
    }

    /// Latest live storage snapshot received directly from [`Storage`].
    #[must_use]
    pub fn storage_snapshot(&self) -> &StorageSnapshot {
        &self.drawer_cache.storage.snapshot
    }

    /// Whether the host has delivered at least one live storage stats measurement.
    #[must_use]
    pub fn has_storage_stats(&self) -> bool {
        self.drawer_cache.storage.snapshot.loaded
    }

    /// Whether a storage refresh request is currently awaiting a fresh snapshot.
    #[must_use]
    pub const fn is_storage_refreshing(&self) -> bool {
        self.storage_refresh.is_refreshing()
    }

    /// Label for the `Settings -> Storage` header Refresh button.
    #[must_use]
    pub const fn storage_refresh_button_label(&self) -> &'static str {
        if self.storage_refresh.is_refreshing() {
            "Refreshing…"
        } else {
            "Refresh"
        }
    }

    /// Quiet loading or placeholder text shown before the first storage snapshot arrives.
    #[must_use]
    pub const fn storage_loading_message(&self) -> &'static str {
        if self.storage_refresh.is_refreshing() {
            "Loading storage stats…"
        } else {
            "No storage telemetry received yet. Click Refresh to inspect Bloomery folders."
        }
    }

    /// Human-readable total on-disk footprint (`"412.4 MB"`).
    #[must_use]
    pub fn storage_total_footprint_label(&self) -> Str {
        format_bytes(self.drawer_cache.storage.snapshot.total_bytes)
    }

    /// Summary caption counting configured vs disabled Bloomery storage locations.
    #[must_use]
    pub fn storage_location_summary_label(&self) -> Str {
        let total = self.drawer_cache.storage.snapshot.locations.len();
        let active = self
            .drawer_cache
            .storage
            .snapshot
            .locations
            .iter()
            .filter(|loc| loc.status != StorageLocationStatus::Disabled)
            .count();
        let disabled = total.saturating_sub(active);
        if disabled == 0 {
            text!("{active} active locations")
        } else {
            text!("{active} active · {disabled} disabled")
        }
    }

    /// Non-zero proportional segments for the horizontal stacked disk-usage bar.
    #[must_use]
    pub fn storage_bar_segments(&self) -> Vec<StorageBarSegmentItem> {
        let buckets = breakdown_buckets(&self.drawer_cache.storage.snapshot);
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
        let buckets = breakdown_buckets(&self.drawer_cache.storage.snapshot);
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
        format_count(self.drawer_cache.storage.snapshot.journal.entry_count)
    }

    #[must_use]
    pub fn storage_head_seq_label(&self) -> Str {
        text!("seq #{}", format_count(self.drawer_cache.storage.snapshot.journal.head_seq))
    }

    #[must_use]
    pub fn storage_heads_value(&self) -> Str {
        format_count(u64::from(self.drawer_cache.storage.snapshot.journal.head_count))
    }

    #[must_use]
    pub fn storage_schemas_value(&self) -> Str {
        format_count(u64::from(self.drawer_cache.storage.snapshot.journal.schema_count))
    }

    #[must_use]
    pub fn storage_blobs_count_value(&self) -> Str {
        format_count(self.drawer_cache.storage.snapshot.journal.blob_count)
    }

    #[must_use]
    pub fn storage_blobs_bytes_label(&self) -> Str {
        format_bytes(self.drawer_cache.storage.snapshot.journal.blob_bytes)
    }

    #[must_use]
    pub fn has_storage_blob_categories(&self) -> bool {
        !self.drawer_cache.storage.snapshot.journal.blob_categories.is_empty()
    }

    /// Sorted blob breakdown rows with mini proportion bar weights.
    #[must_use]
    pub fn storage_blob_category_items(&self) -> Vec<StorageBlobCategoryItem> {
        let categories = &self.drawer_cache.storage.snapshot.journal.blob_categories;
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
        self.drawer_cache
            .storage
            .snapshot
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

    /// Switches to `Settings -> Storage`, subscribes to [`Storage`], and requests fresh live stats directly.
    pub fn select_settings_tab_storage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.settings_tab = SettingsTab::Storage;
        self.subscribe_storage(turn)?;
        self.refresh_storage_stats(turn)
    }

    /// Triggers an asynchronous storage stats refresh directly on [`Storage`].
    pub fn refresh_storage_stats(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.storage_refresh.is_refreshing() {
            return Ok(());
        }

        self.subscribe_storage(turn)?;
        self.storage_refresh.begin(self.drawer_cache.storage.snapshot.revision);
        if !self.is_sandbox() {
            turn.to(path::<Storage>(())).send(&RefreshStorage)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk_state::StorageRefreshState;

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
    fn storage_refresh_state_settles_only_on_newer_loaded_revision() {
        // Catches Refresh button getting stuck in `Refreshing…` or clearing prematurely on unrelated snapshots.
        let mut state = StorageRefreshState::Idle;
        state.begin(0);
        assert!(state.is_refreshing());

        // Unrelated snapshot before storage stats load keeps Refreshing active.
        state.reconcile(false, false, 0);
        assert!(state.is_refreshing());

        // First loaded snapshot clears Refreshing.
        state.reconcile(false, true, 1);
        assert!(!state.is_refreshing());

        // Second refresh stays active until revision increments past 1.
        state.begin(1);
        state.reconcile(true, true, 1);
        assert!(state.is_refreshing());
        state.reconcile(true, true, 2);
        assert!(!state.is_refreshing());
    }

    #[test]
    fn breakdown_buckets_do_not_double_count_shared_reactors_cache() {
        // Catches proportional stacked bar double-counting when Reactors Cache shares WASI Cache's directory.
        let snapshot = StorageSnapshot {
            loaded: true,
            revision: 1,
            total_bytes: 1_500,
            locations: vec![
                StorageLocationStat {
                    kind: StorageLocationKind::JournalRoot,
                    status: StorageLocationStatus::Present,
                    path: Str::from_static("/data/journal"),
                    file_count: 5,
                    bytes: 1_000,
                    database_bytes: 400,
                    blob_dir_bytes: 600,
                },
                StorageLocationStat {
                    kind: StorageLocationKind::WasiCache,
                    status: StorageLocationStatus::Present,
                    path: Str::from_static("/cache/wasi"),
                    file_count: 2,
                    bytes: 500,
                    database_bytes: 0,
                    blob_dir_bytes: 0,
                },
                StorageLocationStat {
                    kind: StorageLocationKind::ReactorsCache,
                    status: StorageLocationStatus::SharedWithWasi,
                    path: Str::from_static("/cache/wasi"),
                    file_count: 2,
                    bytes: 500,
                    database_bytes: 0,
                    blob_dir_bytes: 0,
                },
            ],
            ..StorageSnapshot::default()
        };

        let buckets = breakdown_buckets(&snapshot);
        let sum: u64 = buckets.iter().map(|(_, _, _, bytes)| *bytes).sum();
        assert_eq!(sum, 1_500);
        assert_eq!(buckets[3].3, 0, "SharedWithWasi reactors cache must not add duplicate bytes to stacked bar");
    }
}
