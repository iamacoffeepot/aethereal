//! Compiles the pre-built `aethereal-quine-runtime` WebAssembly shell for `wasm32-unknown-unknown` and exports its
//! path via `AETHEREAL_QUINE_RUNTIME_WASM` so `aethereal-quine` can embed it with `include_bytes!` on both native and
//! browser hosts (ADR-0001, ADR-0066).

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let runtime_manifest = manifest_dir.join("runtime/Cargo.toml");

    println!("cargo::rerun-if-changed=runtime/Cargo.toml");
    println!("cargo::rerun-if-changed=runtime/src");
    println!("cargo::rerun-if-changed=../aethereal-actor/src");
    println!("cargo::rerun-if-changed=../aethereal-data/src");

    let target_dir = runtime_target_dir(&manifest_dir);
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(&runtime_manifest)
        .arg("--target-dir")
        .arg(&target_dir)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CLIPPY_ARGS");

    // Keep debug/test iteration fast by skipping fat LTO when the outer build is not `--release`.
    if env::var("PROFILE").as_deref() != Ok("release") {
        command.env("CARGO_PROFILE_RELEASE_LTO", "off").env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "16");
    }

    let status = command.status().expect("spawn cargo to build aethereal-quine-runtime");
    assert!(status.success(), "building aethereal-quine-runtime for wasm32-unknown-unknown failed");

    let wasm = target_dir.join("wasm32-unknown-unknown/release/aethereal_quine_runtime.wasm");
    println!("cargo::rustc-env=AETHEREAL_QUINE_RUNTIME_WASM={}", wasm.display());
}

/// Resolves a dedicated `quine-runtime` target directory beneath `CARGO_TARGET_DIR` (if set) or the nearest ancestor
/// `target/` directory above `OUT_DIR` so nested Cargo invocations never deadlock on outer Cargo's lock.
fn runtime_target_dir(manifest_dir: &Path) -> PathBuf {
    if let Some(dir) = env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(dir).join("quine-runtime");
    }
    if let Some(out) = env::var_os("OUT_DIR").map(PathBuf::from) {
        for ancestor in out.ancestors() {
            if ancestor.file_name().is_some_and(|name| name == "build")
                && let Some(profile) = ancestor.parent()
                && let Some(target) = profile.parent()
            {
                return target.join("quine-runtime");
            }
        }
    }

    manifest_dir.join("target/quine-runtime")
}
