//! Builds `aethereal-quine-runtime` for `wasm32-unknown-unknown` via `aethereal-guest-build` and exports its path
//! through `AETHEREAL_QUINE_RUNTIME_WASM` so `aethereal-quine` can embed the pre-compiled runtime shell on both native
//! and browser hosts (ADR-0066).

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;

fn main() {
    println!("cargo::rerun-if-env-changed=CARGO_FEATURE_RUNTIME");
    if env::var_os("CARGO_FEATURE_RUNTIME").is_none() {
        return;
    }

    let wasm_path = aethereal_guest_build::build_manifest(
        "runtime/Cargo.toml",
        "quine-runtime-wasm",
        "aethereal_quine_runtime.wasm",
        &["runtime/Cargo.toml", "runtime/Cargo.lock", "runtime/src", "../aethereal-actor/src", "../aethereal-data/src"],
    );
    println!("cargo::rustc-env=AETHEREAL_QUINE_RUNTIME_WASM={}", wasm_path.display());
}
