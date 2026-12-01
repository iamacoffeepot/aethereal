//! Compiles the bundled dev-overlay WASM guest when `features = ["bundled"]` is active on a native target.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

fn main() {
    if let Some(wasm) = aethereal_guest_build::build_self_if_bundled(&[
        "../aethereal-actor/src",
        "../aethereal-data/src",
        "../aethereal-link/src",
        "../aethereal-math/src",
        "../aethereal-render/src",
        "../aethereal-sessions/src",
        "../aethereal-tools/src",
        "../aethereal-ui/src",
        "../aethereal-window/src",
    ]) {
        println!("cargo::rustc-env=AETHEREAL_OVERLAY_WASM={}", wasm.display());
    }
}
