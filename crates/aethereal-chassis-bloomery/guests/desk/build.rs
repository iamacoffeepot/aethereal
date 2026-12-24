//! Compiles `Desk` as a standalone WASM guest module when `features = ["bundled"]` is active on a native target
//! (ADR-0054, ADR-0071).

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

fn main() {
    if let Some(wasm) = aethereal_guest_build::build_self_if_bundled(&[
        "../backdrop/src",
        "../desk-ui/src",
        "../stage/src",
        "../views/src",
        "../../../aethereal-acp/src",
        "../../../aethereal-actor/src",
        "../../../aethereal-audio/src",
        "../../../aethereal-bloomery-acp/src",
        "../../../aethereal-bloomery-journal/src",
        "../../../aethereal-bloomery-llm/src",
        "../../../aethereal-bloomery-program/src",
        "../../../aethereal-bloomery-reactor/src",
        "../../../aethereal-bloomery-tree/src",
        "../../../aethereal-data/src",
        "../../../aethereal-lattice/src",
        "../../../aethereal-math/src",
        "../../../aethereal-render/src",
        "../../../aethereal-tools/src",
        "../../../aethereal-ui/src",
        "../../../aethereal-window/src",
    ]) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_DESK_WASM={}", wasm.display());
    }
}
