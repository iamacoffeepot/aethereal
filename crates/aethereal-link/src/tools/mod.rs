//! The hub's tools: the agent lists engines, reads an engine's tools, calls one, mints a token for an engine it starts
//! itself, spawns an engine from the store, places stored guest modules in a spawned engine's `Code`, and terminates
//! one (ADR-0038, ADR-0040).

mod kinds;
#[cfg(test)]
mod tests;

pub use kinds::{
    DescribeTools, DescribedTools, EngineAnswer, EngineCall, EngineDescription, JsonSheet, PlacedModules,
    SpawnedEngine, ToolSummary, ToolsShown,
};

use crate::{
    AccessOf, CallEngine, DescribeEngine, Described, Engine, EngineAccess, EngineGranted, EngineList, Engines,
    GrantEngine, ListEngines, MintFor, MintToken, Minted, Outcome, PlaceModules, RevokeEngine, Spawn, SpawnEngine,
    SpawnFor, TerminateEngine, Terminated,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_data::{
    Bound, Budget, Json, JsonError, Plain, Schema, SchemaNodes, Str, from_bytes, json_schema, text, to_bytes, to_json,
};
use aethereal_process::ExitStatus;
use aethereal_store::{Binary, Placed};
use aethereal_tools::{Call, Called, Caller, Done, Output, Tool, ToolSheet, Tooling, first_sentence};
use std::collections::BTreeMap;

/// The tool that lists engines.
const LIST_ENGINES: &str = "list_engines";
/// The tool that describes an engine's tools.
const DESCRIBE_ENGINE: &str = "describe_engine";
/// The tool that calls an engine's tool.
const CALL_TOOL: &str = "call_tool";
/// The tool that mints a token for an engine started outside the hub.
const MINT_TOKEN: &str = "mint_token";
/// The tool that spawns an engine from the store.
const SPAWN_ENGINE: &str = "spawn_engine";
/// The tool that terminates an engine.
const TERMINATE_ENGINE: &str = "terminate_engine";
/// The tool that places stored guest modules in a spawned engine's `Code`.
const PLACE_MODULES: &str = "place_modules";
/// The tool that grants a session access to a trusted engine.
const GRANT_ENGINE: &str = "grant_engine";
/// The tool that revokes a session's grant to a trusted engine.
const REVOKE_ENGINE: &str = "revoke_engine";

/// The most bytes one decode of an input, or one walk between JSON and bytes or a schema and JSON Schema, may take.
const WALK_BYTES: usize = 16 * 1024 * 1024;

/// What the tools keep for an ask they made: the call it was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.tools_asking")]
pub struct Asking {
    number: u64,
}

/// What the tools are made from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_tools_config")]
pub struct EngineToolsConfig;

/// Where a call held is: which ask it waits on, and what its answer needs.
#[derive(Bound)]
enum Pending {
    /// `list_engines`: `Engines` is asked for its list, shown as `caller` reaches it.
    Listing { held: Held<Called>, caller: Caller },
    /// A session's call of one engine: `Engines` is asked the engine's trust, and the engine is reached only when
    /// `caller` reaches it.
    Checking { held: Held<Called>, caller: Caller, reaching: Reaching },
    /// `describe_engine`: the engine is asked for its tools, to show them as `show` says.
    Describing { held: Held<Called>, engine: u32, show: ToolsShown },
    /// `call_tool`: the engine is asked for its tools, to find `tool` and convert `input` by its input schema.
    Finding { held: Held<Called>, engine: u32, tool: Str, input: Json, caller: Caller },
    /// `call_tool`: the engine is asked to call `tool`, whose sheet says it answers with `output`.
    Calling { held: Held<Called>, tool: Str, output: Output },
    /// `mint_token`: `Engines` is asked for a token.
    Minting { held: Held<Called> },
    /// `spawn_engine`: `Engines` is asked to spawn an engine.
    Spawning { held: Held<Called> },
    /// `terminate_engine`: `Engines` is asked to terminate engine `engine`.
    Terminating { held: Held<Called>, engine: u32 },
    /// `place_modules`: `Engines` is asked to place modules in engine `engine`'s `Code`.
    Placing { held: Held<Called>, engine: u32 },
    /// `grant_engine` or `revoke_engine`: `Engines` is asked to grant or revoke a session on engine `engine`.
    Granting { held: Held<Called>, engine: u32 },
}

impl Pending {
    /// The call held, whatever ask it waits on.
    fn into_held(self) -> Held<Called> {
        match self {
            Self::Listing { held, .. }
            | Self::Checking { held, .. }
            | Self::Describing { held, .. }
            | Self::Finding { held, .. }
            | Self::Calling { held, .. }
            | Self::Minting { held }
            | Self::Spawning { held }
            | Self::Terminating { held, .. }
            | Self::Placing { held, .. }
            | Self::Granting { held, .. } => held,
        }
    }
}

/// What a call asks for, read from its input.
enum Order {
    List,
    Reach(Reaching),
    Mint,
    Spawn(SpawnEngine),
    Grant(GrantEngine),
    Revoke(RevokeEngine),
}

/// What a call asks of one engine, named by its id, which a session may ask only of an engine it started (ADR-0057).
#[derive(Bound)]
enum Reaching {
    Describe(DescribeTools),
    Call(EngineCall),
    Terminate(TerminateEngine),
    Place(PlaceModules),
}

impl Reaching {
    /// The engine it names.
    const fn engine(&self) -> u32 {
        match self {
            Self::Describe(DescribeTools { engine, .. })
            | Self::Call(EngineCall { engine, .. })
            | Self::Terminate(TerminateEngine { engine })
            | Self::Place(PlaceModules { engine, .. }) => *engine,
        }
    }
}

/// A call of an engine's tool, ready to ask: the set it was converted with, the input's bytes, and what its sheet says
/// it answers with.
struct Converted {
    revision: u64,
    input: Vec<u8>,
    output: Output,
}

/// The hub's tools for the agent (ADR-0038, ADR-0040), served by one worker: `list_engines` asks [`Engines`] for every
/// engine linked, `describe_engine` asks an [`Engine`] for its tools and lists each by its name and the first
/// sentence of its description, or writes the sheets asked for with their input and output as JSON Schema, and
/// `call_tool` converts its JSON input to bytes by the tool's input schema, asks the engine to call it,
/// and converts the bytes it answers back to JSON by the tool's output schema. Input that is not of the schema is
/// refused before anything is sent, so an engine receives only bytes its schema reads. `mint_token` asks `Engines`
/// for a token, and answers it with the arguments to start an engine with, for an engine the agent starts itself.
/// `spawn_engine` asks `Engines` to spawn an engine from the store, and answers its id once it has linked, or refuses
/// saying how the spawn failed; `terminate_engine` asks `Engines` to terminate an engine, spawned or not; and
/// `place_modules` asks `Engines` to place stored modules in the `Code` of an engine it spawned, each as
/// `<hash>.wasm`, and answers those paths in the order asked.
///
/// An engine's id is a `u32`, as `Engines` counts them: a 64-bit integer's JSON form is a string (ADR-0007), and an
/// agent writes the `3` it was shown. `list_engines` takes and answers the link's own `ListEngines` and `EngineList`,
/// `mint_token` its `MintToken` and `Minted`, whose token JSON writes as 32 hexadecimal digits, `spawn_engine` takes
/// its `SpawnEngine`, whose binary is one string, a hash when it spells one and a name otherwise, and
/// `terminate_engine` takes its `TerminateEngine`. Each case short of done is refused with a reason the agent reads.
///
/// `describe_engine` does not show the set's revision. The agent never passes one: `call_tool` reads the engine's
/// latest set when it is called, and converts by it.
///
/// A session reaches the engines it started and any trusted engine the owner granted it access to (ADR-0057). Its
/// `list_engines` is shown only those, with `granted` cleared on listings so it never learns which other sessions are
/// granted; before its `describe_engine`, `call_tool`, `terminate_engine`, or `place_modules` reaches an engine,
/// `Engines` is asked the caller's [`AccessOf`]. On a granted trusted engine, `describe_engine`, `call_tool`, and
/// `place_modules` are allowed while `terminate_engine` is refused; any other engine is refused as unreached, so a
/// refusal does not tell a session which engines the owner runs. `grant_engine` and `revoke_engine` are the owner's
/// alone. The owner's calls reach every engine, unasked.
#[derive(Bound)]
#[kind(name = "aether.link.engine_tools")]
pub struct EngineTools {
    /// Each call held, by a number of its own, with where it is.
    calls: BTreeMap<u64, Pending>,
    next: u64,
}

#[actor(parent = Anywhere, depends(Engines))]
impl EngineTools {
    fn begin(_: EngineToolsConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    /// Reads the call's input, or refuses it; holds the call, and asks `Engines` or the engine named. A token or a
    /// spawn is asked for the call's caller, which decides whether the engine is trusted, and a session's call of one
    /// engine first asks `Engines` that engine's trust (ADR-0057).
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let order = match order(&call.tool, turn.read(&call.input)) {
            Ok(order) => order,
            Err(refusal) => {
                let refusal = refusal.into_called(turn);
                return Ok(Reply::Now(refusal));
            }
        };
        // The hub's engines are the owner's and its sessions', and a scoped caller is neither.
        if let Caller::Scoped { .. } = call.caller {
            let refusal = text!("the hub's engines are reached only by the owner and its sessions");
            return Ok(Reply::Now(Called::Refused(refusal)));
        }
        if matches!((&order, call.caller), (Order::Grant(_) | Order::Revoke(_), Caller::Session { .. })) {
            let refusal = text!("only the owner may grant or revoke access to an engine");
            return Ok(Reply::Now(Called::Refused(refusal)));
        }
        let (held, later) = turn.hold();
        let asking = Asking { number: self.next };
        self.next += 1;
        let pending = match (order, call.caller) {
            (Order::List, caller) => {
                turn.to(path::<Engines>(())).ask(&ListEngines, &asking)?;
                Pending::Listing { held, caller }
            }
            (Order::Reach(reaching), Caller::Owner) => reach(turn, held, asking, reaching, Caller::Owner)?,
            (Order::Reach(reaching), caller @ Caller::Session { .. }) => {
                turn.to(path::<Engines>(())).ask(&AccessOf { engine: reaching.engine(), caller }, &asking)?;
                Pending::Checking { held, caller, reaching }
            }
            (Order::Mint, _) => {
                turn.to(path::<Engines>(())).ask(&MintFor { by: call.caller }, &asking)?;
                Pending::Minting { held }
            }
            (Order::Spawn(spawn), _) => {
                turn.to(path::<Engines>(())).ask(&SpawnFor { spawn, by: call.caller }, &asking)?;
                Pending::Spawning { held }
            }
            (Order::Grant(grant), Caller::Owner) => {
                turn.to(path::<Engines>(())).ask(&grant, &asking)?;
                Pending::Granting { held, engine: grant.engine }
            }
            (Order::Revoke(revoke), Caller::Owner) => {
                turn.to(path::<Engines>(())).ask(&revoke, &asking)?;
                Pending::Granting { held, engine: revoke.engine }
            }
            (Order::Reach(_) | Order::Grant(_) | Order::Revoke(_), Caller::Scoped { .. })
            | (Order::Grant(_) | Order::Revoke(_), Caller::Session { .. }) => unreachable!("refused above"),
        };
        self.calls.insert(asking.number, pending);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn engine_list(
        &mut self,
        (answered, Asking { number }): (Answered<EngineList>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&number) else {
            return Ok(());
        };
        let (held, called) = match (pending, answered) {
            (Pending::Listing { held, caller }, Answered::Yes(list)) => (held, listed(&list.reachable_by(caller))?),
            (Pending::Listing { held, .. }, Answered::No(_)) => (held, refused(text!("`Engines` did not answer"))),
            (
                other @ (Pending::Checking { .. }
                | Pending::Describing { .. }
                | Pending::Finding { .. }
                | Pending::Calling { .. }
                | Pending::Minting { .. }
                | Pending::Spawning { .. }
                | Pending::Terminating { .. }
                | Pending::Placing { .. }
                | Pending::Granting { .. }),
                _,
            ) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// The access a session's call has to the engine it names: full access reaches every operation; granted access
    /// reaches `describe_engine`, `call_tool`, and `place_modules` while refusing `terminate_engine`; denied access
    /// is refused the same whether the engine is another's or not linked at all.
    #[answer]
    fn engine_access(
        &mut self,
        (answered, asking): (Answered<EngineAccess>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&asking.number) else {
            return Ok(());
        };
        let (held, called) = match (pending, answered) {
            (
                Pending::Checking { held, reaching: Reaching::Terminate(TerminateEngine { engine }), .. },
                Answered::Yes(EngineAccess::Granted),
            ) => (
                held,
                refused(text!(
                    "engine {engine} was granted to this session, not started by it: only the owner may terminate it"
                )),
            ),
            (
                Pending::Checking { held, caller, reaching },
                Answered::Yes(EngineAccess::Full | EngineAccess::Granted),
            ) => {
                let pending = reach(turn, held, asking, reaching, caller)?;
                self.calls.insert(asking.number, pending);
                return Ok(());
            }
            (Pending::Checking { held, reaching, .. }, Answered::Yes(EngineAccess::Denied)) => {
                (held, unreached(reaching.engine()))
            }
            (Pending::Checking { held, .. }, Answered::No(_)) => (held, refused(text!("`Engines` did not answer"))),
            (
                other @ (Pending::Listing { .. }
                | Pending::Describing { .. }
                | Pending::Finding { .. }
                | Pending::Calling { .. }
                | Pending::Minting { .. }
                | Pending::Spawning { .. }
                | Pending::Terminating { .. }
                | Pending::Placing { .. }
                | Pending::Granting { .. }),
                _,
            ) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// For `describe_engine`, answers the engine's tools; for `call_tool`, converts the input by the tool's sheet and
    /// asks the engine to call it, or refuses.
    #[answer]
    fn described(
        &mut self,
        (answered, asking): (Answered<Described>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&asking.number) else {
            return Ok(());
        };
        let (held, called) = match pending {
            Pending::Describing { held, engine, show } => (held, described(answered, engine, &show)?),
            Pending::Finding { held, engine, tool, input, caller } => {
                match converted(answered, engine, &tool, &input) {
                    Ok(Converted { revision, input, output }) => {
                        let Ok(input) = turn.put(input) else {
                            let unheld = Called::Refused(text!("the hub had no room to hold the input"));
                            turn.answer(held, &unheld)?;
                            return Ok(());
                        };
                        let call = CallEngine { revision, tool: tool.clone(), input, caller };
                        // This turn handles the engine's tools, not the call held, so it states the call's deadline.
                        turn.to(path::<Engine>(u64::from(engine))).within(held.due()).ask(&call, &asking)?;
                        self.calls.insert(asking.number, Pending::Calling { held, tool, output });
                        return Ok(());
                    }
                    Err(refusal) => (held, refusal),
                }
            }
            other @ (Pending::Listing { .. }
            | Pending::Checking { .. }
            | Pending::Calling { .. }
            | Pending::Minting { .. }
            | Pending::Spawning { .. }
            | Pending::Terminating { .. }
            | Pending::Placing { .. }
            | Pending::Granting { .. }) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// The engine's answer: its output converted to JSON by the tool's output schema, or its refusal as it gave it.
    #[answer]
    fn called(
        &mut self,
        (answered, Asking { number }): (Answered<Called>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&number) else {
            return Ok(());
        };
        let (held, called) = match pending {
            Pending::Calling { held, tool, output } => (held, output_of(turn, answered, &tool, &output)?),
            other @ (Pending::Listing { .. }
            | Pending::Checking { .. }
            | Pending::Describing { .. }
            | Pending::Finding { .. }
            | Pending::Minting { .. }
            | Pending::Spawning { .. }
            | Pending::Terminating { .. }
            | Pending::Placing { .. }
            | Pending::Granting { .. }) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// `Engines`' token, answered as it gave it.
    #[answer]
    fn minted(
        &mut self,
        (answered, Asking { number }): (Answered<Minted>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&number) else {
            return Ok(());
        };
        let (held, called) = match (pending, answered) {
            (Pending::Minting { held }, Answered::Yes(minted)) => (held, Outcome::Output(to_bytes(&minted)?)),
            (Pending::Minting { held }, Answered::No(_)) => (held, refused(text!("`Engines` minted no token"))),
            (
                other @ (Pending::Listing { .. }
                | Pending::Checking { .. }
                | Pending::Describing { .. }
                | Pending::Finding { .. }
                | Pending::Calling { .. }
                | Pending::Spawning { .. }
                | Pending::Terminating { .. }
                | Pending::Placing { .. }
                | Pending::Granting { .. }),
                _,
            ) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// The spawned engine's id once it has linked, or the refusal saying how the spawn failed.
    #[answer]
    fn spawn(
        &mut self,
        (answered, Asking { number }): (Answered<Spawn>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&number) else {
            return Ok(());
        };
        let (held, called) = match pending {
            Pending::Spawning { held } => (held, spawned(answered)?),
            other @ (Pending::Listing { .. }
            | Pending::Checking { .. }
            | Pending::Describing { .. }
            | Pending::Finding { .. }
            | Pending::Calling { .. }
            | Pending::Minting { .. }
            | Pending::Terminating { .. }
            | Pending::Placing { .. }
            | Pending::Granting { .. }) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// That the engine is being stopped, or the refusal of an id no engine is linked under.
    #[answer]
    fn terminated(
        &mut self,
        (answered, Asking { number }): (Answered<Terminated>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&number) else {
            return Ok(());
        };
        let (held, called) = match (pending, answered) {
            (Pending::Terminating { held, .. }, Answered::Yes(Terminated::Stopping)) => {
                (held, Outcome::Output(to_bytes(&Done {})?))
            }
            (Pending::Terminating { held, engine }, Answered::Yes(Terminated::NotLinked)) => {
                (held, refused(text!("no engine {engine} is linked")))
            }
            (Pending::Terminating { held, .. }, Answered::No(_)) => (held, refused(text!("`Engines` did not answer"))),
            (
                other @ (Pending::Listing { .. }
                | Pending::Checking { .. }
                | Pending::Describing { .. }
                | Pending::Finding { .. }
                | Pending::Calling { .. }
                | Pending::Minting { .. }
                | Pending::Spawning { .. }
                | Pending::Placing { .. }
                | Pending::Granting { .. }),
                _,
            ) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// Each module's path and the hash placed there, or the refusal saying why nothing, or not all, was placed.
    #[answer]
    fn placed(
        &mut self,
        (answered, Asking { number }): (Answered<Placed>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&number) else {
            return Ok(());
        };
        let (held, called) = match pending {
            Pending::Placing { held, engine } => (held, placed(answered, engine)?),
            other @ (Pending::Listing { .. }
            | Pending::Checking { .. }
            | Pending::Describing { .. }
            | Pending::Finding { .. }
            | Pending::Calling { .. }
            | Pending::Minting { .. }
            | Pending::Spawning { .. }
            | Pending::Terminating { .. }
            | Pending::Granting { .. }) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }

    /// That the session grant was updated, or the refusal of an engine not linked or untrusted.
    #[answer]
    fn granted(
        &mut self,
        (answered, Asking { number }): (Answered<EngineGranted>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&number) else {
            return Ok(());
        };
        let (held, called) = match (pending, answered) {
            (Pending::Granting { held, .. }, Answered::Yes(EngineGranted::Done)) => {
                (held, Outcome::Output(to_bytes(&Done {})?))
            }
            (Pending::Granting { held, engine }, Answered::Yes(EngineGranted::NotLinked)) => {
                (held, refused(text!("no engine {engine} is linked")))
            }
            (Pending::Granting { held, engine }, Answered::Yes(EngineGranted::Untrusted)) => (
                held,
                refused(text!("engine {engine} is untrusted: only a trusted engine may be granted to a session")),
            ),
            (Pending::Granting { held, .. }, Answered::No(_)) => (held, refused(text!("`Engines` did not answer"))),
            (
                other @ (Pending::Listing { .. }
                | Pending::Checking { .. }
                | Pending::Describing { .. }
                | Pending::Finding { .. }
                | Pending::Calling { .. }
                | Pending::Minting { .. }
                | Pending::Spawning { .. }
                | Pending::Terminating { .. }
                | Pending::Placing { .. }),
                _,
            ) => (other.into_held(), lost()),
        };
        let called = called.into_called(turn);
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for EngineTools {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json::<ListEngines>(
                Str::from_static(LIST_ENGINES),
                text!(
                    "Lists the engines linked to this hub and those that last ended. Each linked engine is listed with \
                 its id, name, count of tools, link revision, optional build, and origin, the binary and hash it was \
                 spawned from or `External` for \
                 one started by hand. Also lists the last engines the hub spawned that have ended (at most \
                 `most_exited`, 8 unless set), each with its binary, exit status, and its stderr: its first 1 KiB \
                 and its last 512 bytes, cut at lines, with a line saying how many lines and bytes were left out \
                 between them, and every line past 200 characters cut with `…`. A session is shown only the engines \
                 it started or was granted access to."
                ),
                Output::Value(SchemaNodes::of(&EngineList::SHAPE)),
            ),
            ToolSheet::of::<DescribeTools>(
                Str::from_static(DESCRIBE_ENGINE),
                Str::from_static(
                    "Describes an engine's tools. Ask with `\"show\": \"Names\"` first, or leave `show` out, for every \
                 tool's name and the first sentence of what it does; then with `\"show\": {\"Sheets\": [...]}`, naming \
                 the tools you will call, for each one's full description and its input and output as JSON Schema. A \
                 name the engine has no tool of is refused, and so is an engine a session neither started nor was \
                 granted.",
                ),
                Output::Value(SchemaNodes::of(&EngineDescription::SHAPE)),
            ),
            ToolSheet::of::<EngineCall>(
                Str::from_static(CALL_TOOL),
                text!(
                    "Calls an engine's tool and answers its output. The input is of the tool's input schema, and the \
                 answer is its output, or the image and text it answers when its output is `\"image\"`. Describe the \
                 engine again when a call is refused because its tools changed. A session may call only the engines \
                 it started or was granted access to."
                ),
                Output::ValueOrImage(SchemaNodes::of(&EngineAnswer::SHAPE)),
            ),
            ToolSheet::json::<MintToken>(
                Str::from_static(MINT_TOKEN),
                text!(
                    "Mints a token for an engine started outside the hub. It answers the arguments to start it with. \
                 The token links one engine once, and expires if it goes unused."
                ),
                Output::Value(SchemaNodes::of(&Minted::SHAPE)),
            ),
            ToolSheet::of::<SpawnEngine>(
                Str::from_static(SPAWN_ENGINE),
                text!(
                    "Spawns an engine from a binary checked into the store. The binary is named by a name or by its \
                 64-digit hash, and the engine is started with `args` (none when left out) and then the arguments \
                 that link it to this hub. Answers the engine's id once it has linked; refused if nothing is stored \
                 by that binary, the hub would not start it, it exited before linking (with its exit status and the \
                 head and tail of its stderr, bounded), or it did not link in time, when it is stopped."
                ),
                Output::Value(SchemaNodes::of(&SpawnedEngine::SHAPE)),
            ),
            ToolSheet::of::<PlaceModules>(
                Str::from_static(PLACE_MODULES),
                text!(
                    "Places guest modules checked into the store in the `Code` of an engine this hub spawned, each as \
                 `<hash>.wasm`, so the engine's own `publish` can take the returned paths directly. Each module is a \
                 stored binary, by a name or its 64-digit hash. Answers the paths placed in `Code`, in the order \
                 asked. Refused, placing nothing, for a module not stored or an engine the hub did not spawn, and \
                 when a session neither started nor was granted it."
                ),
                Output::Value(SchemaNodes::of(&PlacedModules::SHAPE)),
            ),
            ToolSheet::of::<TerminateEngine>(
                Str::from_static(TERMINATE_ENGINE),
                text!(
                    "Terminates an engine. A spawned engine's process is stopped, and an engine started by hand has \
                 its link shut, so it ends. Refused if no engine of that id is linked, or when a session did not start \
                 it."
                ),
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
            ToolSheet::of::<GrantEngine>(
                Str::from_static(GRANT_ENGINE),
                text!(
                    "Grants a session access to a trusted engine's tools (`describe_engine`, `call_tool`, and \
                 `place_modules`, not `terminate_engine`) until revoked or the engine ends. Owner-only; refused if \
                 the engine is not linked or is untrusted."
                ),
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
            ToolSheet::of::<RevokeEngine>(
                Str::from_static(REVOKE_ENGINE),
                text!(
                    "Revokes a session's granted access to a trusted engine. Owner-only; refused if the engine is not \
                 linked or is untrusted."
                ),
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// The refusal of a call whose answer came to it at the wrong stage, which one ask out for each call rules out.
fn lost() -> Outcome {
    refused(text!("the hub's tools lost track of this call"))
}

/// The refusal of a session's call of engine `engine`, which it did not start: the same whether the engine is the
/// owner's, another session's, or not linked, so it tells the session nothing of engines it cannot reach.
fn unreached(engine: u32) -> Outcome {
    refused(text!(
        "engine {engine} is not one this session started or was granted: a session reaches only the engines it \
         started or was granted, which `list_engines` lists"
    ))
}

/// Asks what `reaching` asks of its engine, for the call `held`, as the ask `asking`, on behalf of `caller`: its
/// tools, of the engine itself, or its end, of `Engines`. What the call then waits on.
fn reach(
    turn: &mut Turn<'_, EngineTools>,
    held: Held<Called>,
    asking: Asking,
    reaching: Reaching,
    caller: Caller,
) -> Result<Pending, Fault> {
    let pending = match reaching {
        Reaching::Describe(DescribeTools { engine, show }) => {
            turn.to(path::<Engine>(u64::from(engine))).ask(&DescribeEngine, &asking)?;
            let show = show.unwrap_or(ToolsShown::Names);
            Pending::Describing { held, engine, show }
        }
        Reaching::Call(EngineCall { engine, tool, input }) => {
            turn.to(path::<Engine>(u64::from(engine))).ask(&DescribeEngine, &asking)?;
            Pending::Finding { held, engine, tool, input, caller }
        }
        Reaching::Terminate(terminate) => {
            turn.to(path::<Engines>(())).ask(&terminate, &asking)?;
            Pending::Terminating { held, engine: terminate.engine }
        }
        Reaching::Place(place) => {
            let engine = place.engine;
            turn.to(path::<Engines>(())).ask(&place, &asking)?;
            Pending::Placing { held, engine }
        }
    };

    Ok(pending)
}

/// A refusal saying `why`.
fn refused(why: Str) -> Outcome {
    Outcome::Refused(why)
}

/// What a call of `tool` with `input`, the bytes of its input, asks for, or its refusal: a tool these are not, or
/// input that is not of the tool's.
fn order(tool: &str, input: &[u8]) -> Result<Order, Outcome> {
    let budget = &mut Budget::new(WALK_BYTES);
    let read = match tool {
        LIST_ENGINES => from_bytes::<ListEngines>(input, budget).map(|_| Order::List),
        DESCRIBE_ENGINE => from_bytes(input, budget).map(|describe| Order::Reach(Reaching::Describe(describe))),
        CALL_TOOL => from_bytes::<EngineCall>(input, budget).map(|call| Order::Reach(Reaching::Call(call))),
        MINT_TOKEN => from_bytes::<MintToken>(input, budget).map(|_| Order::Mint),
        SPAWN_ENGINE => from_bytes(input, budget).map(Order::Spawn),
        TERMINATE_ENGINE => from_bytes(input, budget).map(|terminate| Order::Reach(Reaching::Terminate(terminate))),
        PLACE_MODULES => from_bytes(input, budget).map(|place| Order::Reach(Reaching::Place(place))),
        GRANT_ENGINE => from_bytes(input, budget).map(Order::Grant),
        REVOKE_ENGINE => from_bytes(input, budget).map(Order::Revoke),
        other => return Err(refused(text!("there is no tool `{other}` here"))),
    };

    read.map_err(|fault| refused(text!("the input of `{tool}`: {fault}")))
}

/// What `spawn_engine` answers of what the spawn came to: the engine's id once it has linked, and otherwise a refusal
/// saying how it failed.
fn spawned(answered: Answered<Spawn>) -> Result<Outcome, Fault> {
    let called = match answered {
        Answered::Yes(Spawn::Linked { engine }) => Outcome::Output(to_bytes(&SpawnedEngine { engine })?),
        Answered::Yes(Spawn::NotStored) => refused(text!("no binary of that name or hash is stored")),
        Answered::Yes(Spawn::Refused) => refused(text!("the hub would not start the binary")),
        Answered::Yes(Spawn::Exited { status, stderr }) => {
            refused(text!("the engine exited before it linked, {}; its stderr ended: {stderr}", ended(status)))
        }
        Answered::Yes(Spawn::Unlinked) => refused(text!("the engine did not link in time, and was stopped")),
        Answered::No(_) => refused(text!("`Engines` did not answer")),
    };

    Ok(called)
}

/// What `place_modules` answers of what placing in engine `engine`'s `Code` came to: each path placed there, and
/// otherwise a refusal saying why.
fn placed(answered: Answered<Placed>, engine: u32) -> Result<Outcome, Fault> {
    let called = match answered {
        Answered::Yes(Placed::Ready { paths }) => Outcome::Output(to_bytes(&PlacedModules { paths })?),
        Answered::Yes(Placed::NotStored { modules }) => {
            let names: Vec<String> = modules.iter().map(Binary::to_string).collect();
            refused(text!("nothing was placed: no binary is stored by {}", names.join(", ")))
        }
        Answered::Yes(Placed::NotLaunched) => refused(text!(
            "engine {engine} is not one this hub spawned, linked and running: only an engine `spawn_engine` started \
             has a `Code` the hub places in"
        )),
        Answered::Yes(Placed::Failed) => refused(text!("the hub could not place every module")),
        Answered::No(_) => refused(text!("`Engines` did not answer")),
    };

    Ok(called)
}

/// How a program ended, as a refusal says it.
fn ended(status: ExitStatus) -> String {
    match status {
        ExitStatus::Code(code) => format!("with code {code}"),
        ExitStatus::Signal(signal) => format!("ended by signal {signal}"),
    }
}

/// What `list_engines` answers of `list`: the list itself.
fn listed(list: &EngineList) -> Result<Outcome, Fault> {
    Ok(Outcome::Output(to_bytes(list)?))
}

/// The refusal of an engine's tools that could not be read: no such engine, or one that has not sent them.
fn unread(answered: Answered<Described>, engine: u32) -> Result<(u64, Vec<ToolSheet>), Outcome> {
    match answered {
        Answered::Yes(Described::Tools { revision, tools }) => Ok((revision, tools)),
        Answered::Yes(Described::NotYet) => Err(refused(text!("engine {engine} has not sent its tools yet"))),
        Answered::No(_) => Err(refused(text!("there is no engine {engine}"))),
    }
}

/// What `describe_engine` answers of the engine's tools, shown as `show` asks: every tool by its name and the first
/// sentence of its description, or the sheets of the tools named, refused when the engine has no tool of a name.
fn described(answered: Answered<Described>, engine: u32, show: &ToolsShown) -> Result<Outcome, Fault> {
    let tools = match unread(answered, engine) {
        Ok((_, tools)) => tools,
        Err(refusal) => return Ok(refusal),
    };
    let shown = match show {
        ToolsShown::Names => DescribedTools::Names(tools.into_iter().map(summary).collect()),
        ToolsShown::Sheets(names) => match asked_sheets(tools, names, engine) {
            Ok(sheets) => DescribedTools::Sheets(sheets),
            Err(refusal) => return Ok(refusal),
        },
    };

    Ok(Outcome::Output(to_bytes(&EngineDescription { tools: shown })?))
}

/// `sheet` as `describe_engine` lists it by name: its name and the first sentence of its description.
fn summary(sheet: ToolSheet) -> ToolSummary {
    // The first sentence begins the description, so it is a slice of the same text.
    let description = sheet.description.slice(0..first_sentence(&sheet.description).len());

    ToolSummary { name: sheet.name, description }
}

/// The sheets of `tools` that `names` asks for, in the order `tools` lists them, each written for the agent; or the
/// refusal of a name engine `engine` has no tool of, or of a schema with no JSON Schema.
fn asked_sheets(tools: Vec<ToolSheet>, names: &[Str], engine: u32) -> Result<Vec<JsonSheet>, Outcome> {
    let unknown = names.iter().find(|name| !tools.iter().any(|sheet| sheet.name == **name));
    if let Some(tool) = unknown {
        return Err(refused(text!("engine {engine} has no tool `{tool}`")));
    }
    let written: Result<Vec<JsonSheet>, JsonError> =
        tools.into_iter().filter(|sheet| names.contains(&sheet.name)).map(json_sheet).collect();

    written.map_err(|_| refused(text!("a tool's schema has no JSON Schema")))
}

/// `sheet` as `describe_engine` shows it: an output that is an image as `"image"`, one that may be either as the
/// schema of its value beside `"image"`, and JSON of no schema as `"json"`.
fn json_sheet(sheet: ToolSheet) -> Result<JsonSheet, JsonError> {
    let input = sheet.input.json_schema(&mut Budget::new(WALK_BYTES))?;
    let output = match &sheet.output {
        Output::Value(schema) => schema_json(schema)?,
        Output::Image => image_json()?,
        Output::Json => Json::parse("\"json\"", &mut Budget::new(WALK_BYTES))?,
        Output::JsonOrImage => Json::parse("\"json_or_image\"", &mut Budget::new(WALK_BYTES))?,
        Output::ValueOrImage(schema) => {
            let budget = &mut Budget::new(WALK_BYTES);
            Json::parse(format!("{{\"value\":{},\"or\":\"image\"}}", json_schema(schema, budget)?), budget)?
        }
    };
    let ToolSheet { name, description, .. } = sheet;

    Ok(JsonSheet { name, description, input, output })
}

/// What `describe_engine` shows of an output that is an image.
fn image_json() -> Result<Json, JsonError> {
    Json::parse(String::from("\"image\""), &mut Budget::new(WALK_BYTES))
}

/// `schema` written as JSON Schema.
fn schema_json(schema: &SchemaNodes) -> Result<Json, JsonError> {
    let budget = &mut Budget::new(WALK_BYTES);

    Json::parse(json_schema(schema, budget)?, budget)
}

/// The call of `tool` on `engine` with `input`, converted by the latest set, or its refusal: no such engine, one that
/// has not sent its tools, no such tool, or input not of its schema.
fn converted(answered: Answered<Described>, engine: u32, tool: &str, input: &Json) -> Result<Converted, Outcome> {
    let (revision, tools) = unread(answered, engine)?;
    let Some(sheet) = tools.into_iter().find(|sheet| sheet.name == tool) else {
        return Err(refused(text!("engine {engine} has no tool `{tool}`")));
    };
    let read = sheet.input.bytes_of(input.as_str(), &mut Budget::new(WALK_BYTES));
    let input = read.map_err(|why| refused(text!("the input is not of `{tool}`'s input schema: {why}")))?;

    Ok(Converted { revision, input, output: sheet.output })
}

/// What `call_tool` answers of the engine's answer to a call of `tool`, whose sheet says it answers with `output`, read
/// in `turn`: a value as JSON of its schema, and an image as it is (ADR-0043).
fn output_of(
    turn: &Turn<'_, EngineTools>,
    answered: Answered<Called>,
    tool: &str,
    output: &Output,
) -> Result<Outcome, Fault> {
    let (bytes, schema) = match (answered, output) {
        (Answered::Yes(Called::Output(bytes)), Output::Value(schema) | Output::ValueOrImage(schema)) => (bytes, schema),
        (Answered::Yes(Called::Image { png, text }), Output::Image | Output::ValueOrImage(_) | Output::JsonOrImage) => {
            return Ok(Outcome::Image { png: turn.read(&png).to_vec(), text });
        }
        (Answered::Yes(Called::Output(bytes)), Output::Json | Output::JsonOrImage) => {
            let text = str::from_utf8(turn.read(&bytes)).map_err(|_| ());
            let parsed = text.and_then(|text| Json::parse(text, &mut Budget::for_json(text)).map_err(|_| ()));
            let Ok(output) = parsed else {
                return Ok(refused(text!("the engine's output of `{tool}` is not JSON")));
            };
            return Ok(Outcome::Output(to_bytes(&EngineAnswer { output })?));
        }
        (Answered::Yes(Called::Output(_)), Output::Image) => {
            return Ok(refused(text!("`{tool}` answered a value, and its sheet says an image")));
        }
        (Answered::Yes(Called::Image { .. }), Output::Value(_) | Output::Json) => {
            return Ok(refused(text!("`{tool}` answered an image, and its sheet says a value")));
        }
        (Answered::Yes(Called::Refused(why)), _) => return Ok(Outcome::Refused(why)),
        (Answered::No(_), _) => return Ok(refused(text!("the engine went before it answered"))),
    };
    let budget = &mut Budget::new(WALK_BYTES);
    let written = to_json(schema, turn.read(&bytes), budget).and_then(|text| Json::parse(text, budget));
    let Ok(output) = written else {
        return Ok(refused(text!("the engine's output is not of `{tool}`'s output schema")));
    };

    Ok(Outcome::Output(to_bytes(&EngineAnswer { output })?))
}
