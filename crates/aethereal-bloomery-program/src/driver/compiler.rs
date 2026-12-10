//! Compiling a bundle for [`Driver`]: once for each bundle's digest, on a [`ProgramBundleCompiler`] of its own apart
//! from the steps, into a shareable [`ProgramBundleCode`] resource that every [`ProgramRun`](crate::ProgramRun) actor
//! instantiates and steps directly on its own actor worker thread (ADR-0064, ADR-0072).

use super::executor::{ProgramBundleCode, ProgramCompiler};
use super::root::{Driver, Unput};
use crate::FaultReason;
use aethereal_actor::{Beginning, BlockingTurn, Bytes, Fault, Given, Handle, actor};
use aethereal_data::{Bound, Digest, Plain};

/// Asks a compiler to compile `bundle_wasm`, whose digest is `bundle_digest`, once.
#[derive(Bound)]
#[kind(name = "bloomery.program.compile_program_bundle")]
pub struct CompileProgramBundle {
    pub bundle_digest: Digest,
    pub bundle_wasm: Bytes,
    pub most_fault_detail_bytes: u32,
}

/// What compiling a bundle came to, as mail carries it.
#[derive(Bound)]
#[kind(name = "bloomery.program.program_bundle_compiled")]
pub enum ProgramBundleCompiled {
    /// Compiled and ready to share into [`ProgramRun`](crate::ProgramRun) children.
    Ready { code: Given<ProgramBundleCode> },
    /// Failed to compile, or the host serves no executor.
    Fault { reason: FaultReason, detail: Bytes },
}

/// What the driver keeps while a bundle compiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.compiling")]
pub struct Compiling {
    pub digest: Digest,
}

/// What a compiler is made from: its share of the host's executor.
#[derive(Bound)]
#[kind(name = "bloomery.program.program_bundle_compiler_config")]
pub struct ProgramBundleCompilerConfig {
    pub compiler: Given<ProgramCompiler>,
}

/// A compiler of one bundle: a blocking child of the driver, keyed by the number the driver gave it, that compiles
/// apart from the steps, answers, and closes (ADR-0064, ADR-0072).
#[derive(Bound)]
#[kind(name = "bloomery.program.program_bundle_compiler")]
pub struct ProgramBundleCompiler {
    compiler: Handle<ProgramCompiler>,
}

#[actor(blocking, parent = Driver, key = u64)]
impl ProgramBundleCompiler {
    fn begin(config: ProgramBundleCompilerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { compiler: turn.take(config.compiler)? })
    }

    /// Compiles the bundle, keeps what it compiled, and gives it back with its answer: a bundle that does not compile
    /// is answered with its detail, cut to its bound.
    #[request]
    fn compile_program_bundle(
        &mut self,
        compile: CompileProgramBundle,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<ProgramBundleCompiled, Fault> {
        turn.close();
        let compiled = turn.resource(&self.compiler)?.compile(compile.bundle_digest, turn.read(&compile.bundle_wasm));
        let detail = match compiled {
            Ok(code) => {
                let kept = turn.keep(code)?;
                return Ok(ProgramBundleCompiled::Ready { code: turn.give(kept)? });
            }
            Err(detail) => detail,
        };
        let limit = usize::try_from(compile.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let cut = &detail[..detail.floor_char_boundary(limit)];
        let Ok(detail) = turn.put(cut.as_bytes()) else {
            return Err(Fault::new(&Unput)?);
        };

        Ok(ProgramBundleCompiled::Fault { reason: FaultReason::BundleInvalid, detail })
    }
}
