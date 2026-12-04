//! Build-script helper that compiles a crate itself as a bundled WebAssembly guest `cdylib` for
//! `wasm32-unknown-unknown` into a shared `guest-wasm` target directory so it can embed its own guest module via
//! `include_bytes!` without needing a separate excluded shim crate (ADR-0015, ADR-0054).
//!
//! **A native-only build helper**: compiles empty on `wasm32`.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Compiles the calling crate itself as a `wasm32-unknown-unknown` `cdylib` with `--cfg aethereal_guest` when the
/// `bundled` Cargo feature is enabled and the current target is not `wasm32`, returning the built `.wasm` path so the
/// caller's `build.rs` can emit its `cargo::rustc-env=<VAR>=<path>` directive directly.
///
/// Always emits `cargo::rustc-check-cfg=cfg(aethereal_guest)` so `#[cfg(aethereal_guest)]` in the crate never triggers
/// `unexpected_cfgs` warnings.
///
/// `watch_dirs` lists any additional directories (relative to `CARGO_MANIFEST_DIR`) beyond `"src"` whose changes
/// should re-run the build script, such as sibling workspace crate `src` directories.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing or if the nested wasm32 build fails.
#[must_use]
pub fn build_self_if_bundled(watch_dirs: &[&str]) -> Option<PathBuf> {
    println!("cargo::rustc-check-cfg=cfg(aethereal_guest)");
    println!("cargo::rerun-if-env-changed=CARGO_FEATURE_BUNDLED");
    if env::var_os("CARGO_FEATURE_BUNDLED").is_none() || env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        return None;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let package = env::var("CARGO_PKG_NAME").expect("CARGO_PKG_NAME is set");
    let manifest = manifest_dir.join("Cargo.toml");
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=Cargo.toml");
    for dir in watch_dirs {
        println!("cargo::rerun-if-changed={dir}");
    }

    // Place the nested wasm build in a dedicated `guest-wasm` subdirectory of the workspace's target dir so it never
    // deadlocks on outer Cargo's lock, shares compiled wasm dependencies across bundled guests, and is cleaned by
    // `cargo clean`.
    let target_dir = guest_target_dir(&manifest_dir);
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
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
        .args(["--", "--cfg", "aethereal_guest"])
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CLIPPY_ARGS");
    // Skip fat LTO during debug/test builds to keep iteration fast; keep workspace LTO for release builds.
    if env::var("PROFILE").as_deref() != Ok("release") {
        command.env("CARGO_PROFILE_RELEASE_LTO", "off").env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "16");
    }

    let status = command.status().expect("spawn cargo for bundled guest wasm");
    assert!(status.success(), "bundled guest build failed for {package}");

    let artifact = format!("{}.wasm", package.replace('-', "_"));
    Some(target_dir.join("wasm32-unknown-unknown/release").join(artifact))
}

/// Compiles an external guest crate manifest (`manifest_rel`, relative to `CARGO_MANIFEST_DIR`) as a
/// `wasm32-unknown-unknown` release artifact into `<target>/<subdir>`, returning the built `.wasm` path (ADR-0066).
///
/// Runs regardless of the outer target architecture so a browser-host crate (`wasm32-unknown-unknown`) can still embed
/// a separately built wasm32 runtime module via `include_bytes!`.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing or if the nested wasm32 build fails.
#[must_use]
pub fn build_manifest(manifest_rel: &str, subdir: &str, artifact: &str, watch_dirs: &[&str]) -> PathBuf {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let manifest = manifest_dir.join(manifest_rel);
    for path in watch_dirs {
        println!("cargo::rerun-if-changed={path}");
    }

    let target_dir = target_subdir(&manifest_dir, subdir);
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target_dir)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CLIPPY_ARGS");
    if env::var("PROFILE").as_deref() != Ok("release") {
        command.env("CARGO_PROFILE_RELEASE_LTO", "off").env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "16");
    }

    let status = command.status().expect("spawn cargo for wasm32 guest manifest");
    assert!(status.success(), "wasm32 guest build failed for {manifest_rel}");

    target_dir.join("wasm32-unknown-unknown/release").join(artifact)
}

/// Resolves the shared `guest-wasm` target directory beneath `CARGO_TARGET_DIR` (if set) or the nearest ancestor
/// `target/` directory above `OUT_DIR`.
fn guest_target_dir(manifest_dir: &Path) -> PathBuf {
    target_subdir(manifest_dir, "guest-wasm")
}

/// Resolves a dedicated nested Cargo target directory `<target>/<subdir>` so nested builds never deadlock on outer
/// Cargo's lock and are cleaned by `cargo clean`.
fn target_subdir(manifest_dir: &Path, subdir: &str) -> PathBuf {
    if let Some(dir) = env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(dir).join(subdir);
    }
    if let Some(out) = env::var_os("OUT_DIR").map(PathBuf::from) {
        // OUT_DIR is `<target>/<profile>/build/<pkg>-<hash>/out` (or `<target>/<triple>/<profile>/build/...`).
        for ancestor in out.ancestors() {
            if ancestor.file_name().is_some_and(|name| name == "build")
                && let Some(profile) = ancestor.parent()
                && let Some(target) = profile.parent()
            {
                return target.join(subdir);
            }
        }
    }

    manifest_dir.join("target").join(subdir)
}
