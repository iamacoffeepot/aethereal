//! Builds the guests the tests run, and the bundles of programs, views, and reactors they run, for wasm32, into the
//! build's own directory (ADR-0015, ADR-0064, ADR-0065).

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let Some(out) = env::var_os("OUT_DIR").map(PathBuf::from) else {
        panic!("cargo sets OUT_DIR for a build script");
    };
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guests/echo/Cargo.toml");
    println!("cargo::rerun-if-changed=guests/echo");
    println!("cargo::rerun-if-changed=../aethereal-actor/src");
    println!("cargo::rerun-if-changed=../aethereal-data/src");
    let first = build(&manifest, &out.join("guests"), "", "aethereal_guest_echo");
    println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO={}", first.display());
    // A second build of the same guests, with their second version, which a test moves them onto (ADR-0054). A cfg
    // selects it, as a feature would be turned on by a build of every feature, the first's types among them.
    let second = build(&manifest, &out.join("guests-v2"), "--cfg echo_v2", "aethereal_guest_echo");
    println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO_V2={}", second.display());
    // A module of the same crate that makes the peer alone: guests of a kind outside a publish's group of the echo's
    // builds, which rely on the guests the group moves (ADR-0054).
    let peer = build(&manifest, &out.join("guests-peer"), "--cfg echo_peer", "aethereal_guest_echo");
    println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO_PEER={}", peer.display());
    // A guest that sends at the journal and the reactors, built from their crates whole as any guest that depends on
    // them is (ADR-0063, ADR-0065): beside the echo's, so the actor runtime they share compiles once.
    let clerk = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guests/clerk/Cargo.toml");
    // The crates it is built from beyond the echo's are watched below, with the bundles built from them.
    println!("cargo::rerun-if-changed=guests/clerk");
    let clerk = build(&clerk, &out.join("guests"), "", "aethereal_guest_clerk");
    println!("cargo::rustc-env=AETHEREAL_GUEST_CLERK={}", clerk.display());
    // The bundle of programs the executor's tests run (ADR-0064): programs, not guests, importing nothing.
    let programs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guests/program/Cargo.toml");
    println!("cargo::rerun-if-changed=guests/program");
    println!("cargo::rerun-if-changed=../aethereal-mobius-effects/src");
    println!("cargo::rerun-if-changed=../aethereal-mobius-journal/src");
    println!("cargo::rerun-if-changed=../aethereal-mobius-program/src");
    let bundle = build(&programs, &out.join("programs"), "", "aethereal_guest_program");
    println!("cargo::rustc-env=AETHEREAL_GUEST_PROGRAM={}", bundle.display());
    // The bundles of views and of reactors the reactors' tests run (ADR-0065): two modules, as each writes its own
    // `aethereal_alloc`, built into one directory so the crates both are built from compile once. A second build of
    // both, with their second versions, which a test upgrades them to: a cfg selects it, as for the echo's guests.
    let guests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("guests");
    println!("cargo::rerun-if-changed=guests/view");
    println!("cargo::rerun-if-changed=guests/reactor");
    println!("cargo::rerun-if-changed=../aethereal-mobius-reactor/src");
    for (directory, flags, suffix) in [("reactors", "", ""), ("reactors-v2", "--cfg reactor_v2", "_V2")] {
        let views = build(&guests.join("view/Cargo.toml"), &out.join(directory), flags, "aethereal_guest_view");
        println!("cargo::rustc-env=AETHEREAL_GUEST_VIEW{suffix}={}", views.display());
        let reactors =
            build(&guests.join("reactor/Cargo.toml"), &out.join(directory), flags, "aethereal_guest_reactor");
        println!("cargo::rustc-env=AETHEREAL_GUEST_REACTOR{suffix}={}", reactors.display());
    }
}

/// Builds the guest whose manifest is `manifest` for wasm32 into `target`, with `flags` for the compiler, and answers
/// with where its module, named for its library `library`, is.
fn build(manifest: &Path, target: &Path, flags: &str, library: &str) -> PathBuf {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    // The nested build gets an environment of its own: what the outer build set for this script is not for it.
    let status = Command::new(cargo)
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(manifest)
        .arg("--target-dir")
        .arg(target)
        .env("RUSTFLAGS", flags)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .status();
    let built = status.is_ok_and(|status| status.success());
    assert!(built, "the guests the tests run are built for wasm32");

    target.join("wasm32-unknown-unknown/release").join(library).with_extension("wasm")
}
