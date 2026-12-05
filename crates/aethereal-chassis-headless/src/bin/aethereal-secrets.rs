//! `aethereal-secrets`: the host's own administration of its secrets vault from a shell (ADR-0067, §4). A master key
//! made, and secrets written, listed, described, scoped, and deleted, and the master key rotated, through the store the
//! host opens; `cargo xtask secrets` runs it. A secret's bytes are read from standard input alone, typed at a terminal
//! with its echo off or piped, and nothing it prints holds a secret's bytes or a key's.
//!
//! A native-only tool: a build for `wasm32` compiles it empty.

#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
use aethereal_chassis_headless::{SecretTyping, run_secrets_admin};
#[cfg(not(target_arch = "wasm32"))]
use std::io::{self, IsTerminal, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::{env, process::ExitCode};

#[cfg(not(target_arch = "wasm32"))]
fn main() -> ExitCode {
    let stdin = io::stdin();
    let typing = if stdin.is_terminal() {
        SecretTyping::Terminal
    } else {
        SecretTyping::Piped
    };
    let ran = run_secrets_admin(env::args_os(), &mut stdin.lock(), typing, &mut io::stdout(), &mut io::stderr());
    let Err(failure) = ran else {
        return ExitCode::SUCCESS;
    };

    // Nothing more can be done when standard error fails than the exit code.
    let _ = writeln!(io::stderr(), "{failure}");
    ExitCode::from(failure.exit_code())
}

#[cfg(target_arch = "wasm32")]
const fn main() {}
