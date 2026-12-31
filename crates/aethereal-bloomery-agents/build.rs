//! Compiles `HumanActor` and `BuildMedic` into one multi-agent WASM bundle when `features = ["bundled"]` is active
//! on a native target.

#![allow(clippy::print_stdout, reason = "build scripts emit cargo:: directives to stdout")]

fn main() {
    if let Some(wasm) = aethereal_guest_build::build_self_if_bundled(&[]) {
        println!("cargo::rustc-env=AETHEREAL_BLOOMERY_AGENTS_WASM={}", wasm.display());
    }
}
