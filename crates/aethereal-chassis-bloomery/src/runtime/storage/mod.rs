//! Re-exports [`Storage`], [`StorageConfig`], and [`StorageSettings`] from [`aethereal_bloomery_ops::storage`] and
//! resolves Bloomery's configured CLI/env paths into [`StorageSettings`].

#[cfg(test)]
mod tests;

use crate::runtime::SabiSeedSettings;
use aethereal_bloomery_journal::JournalSettings;
use aethereal_bloomery_reactor::ReactorSettings;
use aethereal_wasi::WasiSettings;

pub use aethereal_bloomery_ops::storage::{Storage, StorageConfig, StorageSettings};

/// Captures the final CLI/env-resolved paths from Bloomery's storage-bearing root settings into [`StorageSettings`].
#[must_use]
pub fn resolved_storage_settings(
    journal: &JournalSettings,
    wasi: &WasiSettings,
    reactors: &ReactorSettings,
    sabi: &SabiSeedSettings,
) -> StorageSettings {
    StorageSettings {
        journal_root: journal.root.clone(),
        wasi_cache_dir: wasi.cache_dir.clone(),
        reactors_cache_dir: reactors.cache_dir.clone(),
        sabi_toolchain_dir: sabi.toolchain_dir.clone(),
        sabi_programs_dir: sabi.programs_dir.clone(),
        sabi_sysroot_bundle: sabi.sysroot_bundle.clone(),
        sabi_libraries_bundle: sabi.libraries_bundle.clone(),
    }
}
