//! Builds the guests the tests run, and the bundles of programs, views, and reactors they run, for `wasm32`, sharing
//! the workspace's `guest-wasm` target directory via `aethereal-guest-build` and skipping native test guest builds when
//! cross-checking for `wasm32` (ADR-0015, ADR-0064, ADR-0065).

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

fn main() {
    let echo_watch = ["guests/echo/src", "../aethereal-actor/src", "../aethereal-data/src"];
    if let Some(first) = aethereal_guest_build::build_crate_variant(
        "guests/echo/Cargo.toml",
        "aethereal_guest_echo",
        &[],
        "echo",
        &echo_watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO={}", first.display());
    }
    // A second build of the same guests, with their second version, which a test moves them onto (ADR-0054). A cfg
    // selects it, as a feature would be turned on by a build of every feature, the first's types among them.
    if let Some(second) = aethereal_guest_build::build_crate_variant(
        "guests/echo/Cargo.toml",
        "aethereal_guest_echo",
        &["echo_v2"],
        "echo-v2",
        &echo_watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO_V2={}", second.display());
    }
    // A module of the same crate that makes the peer alone: guests of a kind outside a publish's group of the echo's
    // builds, which rely on the guests the group moves (ADR-0054).
    if let Some(peer) = aethereal_guest_build::build_crate_variant(
        "guests/echo/Cargo.toml",
        "aethereal_guest_echo",
        &["echo_peer"],
        "echo-peer",
        &echo_watch,
    ) {
        println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO_PEER={}", peer.display());
    }

    // The bundle of programs the executor's tests run (ADR-0064): programs, not guests, importing nothing.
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

    // The bundles of views and of reactors the reactors' tests run (ADR-0065): v1 shares `guest-wasm`, while v2 sets
    // `--cfg reactor_v2` across both the view dependency and reactor crate in its own persistent bucket.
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

    // The bundles the peer session driver's tests run (ADR-0069, ADR-0070): three modules sharing `guest-wasm`.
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
}
