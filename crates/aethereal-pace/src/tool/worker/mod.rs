//! The worker of the clock's tools, `PaceTool`: the pacer asked for an agent, so it spaces what it does by exact
//! cycles.

#[cfg(test)]
mod tests;

use crate::pacer::{Advance, Advanced, PaceSet, Pacer, SetPace};
use aethereal_actor::{Answered, Anywhere, Fault, Reply, Turn, actor, path};
use aethereal_data::{Plain, text};
use aethereal_tools::{Called, ForwardedCall, tools};

/// The most bytes reading an input may take: a pace, or two counts.
const INPUT_BYTES: usize = 64;

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.pace.pace_tool_config")]
pub struct PaceToolConfig;

/// The tools `set_pace` and `advance`: each asks the [`Pacer`] what it was called with, and answers what the pacer
/// answered. It keeps no state of the clock: a clock it held stays held until it is set running.
#[derive(Debug, Plain)]
#[kind(name = "aether.pace.pace_tool")]
pub struct PaceTool;

#[tools(host, flagged, async)]
#[actor(parent = Anywhere, depends(Pacer))]
impl PaceTool {
    fn begin(_: PaceToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    /// The pacer set the pace, or no pacer answered.
    #[answer]
    fn pace_set(
        &mut self,
        (answered, call): (Answered<PaceSet>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(call, answered, turn)
    }

    /// The pacer ran the cycles, or refused them, or no pacer answered.
    #[answer]
    fn advanced(
        &mut self,
        (answered, call): (Answered<Advanced>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(call, answered, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn set_pace(set: SetPace, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Pacer>(()), &set)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn advance(advance: Advance, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Pacer>(()), &advance)
    }
}

/// Answers `call` with what the pacer answered, or that none did.
fn answer<A: Plain + 'static>(
    call: ForwardedCall,
    answered: Answered<A>,
    turn: &mut Turn<'_, PaceTool>,
) -> Result<(), Fault> {
    let output = match answered {
        Answered::Yes(answer) => Ok(answer),
        Answered::No(why) => Err(text!("the pacer did not answer: {why:?}")),
    };

    call.answer(turn, output)
}
