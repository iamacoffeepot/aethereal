//! Compiles `Pong` as a WASM guest module of its own when `features = ["bundled"]` is active on a native target.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

fn main() {
    if let Some(wasm) = aethereal_guest_build::build_self_if_bundled(&[
        "../stage/src",
        "../../../aethereal-actor/src",
        "../../../aethereal-data/src",
        "../../../aethereal-math/src",
        "../../../aethereal-render/src",
        "../../../aethereal-ui/src",
        "../../../aethereal-window/src",
    ]) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_PONG_WASM={}", wasm.display());
    }
}
