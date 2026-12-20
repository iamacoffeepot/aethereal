//! Thin Bloomery `analyse.wasm` entrypoint composing `sabi-analyse-driver` with opt-in `sabi-cost-rustc` and
//! `sabi-attention-pass` hooks gated by `SABI_EMIT_COST` and `SABI_EMIT_ATTENTION`.

#![feature(rustc_private)]

extern crate rustc_middle;
extern crate rustc_session;

use rustc_middle::ty::TyCtxt;
use sabi_analyse_driver::{Compilation, program, register_after_analysis_hook};
use sabi_program::Run;
use std::env;
use std::path::Path;
use std::process::ExitCode;

const SCRATCH: &str = "/out/scratch";

fn bloomery_after_analysis<'tcx>(tcx: TyCtxt<'tcx>) -> Compilation {
    if env::var_os("SABI_EMIT_COST").is_some() && !sabi_cost_rustc::check_after_analysis(tcx) {
        tcx.dcx().abort_if_errors();
        return Compilation::Stop;
    }

    if env::var_os("SABI_EMIT_ATTENTION").is_some() {
        sabi_attention_pass::emit(tcx);
    }

    Compilation::Continue
}

fn main() -> ExitCode {
    register_after_analysis_hook(bloomery_after_analysis);

    match program::run(&Run::contract(), Path::new(SCRATCH)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(fault) => {
            eprintln!("analyse: {fault}");
            ExitCode::FAILURE
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rp_analyse_prepare() -> i32 {
    match program::prepare(&Run::contract()) {
        Ok(_) => 0,
        Err(fault) => {
            eprintln!("analyse: {fault}");
            1
        }
    }
}
