//! Build-script helper that compiles bundled WebAssembly guest `cdylib` crates for `wasm32-unknown-unknown` into a
//! shared `guest-wasm` target directory so host crates can embed guest and Bloomery bundles via `include_bytes!`
//! (ADR-0015, ADR-0054, ADR-0064, ADR-0065).
//!
//! **A native-only build helper**: compiles empty on `wasm32`.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;
use std::fs;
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
    if !should_build_bundled() {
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

    let library = package.replace('-', "_");
    let target_dir = guest_target_dir(&manifest_dir);
    let mut command = base_cargo_command(&target_dir);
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

    Some(target_dir.join("wasm32-unknown-unknown/release").join(format!("{library}.wasm")))
}

/// Compiles a nested guest or Bloomery bundle crate at `manifest_rel` (relative to `CARGO_MANIFEST_DIR`) for
/// `wasm32-unknown-unknown` when the `bundled` Cargo feature is enabled and the current target is not `wasm32`,
/// returning the built `.wasm` path for `library` (the crate's library stem with underscores).
///
/// Shares the same `guest-wasm` target directory as [`build_self_if_bundled`] so common `wasm32` dependencies compile
/// once across all bundled modules.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing or if the nested wasm32 build fails.
#[must_use]
pub fn build_crate_if_bundled(manifest_rel: &str, library: &str, watch_dirs: &[&str]) -> Option<PathBuf> {
    if !should_build_bundled() {
        return None;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let manifest = manifest_dir.join(manifest_rel);
    println!("cargo::rerun-if-changed={manifest_rel}");
    for dir in watch_dirs {
        println!("cargo::rerun-if-changed={dir}");
    }

    let target_dir = guest_target_dir(&manifest_dir);
    let mut command = base_cargo_command(&target_dir);
    command
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target_dir);

    run_checked(&mut command, library);

    Some(target_dir.join("wasm32-unknown-unknown/release").join(format!("{library}.wasm")))
}

/// Compiles the guest crate at `manifest_rel` (relative to `CARGO_MANIFEST_DIR`) as a `wasm32-unknown-unknown`
/// `cdylib` with `--cfg <cfg>` for each of `cfgs`, set on that crate alone, when the `bundled` Cargo feature is enabled
/// and the current target is not `wasm32`, and copies its module to `OUT_DIR/<variant>.wasm`, returning that path.
///
/// One crate built with different `cfgs` writes one path in the shared `guest-wasm` target directory, so each build is
/// copied out before the next: its dependencies, built without the cfgs, compile once for every variant, and only the
/// crate itself is compiled again. A test that moves a guest onto a second version of its code builds both so.
///
/// # Panics
///
/// Panics if Cargo's expected build-script environment variables are missing, if the nested wasm32 build fails, or if
/// its module cannot be copied out.
#[must_use]
#[allow(clippy::disallowed_methods, reason = "a build script copies what it built into its own output directory")]
pub fn build_crate_variant_if_bundled(
    manifest_rel: &str,
    library: &str,
    cfgs: &[&str],
    variant: &str,
    watch_dirs: &[&str],
) -> Option<PathBuf> {
    if !should_build_bundled() {
        return None;
    }

    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set"));
    let manifest = manifest_dir.join(manifest_rel);
    println!("cargo::rerun-if-changed={manifest_rel}");
    for dir in watch_dirs {
        println!("cargo::rerun-if-changed={dir}");
    }

    let target_dir = guest_target_dir(&manifest_dir);
    let mut command = base_cargo_command(&target_dir);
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

    let built = target_dir.join("wasm32-unknown-unknown/release").join(format!("{library}.wasm"));
    let copied = out.join(format!("{variant}.wasm"));
    fs::copy(&built, &copied).expect("copy the guest variant's module out of the shared target directory");

    Some(copied)
}

/// Whether the current build should compile bundled `wasm32` artifacts.
fn should_build_bundled() -> bool {
    println!("cargo::rerun-if-env-changed=CARGO_FEATURE_BUNDLED");
    env::var_os("CARGO_FEATURE_BUNDLED").is_some() && env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("wasm32")
}

/// Creates a clean nested Cargo invocation stripped of outer host rustflags/wrappers.
fn base_cargo_command(_target_dir: &Path) -> Command {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CLIPPY_ARGS");
    // Skip fat LTO during debug/test builds to keep iteration fast; keep workspace LTO for release builds.
    if env::var("PROFILE").as_deref() != Ok("release") {
        command.env("CARGO_PROFILE_RELEASE_LTO", "off").env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "16");
    }

    command
}

/// Executes `command` and panics with a clear label if it fails.
fn run_checked(command: &mut Command, label: &str) {
    let status = command.status().expect("spawn cargo for bundled guest wasm");
    assert!(status.success(), "bundled guest build failed for {label}");
}

/// Resolves the shared `guest-wasm` target directory beneath `CARGO_TARGET_DIR` (if set) or the nearest ancestor
/// `target/` directory above `OUT_DIR`.
fn guest_target_dir(manifest_dir: &Path) -> PathBuf {
    if let Some(dir) = env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(dir).join("guest-wasm");
    }
    if let Some(out) = env::var_os("OUT_DIR").map(PathBuf::from) {
        // OUT_DIR is `<target>/<profile>/build/<pkg>-<hash>/out` (or `<target>/<triple>/<profile>/build/...`).
        for ancestor in out.ancestors() {
            if ancestor.file_name().is_some_and(|name| name == "build")
                && let Some(profile) = ancestor.parent()
                && let Some(target) = profile.parent()
            {
                return target.join("guest-wasm");
            }
        }
    }
    manifest_dir.join("target/guest-wasm")
}
