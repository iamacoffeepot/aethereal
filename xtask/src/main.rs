//! The workspace's commands, run as `cargo xtask` through the alias in `.cargo/config.toml`:
//!
//! ```text
//! cargo xtask example <example> [--serve [--port <port>]]   one browser example's page, built and served
//! cargo xtask check [fmt | deny | clippy | pedantic | browser | test | hygiene]... [-p <package>]...
//!                                                           what CI runs; core checks when none is named, `-p` narrows
//!                                                           `clippy` and `test`, and `hygiene` runs the daily sweep
//! cargo xtask affected [--base <ref>] [--github-output] [--run]
//!                                                           the packages whose tests a change can fail
//! cargo xtask create-session-image --claude <version | latest | stable> [--uid <uid>] [--gid <gid>]
//!     [--rust <version>] [--tag <tag>]                       the image Claude sessions run in, built on Docker
//! cargo xtask secrets <command> [<argument>...]             the host's secrets tool, `aethereal-secrets` (ADR-0067),
//!                                                           run with every argument as given: `--help` lists them
//! cargo xtask pack-release [--output <path>] [--check]      packs the workspace source tree as a genesis TreeArchive
//! cargo xtask pack-sabi-base --sabi-repo <dir> --programs <file> --store <dir> --out <file> [--work <dir>]
//!     [--pipe <sabi-pipe>] [--raw]                          builds and packs the libraries Bloomery's guests are
//!                                                           built against as a WRB1 bundle (ADR-0071)
//! cargo xtask pack-sabi-base --from-graph <build-graph.json> --pipe-log <file> --store <dir> --out <file>
//!     [--programs <file>] [--raw]                           packs them from a graph already built
//! cargo xtask style-breath [<path-prefix>]                  reports missing subject-lifecycle paragraph breaths
//! cargo xtask style-baseline                                refreshes `xtask/style-baseline.toml`
//! ```
//!
//! **A native-only tool** (ADR-0001): it runs cargo and serves files on the machine it is run on. A build for `wasm32`
//! compiles it empty. It is no default member of the workspace, so a plain `cargo build` or `cargo test` never compiles
//! it.
#![allow(clippy::print_stdout, clippy::print_stderr)] // A command prints what it did, for a person or a script to read.
#![allow(clippy::disallowed_methods, reason = "a native-only tool that works on the workspace's files")]

#[cfg(not(target_arch = "wasm32"))]
mod affected;
#[cfg(not(target_arch = "wasm32"))]
mod args;
#[cfg(not(target_arch = "wasm32"))]
mod cargo;
#[cfg(not(target_arch = "wasm32"))]
mod check;
#[cfg(not(target_arch = "wasm32"))]
mod example;
#[cfg(not(target_arch = "wasm32"))]
mod failure;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod guest_graphs;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod kind_names;
#[cfg(not(target_arch = "wasm32"))]
mod release;
#[cfg(not(target_arch = "wasm32"))]
mod sabi_base;
#[cfg(not(target_arch = "wasm32"))]
mod secrets;
#[cfg(not(target_arch = "wasm32"))]
mod session_image;
mod ui_invariants;

#[cfg(not(target_arch = "wasm32"))]
use std::env;
#[cfg(not(target_arch = "wasm32"))]
use std::process::ExitCode;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> ExitCode {
    let ran = args::parse(env::args().skip(1)).and_then(|command| match command {
        args::Command::Example { name, serving } => example::run(&name, serving),
        args::Command::Check { jobs, scope } => check::run(&jobs, &scope),
        args::Command::Affected(request) => affected::run(&request),
        args::Command::CreateSessionImage(request) => session_image::run(&request),
        args::Command::Secrets(args) => secrets::run(&args),
        args::Command::PackRelease(request) => release::run(&request),
        args::Command::PackSabiBase(request) => sabi_base::run(&request),
        args::Command::StyleBreath { prefix } => check::style::report_breath(cargo::root(), prefix.as_deref()),
        args::Command::StyleBaseline => check::style::write_baseline(cargo::root()),
    });
    match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failure.report(),
    }
}

#[cfg(target_arch = "wasm32")]
const fn main() {}
