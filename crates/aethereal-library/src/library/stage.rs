//! Unpromoted module staging: compiles a single guest module blob off the step thread and commits it into the guests'
//! host under its blob id without publishing or moving any live head.

use super::{CodeCompiled, CompilingModule, Library, Stage, Staging};
use crate::{BytesStaged, StageBytes};
use aethereal_actor::{Answered, Fault, Level, Reply, Turn};
use core::slice;

impl Library {
    /// Compiles `module` off the step thread and commits it into the guests' host without moving any live head.
    pub fn handle_stage_bytes(
        &mut self,
        StageBytes { module }: StageBytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<BytesStaged>, Fault> {
        let is_open = matches!(self.stage, Stage::Open);
        if !is_open {
            return Ok(Reply::Now(BytesStaged::Unopened));
        }

        let (held, later) = turn.hold();
        let number = self.next_number();
        let compiling = |_| CompilingModule::Staging { number };
        match self.compile_all(slice::from_ref(&module), compiling, turn)? {
            Ok(_) => {
                self.staging.insert(number, Staging { held, module });

                Ok(Reply::Later(later))
            }
            Err((_, refused)) => {
                turn.log(Level::Error, format_args!("staged module could not be compiled: {refused:?}"));
                turn.answer(held, &BytesStaged::Unfit)?;

                Ok(Reply::Later(later))
            }
        }
    }

    /// Commits a staged module compiled off the step thread under its blob id without publishing any head.
    pub fn compiled_to_stage(
        &mut self,
        number: u64,
        answered: Answered<CodeCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Staging { held, module }) = self.staging.remove(&number) else {
            return Ok(());
        };

        let handle = match answered {
            Answered::Yes(CodeCompiled::Compiled { compiled }) => turn.take(compiled)?,
            Answered::Yes(CodeCompiled::Unfit { why }) => {
                turn.log(Level::Error, format_args!("staged module is no module this engine runs: {why:?}"));
                turn.answer(held, &BytesStaged::Unfit)?;

                return Ok(());
            }
            Answered::No(why) => {
                turn.log(Level::Error, format_args!("staged module could not be compiled: {why:?}"));
                turn.answer(held, &BytesStaged::Unfit)?;

                return Ok(());
            }
        };

        let reply = match turn.commit_code(&module, handle)? {
            Ok(kinds) if kinds.is_empty() => BytesStaged::MakesNothing,
            Ok(kinds) => BytesStaged::Staged { kinds },
            Err(unfit) => {
                turn.log(Level::Error, format_args!("staged module is no module this engine runs: {unfit:?}"));

                BytesStaged::Unfit
            }
        };
        turn.answer(held, &reply)?;

        Ok(())
    }
}
