//! Builds the guests the tests run, for wasm32, into the build's own directory (ADR-0015).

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
    let first = build(&manifest, &out.join("guests"), "");
    println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO={}", first.display());
    // A second build of the same guests, with their second version, which a test moves them onto (ADR-0054). A cfg
    // selects it, as a feature would be turned on by a build of every feature, the first's types among them.
    let second = build(&manifest, &out.join("guests-v2"), "--cfg echo_v2");
    println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO_V2={}", second.display());
    // A module of the same crate that makes the peer alone, built with the second version's kinds: a module outside a
    // publish's group of the echo's builds (ADR-0054).
    let peer = build(&manifest, &out.join("guests-peer"), "--cfg echo_v2 --cfg echo_peer");
    println!("cargo::rustc-env=AETHEREAL_GUEST_ECHO_PEER={}", peer.display());
}

/// Builds the guest whose manifest is `manifest` for wasm32 into `target`, with `flags` for the compiler, and answers
/// with where its module is.
fn build(manifest: &Path, target: &Path, flags: &str) -> PathBuf {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    // The nested build gets an environment of its own: what the outer build set for this script is not for it.
    //
    // A guest is linked with fat LTO, or its module's `aethereal.kinds` section misses kinds it sends (ADR-0054):
    // without it, a crate's object is linked only for a symbol the guest calls, and a kind whose encoding is compiled
    // into the guest's own object, as one of a crate of kinds alone is, leaves its crate's object, and the static of
    // its id, out. The guest is a workspace of its own, so its profile is set here, and Cargo does not apply a
    // profile's `lto` to a crate that is also an rlib, as the guest is so the tests can name its types: it is built
    // with `rustc` as a cdylib alone.
    let status = Command::new(cargo)
        .args(["rustc", "--release", "--config", "profile.release.lto=\"fat\"", "--crate-type", "cdylib"])
        .args(["--target", "wasm32-unknown-unknown", "--manifest-path"])
        .arg(manifest)
        .arg("--target-dir")
        .arg(target)
        .env("RUSTFLAGS", flags)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .status();
    let built = status.is_ok_and(|status| status.success());
    assert!(built, "the guests the tests run are built for wasm32");

    target.join("wasm32-unknown-unknown/release/aethereal_guest_echo.wasm")
}
