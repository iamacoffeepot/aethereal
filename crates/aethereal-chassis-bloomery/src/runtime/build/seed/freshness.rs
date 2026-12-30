//! Lightweight startup freshness check of a `WRB1` prebuilt libraries bundle (ADR-0071).
//!
//! The guest ABI `cargo xtask pack-sabi-base` recorded in the `<bundle>.sources.toml` sidecar is compared with this
//! binary's on every launch, as a guest built over a bundle of another ABI does not run here.
//!
//! With a local workspace source directory (`--boot.source-dir`), each workspace crate directory the sidecar lists is
//! then snapshotted via [`snapshot_directory`] with [`default_workspace_filter`] and compared by BLAKE3 digest. When no
//! sidecar lists any (such as an older prebuilt bundle), file modification times of workspace `Cargo.toml` and `.rs`
//! files under `crates/` are compared against the bundle's own modification time.

#![allow(
    clippy::disallowed_methods,
    reason = "base-bundle freshness reads run on a blocking worker outside actor turns, as SabiSeed does"
)]

use super::abi::AbiStamp;
use aethereal_bloomery_tree::MemoryStore;
use aethereal_bloomery_tree::archive::{default_workspace_filter, import_archive, snapshot_directory};
use aethereal_data::{Plain, Str};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Suffix appended to a bundle path by `cargo xtask pack-sabi-base` for its guest ABI and source-digest sidecar.
const SOURCES_SIDECAR_SUFFIX: &str = ".sources.toml";

/// What a prebuilt base bundle is checked against besides this binary's guest ABI.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.freshness_source")]
pub enum FreshnessSource {
    /// Nothing: this launch names no workspace source directory.
    Standalone,
    /// The local workspace source directory (`--boot.source-dir`).
    Directory(Str),
}

impl FreshnessSource {
    /// The workspace source directory, when there is one.
    #[must_use]
    pub fn directory(&self) -> Option<&Path> {
        match self {
            Self::Standalone => None,
            Self::Directory(dir) => Some(Path::new(dir.as_str())),
        }
    }
}

impl fmt::Display for FreshnessSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standalone => f.write_str("no source directory"),
            Self::Directory(dir) => f.write_str(dir.as_str()),
        }
    }
}

/// Result of checking a prebuilt base bundle against this binary and a local workspace source directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseFreshness {
    /// Everything checked matches the bundle.
    Fresh,
    /// The bundle was built with another guest ABI than this binary's: guests built over it do not run here.
    AbiMismatch { bundle: AbiStamp, host: AbiStamp },
    /// The bundle's sidecar is missing or records no whole `guest_abi_hash`, and there is no source directory to compare.
    MissingAbiMetadata,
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

/// Checks whether `bundle_path` matches this binary's guest ABI, and then the workspace sources under `source_dir`.
///
/// The ABI is checked first, with or without a source directory. A `source_dir` that is not a directory counts as none.
/// Returns `None` when the bundle cannot be inspected (non-blocking, best-effort guard).
#[must_use]
pub fn check_base_freshness(bundle_path: &Path, source_dir: Option<&Path>) -> Option<BaseFreshness> {
    if !bundle_path.is_file() {
        return None;
    }

    let sidecar = read_sidecar(bundle_path);
    let host = AbiStamp::HOST;
    let recorded = AbiStamp::read(&sidecar);
    if let Some(bundle) = recorded.filter(|bundle| *bundle != host) {
        return Some(BaseFreshness::AbiMismatch { bundle, host });
    }

    match (source_dir.filter(|dir| dir.is_dir()), recorded) {
        (Some(dir), _) => check_against_source(&sidecar, bundle_path, dir),
        (None, Some(_)) => Some(BaseFreshness::Fresh),
        (None, None) => Some(BaseFreshness::MissingAbiMetadata),
    }
}

/// The sidecar beside `bundle_path`: empty when it is missing or does not read, as neither records anything.
fn read_sidecar(bundle_path: &Path) -> toml::Table {
    let text = fs::read_to_string(sidecar_path(bundle_path)).unwrap_or_default();

    text.parse().unwrap_or_default()
}

/// Compares the workspace sources under `source_dir` by the digests `sidecar` lists, or by age when it lists none.
fn check_against_source(sidecar: &toml::Table, bundle_path: &Path, source_dir: &Path) -> Option<BaseFreshness> {
    match crate_digests(sidecar) {
        Some(expected) => Some(check_against_sidecar(&expected, source_dir)),
        None => check_against_mtime(bundle_path, source_dir),
    }
}

/// The `[crates]` entries of `sidecar`, mapping workspace-relative crate paths to hex digests.
fn crate_digests(sidecar: &toml::Table) -> Option<BTreeMap<String, String>> {
    let crates = sidecar.get("crates")?.as_table()?;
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

        assert_eq!(check_base_freshness(&bundle, Some(&root)), Some(BaseFreshness::Fresh));

        fs::write(crate_dir.join("src").join("lib.rs"), b"pub fn a() -> u32 { 2 }").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            check_base_freshness(&bundle, Some(&root)),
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
            check_base_freshness(&bundle, Some(&root)),
            Some(BaseFreshness::Stale { crates: vec![String::from("crates/sample")], via_sidecar: false })
        );

        let _ = fs::remove_dir_all(&root);
    }
}
