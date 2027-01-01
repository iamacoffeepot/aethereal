//! The store's tools: the agent checks a binary in, lists what the store holds, and pins an entry or clears its pin
//! (ADR-0039).

mod spec;
#[cfg(test)]
mod tests;

use crate::{CheckIn, CheckedIn, ListStored, Pin, Pinned, Store, Stored, Unpin};
use aethereal_actor::{Answered, Anywhere, Fault, Reply, Turn, actor, path};
use aethereal_data::{Plain, Str, text};
use aethereal_tools::{Call, Called, Caller, Done, ForwardedCall, tools};

/// The most bytes reading an input may take: a path and a name are short.
const INPUT_BYTES: usize = 8 * 1024;

/// What a call is refused with when the store did not answer it.
const UNANSWERED: Str = text!("the store did not answer");

/// What the tools are made from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.store_tools_config")]
pub struct StoreToolsConfig;

/// The store's four tools for the agent (ADR-0039), served by one worker: `check_in` asks [`Store`] to copy the file at
/// a path on the host's machine in under a name, `list_stored` asks it for every entry, and `pin` and `unpin` ask it to
/// keep an entry from pruning or to clear that. Each takes the store's own ask as its input, and answers what the store
/// answers, as both are plain (ADR-0037); each case short of done is refused with a reason the agent reads. They are
/// the owner's alone, as a path on the host's machine is the owner's to name.
#[derive(Debug, Plain)]
#[kind(name = "aether.store.store_tools")]
pub struct StoreTools;

#[actor(parent = Anywhere, depends(Store))]
impl StoreTools {
    fn begin(_: StoreToolsConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    /// Serves the call, when its caller is the owner, whose the store is: every tool is refused to any other.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if call.caller != Caller::Owner {
            return Ok(Reply::Now(Called::Refused(text!("the store is reached only by the owner"))));
        }

        self.dispatch_tool(&call, turn)
    }

    /// The check-in's hash, size, and freshness, or its refusal.
    #[answer]
    fn checked_in(
        &mut self,
        (answered, call): (Answered<CheckedIn>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(CheckedIn::Stored(stored)) => Ok(stored),
            Answered::Yes(CheckedIn::Missing) => Err(text!("nothing is at that path")),
            Answered::Yes(CheckedIn::NotAFile) => Err(text!("that is not a regular file")),
            Answered::Yes(CheckedIn::TooLarge) => Err(text!("the file is larger than the store takes")),
            Answered::Yes(CheckedIn::Full) => Err(text!("the store has no room for it, even after pruning all it may")),
            Answered::Yes(CheckedIn::Failed) => Err(text!("the hub could not read the file or write the store")),
            Answered::No(_) => Err(UNANSWERED),
        };

        call.answer(turn, output)
    }

    /// Every entry the store lists.
    #[answer]
    fn stored(
        &mut self,
        (answered, call): (Answered<Stored>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(stored) => Ok(stored),
            Answered::No(_) => Err(UNANSWERED),
        };

        call.answer(turn, output)
    }

    /// That the pin was set or cleared, or the refusal of a name or hash the store does not hold.
    #[answer]
    fn pinned(
        &mut self,
        (answered, call): (Answered<Pinned>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(Pinned::Done) => Ok(Done {}),
            Answered::Yes(Pinned::NotStored) => Err(text!("no binary of that name or hash is stored")),
            Answered::No(_) => Err(UNANSWERED),
        };

        call.answer(turn, output)
    }
}

#[tools(host, flagged, async)]
impl StoreTools {
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn check_in(check_in: CheckIn, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Store>(()), &check_in)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn list_stored(list: ListStored, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Store>(()), &list)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn pin(pin: Pin, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Store>(()), &pin)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn unpin(unpin: Unpin, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Store>(()), &unpin)
    }
}
