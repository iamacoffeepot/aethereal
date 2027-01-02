//! Compiles Bloomery's genesis `.wasm` bundles (`programs`, `views`, `reactors`) and hot-reload test guests when
//! `features = ["bundled"]` is active on a native target (ADR-0054, ADR-0064, ADR-0065, ADR-0071), and optionally
//! forwards an embedded genesis source pack when `AETHEREAL_BLOOMERY_SOURCE_PACK` is set.
//!
//! `Desk`, `VoidBackdrop`, `Pong`, and `Sandbox` each live in their own guest crate under `guests/` and build their
//! own WASM modules independently so editing native runtime code never rebuilds UI guests.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

use std::env;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(bloomery_embedded_source)");
    println!("cargo::rerun-if-env-changed=AETHEREAL_BLOOMERY_SOURCE_PACK");

    if let Ok(pack_path) = env::var("AETHEREAL_BLOOMERY_SOURCE_PACK") {
        if !pack_path.is_empty() {
            println!("cargo::rerun-if-changed={pack_path}");
            println!("cargo::rustc-cfg=bloomery_embedded_source");
            println!("cargo::rustc-env=AETHEREAL_BLOOMERY_SOURCE_PACK={pack_path}");
        }
    }

    build_genesis_guests();
    build_reload_guests();
    build_driver_test_guests();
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
            "../aethereal-bloomery-git/src",
            "../aethereal-data/src",
            "../aethereal-math/src",
            "../aethereal-bloomery-effects/src",
            "../aethereal-bloomery-journal/src",
            "../aethereal-bloomery-llm/src",
            "../aethereal-bloomery-program/src",
            "../aethereal-bloomery-proof/src",
            "../aethereal-bloomery-reactor/src",
            "../aethereal-bloomery-test/src",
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
            "../aethereal-bloomery-git/src",
            "../aethereal-data/src",
            "../aethereal-math/src",
            "../aethereal-bloomery-journal/src",
            "../aethereal-bloomery-llm/src",
            "../aethereal-bloomery-program/src",
            "../aethereal-bloomery-proof/src",
            "../aethereal-bloomery-reactor/src",
            "../aethereal-bloomery-test/src",
            "../aethereal-bloomery-tree/src",
            "../aethereal-tools/src",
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
            "../aethereal-bloomery-git/src",
            "../aethereal-data/src",
            "../aethereal-math/src",
            "../aethereal-bloomery-effects/src",
            "../aethereal-bloomery-journal/src",
            "../aethereal-bloomery-llm/src",
            "../aethereal-bloomery-program/src",
            "../aethereal-bloomery-proof/src",
            "../aethereal-bloomery-reactor/src",
            "../aethereal-bloomery-test/src",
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

/// Builds the native Bloomery program, view, reactor, and session test guest bundles (ADR-0064, ADR-0065, ADR-0070).
fn build_driver_test_guests() {
    let program_watch = [
        "guests/program/src",
        "../aethereal-bloomery-effects/src",
        "../aethereal-bloomery-journal/src",
        "../aethereal-bloomery-program/src",
    ];
    if let Some(bundle) =
        aethereal_guest_build::build_crate("guests/program/Cargo.toml", "aethereal_guest_program", &program_watch)
    {
        println!("cargo::rustc-env=AETHEREAL_GUEST_PROGRAM={}", bundle.display());
    }

    let reactor_watch = [
        "guests/view/src",
        "guests/reactor/src",
        "../aethereal-bloomery-effects/src",
        "../aethereal-bloomery-journal/src",
        "../aethereal-bloomery-program/src",
        "../aethereal-bloomery-reactor/src",
    ];
    if let Some(views) =
        aethereal_guest_build::build_crate("guests/view/Cargo.toml", "aethereal_guest_view", &reactor_watch)
    {
        println!("cargo::rustc-env=AETHEREAL_GUEST_VIEW={}", views.display());
    }
    if let Some(reactors) =
        aethereal_guest_build::build_crate("guests/reactor/Cargo.toml", "aethereal_guest_reactor", &reactor_watch)
    {
        println!("cargo::rustc-env=AETHEREAL_GUEST_REACTOR={}", reactors.display());
    }
    if let Some(views_v2) = aethereal_guest_build::build_crate_with_rustflags(
        "guests/view/Cargo.toml",
        "aethereal_guest_view",
        "reactor-v2",
        "--cfg reactor_v2",
        &reactor_watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_VIEW_V2={}", views_v2.display());
    }
    if let Some(reactors_v2) = aethereal_guest_build::build_crate_with_rustflags(
        "guests/reactor/Cargo.toml",
        "aethereal_guest_reactor",
        "reactor-v2",
        "--cfg reactor_v2",
        &reactor_watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_REACTOR_V2={}", reactors_v2.display());
    }

    let session_watch = [
        "guests/session-program/src",
        "guests/session-view/src",
        "guests/session-reactor/src",
        "../aethereal-bloomery-llm/src",
        "../aethereal-bloomery-tree/src",
    ];
    for (guest, variable) in [
        ("session-program", "AETHEREAL_GUEST_SESSION_PROGRAM"),
        ("session-view", "AETHEREAL_GUEST_SESSION_VIEW"),
        ("session-reactor", "AETHEREAL_GUEST_SESSION_REACTOR"),
    ] {
        let manifest = format!("guests/{guest}/Cargo.toml");
        let library = format!("aethereal_guest_{}", guest.replace('-', "_"));
        if let Some(module) = aethereal_guest_build::build_crate(&manifest, &library, &session_watch) {
            println!("cargo::rustc-env={variable}={}", module.display());
        }
    }

    let env_scenario_watch = [
        "guests/env-scenario/src",
        "../aethereal-actor/src",
        "../aethereal-bloomery-journal/src",
        "../aethereal-data/src",
        "../aethereal-environments/src",
        "../aethereal-files/src",
        "../aethereal-render/src",
        "../aethereal-ui/src",
        "../aethereal-window/src",
    ];
    if let Some(module) = aethereal_guest_build::build_crate(
        "guests/env-scenario/Cargo.toml",
        "aethereal_guest_env_scenario",
        &env_scenario_watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_ENV_SCENARIO={}", module.display());
    }
}
