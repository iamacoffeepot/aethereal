//! The worker of `list_windows`, `resize_window`, `move_window`, and `set_window_mode` (ADR-0047), `WindowTool`: the
//! window root asked for an agent, so it names windows it has listed, and lays them out where the platform lets a
//! program.

#[cfg(test)]
mod tests;

use crate::windows::{ListWindows, ModeSet, MoveWindow, Moved, ResizeWindow, Resized, SetMode, WindowList, Windows};
use aethereal_actor::{Answered, Anywhere, Fault, Reply, Turn, actor, path};
use aethereal_data::{Plain, text};
use aethereal_tools::{Called, ForwardedCall, tools};

/// The most bytes reading an input may take: a window, and a size, a place, or a mode.
const INPUT_BYTES: usize = 64;

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.window_tool_config")]
pub struct WindowToolConfig;

/// The tools `list_windows`, `resize_window`, `move_window`, and `set_window_mode`: each asks the [`Windows`] root
/// what it was called with, and answers what the root answered.
#[derive(Debug, Plain)]
#[kind(name = "aether.window.window_tool")]
pub struct WindowTool;

#[tools(host, flagged, async)]
#[actor(parent = Anywhere, depends(Windows))]
impl WindowTool {
    fn begin(_: WindowToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[answer]
    fn window_list(
        &mut self,
        (answered, call): (Answered<WindowList>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(call, answered, turn)
    }

    #[answer]
    fn resized(
        &mut self,
        (answered, call): (Answered<Resized>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(call, answered, turn)
    }

    #[answer]
    fn moved(
        &mut self,
        (answered, call): (Answered<Moved>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(call, answered, turn)
    }

    #[answer]
    fn mode_set(
        &mut self,
        (answered, call): (Answered<ModeSet>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(call, answered, turn)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn list_windows(list: ListWindows, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Windows>(()), &list)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn resize_window(resize: ResizeWindow, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Windows>(()), &resize)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn move_window(moving: MoveWindow, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Windows>(()), &moving)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn set_mode(set: SetMode, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Windows>(()), &set)
    }
}

/// Answers `call` with what the window root answered, or that it did not.
fn answer<A: Plain + 'static>(
    call: ForwardedCall,
    answered: Answered<A>,
    turn: &mut Turn<'_, WindowTool>,
) -> Result<(), Fault> {
    let output = match answered {
        Answered::Yes(answer) => Ok(answer),
        Answered::No(why) => Err(text!("the window root did not answer: {why:?}")),
    };

    call.answer(turn, output)
}
