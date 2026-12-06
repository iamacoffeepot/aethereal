//! The worker of `send_input` (ADR-0046), `InputTool`: input performed on a window for an agent, as a person at it
//! would.

#[cfg(test)]
mod tests;

use super::SendInput;
use crate::perform::{MOST_INPUTS, Perform, Performed, Unperformed, unperformable};
use crate::window::Window;
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, Unanswered, actor, path};
use aethereal_data::{Bound, Budget, Plain, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Tool, ToolSheet, Tooling};
use std::collections::BTreeMap;

/// The most bytes reading an input may take: the most inputs, each given room for a key's names or the most text.
const INPUT_BYTES: usize = MOST_INPUTS as usize * 512;

/// What the tool keeps for its ask of a window's actor to perform one input: which call it answers, and which input
/// of the call's it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.sending")]
pub struct Sending {
    call: u64,
    at: u32,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.input_tool_config")]
pub struct InputToolConfig;

/// The tool `send_input`: checks the inputs, then asks the actor of the window named to perform each, one a request, in
/// order, so each is read within an engine's default `read_limit`; and answers once the last is performed. A window's
/// actor handles one sender's requests in the order sent, and answers them in that order, so the last answer comes
/// after every other.
#[derive(Bound)]
#[kind(name = "aether.window.input_tool")]
pub struct InputTool {
    /// The calls asked of a window's actor and not yet answered, by number.
    calls: BTreeMap<u64, Sent>,
    /// The number of the next call.
    next: u64,
}

/// A call whose inputs were asked of a window's actor: answered once the input numbered `last` is performed, or once
/// any is refused.
#[derive(Bound)]
struct Sent {
    held: Held<Called>,
    last: u32,
}

#[actor(parent = Anywhere, depends(Window))]
impl InputTool {
    fn begin(_: InputToolConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    /// Checks the inputs, holds the call, and asks the window's actor to perform each, in order: answered once the last
    /// is. A call of no inputs is answered at once, as there is nothing to perform.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let Ok(asked) = from_bytes::<SendInput>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) else {
            return Ok(Reply::Now(Called::Refused(text!("that is no input to send"))));
        };
        let SendInput { window, inputs } = asked;
        let checked = unperformable(&inputs).map_or(Performed::Performed, Performed::Refused);
        let is_empty = inputs.is_empty();
        let is_refused = checked != Performed::Performed;
        if is_empty || is_refused {
            let called = Called::output(turn, to_bytes(&checked)?);
            return Ok(Reply::Now(called));
        }
        let call = self.next;
        self.next += 1;
        let mut last = 0;
        for (input, at) in inputs.into_iter().zip(0..) {
            turn.to(path::<Window>(window)).ask(&Perform { inputs: vec![input] }, &Sending { call, at })?;
            last = at;
        }
        let (held, later) = turn.hold();
        self.calls.insert(call, Sent { held, last });

        Ok(Reply::Later(later))
    }

    /// The window's actor performed an input, refused it, or was not there: the call is answered once its last input is
    /// performed, or with the first refusal, and the answers after that are dropped. A window whose actor had ended, or
    /// never was, is not open.
    #[answer]
    fn performed(
        &mut self,
        (answered, Sending { call, at }): (Answered<Performed>, Sending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(sent) = self.calls.get(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(Performed::Performed) if at < sent.last => return Ok(()),
            Answered::Yes(Performed::Performed) => Called::output(turn, to_bytes(&Performed::Performed)?),
            Answered::Yes(Performed::Refused(why)) => {
                Called::output(turn, to_bytes(&Performed::Refused(counted(why, at)))?)
            }
            Answered::No(Unanswered::Ended) => {
                Called::output(turn, to_bytes(&Performed::Refused(Unperformed::NotOpen))?)
            }
            Answered::No(why) => Called::Refused(text!("input {at} was not performed: {why:?}")),
        };
        let Some(sent) = self.calls.remove(&call) else {
            return Ok(());
        };
        turn.answer(sent.held, &called)?;

        Ok(())
    }
}

impl Tool for InputTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of_spec::<SendInput>()]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// `why`, refused of the one input asked, with the input it names counted within the call, as input `at`.
const fn counted(why: Unperformed, at: u32) -> Unperformed {
    match why {
        Unperformed::NotFinite { .. } => Unperformed::NotFinite { at },
        Unperformed::NameTooLong { most, .. } => Unperformed::NameTooLong { at, most },
        Unperformed::TextTooLong { most, .. } => Unperformed::TextTooLong { at, most },
        Unperformed::NotText { .. } => Unperformed::NotText { at },
        Unperformed::NotOpen | Unperformed::TooMany { .. } => why,
    }
}
