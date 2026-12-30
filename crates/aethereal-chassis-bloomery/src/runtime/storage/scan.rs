//! Off-thread filesystem scanning for Bloomery storage locations with shared/nested path deduplication.
#![allow(
    clippy::disallowed_methods,
    reason = "host storage scanner inspects configured local directories on BlockingCrew"
)]

use aethereal_bloomery_stage::{StorageLocationKind, StorageLocationStat, StorageLocationStatus};
use aethereal_data::{Plain, Str};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Configured Bloomery paths handed to [`StorageScanner`](super::StorageScanner).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.scan_locations")]
pub struct ScanStorageLocations {
    pub journal_root: Str,
    pub wasi_cache_dir: Str,
    pub reactors_cache_dir: Str,
    pub sabi_toolchain_dir: Str,
    pub sabi_programs_dir: Str,
    pub sabi_sysroot_bundle: Str,
    pub sabi_libraries_bundle: Str,
}

/// Measured on-disk folder totals returned by [`StorageScanner`](super::StorageScanner).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.storage_bridge.locations_scanned")]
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

fn disabled_location(kind: StorageLocationKind) -> StorageLocationStat {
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

/// Normalizes a path for equality/containment checks, falling back to the raw path when it does not yet exist.
fn normalize_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    Some(fs::canonicalize(&path).unwrap_or(path))
}

/// Displays a resolved path string cleanly (`canonicalize` when present, otherwise trimmed configured path).
fn display_path(raw: &str) -> Str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Str::empty();
    }
    let path = Path::new(trimmed);
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Str::copy_str(&resolved.to_string_lossy())
}

/// Recursively sums file count and byte size beneath `root`, skipping any directory in `excluded`.
fn walk_dir_excluding(root: &Path, excluded: &[PathBuf]) -> (u64, u64) {
    let mut files: u64 = 0;
    let mut bytes: u64 = 0;
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let normalized = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if excluded.iter().any(|skip| skip == &normalized) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }

    (files, bytes)
}

/// Scans one optional cache directory, excluding sibling roots if nested inside it.
fn scan_cache_dir(kind: StorageLocationKind, raw: &str, excluded: &[PathBuf]) -> StorageLocationStat {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return disabled_location(kind);
    }

    let path = Path::new(trimmed);
    let shown = display_path(trimmed);
    if !path.exists() {
        return StorageLocationStat {
            kind,
            status: StorageLocationStatus::NotYetCreated,
            path: shown,
            file_count: 0,
            bytes: 0,
            database_bytes: 0,
            blob_dir_bytes: 0,
        };
    }

    let (file_count, bytes) = walk_dir_excluding(path, excluded);
    StorageLocationStat {
        kind,
        status: StorageLocationStatus::Present,
        path: shown,
        file_count,
        bytes,
        database_bytes: 0,
        blob_dir_bytes: 0,
    }
}

/// Scans configured Sabi directories and bundles without double-counting files inside scanned directories or nested
/// cache directories.
fn scan_sabi_assets(req: &ScanStorageLocations, excluded: &[PathBuf]) -> StorageLocationStat {
    let dir_inputs = [req.sabi_toolchain_dir.as_str(), req.sabi_programs_dir.as_str()];
    let file_inputs = [req.sabi_sysroot_bundle.as_str(), req.sabi_libraries_bundle.as_str()];

    let mut configured_paths: Vec<Str> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for raw in dir_inputs {
        if let Some(norm) = normalize_path(raw) {
            if !dirs.contains(&norm) {
                dirs.push(norm);
                configured_paths.push(display_path(raw));
            }
        }
    }

    let mut standalone_files: Vec<PathBuf> = Vec::new();
    for raw in file_inputs {
        if let Some(norm) = normalize_path(raw) {
            let covered_by_dir = dirs.iter().any(|dir| norm.starts_with(dir));
            if !covered_by_dir && !standalone_files.contains(&norm) {
                standalone_files.push(norm);
                configured_paths.push(display_path(raw));
            } else if configured_paths.is_empty() {
                configured_paths.push(display_path(raw));
            }
        }
    }

    if configured_paths.is_empty() {
        return disabled_location(StorageLocationKind::SabiAssets);
    }

    let mut unique_dirs: Vec<PathBuf> = Vec::new();
    for dir in &dirs {
        if !dirs.iter().any(|other| other != dir && dir.starts_with(other)) {
            unique_dirs.push(dir.clone());
        }
    }

    let mut any_exists = false;
    let mut file_count: u64 = 0;
    let mut bytes: u64 = 0;
    let mut seen_files: BTreeSet<PathBuf> = BTreeSet::new();

    for dir in &unique_dirs {
        if dir.is_dir() {
            any_exists = true;
            let (dir_files, dir_bytes) = walk_dir_excluding(dir, excluded);
            file_count = file_count.saturating_add(dir_files);
            bytes = bytes.saturating_add(dir_bytes);
        }
    }

    for file in &standalone_files {
        if seen_files.insert(file.clone()) {
            if let Ok(meta) = fs::metadata(file) {
                if meta.is_file() {
                    any_exists = true;
                    file_count = file_count.saturating_add(1);
                    bytes = bytes.saturating_add(meta.len());
                } else if meta.is_dir() {
                    any_exists = true;
                    let (dir_files, dir_bytes) = walk_dir_excluding(file, excluded);
                    file_count = file_count.saturating_add(dir_files);
                    bytes = bytes.saturating_add(dir_bytes);
                }
            }
        }
    }

    let primary_path = configured_paths.into_iter().next().unwrap_or_default();
    let status = if any_exists {
        StorageLocationStatus::Present
    } else {
        StorageLocationStatus::NotYetCreated
    };
    StorageLocationStat {
        kind: StorageLocationKind::SabiAssets,
        status,
        path: primary_path,
        file_count,
        bytes,
        database_bytes: 0,
        blob_dir_bytes: 0,
    }
}

/// Scans all configured Bloomery folders off the step thread, guaranteeing zero double-counting for shared or nested
/// cache directories.
#[must_use]
pub fn scan_locations(req: &ScanStorageLocations) -> StorageLocationsScanned {
    let journal_norm = normalize_path(req.journal_root.as_str());
    let wasi_norm = normalize_path(req.wasi_cache_dir.as_str());
    let reactors_norm = normalize_path(req.reactors_cache_dir.as_str());

    let journal_root_path = display_path(req.journal_root.as_str());
    let journal_path = Path::new(req.journal_root.as_str().trim());
    let journal_exists = !req.journal_root.as_str().trim().is_empty() && journal_path.exists();
    let mut journal_extra_files: u64 = 0;
    if journal_exists {
        if let Ok(entries) = fs::read_dir(journal_path) {
            for entry in entries.flatten() {
                if entry.metadata().is_ok_and(|meta| meta.is_file()) {
                    journal_extra_files = journal_extra_files.saturating_add(1);
                }
            }
        }
    }

    let mut wasi_excluded = Vec::new();
    if let Some(j) = &journal_norm {
        wasi_excluded.push(j.clone());
    }
    if let Some(r) = &reactors_norm {
        if wasi_norm.as_ref().is_some_and(|w| w != r && r.starts_with(w)) {
            wasi_excluded.push(r.clone());
        }
    }
    let wasi = scan_cache_dir(StorageLocationKind::WasiCache, req.wasi_cache_dir.as_str(), &wasi_excluded);

    let reactors = if wasi_norm.is_some() && wasi_norm == reactors_norm {
        StorageLocationStat {
            kind: StorageLocationKind::ReactorsCache,
            status: StorageLocationStatus::SharedWithWasi,
            path: wasi.path.clone(),
            file_count: wasi.file_count,
            bytes: wasi.bytes,
            database_bytes: 0,
            blob_dir_bytes: 0,
        }
    } else {
        let mut reactors_excluded = Vec::new();
        if let Some(j) = &journal_norm {
            reactors_excluded.push(j.clone());
        }
        if let Some(w) = &wasi_norm {
            if reactors_norm.as_ref().is_some_and(|r| r != w && w.starts_with(r)) {
                reactors_excluded.push(w.clone());
            }
        }
        scan_cache_dir(StorageLocationKind::ReactorsCache, req.reactors_cache_dir.as_str(), &reactors_excluded)
    };

    let mut sabi_excluded = Vec::new();
    if let Some(j) = journal_norm {
        sabi_excluded.push(j);
    }
    if let Some(w) = wasi_norm {
        sabi_excluded.push(w);
    }
    if let Some(r) = reactors_norm {
        sabi_excluded.push(r);
    }
    let sabi = scan_sabi_assets(req, &sabi_excluded);

    StorageLocationsScanned { journal_root_path, journal_exists, journal_extra_files, wasi, reactors, sabi }
}
