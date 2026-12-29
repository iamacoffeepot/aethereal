//! Lightweight startup freshness check for a `WRB1` prebuilt libraries bundle relative to a local workspace source
//! directory (`--boot.source-dir`, ADR-0071).
//!
//! When `cargo xtask pack-sabi-base` wrote a `<bundle>.sources.toml` sidecar beside the bundle, each listed workspace
//! crate directory is snapshotted via [`snapshot_directory`] with [`default_workspace_filter`] and compared by BLAKE3
//! digest. When no sidecar exists (such as an older prebuilt bundle), file modification times of workspace `Cargo.toml`
//! and `.rs` files under `crates/` are compared against the bundle's own modification time.

#![allow(
    clippy::disallowed_methods,
    reason = "base-bundle freshness reads run on a blocking worker outside actor turns, as SabiSeed does"
)]

use aethereal_bloomery_tree::MemoryStore;
use aethereal_bloomery_tree::archive::{default_workspace_filter, import_archive, snapshot_directory};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Suffix appended to a bundle path by `cargo xtask pack-sabi-base` for its per-crate source-digest sidecar.
const SOURCES_SIDECAR_SUFFIX: &str = ".sources.toml";

/// Result of checking a prebuilt base bundle against a local workspace source directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseFreshness {
    /// Every checked workspace crate matches the bundle.
    Fresh,
    /// One or more workspace crates differ from (or are newer than) the bundle.
    Stale {
        /// Workspace-relative crate directories that appear stale.
        crates: Vec<String>,
        /// True when verified by exact BLAKE3 digests from `<bundle>.sources.toml`; false when inferred from mtimes.
        via_sidecar: bool,
    },
}

/// Sidecar path beside `bundle_path` (`<bundle>.sources.toml`).
#[must_use]
pub fn sidecar_path(bundle_path: &Path) -> PathBuf {
    let mut name = OsString::from(bundle_path.as_os_str());
    name.push(SOURCES_SIDECAR_SUFFIX);

    PathBuf::from(name)
}

/// Checks whether `bundle_path` matches the workspace sources under `source_dir`.
///
/// Returns `None` when the bundle or source directory cannot be inspected (non-blocking, best-effort guard).
#[must_use]
pub fn check_base_freshness(bundle_path: &Path, source_dir: &Path) -> Option<BaseFreshness> {
    if !bundle_path.is_file() || !source_dir.is_dir() {
        return None;
    }

    let sidecar = sidecar_path(bundle_path);
    if let Ok(text) = fs::read_to_string(&sidecar) {
        if let Some(expected) = parse_sidecar(&text) {
            return Some(check_against_sidecar(&expected, source_dir));
        }
    }

    check_against_mtime(bundle_path, source_dir)
}

/// Parses `[crates]` entries mapping workspace-relative crate paths to hex digests from a sidecar TOML document.
fn parse_sidecar(text: &str) -> Option<BTreeMap<String, String>> {
    let table: toml::Table = text.parse().ok()?;
    let crates = table.get("crates")?.as_table()?;
    let mut map = BTreeMap::new();
    for (path, digest) in crates {
        if let Some(hex) = digest.as_str() {
            map.insert(path.clone(), hex.to_owned());
        }
    }

    Some(map)
}

/// Compares each crate recorded in `expected` against its live workspace snapshot under `source_dir`.
fn check_against_sidecar(expected: &BTreeMap<String, String>, source_dir: &Path) -> BaseFreshness {
    let mut stale = Vec::new();
    for (rel_dir, recorded) in expected {
        let dir = source_dir.join(rel_dir);
        let live = crate_digest(&dir);
        if live.as_deref() != Some(recorded.as_str()) {
            stale.push(rel_dir.clone());
        }
    }

    if stale.is_empty() {
        BaseFreshness::Fresh
    } else {
        BaseFreshness::Stale { crates: stale, via_sidecar: true }
    }
}

/// Deterministic BLAKE3 digest of `crate_dir` using `aethereal-bloomery-tree`'s workspace snapshot filter.
fn crate_digest(crate_dir: &Path) -> Option<String> {
    let archive = snapshot_directory(crate_dir, default_workspace_filter).ok()?;
    let mut store = MemoryStore::new();
    let tree_ref = import_archive(&archive, &mut store).ok()?;

    Some(tree_ref.digest().to_string())
}

/// Fallback freshness check when no sidecar exists: flags workspace crate directories under `source_dir/crates` that
/// contain a `Cargo.toml` or `.rs` source file modified more recently than `bundle_path`.
fn check_against_mtime(bundle_path: &Path, source_dir: &Path) -> Option<BaseFreshness> {
    let bundle_mtime = fs::metadata(bundle_path).ok()?.modified().ok()?;
    let crates_root = source_dir.join("crates");
    if !crates_root.is_dir() {
        return Some(BaseFreshness::Fresh);
    }

    let mut stale = BTreeSet::new();
    let mut stack: Vec<(PathBuf, Option<PathBuf>)> = vec![(crates_root, None)];
    while let Some((dir, current_crate)) = stack.pop() {
        let owner = if dir.join("Cargo.toml").is_file() {
            Some(dir.clone())
        } else {
            current_crate
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let is_dir = meta.is_dir();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if is_dir {
                if name != "target" && name != ".git" {
                    stack.push((path, owner.clone()));
                }
                continue;
            }
            let is_source = name == "Cargo.toml" || path.extension().is_some_and(|ext| ext == "rs");
            if !is_source {
                continue;
            }
            if is_newer(&meta, bundle_mtime) {
                if let Some(crate_dir) = &owner {
                    if let Ok(rel) = crate_dir.strip_prefix(source_dir) {
                        stale.insert(rel.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
        }
    }

    if stale.is_empty() {
        Some(BaseFreshness::Fresh)
    } else {
        Some(BaseFreshness::Stale { crates: stale.into_iter().collect(), via_sidecar: false })
    }
}

/// Whether `meta`'s modification time is strictly newer than `reference`.
fn is_newer(meta: &fs::Metadata, reference: SystemTime) -> bool {
    meta.modified().is_ok_and(|modified| modified > reference)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::process;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("aethereal-freshness-{}-{label}-{id}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("temp dir: {e}"));
        dir
    }

    #[test]
    fn sidecar_check_reports_fresh_when_matching_and_stale_when_workspace_crate_changes() {
        // Catches startup base-bundle freshness missing a modified workspace crate or falsely flagging a matching one.
        let root = temp_dir("sidecar");
        let crate_dir = root.join("crates").join("sample");
        fs::create_dir_all(crate_dir.join("src")).unwrap_or_else(|e| panic!("{e}"));
        fs::write(crate_dir.join("Cargo.toml"), b"[package]\nname = \"sample\"\n").unwrap_or_else(|e| panic!("{e}"));
        fs::write(crate_dir.join("src").join("lib.rs"), b"pub fn a() -> u32 { 1 }").unwrap_or_else(|e| panic!("{e}"));
        let bundle = root.join("base.bundle.gz");
        fs::write(&bundle, b"WRB1").unwrap_or_else(|e| panic!("{e}"));

        let digest = crate_digest(&crate_dir).unwrap_or_else(|| panic!("digest computes"));
        let sidecar = sidecar_path(&bundle);
        let sidecar_text = format!("[crates]\n\"crates/sample\" = \"{digest}\"\n");
        fs::write(&sidecar, sidecar_text).unwrap_or_else(|e| panic!("{e}"));

        assert_eq!(check_base_freshness(&bundle, &root), Some(BaseFreshness::Fresh));

        fs::write(crate_dir.join("src").join("lib.rs"), b"pub fn a() -> u32 { 2 }").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            check_base_freshness(&bundle, &root),
            Some(BaseFreshness::Stale { crates: vec![String::from("crates/sample")], via_sidecar: true })
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mtime_fallback_flags_crates_newer_than_bundle_when_sidecar_is_absent() {
        // Catches bundles packed before `.sources.toml` sidecars existed silently passing when workspace sources are
        // strictly newer than the bundle file.
        let root = temp_dir("mtime");
        let crate_dir = root.join("crates").join("sample");
        fs::create_dir_all(crate_dir.join("src")).unwrap_or_else(|e| panic!("{e}"));
        fs::write(crate_dir.join("Cargo.toml"), b"[package]\nname = \"sample\"\n").unwrap_or_else(|e| panic!("{e}"));
        let lib = crate_dir.join("src").join("lib.rs");
        fs::write(&lib, b"pub fn a() -> u32 { 1 }").unwrap_or_else(|e| panic!("{e}"));
        let bundle = root.join("base.bundle.gz");
        fs::write(&bundle, b"WRB1").unwrap_or_else(|e| panic!("{e}"));

        let older = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let newer = older + Duration::from_mins(1);
        fs::File::options()
            .write(true)
            .open(&bundle)
            .and_then(|f| f.set_modified(older))
            .unwrap_or_else(|e| panic!("{e}"));
        fs::File::options()
            .write(true)
            .open(&lib)
            .and_then(|f| f.set_modified(newer))
            .unwrap_or_else(|e| panic!("{e}"));

        assert_eq!(
            check_base_freshness(&bundle, &root),
            Some(BaseFreshness::Stale { crates: vec![String::from("crates/sample")], via_sidecar: false })
        );

        let _ = fs::remove_dir_all(&root);
    }
}
