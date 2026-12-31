//! The hub's tools: the agent lists engines, reads an engine's tools, calls one, mints a token for an engine it starts
//! itself, spawns an engine from the store, places stored guest modules in a spawned engine's `Code`, and terminates
//! one (ADR-0038, ADR-0040).

mod kinds;
#[cfg(test)]
mod tests;

pub use kinds::{
    DescribeTools, DescribedTools, EngineAnswer, EngineAnswered, EngineCall, EngineDescription, JsonSheet,
    PlacedModules, SpawnedEngine, ToolSummary, ToolsShown,
};

use crate::{
    AccessOf, CallEngine, DescribeEngine, Described, Engine, EngineAccess, EngineGranted, EngineList, Engines,
    GrantEngine, ListEngines, MintFor, MintToken, Minted, Outcome, PlaceModules, RevokeEngine, Spawn, SpawnEngine,
    SpawnFor, TerminateEngine, Terminated,
};
use aethereal_actor::{Answered, Anywhere, Fault, Held, Reply, Turn, actor, path};
use aethereal_data::{Bound, Budget, Json, JsonError, Plain, SchemaNodes, Str, json_schema, text, to_bytes, to_json};
use aethereal_process::ExitStatus;
use aethereal_store::{Binary, Placed};
use aethereal_tools::{Call, Called, Caller, Done, Output, ToolSheet, first_sentence, tools};
use std::collections::BTreeMap;

/// The most bytes one decode of an input, or one walk between JSON and bytes or a schema and JSON Schema, may take.
const WALK_BYTES: usize = 16 * 1024 * 1024;

/// What the tools are made from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.engine_tools_config")]
pub struct EngineToolsConfig;

/// What the tools keep while `Engines` lists: the call, and who is shown the list.
#[derive(Bound)]
#[kind(name = "aether.link.tools_listing")]
pub struct Listing {
    held: Held<Called>,
    caller: Caller,
}

/// What the tools keep while `Engines` mints or spawns: the call.
#[derive(Bound)]
#[kind(name = "aether.link.tools_starting")]
pub struct Starting {
    held: Held<Called>,
}

/// What the tools keep while `Engines` does something to one engine: the call, and the engine.
#[derive(Bound)]
#[kind(name = "aether.link.tools_changing")]
pub struct Changing {
    held: Held<Called>,
    engine: u32,
}

/// What the tools keep while an engine runs `tool`, whose sheet says it answers with `output`: the call.
#[derive(Bound)]
#[kind(name = "aether.link.tools_calling")]
pub struct Calling {
    held: Held<Called>,
    tool: Str,
    output: Output,
}

/// What the tools keep for an ask made of a call they keep themselves: its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.tools_asking")]
pub struct Asking {
    number: u64,
}

/// A call of one engine, named by its id, which a session may make only of an engine it reaches (ADR-0057).
#[derive(Bound)]
struct Reaching {
    held: Held<Called>,
    caller: Caller,
    engine: u32,
    order: Order,
}

/// What a call asks of the engine it names.
#[derive(Bound)]
enum Order {
    /// `describe_engine` or `call_tool`, which begin with the engine's tools.
    Read(Purpose),
    Terminate,
    Place {
        modules: Vec<Binary>,
    },
}

/// A call whose engine is asked for its tools.
#[derive(Bound)]
struct Reading {
    held: Held<Called>,
    caller: Caller,
    engine: u32,
    purpose: Purpose,
}

/// What an engine's tools are read for.
#[derive(Bound)]
enum Purpose {
    /// To show them as `show` says.
    Describe { show: ToolsShown },
    /// To find `tool`, and convert `input` by its input schema.
    Call { tool: Str, input: Json },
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
    /// Each session's call of one engine, until `Engines` says whether the session reaches it. It and `reading` are
    /// kept here and not in the context of their ask, as they hold what the caller wrote, of any length: a context past
    /// the engine's `read_limit` does not read, which would end the tools.
    checking: BTreeMap<u64, Reaching>,
    /// Each call whose engine is asked for its tools.
    reading: BTreeMap<u64, Reading>,
    /// The number of the next call kept in either.
    next: u64,
}

#[actor(parent = Anywhere, depends(Engines))]
impl EngineTools {
    fn begin(_: EngineToolsConfig) -> Result<Self, Fault> {
        Ok(Self { checking: BTreeMap::new(), reading: BTreeMap::new(), next: 0 })
    }

    /// Hands the call to its tool, unless its caller is scoped: the hub's engines are the owner's and its sessions',
    /// and a scoped caller is neither (ADR-0057). It is refused here, before its tool is looked up, so no tool has to
    /// refuse it.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if let Caller::Scoped { .. } = call.caller {
            let refusal = text!("the hub's engines are reached only by the owner and its sessions");
            return Ok(Reply::Now(Called::Refused(refusal)));
        }

        self.dispatch_tool(&call, turn)
    }

    #[answer]
    fn engine_list(
        &mut self,
        (answered, Listing { held, caller }): (Answered<EngineList>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(list) => Outcome::Output(to_bytes(&list.reachable_by(caller))?),
            Answered::No(_) => refused(text!("`Engines` did not answer")),
        };

        answer(held, called, turn)
    }

    /// The access a session's call has to the engine it names: full access reaches every operation; granted access
    /// reaches `describe_engine`, `call_tool`, and `place_modules` while refusing `terminate_engine`; denied access
    /// is refused the same whether the engine is another's or not linked at all.
    #[answer]
    fn engine_access(
        &mut self,
        (answered, Asking { number }): (Answered<EngineAccess>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(reaching) = self.checking.remove(&number) else {
            return Ok(());
        };
        let engine = reaching.engine;
        let refusal = match (answered, &reaching.order) {
            (Answered::Yes(EngineAccess::Granted), Order::Terminate) => refused(text!(
                "engine {engine} was granted to this session, not started by it: only the owner may terminate it"
            )),
            (Answered::Yes(EngineAccess::Full | EngineAccess::Granted), _) => return self.reach(reaching, turn),
            (Answered::Yes(EngineAccess::Denied), _) => unreached(engine),
            (Answered::No(_), _) => refused(text!("`Engines` did not answer")),
        };

        answer(reaching.held, refusal, turn)
    }

    /// For `describe_engine`, answers the engine's tools; for `call_tool`, converts the input by the tool's sheet and
    /// asks the engine to call it, or refuses.
    #[answer]
    fn described(
        &mut self,
        (answered, Asking { number }): (Answered<Described>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Reading { held, caller, engine, purpose }) = self.reading.remove(&number) else {
            return Ok(());
        };
        let (tool, input) = match purpose {
            Purpose::Describe { show } => return answer(held, described(answered, engine, &show)?, turn),
            Purpose::Call { tool, input } => (tool, input),
        };
        let Converted { revision, input, output } = match converted(answered, engine, &tool, &input) {
            Ok(converted) => converted,
            Err(refusal) => return answer(held, refusal, turn),
        };
        let Ok(input) = turn.put(input) else {
            return answer(held, refused(text!("the hub had no room to hold the input")), turn);
        };
        let call = CallEngine { revision, tool: tool.clone(), input, caller };
        // This turn handles the engine's tools, not the call held, so it states the call's deadline.
        turn.to(path::<Engine>(u64::from(engine))).within(held.due()).ask(&call, &Calling { held, tool, output })?;

        Ok(())
    }

    /// The engine's answer: its output converted to JSON by the tool's output schema, or its refusal as it gave it.
    #[answer]
    fn called(
        &mut self,
        (answered, Calling { held, tool, output }): (Answered<Called>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = output_of(turn, answered, &tool, &output)?;

        answer(held, called, turn)
    }

    /// `Engines`' token, answered as it gave it.
    #[answer]
    fn minted(
        &mut self,
        (answered, Starting { held }): (Answered<Minted>, Starting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(minted) => Outcome::Output(to_bytes(&minted)?),
            Answered::No(_) => refused(text!("`Engines` minted no token")),
        };

        answer(held, called, turn)
    }

    /// The spawned engine's id once it has linked, or the refusal saying how the spawn failed.
    #[answer]
    fn spawn(
        &mut self,
        (answered, Starting { held }): (Answered<Spawn>, Starting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(held, spawned(answered)?, turn)
    }

    /// That the engine is being stopped, or the refusal of an id no engine is linked under.
    #[answer]
    fn terminated(
        &mut self,
        (answered, Changing { held, engine }): (Answered<Terminated>, Changing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(Terminated::Stopping) => Outcome::Output(to_bytes(&Done {})?),
            Answered::Yes(Terminated::NotLinked) => refused(text!("no engine {engine} is linked")),
            Answered::No(_) => refused(text!("`Engines` did not answer")),
        };

        answer(held, called, turn)
    }

    /// Each module's path and the hash placed there, or the refusal saying why nothing, or not all, was placed.
    #[answer]
    fn placed(
        &mut self,
        (answered, Changing { held, engine }): (Answered<Placed>, Changing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        answer(held, placed(answered, engine)?, turn)
    }

    /// That the session grant was updated, or the refusal of an engine not linked or untrusted.
    #[answer]
    fn granted(
        &mut self,
        (answered, Changing { held, engine }): (Answered<EngineGranted>, Changing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(EngineGranted::Done) => Outcome::Output(to_bytes(&Done {})?),
            Answered::Yes(EngineGranted::NotLinked) => refused(text!("no engine {engine} is linked")),
            Answered::Yes(EngineGranted::Untrusted) => {
                refused(text!("engine {engine} is untrusted: only a trusted engine may be granted to a session"))
            }
            Answered::No(_) => refused(text!("`Engines` did not answer")),
        };

        answer(held, called, turn)
    }
}

/// Each tool, called by the owner or a session, as `call` refuses any other. A token or a spawn is asked for the call's
/// caller, which decides whether the engine is trusted; a call of one engine goes through `check`; and a grant is
/// refused to all but the owner (ADR-0057).
#[tools(host, flagged, async)]
impl EngineTools {
    #[tool(spec, json, input_bytes = WALK_BYTES)]
    fn list_engines(list: ListEngines, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        turn.to(path::<Engines>(())).ask(&list, &Listing { held, caller })?;

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = WALK_BYTES)]
    fn describe_engine(
        &mut self,
        describe: DescribeTools,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let DescribeTools { engine, show } = describe;
        let show = show.unwrap_or(ToolsShown::Names);

        self.check(engine, Order::Read(Purpose::Describe { show }), caller, turn)
    }

    #[tool(spec, input_bytes = WALK_BYTES)]
    fn call_tool(
        &mut self,
        call: EngineCall,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let EngineCall { engine, tool, input } = call;

        self.check(engine, Order::Read(Purpose::Call { tool, input }), caller, turn)
    }

    #[tool(spec, json, input_bytes = WALK_BYTES)]
    fn mint_token(_: MintToken, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        turn.to(path::<Engines>(())).ask(&MintFor { by: caller }, &Starting { held })?;

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = WALK_BYTES)]
    fn spawn_engine(spawn: SpawnEngine, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        turn.to(path::<Engines>(())).ask(&SpawnFor { spawn, by: caller }, &Starting { held })?;

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = WALK_BYTES)]
    fn place_modules(
        &mut self,
        place: PlaceModules,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let PlaceModules { engine, modules } = place;

        self.check(engine, Order::Place { modules }, caller, turn)
    }

    #[tool(spec, input_bytes = WALK_BYTES)]
    fn terminate_engine(
        &mut self,
        terminate: TerminateEngine,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        self.check(terminate.engine, Order::Terminate, caller, turn)
    }

    #[tool(spec, input_bytes = WALK_BYTES)]
    fn grant_engine(grant: GrantEngine, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if caller != Caller::Owner {
            return Ok(not_the_owner());
        }
        let (held, later) = turn.hold();
        turn.to(path::<Engines>(())).ask(&grant, &Changing { held, engine: grant.engine })?;

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = WALK_BYTES)]
    fn revoke_engine(revoke: RevokeEngine, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if caller != Caller::Owner {
            return Ok(not_the_owner());
        }
        let (held, later) = turn.hold();
        turn.to(path::<Engines>(())).ask(&revoke, &Changing { held, engine: revoke.engine })?;

        Ok(Reply::Later(later))
    }
}

impl EngineTools {
    /// Holds a call of `engine`, and asks `order` of it for the owner; for any other caller, first asks `Engines`
    /// whether that caller reaches it.
    fn check(
        &mut self,
        engine: u32,
        order: Order,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        let reaching = Reaching { held, caller, engine, order };
        if caller == Caller::Owner {
            self.reach(reaching, turn)?;
            return Ok(Reply::Later(later));
        }

        let number = self.number();
        turn.to(path::<Engines>(())).ask(&AccessOf { engine, caller }, &Asking { number })?;
        self.checking.insert(number, reaching);

        Ok(Reply::Later(later))
    }

    /// Asks what `reaching` orders, its caller known to reach its engine: its tools, of the engine itself, or anything
    /// else, of `Engines`.
    fn reach(&mut self, reaching: Reaching, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Reaching { held, caller, engine, order } = reaching;
        match order {
            Order::Read(purpose) => {
                let number = self.number();
                turn.to(path::<Engine>(u64::from(engine))).ask(&DescribeEngine, &Asking { number })?;
                self.reading.insert(number, Reading { held, caller, engine, purpose });
            }
            Order::Terminate => {
                turn.to(path::<Engines>(())).ask(&TerminateEngine { engine }, &Changing { held, engine })?;
            }
            Order::Place { modules } => {
                turn.to(path::<Engines>(())).ask(&PlaceModules { engine, modules }, &Changing { held, engine })?;
            }
        }

        Ok(())
    }

    /// The number of a call to keep, and of the ask made for it.
    const fn number(&mut self) -> u64 {
        let number = self.next;
        self.next += 1;

        number
    }
}

/// Answers the call `held` with what it came to.
fn answer(held: Held<Called>, called: Outcome, turn: &mut Turn<'_, EngineTools>) -> Result<(), Fault> {
    let called = called.into_called(turn);
    turn.answer(held, &called)?;

    Ok(())
}

/// The refusal of a grant or a revoke that is not the owner's.
const fn not_the_owner() -> Reply<Called> {
    Reply::Now(Called::Refused(text!("only the owner may grant or revoke access to an engine")))
}

/// The refusal of a session's call of engine `engine`, which it did not start: the same whether the engine is the
/// owner's, another session's, or not linked, so it tells the session nothing of engines it cannot reach.
fn unreached(engine: u32) -> Outcome {
    refused(text!(
        "engine {engine} is not one this session started or was granted: a session reaches only the engines it \
         started or was granted, which `list_engines` lists"
    ))
}

/// A refusal saying `why`.
fn refused(why: Str) -> Outcome {
    Outcome::Refused(why)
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
