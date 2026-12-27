//! Standalone headless Bloomery Swarm runner binary (`bloomery-swarm`, Bloomery ADR-0006 Phase 4).
//!
//! Runs multi-stage `swarm.toml` graphs over a durable `Journal` with local or remote Streamable HTTP ACP workers,
//! requiring zero desktop window or GPU surface.

#![allow(clippy::print_stdout, clippy::print_stderr)]

#[cfg(not(target_arch = "wasm32"))]
use std::process::ExitCode;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> ExitCode {
    use aethereal_chassis_bloomery::runtime::swarm::runner::{CliCommand, parse_cli_args, run_headless};
    use std::env;

    let opts = match parse_cli_args(env::args().skip(1)) {
        Ok(CliCommand::Help(usage)) => {
            println!("{usage}");
            return ExitCode::SUCCESS;
        }
        Ok(CliCommand::Run(opts)) => opts,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    match run_headless(&opts) {
        Ok(outcome) => {
            print!("{}", outcome.report);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("bloomery-swarm error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
