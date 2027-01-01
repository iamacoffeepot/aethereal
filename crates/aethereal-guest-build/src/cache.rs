//! Optional content-addressed disk cache for compiled bundled `wasm32` guest modules (ADR-0015).
//!
//! Activated only when `AETHEREAL_GUEST_WASM_CACHE` is set to a non-empty directory path. Hashes the full input set
//! of a bundled guest build — host ABI hash, build profile tier, build kind, library name, `cfg`s, `RUSTFLAGS`,
//! `rustc --version --verbose`, nearest enclosing `Cargo.lock`, all transitive local path-dependency files (keyed by
//! relative path so separate worktrees share identical keys), and all `extra_watch_dirs` files — using BLAKE3.
//!
//! The cache is strictly best-effort: any I/O error or missing tool output bypasses the cache and runs the normal
//! nested Cargo build.

use crate::{abi, deps};
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Environment variable that enables and names the shared content-addressed guest `.wasm` cache directory.
pub const CACHE_ENV_VAR: &str = "AETHEREAL_GUEST_WASM_CACHE";

/// Maximum number of cached `.wasm` guest modules retained per cache directory before oldest entries are pruned.
pub const MAX_CACHED_GUEST_MODULES: usize = 512;

/// Domain-separation tag hashed into every cache key so format revisions never collide with older entries.
const CACHE_SCHEMA_TAG: &str = "aethereal-guest-wasm-cache-v1";

/// File extension of cached guest WebAssembly modules.
const EXTENSION: &str = "wasm";

/// Process-wide unique counter for temporary files written before atomic rename. Build scripts run outside the actor
/// scheduler and may share one cache directory across concurrent processes or test threads, so one-mail-at-a-time does
/// not cover temp-file naming.
static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

/// Process-wide memoized `rustc --version --verbose` output so multi-guest build scripts invoke `rustc` once. Build
/// scripts run outside the actor scheduler, so one-mail-at-a-time does not apply here.
static RUSTC_VERSION: OnceLock<RustcVersion> = OnceLock::new();

/// Memoized result of querying the active `rustc` toolchain identity.
enum RustcVersion {
    Known(Vec<u8>),
    Unavailable,
}

/// Build profile tier that selects LTO and codegen settings for nested `wasm32` guest builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestBuildProfile {
    /// Full shipping `release` profile retaining workspace LTO settings.
    ShippingRelease,
    /// Non-shipping dev or `fast` profile using `lto=off`, `codegen-units=16`, `opt-level=s`, and `strip=symbols`.
    FastDev,
}

impl GuestBuildProfile {
    const fn tag(self) -> u8 {
        match self {
            Self::ShippingRelease => 1,
            Self::FastDev => 2,
        }
    }
}

/// Which `aethereal-guest-build` entrypoint and compiler invocation shape produce the `.wasm` artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestBuildKind {
    /// `build_self_if_bundled`: compiles the calling crate with `--cfg aethereal_guest`.
    SelfBundled,
    /// `build_crate`: compiles a nested guest crate via `cargo build --release`.
    Crate,
    /// `build_crate_variant`: compiles a nested guest crate with per-crate `--cfg` flags.
    Variant,
    /// `build_crate_with_rustflags`: compiles a nested guest crate with workspace-wide `RUSTFLAGS`.
    Rustflags,
}

impl GuestBuildKind {
    const fn tag(self) -> u8 {
        match self {
            Self::SelfBundled => 1,
            Self::Crate => 2,
            Self::Variant => 3,
            Self::Rustflags => 4,
        }
    }
}

/// Whether an atomic file write must call `sync_all` before renaming into place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteDurability {
    Durable,
    Fast,
}

/// Complete specification of a bundled guest build's cache key inputs.
#[derive(Debug, Clone, Copy)]
pub struct GuestCacheKeyInput<'a> {
    pub manifest_dir: &'a Path,
    pub target_crate_dir: &'a Path,
    pub kind: GuestBuildKind,
    pub profile: GuestBuildProfile,
    pub library: &'a str,
    pub cfgs: &'a [&'a str],
    pub rustflags: &'a str,
    pub extra_watch_dirs: &'a [&'a str],
}

/// Content-addressed on-disk directory holding prebuilt guest `.wasm` artifacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestWasmCache {
    dir: PathBuf,
    max_entries: usize,
}

impl GuestWasmCache {
    /// Creates a cache rooted at `dir` with the default [`MAX_CACHED_GUEST_MODULES`] entry cap.
    #[must_use]
    pub const fn new(dir: PathBuf) -> Self {
        Self { dir, max_entries: MAX_CACHED_GUEST_MODULES }
    }

    #[cfg(test)]
    #[must_use]
    pub const fn with_max_entries(dir: PathBuf, max_entries: usize) -> Self {
        Self { dir, max_entries }
    }

    /// Reads [`CACHE_ENV_VAR`], emitting `cargo::rerun-if-env-changed` so toggling the cache re-evaluates the build
    /// script, and returns `None` when unset or empty.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        println!("cargo::rerun-if-env-changed={CACHE_ENV_VAR}");
        env::var_os(CACHE_ENV_VAR).filter(|dir| !dir.is_empty()).map(PathBuf::from).map(Self::new)
    }

    /// Returns the on-disk cache path for hex `key`.
    #[must_use]
    pub fn entry_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.{EXTENSION}"))
    }

    /// Looks up `key` in the cache, verifies that the cached bytes form a valid WebAssembly module matching
    /// [`aethereal_actor::GUEST_ABI_HASH`], writes them atomically to `out_path`, and refreshes the entry's mtime.
    ///
    /// Corrupt or ABI-mismatched cache entries are removed and treated as a miss.
    #[must_use]
    #[allow(clippy::disallowed_methods, reason = "build script reads and refreshes cached guest wasm entries on disk")]
    pub fn lookup(&self, key: &str, out_path: &Path) -> Option<PathBuf> {
        let cache_path = self.entry_path(key);
        let wasm_bytes = fs::read(&cache_path).ok()?;
        if !is_valid_cached_wasm(&wasm_bytes) {
            let _ = fs::remove_file(&cache_path);
            return None;
        }

        write_file_atomic(out_path, &wasm_bytes, WriteDurability::Fast).ok()?;
        let _ = File::options().write(true).open(&cache_path).and_then(|file| file.set_modified(SystemTime::now()));

        Some(out_path.to_path_buf())
    }

    /// Stores the freshly built `.wasm` file at `built_wasm` into the cache under `key`, best-effort.
    #[allow(clippy::disallowed_methods, reason = "build script reads freshly built guest wasm artifact to cache it")]
    pub fn store_from_path(&self, key: &str, built_wasm: &Path) {
        let Ok(wasm_bytes) = fs::read(built_wasm) else {
            return;
        };
        self.store_bytes(key, &wasm_bytes);
    }

    /// Stores `wasm_bytes` atomically under `key` and prunes the oldest `.wasm` entries past `max_entries`,
    /// best-effort.
    pub fn store_bytes(&self, key: &str, wasm_bytes: &[u8]) {
        if !is_valid_cached_wasm(wasm_bytes) {
            return;
        }

        let cache_path = self.entry_path(key);
        if write_file_atomic(&cache_path, wasm_bytes, WriteDurability::Durable).is_ok() {
            self.prune();
        }
    }

    /// Removes the `.wasm` files touched longest ago when the directory exceeds `max_entries`, leaving non-`.wasm`
    /// files untouched.
    #[allow(clippy::disallowed_methods, reason = "build script prunes oldest cached guest wasm entries by mtime")]
    fn prune(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut cached: Vec<(SystemTime, PathBuf)> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == EXTENSION))
            .filter_map(|path| Some((fs::metadata(&path).and_then(|metadata| metadata.modified()).ok()?, path)))
            .collect();
        let excess = cached.len().saturating_sub(self.max_entries);
        if excess == 0 {
            return;
        }

        cached.sort_unstable();
        for (_, path) in cached.into_iter().take(excess) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Computes the deterministic BLAKE3 hex cache key for `input`, returning `None` if `rustc --version --verbose` fails
/// or any watched input file cannot be read.
#[must_use]
pub fn compute_cache_key(input: &GuestCacheKeyInput<'_>) -> Option<String> {
    let rustc_version_bytes = active_rustc_version()?;

    compute_cache_key_with_rustc(input, rustc_version_bytes)
}

/// Computes the BLAKE3 hex cache key using explicit `rustc_version_bytes` (separated so tests can verify toolchain
/// sensitivity deterministically).
#[allow(clippy::disallowed_methods, reason = "build script hashes watched guest dependency and asset files on disk")]
fn compute_cache_key_with_rustc(input: &GuestCacheKeyInput<'_>, rustc_version_bytes: &[u8]) -> Option<String> {
    let manifest_root = deps::canonicalize_or_normalize(input.manifest_dir);
    let target_root = deps::canonicalize_or_normalize(input.target_crate_dir);

    let mut hasher = blake3::Hasher::new();
    hash_length_prefixed(&mut hasher, CACHE_SCHEMA_TAG.as_bytes());
    hasher.update(&aethereal_actor::GUEST_ABI_HASH.to_le_bytes());
    hasher.update(&[input.profile.tag(), input.kind.tag()]);
    hash_length_prefixed(&mut hasher, input.library.as_bytes());
    hash_count(&mut hasher, input.cfgs.len());
    for cfg in input.cfgs {
        hash_length_prefixed(&mut hasher, cfg.as_bytes());
    }
    hash_length_prefixed(&mut hasher, input.rustflags.as_bytes());
    hash_length_prefixed(&mut hasher, rustc_version_bytes);

    if let Some(lock_path) = find_nearest_cargo_lock(&target_root) {
        let rel_lock = deps::relative_path(&target_root, &lock_path)?;
        let lock_bytes = fs::read(&lock_path).ok()?;
        hasher.update(&[1]);
        hash_length_prefixed(&mut hasher, normalized_path_key(&rel_lock).as_bytes());
        hash_length_prefixed(&mut hasher, &lock_bytes);
    } else {
        hasher.update(&[0]);
    }

    let mut transitive_files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for path in deps::collect_transitive_watch_paths(&target_root) {
        let metadata = fs::metadata(&path).ok()?;
        if metadata.is_dir() {
            continue;
        }
        if !metadata.is_file() {
            return None;
        }

        let rel = deps::relative_path(&target_root, &path)?;
        transitive_files.insert(normalized_path_key(&rel), path);
    }
    hash_file_map(&mut hasher, &transitive_files)?;

    let mut extra_files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for extra in input.extra_watch_dirs {
        let extra_path = deps::canonicalize_or_normalize(&manifest_root.join(extra));
        let metadata = fs::metadata(&extra_path).ok()?;
        if metadata.is_file() {
            let rel = deps::relative_path(&manifest_root, &extra_path)?;
            extra_files.insert(normalized_path_key(&rel), extra_path);
        } else if metadata.is_dir() {
            let mut collected = Vec::new();
            collect_files_recursive(&extra_path, &mut collected).ok()?;
            for file in collected {
                let rel = deps::relative_path(&manifest_root, &file)?;
                extra_files.insert(normalized_path_key(&rel), file);
            }
        } else {
            return None;
        }
    }
    hash_file_map(&mut hasher, &extra_files)?;

    Some(hasher.finalize().to_hex().to_string())
}

fn active_rustc_version() -> Option<&'static [u8]> {
    match RUSTC_VERSION.get_or_init(query_rustc_version) {
        RustcVersion::Known(bytes) => Some(bytes.as_slice()),
        RustcVersion::Unavailable => None,
    }
}

fn query_rustc_version() -> RustcVersion {
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
    let Ok(output) = Command::new(rustc).args(["--version", "--verbose"]).output() else {
        return RustcVersion::Unavailable;
    };
    if !output.status.success() || output.stdout.is_empty() {
        return RustcVersion::Unavailable;
    }

    RustcVersion::Known(output.stdout)
}

fn is_valid_cached_wasm(wasm_bytes: &[u8]) -> bool {
    wasm_bytes.starts_with(&abi::WASM_HEADER)
        && abi::verify_wasm_abi(wasm_bytes, aethereal_actor::GUEST_ABI_HASH).is_ok()
}

fn find_nearest_cargo_lock(start_dir: &Path) -> Option<PathBuf> {
    for ancestor in start_dir.ancestors() {
        let candidate = ancestor.join("Cargo.lock");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

#[allow(clippy::disallowed_methods, reason = "build script walks watched asset directories to hash their files")]
fn collect_files_recursive(root: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let metadata = fs::metadata(&path)?;
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                out.push(path);
            } else {
                return Err(io::Error::other("unsupported special file in watched directory"));
            }
        }
    }

    Ok(())
}

#[allow(clippy::disallowed_methods, reason = "build script reads watched source and asset files to compute cache key")]
fn hash_file_map(hasher: &mut blake3::Hasher, files: &BTreeMap<String, PathBuf>) -> Option<()> {
    hash_count(hasher, files.len());
    for (rel_key, file_path) in files {
        let file_bytes = fs::read(file_path).ok()?;
        hash_length_prefixed(hasher, rel_key.as_bytes());
        hash_length_prefixed(hasher, &file_bytes);
    }

    Some(())
}

fn hash_count(hasher: &mut blake3::Hasher, count: usize) {
    hasher.update(&(count as u64).to_le_bytes());
}

fn hash_length_prefixed(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn normalized_path_key(path: &Path) -> String {
    let mut key = String::new();
    for component in path.components() {
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(&component.as_os_str().to_string_lossy());
    }

    key
}

#[allow(clippy::disallowed_methods, reason = "build script writes cached guest wasm atomically via temp file + rename")]
fn write_file_atomic(target: &Path, wasm_bytes: &[u8], durability: WriteDurability) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let suffix = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    let temp = target.with_extension(format!("{}.{suffix}.tmp", process::id()));
    let written = File::create_new(&temp)
        .and_then(|mut file| {
            file.write_all(wasm_bytes)?;
            if durability == WriteDurability::Durable {
                file.sync_all()?;
            }
            Ok(())
        })
        .and_then(|()| fs::rename(&temp, target));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }

    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_actor::{ABI_SECTION, GUEST_ABI_HASH};
    use std::time::{Duration, UNIX_EPOCH};

    /// Counter ensuring parallel test threads never collide on temporary directory names.
    static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempTree(PathBuf);

    impl TempTree {
        #[allow(clippy::disallowed_methods, reason = "unit test fixture creates an isolated temp directory")]
        fn new(label: &str) -> Self {
            let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!("aethereal-guest-cache-{label}-{}-{id}", process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        #[allow(clippy::disallowed_methods, reason = "unit test fixture writes files into its temp directory")]
        fn write(&self, rel: &str, contents: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dirs");
            }
            fs::write(path, contents).expect("write fixture file");
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }
    }

    impl Drop for TempTree {
        #[allow(clippy::disallowed_methods, reason = "unit test fixture cleans up its temp directory")]
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn populate_sample_worktree(tree: &TempTree, prefix: &str) {
        let p = |rel: &str| {
            if prefix.is_empty() {
                rel.to_owned()
            } else {
                format!("{prefix}/{rel}")
            }
        };
        tree.write(&p("Cargo.lock"), "# sample lock v1\nversion = 4\n");
        tree.write(
            &p("Cargo.toml"),
            r#"
[workspace]
members = ["crates/host", "crates/dep"]

[workspace.dependencies]
dep = { path = "crates/dep" }
"#,
        );
        tree.write(
            &p("crates/host/Cargo.toml"),
            r#"
[package]
name = "host"
version = "0.1.0"
"#,
        );
        tree.write(
            &p("crates/host/guests/demo/Cargo.toml"),
            r#"
[package]
name = "demo"
version = "0.1.0"

[dependencies]
dep = { path = "../../../dep" }
"#,
        );
        tree.write(&p("crates/host/guests/demo/src/lib.rs"), "pub fn answer() -> u32 { dep::value() }\n");
        tree.write(&p("crates/host/shaders/panel.wgsl"), "// panel shader v1\n");
        tree.write(&p("crates/dep/Cargo.toml"), "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n");
        tree.write(&p("crates/dep/build.rs"), "fn main() { println!(\"cargo::rerun-if-changed=build.rs\"); }\n");
        tree.write(&p("crates/dep/src/lib.rs"), "pub const fn value() -> u32 { 42 }\n");
    }

    fn encode_var_u32(mut value: usize, out: &mut Vec<u8>) {
        loop {
            let mut byte = u8::try_from(value & 0x7f).expect("7-bit chunk fits in u8");
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);

            if value == 0 {
                break;
            }
        }
    }

    fn wasm_with_abi(abi_hash: u64, marker: &[u8]) -> Vec<u8> {
        let mut section_body = Vec::new();
        encode_var_u32(ABI_SECTION.len(), &mut section_body);
        section_body.extend_from_slice(ABI_SECTION.as_bytes());
        section_body.extend_from_slice(&abi_hash.to_le_bytes());

        let mut marker_body = Vec::new();
        encode_var_u32("test.marker".len(), &mut marker_body);
        marker_body.extend_from_slice(b"test.marker");
        marker_body.extend_from_slice(marker);

        let mut wasm = abi::WASM_HEADER.to_vec();
        wasm.push(0);
        encode_var_u32(section_body.len(), &mut wasm);
        wasm.extend_from_slice(&section_body);
        wasm.push(0);
        encode_var_u32(marker_body.len(), &mut wasm);
        wasm.extend_from_slice(&marker_body);

        wasm
    }

    #[test]
    fn separate_worktree_directories_with_identical_inputs_produce_the_exact_same_cache_key() {
        // Catches absolute worktree paths leaking into the hash, which would prevent cross-worktree cache hits.
        let wt_a = TempTree::new("wt-alpha");
        let wt_b = TempTree::new("wt-beta");
        populate_sample_worktree(&wt_a, "");
        populate_sample_worktree(&wt_b, "deep/nested/checkout");

        let host_a = wt_a.path("crates/host");
        let guest_a = wt_a.path("crates/host/guests/demo");
        let host_b = wt_b.path("deep/nested/checkout/crates/host");
        let guest_b = wt_b.path("deep/nested/checkout/crates/host/guests/demo");

        let input_a = GuestCacheKeyInput {
            manifest_dir: &host_a,
            target_crate_dir: &guest_a,
            kind: GuestBuildKind::Variant,
            profile: GuestBuildProfile::FastDev,
            library: "demo",
            cfgs: &["demo_v2"],
            rustflags: "",
            extra_watch_dirs: &["shaders"],
        };
        let input_b = GuestCacheKeyInput {
            manifest_dir: &host_b,
            target_crate_dir: &guest_b,
            kind: GuestBuildKind::Variant,
            profile: GuestBuildProfile::FastDev,
            library: "demo",
            cfgs: &["demo_v2"],
            rustflags: "",
            extra_watch_dirs: &["shaders"],
        };

        let key_a = compute_cache_key(&input_a).expect("cache key for worktree A");
        let key_b = compute_cache_key(&input_b).expect("cache key for worktree B");
        assert_eq!(key_a, key_b, "identical crates in different worktree paths must share one cache key");
    }

    #[test]
    fn cache_key_invalidates_when_any_source_build_script_asset_lock_profile_or_flags_change() {
        // Catches any unhashed build input silently serving a stale guest `.wasm` after an edit or flag change.
        let wt = TempTree::new("invalidation");
        populate_sample_worktree(&wt, "");
        let host = wt.path("crates/host");
        let guest = wt.path("crates/host/guests/demo");
        let rustc_v1 = b"rustc 1.88.0 (abc)\nhost: x86_64\n";
        let rustc_v2 = b"rustc 1.89.0 (def)\nhost: x86_64\n";

        let make_input = |kind, profile, cfgs: &'static [&'static str], rustflags: &'static str| GuestCacheKeyInput {
            manifest_dir: &host,
            target_crate_dir: &guest,
            kind,
            profile,
            library: "demo",
            cfgs,
            rustflags,
            extra_watch_dirs: &["shaders"],
        };

        let base = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::FastDev, &["v1"], ""),
            rustc_v1,
        )
        .expect("baseline key");

        let diff_cfgs = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::FastDev, &["v2"], ""),
            rustc_v1,
        )
        .expect("diff cfgs key");
        assert_ne!(base, diff_cfgs, "changing cfgs must invalidate cache key");

        let diff_rustflags = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Rustflags, GuestBuildProfile::FastDev, &[], "--cfg reactor_v2"),
            rustc_v1,
        )
        .expect("diff rustflags key");
        assert_ne!(base, diff_rustflags, "changing rustflags/kind must invalidate cache key");

        let diff_profile = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::ShippingRelease, &["v1"], ""),
            rustc_v1,
        )
        .expect("diff profile key");
        assert_ne!(base, diff_profile, "changing build profile must invalidate cache key");

        let diff_rustc = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::FastDev, &["v1"], ""),
            rustc_v2,
        )
        .expect("diff rustc key");
        assert_ne!(base, diff_rustc, "changing rustc version must invalidate cache key");

        wt.write("crates/dep/src/lib.rs", "pub const fn value() -> u32 { 43 }\n");
        let after_dep_src = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::FastDev, &["v1"], ""),
            rustc_v1,
        )
        .expect("after dep src edit");
        assert_ne!(base, after_dep_src, "editing a transitive dep source file must invalidate cache key");

        wt.write("crates/dep/build.rs", "fn main() { println!(\"cargo::rustc-cfg=changed\"); }\n");
        let after_dep_build = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::FastDev, &["v1"], ""),
            rustc_v1,
        )
        .expect("after dep build.rs edit");
        assert_ne!(after_dep_src, after_dep_build, "editing a transitive dep build.rs must invalidate cache key");

        wt.write("crates/host/shaders/panel.wgsl", "// panel shader v2\n");
        let after_extra = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::FastDev, &["v1"], ""),
            rustc_v1,
        )
        .expect("after extra watch edit");
        assert_ne!(after_dep_build, after_extra, "editing an extra_watch_dirs file must invalidate cache key");

        wt.write("Cargo.lock", "# sample lock v2\nversion = 4\n");
        let after_lock = compute_cache_key_with_rustc(
            &make_input(GuestBuildKind::Variant, GuestBuildProfile::FastDev, &["v1"], ""),
            rustc_v1,
        )
        .expect("after Cargo.lock edit");
        assert_ne!(after_extra, after_lock, "editing Cargo.lock must invalidate cache key");
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason = "unit test verifies on-disk cache hit, rejection, and cleanup")]
    fn stores_hits_valid_modules_and_rejects_corrupt_or_wrong_abi_entries() {
        // Catches corrupt or ABI-mismatched cache files being served instead of rejected and purged.
        let tree = TempTree::new("store-lookup");
        let cache = GuestWasmCache::new(tree.path("cache"));
        let out_dir = tree.path("out");
        let valid_wasm = wasm_with_abi(GUEST_ABI_HASH, b"good");

        cache.store_bytes("key-valid", &valid_wasm);
        let hit_path = out_dir.join("cached-demo.wasm");
        let loaded = cache.lookup("key-valid", &hit_path);
        assert_eq!(loaded.as_deref(), Some(hit_path.as_path()));
        assert_eq!(fs::read(&hit_path).expect("read hit wasm"), valid_wasm);

        let wrong_abi_path = cache.entry_path("key-wrong-abi");
        let wrong_abi_wasm = wasm_with_abi(GUEST_ABI_HASH ^ 0xfeed_beef, b"stale");
        fs::write(&wrong_abi_path, &wrong_abi_wasm).expect("write wrong-abi cache file");
        assert!(
            cache.lookup("key-wrong-abi", &out_dir.join("stale.wasm")).is_none(),
            "wrong-ABI cache entry must be rejected",
        );
        assert!(!wrong_abi_path.exists(), "rejected wrong-ABI cache file must be removed");

        let corrupt_path = cache.entry_path("key-corrupt");
        fs::write(&corrupt_path, b"not a wasm module").expect("write corrupt cache file");
        assert!(
            cache.lookup("key-corrupt", &out_dir.join("corrupt.wasm")).is_none(),
            "corrupt non-wasm cache entry must be rejected",
        );
        assert!(!corrupt_path.exists(), "rejected corrupt cache file must be removed");
    }

    #[test]
    #[allow(clippy::disallowed_methods, reason = "unit test ages cache files to verify LRU pruning behavior")]
    fn prunes_least_recently_used_entries_past_cap_while_preserving_active_hits_and_non_wasm_files() {
        // Catches unbounded cache growth, pruning by creation instead of last hit, or deleting non-`.wasm` files.
        let tree = TempTree::new("lru-prune");
        let cache = GuestWasmCache::with_max_entries(tree.path("cache"), 3);
        let out_dir = tree.path("out");

        let wasm_a = wasm_with_abi(GUEST_ABI_HASH, b"a");
        let wasm_b = wasm_with_abi(GUEST_ABI_HASH, b"b");
        let wasm_c = wasm_with_abi(GUEST_ABI_HASH, b"c");
        let wasm_d = wasm_with_abi(GUEST_ABI_HASH, b"d");

        cache.store_bytes("key-a", &wasm_a);
        cache.store_bytes("key-b", &wasm_b);
        cache.store_bytes("key-c", &wasm_c);

        // Age entries so key-a is oldest, key-b is middle, key-c is newest, and leave an unrelated `.tmp` file.
        for (key, seconds) in [("key-a", 10), ("key-b", 20), ("key-c", 30)] {
            File::options()
                .write(true)
                .open(cache.entry_path(key))
                .and_then(|file| file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
                .expect("age cache file");
        }
        let unrelated = tree.path("cache/in-flight.tmp");
        File::create_new(&unrelated)
            .and_then(|file| file.set_modified(UNIX_EPOCH))
            .expect("create unrelated temp file");

        // Hit key-a so its mtime refreshes to now; key-b becomes the oldest unused entry.
        assert!(cache.lookup("key-a", &out_dir.join("hit-a.wasm")).is_some());

        // Storing key-d pushes the count to 4 > cap(3), so key-b must be evicted while key-a, key-c, key-d stay.
        cache.store_bytes("key-d", &wasm_d);

        assert!(cache.entry_path("key-a").is_file(), "recently hit entry must outlive older unused entries");
        assert!(!cache.entry_path("key-b").exists(), "oldest unused entry must be pruned past cap");
        assert!(cache.entry_path("key-c").is_file());
        assert!(cache.entry_path("key-d").is_file());
        assert!(unrelated.is_file(), "non-.wasm files must never be pruned");
    }
}
