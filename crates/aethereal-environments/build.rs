//! Compiles the sample WASM scenario guest crate for `wasm32-unknown-unknown` when `test-guest` is enabled on native
//! targets so integration tests run real compiled WebAssembly scenarios (ADR-0077).

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;

fn main() {
    if env::var_os("CARGO_FEATURE_TEST_GUEST").is_none() {
        return;
    }

    let watch = [
        "guests/sample/src",
        "src",
        "../aethereal-actor/src",
        "../aethereal-data/src",
        "../aethereal-files/src",
        "../aethereal-daemons/src",
        "../aethereal-render/src",
        "../aethereal-window/src",
    ];
    if let Some(wasm) = aethereal_guest_build::build_crate_variant(
        "guests/sample/Cargo.toml",
        "aethereal_guest_environments_sample",
        &[],
        "environments-sample",
        &watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_ENVIRONMENTS_SAMPLE={}", wasm.display());
    }
}
