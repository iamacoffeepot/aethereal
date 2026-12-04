//! Compiles `crates/aethereal-quine/runtime` for `wasm32-unknown-unknown` via `aethereal-guest-build` and exports its
//! path via `AETHEREAL_QUINE_RUNTIME_WASM` so `aethereal-quine` can embed it with `include_bytes!` on both native and
//! browser hosts (ADR-0001, ADR-0066).

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

fn main() {
    let wasm = aethereal_guest_build::build_manifest(
        "runtime/Cargo.toml",
        "quine-runtime",
        "aethereal_quine_runtime.wasm",
        &["runtime/Cargo.toml", "runtime/src", "../aethereal-actor/src", "../aethereal-data/src"],
    );
    println!("cargo::rustc-env=AETHEREAL_QUINE_RUNTIME_WASM={}", wasm.display());
}
