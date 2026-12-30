//! [`StorageBridge`]: host-side asynchronous storage and journal statistics collector wired to [`Journal`],
//! [`StageBus`], and a blocking folder scanner on `BlockingCrew`.

mod scan;
#[cfg(test)]
mod tests;

use crate::runtime::SabiSeedSettings;
use aethereal_actor::{ActorRef, Answered, Beginning, BlockingTurn, Fault, Turn, actor, path};
use aethereal_bloomery_journal::{Journal, JournalSettings, ReadStats, StatsRead, VaultStats};
use aethereal_bloomery_reactor::ReactorSettings;
use aethereal_bloomery_stage::{
    JournalStorageStats, StageBus, StageStorageAction, StageStorageSnapshot, StageStorageSync, StorageLocationKind,
    StorageLocationStat, StorageLocationStatus, SubscribeStorageBridge, summarize_blob_categories,
};
use aethereal_data::{Bound, Plain, Str};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_wasi::WasiSettings;
use core::mem;
use scan::{ScanStorageLocations, StorageLocationsScanned, scan_locations};

/// Resolved Bloomery storage paths inspected by [`StorageBridge`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.settings")]
#[settings]
pub struct StorageBridgeSettings {
    pub journal_root: String,
    pub wasi_cache_dir: String,
    pub reactors_cache_dir: String,
    pub sabi_toolchain_dir: String,
    pub sabi_programs_dir: String,
    pub sabi_sysroot_bundle: String,
    pub sabi_libraries_bundle: String,
}

impl StorageBridgeSettings {
    /// Captures the final CLI/env-resolved paths from Bloomery's storage-bearing root settings.
    #[must_use]
    pub fn from_resolved(
        journal: &JournalSettings,
        wasi: &WasiSettings,
        reactors: &ReactorSettings,
        sabi: &SabiSeedSettings,
    ) -> Self {
        Self {
            journal_root: journal.root.clone(),
            wasi_cache_dir: wasi.cache_dir.clone(),
            reactors_cache_dir: reactors.cache_dir.clone(),
            sabi_toolchain_dir: sabi.toolchain_dir.clone(),
            sabi_programs_dir: sabi.programs_dir.clone(),
            sabi_sysroot_bundle: sabi.sysroot_bundle.clone(),
            sabi_libraries_bundle: sabi.libraries_bundle.clone(),
        }
    }

    /// Converts CLI/env settings into the [`Actors`](aethereal_actor::Actors)-encodable [`StorageBridgeConfig`].
    #[must_use]
    pub fn config(&self) -> StorageBridgeConfig {
        StorageBridgeConfig {
            locations: ScanStorageLocations {
                journal_root: Str::copy_str(&self.journal_root),
                wasi_cache_dir: Str::copy_str(&self.wasi_cache_dir),
                reactors_cache_dir: Str::copy_str(&self.reactors_cache_dir),
                sabi_toolchain_dir: Str::copy_str(&self.sabi_toolchain_dir),
                sabi_programs_dir: Str::copy_str(&self.sabi_programs_dir),
                sabi_sysroot_bundle: Str::copy_str(&self.sabi_sysroot_bundle),
                sabi_libraries_bundle: Str::copy_str(&self.sabi_libraries_bundle),
            },
        }
    }
}

/// Actor startup configuration for [`StorageBridge`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.config")]
pub struct StorageBridgeConfig {
    locations: ScanStorageLocations,
}

/// Fault emitted if the blocking [`StorageScanner`] child cannot be spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.scanner_unavailable")]
struct ScannerUnavailable;

/// Configuration for [`StorageScanner`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.scanner_config")]
pub struct StorageScannerConfig;

/// Blocking child actor that walks configured Bloomery cache/asset directories on `BlockingCrew`, off the UI/actor
/// step thread.
#[derive(Debug, Plain)]
#[kind(name = "bloomery.storage_bridge.scanner")]
pub struct StorageScanner;

#[actor(blocking, parent = StorageBridge)]
impl StorageScanner {
    fn begin(_: StorageScannerConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    #[allow(clippy::unused_self, reason = "actor request handler takes &mut self")]
    fn scan(
        &mut self,
        request: ScanStorageLocations,
        _: &mut BlockingTurn<'_, Self>,
    ) -> Result<StorageLocationsScanned, Fault> {
        Ok(scan_locations(&request))
    }
}

/// Ask context for [`ReadStats`] sent to [`Journal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.reading_journal_stats")]
pub struct ReadingJournalStats;

/// Ask context for storage location scanning sent to [`StorageScanner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.scanning_locations")]
pub struct ScanningLocations;

/// Accumulated partial results for one in-flight storage stats refresh.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.collecting_refresh")]
struct CollectingRefresh {
    journal: Option<VaultStats>,
    locations: Option<StorageLocationsScanned>,
    dirty: bool,
}

/// In-flight state of an asynchronous storage stats refresh.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.refresh_phase")]
enum RefreshPhase {
    #[default]
    Idle,
    Collecting(Box<CollectingRefresh>),
}

/// Host actor subscribed to [`StageBus`] that collects read-only disk and journal statistics off the step thread on
/// demand (`StageStorageAction::Refresh`) and publishes [`StageStorageSync`].
#[derive(Bound)]
#[kind(name = "bloomery.storage_bridge")]
pub struct StorageBridge {
    locations: ScanStorageLocations,
    scanner: ActorRef<StorageScanner>,
    phase: RefreshPhase,
    revision: u64,
}

impl StorageBridge {
    fn start_refresh(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let RefreshPhase::Collecting(state) = &mut self.phase {
            state.dirty = true;
            return Ok(());
        }

        self.phase = RefreshPhase::Collecting(Box::default());
        turn.to(path::<Journal>(())).ask(&ReadStats, &ReadingJournalStats)?;
        turn.to(self.scanner).ask(&self.locations, &ScanningLocations)?;
        Ok(())
    }

    fn try_finish_refresh(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ready = matches!(
            &self.phase,
            RefreshPhase::Collecting(state) if state.journal.is_some() && state.locations.is_some()
        );
        if !ready {
            return Ok(());
        }

        let RefreshPhase::Collecting(state) = mem::take(&mut self.phase) else {
            return Ok(());
        };
        let (Some(vault), Some(scanned)) = (state.journal, state.locations) else {
            return Ok(());
        };

        self.revision = self.revision.saturating_add(1);
        let snapshot = build_storage_snapshot(self.revision, &vault, scanned);
        turn.to(path::<StageBus>(())).send(&StageStorageSync { snapshot })?;

        if state.dirty {
            self.start_refresh(turn)?;
        }
        Ok(())
    }
}

/// Combines `SQLite`/in-memory [`VaultStats`] and off-thread [`StorageLocationsScanned`] into one
/// [`StageStorageSnapshot`].
#[must_use]
fn build_storage_snapshot(revision: u64, vault: &VaultStats, scanned: StorageLocationsScanned) -> StageStorageSnapshot {
    let journal_status = if scanned.journal_root_path.is_empty() {
        StorageLocationStatus::Disabled
    } else if scanned.journal_exists || vault.database_bytes > 0 || vault.blob_dir_bytes > 0 {
        StorageLocationStatus::Present
    } else {
        StorageLocationStatus::NotYetCreated
    };
    let journal_bytes = vault.database_bytes.saturating_add(vault.blob_dir_bytes);
    let journal_files = scanned.journal_extra_files.saturating_add(vault.blob_dir_file_count);
    let journal_location = StorageLocationStat {
        kind: StorageLocationKind::JournalRoot,
        status: journal_status,
        path: scanned.journal_root_path,
        file_count: journal_files,
        bytes: journal_bytes,
        database_bytes: vault.database_bytes,
        blob_dir_bytes: vault.blob_dir_bytes,
    };

    let reactors_unique_bytes = match scanned.reactors.status {
        StorageLocationStatus::SharedWithWasi => 0,
        _ => scanned.reactors.bytes,
    };
    let total_bytes = journal_location
        .bytes
        .saturating_add(scanned.wasi.bytes)
        .saturating_add(reactors_unique_bytes)
        .saturating_add(scanned.sabi.bytes);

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

    StageStorageSnapshot {
        loaded: true,
        revision,
        total_bytes,
        locations: vec![journal_location, scanned.wasi, scanned.reactors, scanned.sabi],
        journal,
    }
}

#[actor(depends(Journal, StageBus), spawns(StorageScanner))]
impl StorageBridge {
    fn begin(config: StorageBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(scanner) = turn.spawn::<StorageScanner>(&(), StorageScannerConfig) else {
            return Err(Fault::new(&ScannerUnavailable)?);
        };
        turn.to(path::<StageBus>(())).send(&SubscribeStorageBridge)?;
        Ok(Self { locations: config.locations, scanner, phase: RefreshPhase::Idle, revision: 0 })
    }

    #[tell]
    fn on_action(&mut self, action: StageStorageAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match action {
            StageStorageAction::Refresh => self.start_refresh(turn),
        }
    }

    #[answer]
    fn on_journal_stats(
        &mut self,
        (answered, ReadingJournalStats): (Answered<StatsRead>, ReadingJournalStats),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stats = match answered {
            Answered::Yes(StatsRead::Read(stats)) => stats,
            Answered::Yes(StatsRead::Failed) | Answered::No(_) => VaultStats::default(),
        };
        if let RefreshPhase::Collecting(state) = &mut self.phase {
            state.journal = Some(stats);
        }
        self.try_finish_refresh(turn)
    }

    #[answer]
    fn on_locations_scanned(
        &mut self,
        (answered, ScanningLocations): (Answered<StorageLocationsScanned>, ScanningLocations),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let scanned = match answered {
            Answered::Yes(scanned) => scanned,
            Answered::No(_) => StorageLocationsScanned::default(),
        };
        if let RefreshPhase::Collecting(state) = &mut self.phase {
            state.locations = Some(scanned);
        }
        self.try_finish_refresh(turn)
    }
}

impl<H: Host> Bootstrap<H> for StorageBridge {
    const SECTION: &'static str = "storage_bridge";
    type Settings = StorageBridgeSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: StorageBridgeSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;
        Ok(())
    }
}
