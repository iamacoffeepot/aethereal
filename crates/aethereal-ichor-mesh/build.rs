//! Compiles the guest that bakes on wasm32 when `features = ["bundled"]` is active on a native target.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

fn main() {
    if let Some(wasm) = aethereal_guest_build::build_crate_if_bundled(
        "guests/bake/Cargo.toml",
        "aethereal_guest_ichor_bake",
        &[
            "guests/bake/src",
            "src",
            "../aethereal-actor/src",
            "../aethereal-daemons/src",
            "../aethereal-data/src",
            "../aethereal-ichor-sdf/src",
            "../aethereal-math/src",
        ],
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_ICHOR_BAKE={}", wasm.display());
    }
}
