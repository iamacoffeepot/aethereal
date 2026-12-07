//! Compiles the bundled Bloomery WASM guest (`VoidBackdrop` and `Desk`) when `features = ["bundled"]` is active on a
//! native target (ADR-0054), and optionally forwards an embedded genesis source pack when
//! `AETHEREAL_BLOOMERY_SOURCE_PACK` is set.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(bloomery_embedded_source)");
    println!("cargo::rerun-if-env-changed=AETHEREAL_BLOOMERY_SOURCE_PACK");

    if let Ok(pack_path) = env::var("AETHEREAL_BLOOMERY_SOURCE_PACK")
        && !pack_path.is_empty()
    {
        println!("cargo::rerun-if-changed={pack_path}");
        println!("cargo::rustc-cfg=bloomery_embedded_source");
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_SOURCE_PACK={pack_path}");
    }

    if let Some(wasm) = aethereal_guest_build::build_self_if_bundled(&[
        "../aethereal-actor/src",
        "../aethereal-data/src",
        "../aethereal-lattice/src",
        "../aethereal-math/src",
        "../aethereal-render/src",
        "../aethereal-ui/src",
        "../aethereal-window/src",
    ]) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_WASM={}", wasm.display());
    }
}
