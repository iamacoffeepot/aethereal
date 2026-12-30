//! Builds the echo guest variants the native guest host tests run for `wasm32`, sharing the workspace's `guest-wasm`
//! target directory via `aethereal-guest-build` and skipping native test guest builds when cross-checking for `wasm32`
//! (ADR-0015, ADR-0054).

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
}
