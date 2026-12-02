//! Compiling a guest module off the step thread as a compute job (ADR-0015, ADR-0018).

use crate::{Bytes, CompiledCode, Fault, Given, Job, Runner, Running, Unfit};
use aethereal_data::Bound;

/// Compiles the guest module held in `code` on a compute job thread without committing it into the guests' host yet
/// (ADR-0015, ADR-0018).
///
/// The compiled module is handed back as a [`CompiledCode`] resource so the actor can commit the whole group once every
/// module has compiled, or discard it cleanly if another module in the group is unfit.
#[derive(Debug, Bound)]
#[kind(name = "aether.actor.compile_code")]
pub struct CompileCode {
    pub code: Bytes,
}

/// What became of [`CompileCode`].
#[derive(Debug, Bound)]
#[kind(name = "aether.actor.code_compiled")]
pub enum CodeCompiled {
    /// Compiled off-thread and handed back to commit under the blob's id.
    Compiled { compiled: Given<CompiledCode> },
    /// The guests' host refused the module for `why`.
    Unfit { why: Unfit },
}

impl Job for CompileCode {
    type Done = CodeCompiled;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, job: &mut Running) -> Result<CodeCompiled, Fault> {
        let outcome = match job.compile_code(&self.code) {
            Ok(compiled) => CodeCompiled::Compiled { compiled: job.hand(compiled) },
            Err(why) => CodeCompiled::Unfit { why },
        };

        Ok(outcome)
    }
}
