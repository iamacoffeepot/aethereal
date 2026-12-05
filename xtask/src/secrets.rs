//! `cargo xtask secrets`: the host's secrets tool, `aethereal-secrets` in the headless chassis (ADR-0067), built and
//! run with every argument after `secrets` handed to it as given. This tool depends on none of the chassis's crates, so
//! its own build stays small: cargo builds the chassis only when `secrets` is run.
//!
//! The tool runs in the directory `cargo xtask` was run from, so relative paths name what they name there, and its
//! standard input, output, and error are this one's: a secret typed at a terminal, with its echo off, or piped in, as
//! `printf %s "$TOKEN" | cargo xtask secrets set ...`, reaches it alone.

use crate::cargo;
use crate::failure::Failure;
use std::env;
use std::ffi::OsString;
use std::process::Command;

/// Runs `aethereal-secrets` with `args`, and exits as it exits: what it printed of a failure is all that is printed.
pub fn run(args: &[String]) -> Result<(), Failure> {
    let cargo_path = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let manifest = cargo::root().join("Cargo.toml");
    let status = Command::new(cargo_path)
        .arg("run")
        .arg("--quiet")
        .arg("--manifest-path")
        .arg(manifest)
        .args(["--package", "aethereal-chassis-headless", "--bin", "aethereal-secrets", "--"])
        .args(args)
        .status()?;
    if status.success() {
        return Ok(());
    }

    // A tool killed by a signal has no code; it exits as a failed step does.
    let code = status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1);
    Err(Failure::exited(code))
}
