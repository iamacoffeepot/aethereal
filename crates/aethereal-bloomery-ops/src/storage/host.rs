//! Host runtime handlers, blocking [`StorageScanner`] child actor, and `Bootstrap` for [`Storage`].

use super::scan::scan_locations;
use super::{
    JournalStorageStats, ReadingJournalStats, RefreshFollowUp, RefreshPhase, ScanStorageLocations, ScanningLocations,
    Storage, StorageConfig, StorageLocationKind, StorageLocationStat, StorageLocationStatus, StorageLocationsScanned,
    StorageSnapshot, summarize_blob_categories,
};
use aethereal_actor::{
    Answered, Beginning, BlockingTurn, Ended, Fault, Spawn as _, Speaks, Subscribers, Turn, actor, path,
};
use aethereal_bloomery_journal::{Journal, ReadStats, StatsRead, VaultStats};
use aethereal_data::{Plain, Str};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use core::mem;

/// Resolved Bloomery storage paths inspected by [`Storage`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage.settings")]
#[settings]
pub struct StorageSettings {
    pub journal_root: String,
    pub wasi_cache_dir: String,
    pub reactors_cache_dir: String,
    pub sabi_toolchain_dir: String,
    pub sabi_programs_dir: String,
    pub sabi_sysroot_bundle: String,
    pub sabi_libraries_bundle: String,
}

impl StorageSettings {
    /// Converts CLI/env settings into the [`Actors`](aethereal_actor::Actors)-encodable [`StorageConfig`].
    #[must_use]
    pub fn config(&self) -> StorageConfig {
        StorageConfig {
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

/// Fault emitted if the blocking [`StorageScanner`] child cannot be spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage.scanner_unavailable")]
struct ScannerUnavailable;

/// Configuration for [`StorageScanner`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ops.storage.scanner_config")]
pub struct StorageScannerConfig;

/// Blocking child actor that walks configured Bloomery cache/asset directories on `BlockingCrew`, off the UI/actor
/// step thread.
#[derive(Debug, Plain)]
#[kind(name = "bloomery.ops.storage.scanner")]
pub struct StorageScanner;

#[actor(blocking, parent = Storage)]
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

/// Combines `SQLite`/in-memory [`VaultStats`] and off-thread [`StorageLocationsScanned`] into one
/// [`StorageSnapshot`].
#[must_use]
pub fn build_storage_snapshot(revision: u64, vault: &VaultStats, scanned: StorageLocationsScanned) -> StorageSnapshot {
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

    StorageSnapshot {
        loaded: true,
        revision,
        total_bytes,
        locations: vec![journal_location, scanned.wasi, scanned.reactors, scanned.sabi],
        journal,
    }
}

impl Storage {
    pub fn handle_begin(config: StorageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(scanner) = turn.spawn::<StorageScanner>(&(), StorageScannerConfig) else {
            return Err(Fault::new(&ScannerUnavailable)?);
        };

        Ok(Self {
            locations: config.locations,
            scanner,
            subscribers: Subscribers::new(),
            phase: RefreshPhase::Idle,
            revision: 0,
        })
    }

    pub fn handle_subscribe(&mut self, turn: &mut Turn<'_, Self, Speaks<(StorageSnapshot,)>>) {
        let who = *turn.from();
        let _ = self.subscribers.subscribe(turn, who);
    }

    pub fn handle_unsubscribe(&mut self, turn: &mut Turn<'_, Self>) {
        self.subscribers.unsubscribe(*turn.from());
    }

    pub fn handle_subscriber_ended(&mut self, ended: &Ended) {
        self.subscribers.ended(ended);
    }

    pub fn handle_refresh(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &mut self.phase {
            RefreshPhase::Idle => {
                self.phase = RefreshPhase::AwaitingBoth { follow_up: RefreshFollowUp::None };
                turn.to(path::<Journal>(())).ask(&ReadStats, &ReadingJournalStats)?;
                turn.to(self.scanner).ask(&self.locations, &ScanningLocations)?;
            }
            RefreshPhase::AwaitingBoth { follow_up }
            | RefreshPhase::AwaitingLocations { follow_up, .. }
            | RefreshPhase::AwaitingJournal { follow_up, .. } => {
                *follow_up = RefreshFollowUp::Again;
            }
        }

        Ok(())
    }

    pub fn handle_journal_stats(
        &mut self,
        (answered, ReadingJournalStats): (Answered<StatsRead>, ReadingJournalStats),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stats = match answered {
            Answered::Yes(StatsRead::Read(stats)) => stats,
            Answered::Yes(StatsRead::Failed) | Answered::No(_) => VaultStats::default(),
        };

        match mem::take(&mut self.phase) {
            RefreshPhase::AwaitingBoth { follow_up } => {
                self.phase = RefreshPhase::AwaitingLocations { journal: Box::new(stats), follow_up };
                Ok(())
            }
            RefreshPhase::AwaitingJournal { locations, follow_up } => {
                self.finish_refresh(&stats, *locations, follow_up, turn)
            }
            other @ (RefreshPhase::Idle | RefreshPhase::AwaitingLocations { .. }) => {
                self.phase = other;
                Ok(())
            }
        }
    }

    pub fn handle_locations_scanned(
        &mut self,
        (answered, ScanningLocations): (Answered<StorageLocationsScanned>, ScanningLocations),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let scanned = match answered {
            Answered::Yes(scanned) => scanned,
            Answered::No(_) => StorageLocationsScanned::default(),
        };

        match mem::take(&mut self.phase) {
            RefreshPhase::AwaitingBoth { follow_up } => {
                self.phase = RefreshPhase::AwaitingJournal { locations: Box::new(scanned), follow_up };
                Ok(())
            }
            RefreshPhase::AwaitingLocations { journal, follow_up } => {
                self.finish_refresh(&journal, scanned, follow_up, turn)
            }
            other @ (RefreshPhase::Idle | RefreshPhase::AwaitingJournal { .. }) => {
                self.phase = other;
                Ok(())
            }
        }
    }

    fn finish_refresh(
        &mut self,
        vault: &VaultStats,
        scanned: StorageLocationsScanned,
        follow_up: RefreshFollowUp,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.revision = self.revision.saturating_add(1);
        let snapshot = build_storage_snapshot(self.revision, vault, scanned);
        if !self.subscribers.references().is_empty() {
            turn.to(&self.subscribers).send(&snapshot)?;
        }

        if follow_up == RefreshFollowUp::Again && !self.subscribers.references().is_empty() {
            self.handle_refresh(turn)?;
        }

        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for Storage {
    const SECTION: &'static str = "storage";
    type Settings = StorageSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: StorageSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}
