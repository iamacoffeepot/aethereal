//! Build-script helper that compiles bundled WebAssembly guest `cdylib` crates for `wasm32-unknown-unknown` into a
//! shared `guest-wasm` target directory so host crates can embed guest and Bloomery bundles via `include_bytes!`
//! (ADR-0015, ADR-0054, ADR-0064, ADR-0065).
//!
//! Automatically walks each guest crate's `Cargo.toml` (and enclosing `[workspace]` manifest when `workspace = true`
//! is used) to emit `cargo::rerun-if-changed` directives for every transitive local path dependency's `Cargo.toml`,
//! `build.rs`, and `src/` directory without invoking `cargo metadata` recursively.
//!
//! When `AETHEREAL_GUEST_WASM_CACHE` is set to a directory path, compiled `.wasm` modules are cached and reused across
//! target directories and worktrees keyed by BLAKE3 over all build inputs and watched sources.
//!
//! **A native-only build helper**: compiles empty on `wasm32`.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

mod abi;
mod cache;
mod deps;

pub use abi::{AbiMismatch, abi_target_subdir, find_custom_section, invalidate_stale_cached_wasm, verify_wasm_abi};
pub use deps::{collect_transitive_watch_paths, watch_transitive_path_deps};

use cache::{GuestBuildKind, GuestBuildProfile, GuestCacheKeyInput, GuestWasmCache};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Minimal valid empty WebAssembly module header, written when `AETHEREAL_STUB_BUNDLED_WASM=1` skips compiling bundled
/// `cdylib`s during lint-only passes (`clippy`, `rustdoc`) that never execute the embedded bytes.
const STUB_WASM: &[u8] = &abi::WASM_HEADER;

/// Compiles the calling crate itself as a `wasm32-unknown-unknown` `cdylib` with `--cfg aethereal_guest` when the
/// `bundled` Cargo feature is enabled and the current target is not `wasm32`, returning the built `.wasm` path so the
/// caller's `build.rs` can emit its `cargo::rustc-env=<VAR>=<path>` directive directly.
///
/// Always emits `cargo::rustc-check-cfg=cfg(aethereal_guest)` so `#[cfg(aethereal_guest)]` in the crate never triggers
/// `unexpected_cfgs` warnings.
///
/// Automatically emits `cargo::rerun-if-changed` directives for this crate and all of its transitive local path
/// dependencies (`Cargo.toml`, `build.rs`, and `src/`). `extra_watch_dirs` lists any additional paths (relative to
/// `CARGO_MANIFEST_DIR`) beyond Rust crate sources, such as shader or asset directories.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing or if the nested wasm32 build fails.
#[must_use]
pub fn build_self_if_bundled(extra_watch_dirs: &[&str]) -> Option<PathBuf> {
    println!("cargo::rustc-check-cfg=cfg(aethereal_guest)");
    if !should_build_bundled() {
        return None;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let package = env::var("CARGO_PKG_NAME").expect("CARGO_PKG_NAME is set");
    let manifest = manifest_dir.join("Cargo.toml");
    watch_transitive_path_deps(&manifest_dir, extra_watch_dirs);

    if let Some(stub) = stub_wasm_if_requested(&package) {
        return Some(stub);
    }

    let library = package.replace('-', "_");
    let key_input = GuestCacheKeyInput {
        manifest_dir: &manifest_dir,
        target_crate_dir: &manifest_dir,
        kind: GuestBuildKind::SelfBundled,
        profile: current_build_profile(),
        library: &library,
        cfgs: &["aethereal_guest"],
        rustflags: "",
        extra_watch_dirs,
    };

    let wasm = build_or_reuse_cached(&key_input, &format!("cached-{package}.wasm"), || {
        let target_dir =
            guest_target_dir(&manifest_dir, &abi_target_subdir("guest-wasm", aethereal_actor::GUEST_ABI_HASH));
        let built = target_dir.join("wasm32-unknown-unknown/release").join(format!("{library}.wasm"));
        let _ = invalidate_stale_cached_wasm(&built, aethereal_actor::GUEST_ABI_HASH);

        let mut command = base_cargo_command();
        command
            .args([
                "rustc",
                "--release",
                "--target",
                "wasm32-unknown-unknown",
                "--lib",
                "--crate-type",
                "cdylib",
                "--manifest-path",
            ])
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .args(["--", "--cfg", "aethereal_guest"]);

        run_checked(&mut command, &package);
        abi::assert_built_wasm_matches_host_abi(&built, &package);

        built
    });

    Some(wasm)
}

/// Compiles a nested guest or Bloomery bundle crate at `manifest_rel` (relative to `CARGO_MANIFEST_DIR`) for
/// `wasm32-unknown-unknown` on native targets, returning `None` when targeting `wasm32`.
///
/// Shares the `guest-wasm` target directory so common `wasm32` dependencies compile once across all guest modules, and
/// automatically watches all transitive local path dependencies of `manifest_rel` plus `extra_watch_dirs`.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing or if the nested wasm32 build fails.
#[must_use]
pub fn build_crate(manifest_rel: &str, library: &str, extra_watch_dirs: &[&str]) -> Option<PathBuf> {
    if !is_native_target() {
        return None;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let manifest = manifest_dir.join(manifest_rel);
    let target_crate_dir = manifest.parent().unwrap_or(&manifest_dir);
    deps::watch_transitive_path_deps_from(&manifest_dir, target_crate_dir, extra_watch_dirs);

    if let Some(stub) = stub_wasm_if_requested(library) {
        return Some(stub);
    }

    let key_input = GuestCacheKeyInput {
        manifest_dir: &manifest_dir,
        target_crate_dir,
        kind: GuestBuildKind::Crate,
        profile: current_build_profile(),
        library,
        cfgs: &[],
        rustflags: "",
        extra_watch_dirs,
    };

    let wasm = build_or_reuse_cached(&key_input, &format!("cached-{library}.wasm"), || {
        let target_dir =
            guest_target_dir(&manifest_dir, &abi_target_subdir("guest-wasm", aethereal_actor::GUEST_ABI_HASH));
        let built = target_dir.join("wasm32-unknown-unknown/release").join(format!("{library}.wasm"));
        let _ = invalidate_stale_cached_wasm(&built, aethereal_actor::GUEST_ABI_HASH);

        let mut command = base_cargo_command();
        command
            .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir);

        run_checked(&mut command, library);
        abi::assert_built_wasm_matches_host_abi(&built, library);

        built
    });

    Some(wasm)
}

/// Compiles a nested guest or Bloomery bundle crate at `manifest_rel` when the `bundled` Cargo feature is enabled and
/// the current target is not `wasm32` (see [`build_crate`]).
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing or if the nested wasm32 build fails.
#[must_use]
pub fn build_crate_if_bundled(manifest_rel: &str, library: &str, extra_watch_dirs: &[&str]) -> Option<PathBuf> {
    if !should_build_bundled() {
        return None;
    }

    build_crate(manifest_rel, library, extra_watch_dirs)
}

/// Compiles the guest crate at `manifest_rel` (relative to `CARGO_MANIFEST_DIR`) as a `wasm32-unknown-unknown`
/// `cdylib` with `--cfg <cfg>` for each of `cfgs`, set on that crate alone, on native targets, and copies its module
/// to `OUT_DIR/<variant>.wasm`, returning `None` when targeting `wasm32`.
///
/// One crate built with different `cfgs` writes one path in the shared `guest-wasm` target directory, so each build is
/// copied out before the next: its dependencies, built without the cfgs, compile once for every variant, and only the
/// crate itself is compiled again.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing, if the nested wasm32 build fails, or if
/// its module cannot be copied out.
#[must_use]
#[allow(clippy::disallowed_methods, reason = "a build script copies what it built into its own output directory")]
pub fn build_crate_variant(
    manifest_rel: &str,
    library: &str,
    cfgs: &[&str],
    variant: &str,
    extra_watch_dirs: &[&str],
) -> Option<PathBuf> {
    if !is_native_target() {
        return None;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    let manifest = manifest_dir.join(manifest_rel);
    let target_crate_dir = manifest.parent().unwrap_or(&manifest_dir);
    deps::watch_transitive_path_deps_from(&manifest_dir, target_crate_dir, extra_watch_dirs);

    if let Some(stub) = stub_wasm_if_requested(variant) {
        return Some(stub);
    }

    let key_input = GuestCacheKeyInput {
        manifest_dir: &manifest_dir,
        target_crate_dir,
        kind: GuestBuildKind::Variant,
        profile: current_build_profile(),
        library,
        cfgs,
        rustflags: "",
        extra_watch_dirs,
    };

    let out_filename = format!("{variant}.wasm");
    let copied = build_or_reuse_cached(&key_input, &out_filename, || {
        let target_dir =
            guest_target_dir(&manifest_dir, &abi_target_subdir("guest-wasm", aethereal_actor::GUEST_ABI_HASH));
        let built = target_dir.join("wasm32-unknown-unknown/release").join(format!("{library}.wasm"));
        let _ = invalidate_stale_cached_wasm(&built, aethereal_actor::GUEST_ABI_HASH);

        let mut command = base_cargo_command();
        command
            .args([
                "rustc",
                "--release",
                "--target",
                "wasm32-unknown-unknown",
                "--lib",
                "--crate-type",
                "cdylib",
                "--manifest-path",
            ])
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .arg("--");
        for cfg in cfgs {
            command.args(["--cfg", cfg]);
        }

        run_checked(&mut command, variant);
        abi::assert_built_wasm_matches_host_abi(&built, variant);

        let destination = out.join(&out_filename);
        fs::copy(&built, &destination).expect("copy the guest variant's module out of the shared target directory");

        destination
    });

    Some(copied)
}

/// Compiles a guest crate variant when the `bundled` Cargo feature is enabled on native targets (see
/// [`build_crate_variant`]).
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing, if the nested wasm32 build fails, or if
/// its module cannot be copied out.
#[must_use]
pub fn build_crate_variant_if_bundled(
    manifest_rel: &str,
    library: &str,
    cfgs: &[&str],
    variant: &str,
    extra_watch_dirs: &[&str],
) -> Option<PathBuf> {
    if !should_build_bundled() {
        return None;
    }

    build_crate_variant(manifest_rel, library, cfgs, variant, extra_watch_dirs)
}

/// Compiles a guest crate whose `rustflags` must apply across both the crate and its workspace dependencies (such as a
/// paired view+reactor v2 cfg), using a persistent shared `guest-wasm-<bucket>` target directory on native targets and
/// returning `None` when targeting `wasm32`.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing or if the nested wasm32 build fails.
#[must_use]
pub fn build_crate_with_rustflags(
    manifest_rel: &str,
    library: &str,
    bucket: &str,
    rustflags: &str,
    extra_watch_dirs: &[&str],
) -> Option<PathBuf> {
    if !is_native_target() {
        return None;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let manifest = manifest_dir.join(manifest_rel);
    let target_crate_dir = manifest.parent().unwrap_or(&manifest_dir);
    deps::watch_transitive_path_deps_from(&manifest_dir, target_crate_dir, extra_watch_dirs);

    if let Some(stub) = stub_wasm_if_requested(&format!("{library}-{bucket}")) {
        return Some(stub);
    }

    let key_input = GuestCacheKeyInput {
        manifest_dir: &manifest_dir,
        target_crate_dir,
        kind: GuestBuildKind::Rustflags,
        profile: current_build_profile(),
        library,
        cfgs: &[],
        rustflags,
        extra_watch_dirs,
    };

    let wasm = build_or_reuse_cached(&key_input, &format!("cached-{library}-{bucket}.wasm"), || {
        let subdir = abi_target_subdir(&format!("guest-wasm-{bucket}"), aethereal_actor::GUEST_ABI_HASH);
        let target_dir = guest_target_dir(&manifest_dir, &subdir);
        let built = target_dir.join("wasm32-unknown-unknown/release").join(format!("{library}.wasm"));
        let _ = invalidate_stale_cached_wasm(&built, aethereal_actor::GUEST_ABI_HASH);

        let mut command = base_cargo_command();
        command
            .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir);
        if !rustflags.is_empty() {
            command.env("RUSTFLAGS", rustflags);
        }

        run_checked(&mut command, library);
        abi::assert_built_wasm_matches_host_abi(&built, library);

        built
    });

    Some(wasm)
}

/// Checks the optional content-addressed guest `.wasm` cache for `key_input`, returning the cached artifact copied into
/// `OUT_DIR/<out_filename>` on a hit, or running `build` on a miss and populating the cache best-effort.
fn build_or_reuse_cached<F>(key_input: &GuestCacheKeyInput<'_>, out_filename: &str, build: F) -> PathBuf
where
    F: FnOnce() -> PathBuf,
{
    let disk_cache = GuestWasmCache::from_env();
    let cache_key = disk_cache.as_ref().and_then(|_| cache::compute_cache_key(key_input));
    if let (Some(disk), Some(key)) = (&disk_cache, &cache_key) {
        let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set"));
        let out_path = out_dir.join(out_filename);
        if let Some(hit) = disk.lookup(key, &out_path) {
            return hit;
        }
    }

    let artifact = build();
    if let (Some(disk), Some(key)) = (&disk_cache, &cache_key) {
        disk.store_from_path(key, &artifact);
    }

    artifact
}

/// Whether the outer Cargo target is native (not `wasm32`).
fn is_native_target() -> bool {
    env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32")
}

/// Whether the current build should compile bundled `wasm32` artifacts.
fn should_build_bundled() -> bool {
    println!("cargo::rerun-if-env-changed=CARGO_FEATURE_BUNDLED");
    env::var_os("CARGO_FEATURE_BUNDLED").is_some() && is_native_target()
}

/// Whether `entry` matches a guest's Cargo `package` name or nested `label` (treating `-` and `_` equivalently so
/// callers can pass either `aethereal-bloomery-views` or `aethereal_bloomery_views`).
fn matches_guest_selector(entry: &str, package: &str, label: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return false;
    }

    let normalized = trimmed.replace('-', "_");
    let package_normalized = package.replace('-', "_");
    trimmed == package || trimmed == label || normalized == label || normalized == package_normalized
}

/// Whether `AETHEREAL_STUB_BUNDLED_WASM` value `setting` requests stubbing `package` or `label`: `"1"` stubs every
/// guest, and a comma-separated list stubs only the named packages or labels.
fn should_stub_package(setting: &str, package: &str, label: &str) -> bool {
    setting == "1" || setting.split(',').any(|entry| matches_guest_selector(entry, package, label))
}

/// Whether `AETHEREAL_ONLY_BUNDLED_WASM` value `setting` requests stubbing `package` and `label` because neither is
/// named in the non-empty comma-separated allowlist of guests to build for real.
fn should_stub_unless_only(setting: &str, package: &str, label: &str) -> bool {
    let has_entries = setting.split(',').any(|entry| !entry.trim().is_empty());
    if !has_entries {
        return false;
    }

    !setting.split(',').any(|entry| matches_guest_selector(entry, package, label))
}

/// Writes and returns a valid minimal stub `.wasm` when `AETHEREAL_STUB_BUNDLED_WASM` stubs this guest (`"1"` for
/// lint-only passes, or a comma-separated list of crate names or labels) or when `AETHEREAL_ONLY_BUNDLED_WASM` lists
/// specific guests to build for real and omits this one.
#[allow(clippy::disallowed_methods, reason = "a build script writes its stub artifact into OUT_DIR")]
fn stub_wasm_if_requested(label: &str) -> Option<PathBuf> {
    println!("cargo::rerun-if-env-changed=AETHEREAL_STUB_BUNDLED_WASM");
    println!("cargo::rerun-if-env-changed=AETHEREAL_ONLY_BUNDLED_WASM");
    let package = env::var("CARGO_PKG_NAME").unwrap_or_default();
    let stubbed_by_list = env::var("AETHEREAL_STUB_BUNDLED_WASM")
        .ok()
        .is_some_and(|setting| should_stub_package(&setting, &package, label));
    let stubbed_by_only = env::var("AETHEREAL_ONLY_BUNDLED_WASM")
        .ok()
        .is_some_and(|setting| should_stub_unless_only(&setting, &package, label));
    let should_stub = stubbed_by_list || stubbed_by_only;
    if !should_stub {
        return None;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    let stub = out.join(format!("stub-{label}.wasm"));
    fs::write(&stub, STUB_WASM).expect("write stub wasm module to OUT_DIR");

    Some(stub)
}

/// Whether the outer build is the full shipping `release` profile (not `debug` or custom profiles like `fast`, which
/// Cargo also reports as `PROFILE=release` because they inherit from `release`).
fn is_shipping_release_profile() -> bool {
    if env::var("PROFILE").as_deref() != Ok("release") {
        return false;
    }
    if let Some(out) = env::var_os("OUT_DIR").map(PathBuf::from) {
        for ancestor in out.ancestors() {
            if ancestor.file_name().is_some_and(|name| name == "build") {
                return ancestor.parent().and_then(Path::file_name).is_some_and(|name| name == "release");
            }
        }
    }

    true
}

/// Classifies the active outer Cargo profile into [`GuestBuildProfile`].
fn current_build_profile() -> GuestBuildProfile {
    if is_shipping_release_profile() {
        GuestBuildProfile::ShippingRelease
    } else {
        GuestBuildProfile::FastDev
    }
}

/// Creates a clean nested Cargo invocation stripped of outer host rustflags/wrappers, with job slots of its own.
///
/// A build script holds one of the outer build's job slots until it returns. Those of many packages build guests at
/// once, and all but one wait on the lock of the shared `guest-wasm` directory, so together they hold nearly every
/// slot while they compile nothing. A nested build that drew its slots from the same job server would then compile its
/// guest one crate at a time, with the rest of the workspace waiting on it, so it runs its own, as wide as the outer
/// build's (`NUM_JOBS`).
fn base_cargo_command() -> Command {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CLIPPY_ARGS")
        .env_remove("CARGO_MAKEFLAGS")
        .env_remove("MAKEFLAGS")
        .env_remove("MFLAGS");
    if let Some(jobs) = env::var_os("NUM_JOBS") {
        command.env("CARGO_BUILD_JOBS", jobs);
    }
    // Disable LTO outside shipping releases: `lto=off` enables `-C embed-bitcode=no` and skips ThinLTO, cutting
    // `desk` leaf rebuilds by ~26% (34.9s -> 25.8s) with only +1.7% module size (6.00 MiB -> 6.10 MiB), while
    // shipping `release` builds retain workspace LTO.
    if !is_shipping_release_profile() {
        command
            .env("CARGO_PROFILE_RELEASE_LTO", "off")
            .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "16")
            .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "s")
            .env("CARGO_PROFILE_RELEASE_STRIP", "symbols");
    }

    command
}

/// Executes `command` and panics with a clear label if it fails.
fn run_checked(command: &mut Command, label: &str) {
    let status = command.status().expect("spawn cargo for bundled guest wasm");
    assert!(status.success(), "bundled guest build failed for {label}");
}

/// Resolves the shared `<subdir>` target directory beneath `CARGO_TARGET_DIR` (if set) or the nearest ancestor
/// `target/` directory above `OUT_DIR`.
fn guest_target_dir(manifest_dir: &Path, subdir: &str) -> PathBuf {
    if let Some(dir) = env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(dir).join(subdir);
    }
    if let Some(out) = env::var_os("OUT_DIR").map(PathBuf::from) {
        // OUT_DIR is `<target>/<profile>/build/<pkg>-<hash>/out` (or `<target>/<triple>/<profile>/build/...`).
        for ancestor in out.ancestors() {
            if ancestor.file_name().is_some_and(|name| name == "build") {
                if let Some(target) = ancestor.parent().and_then(Path::parent) {
                    return target.join(subdir);
                }
            }
        }
    }

    manifest_dir.join("target").join(subdir)
}

#[cfg(test)]
mod tests {
    use super::{should_stub_package, should_stub_unless_only};

    #[test]
    fn stub_setting_matches_wildcard_or_named_packages_only() {
        // Catches a broken list parser that either stubs every crate or misses named test-only guest crates or labels.
        assert!(should_stub_package("1", "aethereal-chassis-headless", "aethereal_guest_echo"));
        assert!(should_stub_package(
            "aethereal-chassis-headless,aethereal-ichor-mesh",
            "aethereal-chassis-headless",
            "aethereal_guest_echo",
        ));
        assert!(should_stub_package(
            "aethereal-chassis-headless, aethereal-ichor-mesh",
            "aethereal-ichor-mesh",
            "aethereal_ichor_mesh",
        ));
        assert!(should_stub_package(
            "aethereal-bloomery-views",
            "aethereal-chassis-bloomery",
            "aethereal_bloomery_views",
        ));
        assert!(!should_stub_package(
            "aethereal-chassis-headless",
            "aethereal-chassis-bloomery",
            "aethereal_bloomery_views",
        ));
        assert!(!should_stub_package("", "aethereal-chassis-headless", "aethereal_guest_echo"));
    }

    #[test]
    fn only_setting_keeps_listed_guests_and_stubs_everything_else() {
        // Catches an inverted or overly loose allowlist that either stubs the requested guest or fails to stub
        // unrelated guests during targeted integration test runs.
        let keep = "aethereal-bloomery-views, aethereal-bloomery-desk";
        assert!(!should_stub_unless_only(keep, "aethereal-chassis-bloomery", "aethereal_bloomery_views"));
        assert!(!should_stub_unless_only(keep, "aethereal-bloomery-desk", "aethereal-bloomery-desk"));
        assert!(should_stub_unless_only(keep, "aethereal-chassis-bloomery", "aethereal_bloomery_programs"));
        assert!(should_stub_unless_only(keep, "aethereal-bloomery-pong", "aethereal-bloomery-pong"));
        assert!(!should_stub_unless_only("", "aethereal-bloomery-pong", "aethereal-bloomery-pong"));
        assert!(!should_stub_unless_only(" , ", "aethereal-bloomery-pong", "aethereal-bloomery-pong"));
    }
}
