//! The library's compilers: one blocking child for each module of a batch, which compiles it apart from the steps,
//! answers with what it came to, and closes (ADR-0015, ADR-0054, ADR-0072).
//!
//! The compilers of a batch run at once, each a turn on the host's blocking crew, so a group of many modules compiles
//! across its threads while every step goes on. The library commits what they hand back only once all of a batch is
//! in, so a group is taken whole or refused whole.

use super::Library;
use aethereal_actor::{BlockingTurn, Bytes, CompiledCode, Fault, Given, Unfit, actor};
use aethereal_data::{Bound, Plain};

/// Asks a compiler to compile the guest module `code` holds, without taking it in under the blob's id yet.
#[derive(Debug, Bound)]
#[kind(name = "aether.library.compile_code")]
pub struct CompileCode {
    pub code: Bytes,
}

/// What became of [`CompileCode`].
#[derive(Debug, Bound)]
#[kind(name = "aether.library.code_compiled")]
pub enum CodeCompiled {
    /// Compiled, and handed back for the library to commit under the blob's id once its whole batch has compiled.
    Compiled { compiled: Given<CompiledCode> },
    /// The guests' host refused the module for `why`.
    Unfit { why: Unfit },
    /// The library asked the compiler to stop, as another module of its batch failed: nothing is handed back.
    Stopped,
}

/// A compiler of one module: a blocking child of the library, keyed by the number the library gave it, that closes
/// once it has answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.code_compiler")]
pub struct CodeCompiler;

#[actor(blocking, parent = Library, key = u64)]
impl CodeCompiler {
    fn begin(compiler: Self) -> Result<Self, Fault> {
        Ok(compiler)
    }

    /// Compiles `code` apart from the steps, keeps what it compiled, and gives it back with its answer. A compile
    /// cannot be stopped part of the way through, so one its library asked to stop is begun only when the ask came
    /// after it, and what it compiled then is let go rather than handed to a library that no longer wants it.
    #[request]
    fn compile_code(
        &mut self,
        CompileCode { code }: CompileCode,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<CodeCompiled, Fault> {
        turn.close();
        if turn.is_cancelled() {
            return Ok(CodeCompiled::Stopped);
        }
        let compiled = match turn.compile_code(&code) {
            Ok(compiled) => compiled,
            Err(why) => return Ok(CodeCompiled::Unfit { why }),
        };
        if turn.is_cancelled() {
            return Ok(CodeCompiled::Stopped);
        }
        let kept = turn.keep(compiled)?;

        Ok(CodeCompiled::Compiled { compiled: turn.give(kept)? })
    }
}
