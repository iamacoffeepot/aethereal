//! Compiles the bundled Bloomery WASM guest (`Desk`; `VoidBackdrop` is its own crate's, built by its build script) and Bloomery's genesis `.wasm`
//! bundles (`programs`, `views`, `reactors`) when `features = ["bundled"]` is active on a native target (ADR-0054,
//! ADR-0064, ADR-0065), with the two versions of the guest its build tests hot-reload (ADR-0071), and optionally forwards an embedded genesis source pack when `AETHEREAL_BLOOMERY_SOURCE_PACK`
//! is set.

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
        "guests/backdrop/src",
        "guests/pong/src",
        "guests/sandbox/src",
        "guests/stage/src",
        "guests/views/src",
        "../aethereal-acp/src",
        "../aethereal-actor/src",
        "../aethereal-bloomery-build/src",
        "../aethereal-data/src",
        "../aethereal-lattice/src",
        "../aethereal-math/src",
        "../aethereal-bloomery-acp/src",
        "../aethereal-bloomery-journal/src",
        "../aethereal-bloomery-llm/src",
        "../aethereal-bloomery-program/src",
        "../aethereal-bloomery-reactor/src",
        "../aethereal-bloomery-tree/src",
        "../aethereal-render/src",
        "../aethereal-tools/src",
        "../aethereal-ui/src",
        "../aethereal-window/src",
    ]) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_WASM={}", wasm.display());
    }

    build_genesis_guests();
    build_reload_guests();
}

/// Builds the bundled genesis program, view, and reactor WASM guests.
fn build_genesis_guests() {
    if let Some(wasm) = aethereal_guest_build::build_crate_if_bundled(
        "guests/programs/Cargo.toml",
        "aethereal_bloomery_programs",
        &[
            "guests/programs/src",
            "guests/views/src",
            "../aethereal-actor/src",
            "../aethereal-bloomery-build/src",
            "../aethereal-data/src",
            "../aethereal-math/src",
            "../aethereal-bloomery-effects/src",
            "../aethereal-bloomery-journal/src",
            "../aethereal-bloomery-llm/src",
            "../aethereal-bloomery-program/src",
            "../aethereal-bloomery-reactor/src",
            "../aethereal-bloomery-tree/src",
            "../aethereal-render/src",
            "../aethereal-tools/src",
            "../aethereal-ui/src",
            "../aethereal-window/src",
        ],
    ) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_PROGRAMS_WASM={}", wasm.display());
    }

    if let Some(wasm) = aethereal_guest_build::build_crate_if_bundled(
        "guests/views/Cargo.toml",
        "aethereal_bloomery_views",
        &[
            "guests/views/src",
            "../aethereal-bloomery-build/src",
            "../aethereal-data/src",
            "../aethereal-math/src",
            "../aethereal-bloomery-journal/src",
            "../aethereal-bloomery-llm/src",
            "../aethereal-bloomery-program/src",
            "../aethereal-bloomery-reactor/src",
            "../aethereal-bloomery-tree/src",
        ],
    ) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_VIEWS_WASM={}", wasm.display());
    }

    if let Some(wasm) = aethereal_guest_build::build_crate_if_bundled(
        "guests/reactors/Cargo.toml",
        "aethereal_bloomery_reactors",
        &[
            "guests/reactors/src",
            "guests/programs/src",
            "guests/views/src",
            "../aethereal-actor/src",
            "../aethereal-bloomery-build/src",
            "../aethereal-data/src",
            "../aethereal-math/src",
            "../aethereal-bloomery-effects/src",
            "../aethereal-bloomery-journal/src",
            "../aethereal-bloomery-llm/src",
            "../aethereal-bloomery-program/src",
            "../aethereal-bloomery-reactor/src",
            "../aethereal-bloomery-tree/src",
            "../aethereal-render/src",
            "../aethereal-tools/src",
            "../aethereal-ui/src",
            "../aethereal-window/src",
        ],
    ) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_REACTORS_WASM={}", wasm.display());
    }
}

/// Builds the guest the build's tests publish from a build's module, then move onto its second version and back
/// (ADR-0054, ADR-0071): one crate built twice, the second with its `reload_v2` cfg.
fn build_reload_guests() {
    let watch = ["guests/reload/src", "../aethereal-actor/src", "../aethereal-data/src"];
    let build = |cfgs: &[&str], variant: &str| {
        aethereal_guest_build::build_crate_variant_if_bundled(
            "guests/reload/Cargo.toml",
            "aethereal_bloomery_reload",
            cfgs,
            variant,
            &watch,
        )
    };
    if let Some(wasm) = build(&[], "reload") {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_RELOAD_WASM={}", wasm.display());
    }
    if let Some(wasm) = build(&["reload_v2"], "reload-v2") {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_RELOAD_V2_WASM={}", wasm.display());
    }
}
