//! Emits `cfg(aethereal_guest)` check-cfg and, when `features = ["bundled"]` is active on a native target, compiles
//! the sample `#[agent]` guest crate to `wasm32-unknown-unknown` for real `.wasm` custom-section verification.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(aethereal_guest)");
    if env::var_os("CARGO_FEATURE_BUNDLED").is_none() {
        return;
    }

    if let Some(wasm) = aethereal_guest_build::build_crate_variant(
        "guests/sample/Cargo.toml",
        "aethereal_guest_agent_sample",
        &["aethereal_guest"],
        "sample-agent",
        &[],
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_AGENT_SAMPLE_WASM={}", wasm.display());
    }
}
