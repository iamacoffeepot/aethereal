//! The worker of the clock's tools, `PaceTool`: the pacer asked for an agent, so it spaces what it does by exact
//! cycles.

#[cfg(test)]
mod tests;

use crate::pacer::{Advance, Advanced, PaceSet, Pacer, SetPace};
use aethereal_actor::{Answered, Anywhere, Fault, Held, Reply, Turn, actor, path};
use aethereal_data::{Bound, Plain, text, to_bytes};
use aethereal_tools::{Called, tools};
use std::collections::BTreeMap;

/// The most bytes reading an input may take: a pace, or two counts.
const INPUT_BYTES: usize = 64;

/// What the tool keeps for its ask of the pacer: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.pace.calling")]
pub struct Calling {
    call: u64,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.pace.pace_tool_config")]
pub struct PaceToolConfig;

/// The tools `set_pace` and `advance`: each asks the [`Pacer`] what it was called with, and answers what the pacer
/// answered. It keeps no state of the clock: a clock it held stays held until it is set running.
#[derive(Bound)]
#[kind(name = "aether.pace.pace_tool")]
pub struct PaceTool {
    /// The calls asked of the pacer and not yet answered, by number.
    calls: BTreeMap<u64, Held<Called>>,
    /// The number of the next call.
    next: u64,
}

#[tools(host, flagged, async)]
#[actor(parent = Anywhere, depends(Pacer))]
impl PaceTool {
    fn begin(_: PaceToolConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    /// The pacer set the pace, or no pacer answered.
    #[answer]
    fn pace_set(
        &mut self,
        (answered, calling): (Answered<PaceSet>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.answer(calling, answered, turn)
    }

    /// The pacer ran the cycles, or refused them, or no pacer answered.
    #[answer]
    fn advanced(
        &mut self,
        (answered, calling): (Answered<Advanced>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.answer(calling, answered, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn set_pace(&mut self, set: SetPace, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let calling = Calling { call: self.next };
        turn.to(path::<Pacer>(())).ask(&set, &calling)?;
        self.next += 1;
        let (held, later) = turn.hold();
        self.calls.insert(calling.call, held);

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn advance(&mut self, advance: Advance, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let calling = Calling { call: self.next };
        turn.to(path::<Pacer>(())).ask(&advance, &calling)?;
        self.next += 1;
        let (held, later) = turn.hold();
        self.calls.insert(calling.call, held);

        Ok(Reply::Later(later))
    }
}

impl PaceTool {
    /// Answers the call `calling` with what the pacer answered, or that none did.
    fn answer<A: Plain>(
        &mut self,
        Calling { call }: Calling,
        answered: Answered<A>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(answer) => Called::output(turn, to_bytes(&answer)?),
            Answered::No(why) => Called::Refused(text!("the pacer did not answer: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}
