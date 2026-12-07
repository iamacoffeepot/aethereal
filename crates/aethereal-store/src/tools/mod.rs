//! The store's tools: the agent checks a binary in, lists what the store holds, and pins an entry or clears its pin
//! (ADR-0039).

#[cfg(test)]
mod tests;

use crate::{
    CheckIn, CheckInDropped, CheckedIn, DROP_BOX, DropName, ListStored, Pin, Pinned, Store, Stored, StoredBinary, Unpin,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_data::{Bound, Budget, Plain, Schema, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Caller, Done, Output, Tool, ToolSheet, Tooling};
use std::collections::BTreeMap;

/// The tool that checks a binary in.
const CHECK_IN: &str = "check_in";
/// The tool that lists the store's entries.
const LIST_STORED: &str = "list_stored";
/// The tool that pins an entry.
const PIN: &str = "pin";
/// The tool that clears an entry's pin.
const UNPIN: &str = "unpin";

/// The most bytes reading an input may take: a path and a name are short.
const INPUT_BYTES: usize = 8 * 1024;

/// What the tools keep for an ask they made: the call it was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.tools_asking")]
pub struct Asking {
    number: u64,
}

/// What the tools are made from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.store_tools_config")]
pub struct StoreToolsConfig;

/// What a call asks of the store: its input, which is the store's own ask (ADR-0037), or a session's check-in from its
/// drop box (ADR-0057).
enum Order {
    CheckIn(CheckIn),
    CheckInDropped(CheckInDropped),
    List(ListStored),
    Pin(Pin),
    Unpin(Unpin),
}

impl Order {
    /// What it asks when `caller` calls: a session's check-in is of the file its path names in the session's drop box,
    /// and refused when it names any other path; and a scoped caller, neither the owner nor a session, is refused
    /// every tool, as the store is theirs.
    fn by(self, caller: Caller) -> Result<Self, Called> {
        if let Caller::Scoped { .. } = caller {
            return Err(refused(text!("the store is reached only by the owner and its sessions")));
        }
        let (Self::CheckIn(CheckIn { path, name }), Caller::Session { session }) = (&self, caller) else {
            return Ok(self);
        };
        let Some(file) = DropName::of_container_path(path) else {
            return Err(refused(text!(
                "a session checks in a file it put directly in `{DROP_BOX}`, by its path there"
            )));
        };

        Ok(Self::CheckInDropped(CheckInDropped { session, file, name: name.clone() }))
    }
}

/// The store's four tools for the agent (ADR-0039), served by one worker: `check_in` asks [`Store`] to copy the file
/// at a path on the host's machine in under a name, or, called by a session, the file at a path in its drop box
/// (ADR-0057), `list_stored` asks it for every entry, and `pin` and `unpin` ask it
/// to keep an entry from pruning or to clear that. Each takes the store's own ask as its input, and answers what the
/// store answers, as both are plain (ADR-0037); each case short of done is refused with a reason the agent reads.
#[derive(Bound)]
#[kind(name = "aether.store.store_tools")]
pub struct StoreTools {
    /// Each call held, by the number of the ask made for it. The kind of the answer says which ask it was.
    calls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

#[actor(parent = Anywhere, depends(Store))]
impl StoreTools {
    fn begin(_: StoreToolsConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    /// Reads the call's input, or refuses it; holds the call, and asks the store. A session's check-in reads only its
    /// drop box, whatever path it names, as a path on the hub's machine is the owner's to name (ADR-0057).
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let order = match order(&call.tool, turn.read(&call.input)).and_then(|order| order.by(call.caller)) {
            Ok(order) => order,
            Err(refusal) => return Ok(Reply::Now(refusal)),
        };
        let (held, later) = turn.hold();
        let asking = Asking { number: self.next };
        self.next += 1;
        let store = path::<Store>(());
        match order {
            Order::CheckIn(check_in) => turn.to(store).ask(&check_in, &asking)?,
            Order::CheckInDropped(check_in) => turn.to(store).ask(&check_in, &asking)?,
            Order::List(list) => turn.to(store).ask(&list, &asking)?,
            Order::Pin(pin) => turn.to(store).ask(&pin, &asking)?,
            Order::Unpin(unpin) => turn.to(store).ask(&unpin, &asking)?,
        };
        self.calls.insert(asking.number, held);

        Ok(Reply::Later(later))
    }

    /// The check-in's hash, size, and freshness, or its refusal.
    #[answer]
    fn checked_in(
        &mut self,
        (answered, Asking { number }): (Answered<CheckedIn>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(CheckedIn::Stored(stored)) => Called::output(turn, to_bytes(&stored)?),
            Answered::Yes(CheckedIn::Missing) => refused(text!("nothing is at that path")),
            Answered::Yes(CheckedIn::NotAFile) => refused(text!("that is not a regular file")),
            Answered::Yes(CheckedIn::TooLarge) => refused(text!("the file is larger than the store takes")),
            Answered::Yes(CheckedIn::Full) => {
                refused(text!("the store has no room for it, even after pruning all it may"))
            }
            Answered::Yes(CheckedIn::Failed) => refused(text!("the hub could not read the file or write the store")),
            Answered::No(_) => unanswered(),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    /// Every entry the store lists.
    #[answer]
    fn stored(
        &mut self,
        (answered, Asking { number }): (Answered<Stored>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(stored) => Called::output(turn, to_bytes(&stored)?),
            Answered::No(_) => unanswered(),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    /// That the pin was set or cleared, or the refusal of a hash the store does not hold.
    #[answer]
    fn pinned(
        &mut self,
        (answered, Asking { number }): (Answered<Pinned>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(Pinned::Done) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(Pinned::NotStored) => refused(text!("no binary of that hash is stored")),
            Answered::No(_) => unanswered(),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for StoreTools {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::of::<CheckIn>(
                Str::from_static(CHECK_IN),
                text!(
                    "Copies a file into the store and names it. Called from a Claude session, the file is one the \
                 session put directly in its drop box, `/session/drop`, named by its path there, such as \
                 `/session/drop/engine`; a link there is not followed. Otherwise it is at a path on the hub's \
                 machine. The name pointed at it is 1 to 128 of ASCII letters, digits, `_`, `-`, and `.`, and not \
                 the 64 lowercase hexadecimal digits that spell a hash. Answers the BLAKE3 hash of its bytes, how \
                 many bytes it holds, and whether they were not already stored. A name checked in again moves to the \
                 newer bytes."
                ),
                Output::Value(SchemaNodes::of(&StoredBinary::SHAPE)),
            ),
            ToolSheet::of::<ListStored>(
                Str::from_static(LIST_STORED),
                text!(
                    "Lists binaries in the store, the last checked in first, up to `limit` (20 by default) and \
                 reporting how many matching entries were `omitted`. By default (`show: kept`), lists entries that \
                 have a name, are pinned, or are held by an engine; pass `show: all` for every entry in the store. \
                 Each entry has its hash, names, byte length, pin flag, and hold flag."
                ),
                Output::Value(SchemaNodes::of(&Stored::SHAPE)),
            ),
            ToolSheet::of::<Pin>(
                Str::from_static(PIN),
                text!("Keeps the binary of a hash from being pruned, until it is unpinned."),
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
            ToolSheet::of::<Unpin>(
                Str::from_static(UNPIN),
                text!("Clears the pin of the binary of a hash. Its names and the engines that hold it still keep it."),
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// A refusal saying `why`.
fn refused(why: Str) -> Called {
    Called::Refused(why)
}

/// The refusal of a call the store did not answer.
fn unanswered() -> Called {
    refused(text!("the store did not answer"))
}

/// What a call of `tool` with `input`, the bytes of its input, asks of the store, or its refusal: a tool these are
/// not, or input that is not of the tool's, with the rule it breaks, such as a name's.
fn order(tool: &str, input: &[u8]) -> Result<Order, Called> {
    let budget = &mut Budget::new(INPUT_BYTES);
    let read = match tool {
        CHECK_IN => from_bytes(input, budget).map(Order::CheckIn),
        LIST_STORED => from_bytes(input, budget).map(Order::List),
        PIN => from_bytes(input, budget).map(Order::Pin),
        UNPIN => from_bytes(input, budget).map(Order::Unpin),
        other => return Err(refused(text!("there is no tool `{other}` here"))),
    };

    read.map_err(|fault| refused(text!("the input of `{tool}`: {fault}")))
}
