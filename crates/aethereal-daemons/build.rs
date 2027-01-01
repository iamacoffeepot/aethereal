//! Compiles the sample WASM daemon guest crate (`v1` and `v2`) for `wasm32-unknown-unknown` when `test-guest` is
//! enabled on native targets so integration tests run real compiled WebAssembly daemons (ADR-0075).

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;

fn main() {
    if env::var_os("CARGO_FEATURE_TEST_GUEST").is_none() {
        return;
    }

    let watch =
        ["guests/sample/src", "src", "../aethereal-actor/src", "../aethereal-data/src", "../aethereal-tools/src"];
    if let Some(first) = aethereal_guest_build::build_crate_variant(
        "guests/sample/Cargo.toml",
        "aethereal_guest_daemons_sample",
        &[],
        "daemons-sample",
        &watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_DAEMONS_SAMPLE={}", first.display());
    }
    if let Some(second) = aethereal_guest_build::build_crate_variant(
        "guests/sample/Cargo.toml",
        "aethereal_guest_daemons_sample",
        &["daemon_v2"],
        "daemons-sample-v2",
        &watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_DAEMONS_SAMPLE_V2={}", second.display());
    }
}
