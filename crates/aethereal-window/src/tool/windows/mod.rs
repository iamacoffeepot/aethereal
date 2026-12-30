//! The worker of `list_windows`, `resize_window`, `move_window`, and `set_window_mode` (ADR-0047), `WindowTool`: the
//! window root asked for an agent, so it names windows it has listed, and lays them out where the platform lets a
//! program.

#[cfg(test)]
mod tests;

use crate::windows::{ListWindows, ModeSet, MoveWindow, Moved, ResizeWindow, Resized, SetMode, WindowList, Windows};
use aethereal_actor::{Answered, Anywhere, Fault, Held, Reply, Turn, actor, path};
use aethereal_data::{Bound, Plain, text, to_bytes};
use aethereal_tools::{Called, tools};
use std::collections::BTreeMap;

/// The most bytes reading an input may take: a window, and a size, a place, or a mode.
const INPUT_BYTES: usize = 64;

/// What the tool keeps for its ask of the window root: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.placing")]
pub struct Placing {
    call: u64,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.window_tool_config")]
pub struct WindowToolConfig;

/// The tools `list_windows`, `resize_window`, `move_window`, and `set_window_mode`: each asks the [`Windows`] root
/// what it was called with, and answers what the root answered.
#[derive(Bound)]
#[kind(name = "aether.window.window_tool")]
pub struct WindowTool {
    /// The calls asked of the root and not yet answered, by number.
    calls: BTreeMap<u64, Held<Called>>,
    /// The number of the next call.
    next: u64,
}

#[tools(host, flagged, async)]
#[actor(parent = Anywhere, depends(Windows))]
impl WindowTool {
    fn begin(_: WindowToolConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    #[answer]
    fn window_list(
        &mut self,
        (answered, placing): (Answered<WindowList>, Placing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.answer(placing, answered, turn)
    }

    #[answer]
    fn resized(
        &mut self,
        (answered, placing): (Answered<Resized>, Placing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.answer(placing, answered, turn)
    }

    #[answer]
    fn moved(
        &mut self,
        (answered, placing): (Answered<Moved>, Placing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.answer(placing, answered, turn)
    }

    #[answer]
    fn mode_set(
        &mut self,
        (answered, placing): (Answered<ModeSet>, Placing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.answer(placing, answered, turn)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn list_windows(&mut self, list: ListWindows, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let placing = Placing { call: self.next };
        turn.to(path::<Windows>(())).ask(&list, &placing)?;
        self.hold_call(placing, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn resize_window(&mut self, resize: ResizeWindow, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let placing = Placing { call: self.next };
        turn.to(path::<Windows>(())).ask(&resize, &placing)?;
        self.hold_call(placing, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn move_window(&mut self, moving: MoveWindow, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let placing = Placing { call: self.next };
        turn.to(path::<Windows>(())).ask(&moving, &placing)?;
        self.hold_call(placing, turn)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn set_mode(&mut self, set: SetMode, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let placing = Placing { call: self.next };
        turn.to(path::<Windows>(())).ask(&set, &placing)?;
        self.hold_call(placing, turn)
    }

    fn hold_call(&mut self, placing: Placing, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.next += 1;
        let (held, later) = turn.hold();
        self.calls.insert(placing.call, held);

        Ok(Reply::Later(later))
    }
}

impl WindowTool {
    /// Answers the call `placing` with what the window root answered, or that it did not.
    fn answer<A: Plain>(
        &mut self,
        Placing { call }: Placing,
        answered: Answered<A>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(answer) => Called::output(turn, to_bytes(&answer)?),
            Answered::No(why) => Called::Refused(text!("the window root did not answer: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}
