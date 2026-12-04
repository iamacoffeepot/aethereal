//! The library's tools, `publish` and `upgrades` (ADR-0037, ADR-0054): modules of `Code` published for an agent, and
//! what the engine records of the moves onto every kind's head, read when the agent asks.

mod record;
#[cfg(test)]
mod tests;

pub use record::{
    BehindGuest, GuestStanding, GuestWaits, HeadRecord, HolderRecord, ModuleRecord, PublishRecord, Upgrading,
};

use crate::{Holder, Library, Made, ModulesPublished, PublishModules, Unloaded};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, Moves, Pool, ProtocolRef, Reply, Turn, actor, path};
use aethereal_data::{Bound, Budget, FilePath, Plain, Schema, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Output, Tool, ToolSheet, Tooling};
use core::fmt::Write as _;
use std::collections::BTreeMap;

/// The tool that publishes.
const PUBLISH: &str = "publish";
/// The tool that shows every kind's head and the guests behind them.
const UPGRADES: &str = "upgrades";
/// The most bytes reading an input may take: paths.
const INPUT_BYTES: usize = 8 * 1024;
/// The most bytes reading a list the library answers in a blob may take: what each module of a group makes, a path and
/// a name for each kind, or the holders that refused it, a path and an id for each kind.
const LIST_BYTES: usize = 1 << 20;

/// What `publish` is called with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.publish")]
pub struct Publish {
    /// Each module's path in `Code`.
    #[flag(position)]
    pub paths: Vec<FilePath>,
}

/// What `upgrades` is called with: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.read_upgrades")]
pub struct ReadUpgrades {}

/// What the tool keeps for its ask of the library: which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.calling")]
pub struct Calling {
    call: u64,
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.library_tool_config")]
pub struct LibraryToolConfig;

/// The tools `publish` and `upgrades`. `publish` asks the [`Library`] to publish modules of `Code` as one group, and
/// answers as soon as it has: each module's hash and the kinds it makes, with the number of the publish, or the holders
/// that refused it. `upgrades` answers what the engine records of the moves onto every kind's head: each head with how
/// many moved onto it, and each running guest behind its head.
#[derive(Bound)]
#[kind(name = "aether.library.library_tool")]
pub struct LibraryTool {
    /// The publishes called and asked of the library, each held until the library answers, by number.
    calls: BTreeMap<u64, Held<Called>>,
    /// The number of the next call.
    next: u64,
}

#[actor(parent = Anywhere, depends(Library))]
impl LibraryTool {
    fn begin(_: LibraryToolConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    /// `publish` is held and asked of the library; `upgrades` is answered at once.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input = turn.read(&call.input);
        let mut budget = Budget::new(INPUT_BYTES);
        match call.tool.as_str() {
            PUBLISH => {
                let publish = match from_bytes::<Publish>(input, &mut budget) {
                    Ok(publish) => publish,
                    Err(fault) => return Ok(Reply::Now(refused(text!("the input of `{PUBLISH}`: {fault}")))),
                };
                let call = self.next;
                self.next += 1;
                turn.to(path::<Library>(())).ask(&PublishModules { paths: publish.paths }, &Calling { call })?;
                let (held, later) = turn.hold();
                self.calls.insert(call, held);

                Ok(Reply::Later(later))
            }
            UPGRADES => {
                let Moves::Read(standings) = turn.moves() else {
                    return Ok(Reply::Now(refused(text!("`{UPGRADES}` runs where no engine's heads are read"))));
                };

                Ok(Reply::Now(Called::output(turn, to_bytes(&Upgrading::of(&standings))?)))
            }
            _ => Ok(Reply::Now(refused(text!("this worker serves publish and upgrades alone")))),
        }
    }

    /// The library published the modules, or did not: the publish is answered either way.
    #[answer]
    fn modules_published(
        &mut self,
        (answered, Calling { call }): (Answered<ModulesPublished>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&call) else {
            return Ok(());
        };
        let called = published(answered, turn)?;
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for LibraryTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::of::<Publish>(
                Str::from_static(PUBLISH),
                text!(
                    "Publishes guest modules of `Code` as one group, the head of every kind each makes, moving the \
                 heads of kinds other modules made before, and answers at once: each module's hash and the kinds it \
                 makes, with the number of the publish; or, when live actors outside the group rely on guests it moves \
                 for kinds it drops, each of them with those kinds, and nothing is published: name their modules too. \
                 A module that is not read or not taken in as code refuses the whole group. The running guests of \
                 the group's kinds move onto it together, between steps, once each answers that it moves now: \
                 `upgrades` shows whether they have."
                ),
                Output::Value(SchemaNodes::of(&PublishRecord::SHAPE)),
            ),
            ToolSheet::json::<ReadUpgrades>(
                Str::from_static(UPGRADES),
                text!(
                    "Shows every kind's head, with the number of the publish that made it, how many actors have moved \
                 onto it, and the fields their old states lacked; and every publish's group of running guests that has \
                 not moved onto its heads: waiting on a guest, with how many steps, as it answered `Later`, as mail \
                 its new code does not take as its old code does is on its way to it, as an ask of it waits on an \
                 answer its new code would not take, or as the ending of an actor it watched is on its way to it and \
                 its new code has no handler for endings; or parked with the guest that did not move and why. A parked \
                 group runs its old code until one of its heads moves again."
                ),
                Output::Value(SchemaNodes::of(&Upgrading::SHAPE)),
            ),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// What `publish` answers for what the library answered: the group published, or the holders that refused it, as
/// output; any other refusal, refused, for the agent to read.
///
/// # Errors
///
/// Why the record did not encode.
fn published(answered: Answered<ModulesPublished>, turn: &mut Turn<'_, LibraryTool>) -> Result<Called, Fault> {
    let record = match answered {
        Answered::Yes(ModulesPublished::Published { publish, modules, made }) => {
            let Ok(made) = from_bytes::<Vec<Made>>(turn.read(&made), &mut Budget::new(LIST_BYTES)) else {
                return Ok(refused(text!("the library's list of what the modules make does not read")));
            };
            let modules = modules.iter().zip(made).map(|(module, Made { path, kinds })| {
                let hash = turn.hash(module);
                let (_, pool) = turn.split();

                ModuleRecord { path, blob: hex(&hash.bytes(), pool), kinds }
            });
            let modules = modules.collect();

            PublishRecord::Published { publish, modules }
        }
        Answered::Yes(ModulesPublished::Dependents { holders }) => {
            let Ok(holders) = from_bytes::<Vec<Holder>>(turn.read(&holders), &mut Budget::new(LIST_BYTES)) else {
                return Ok(refused(text!("the library's list of the holders that refused the group does not read")));
            };

            let (_, pool) = turn.split();
            let holders = holders.into_iter().map(|holder| HolderRecord::of(holder, pool));

            PublishRecord::Refused { holders: holders.collect() }
        }
        Answered::Yes(ModulesPublished::Unloaded { path, why }) => {
            return Ok(refused(text!("`{path}`: {}; nothing was published", unloaded_why(&why))));
        }
        Answered::Yes(ModulesPublished::Twice { kind }) => {
            return Ok(refused(text!("two of the modules make `{kind}`; nothing was published")));
        }
        Answered::Yes(ModulesPublished::Refused) => {
            return Ok(refused(text!("the engine refused the publish; the library's log says why")));
        }
        Answered::Yes(ModulesPublished::Nothing) => return Ok(refused(text!("no module was named"))),
        Answered::Yes(ModulesPublished::Unopened) => {
            return Ok(refused(text!("the library is still publishing `Code` as the program starts")));
        }
        Answered::No(why) => return Ok(refused(text!("the library did not answer: {why:?}"))),
    };

    Ok(Called::output(turn, to_bytes(&record)?))
}

/// Why a module was not published, for the agent to read.
fn unloaded_why(unloaded: &Unloaded) -> &'static str {
    match unloaded {
        Unloaded::Missing => "no module is at that path in `Code`",
        Unloaded::Unavailable => "this host has no `Code`",
        Unloaded::Unread => "the module could not be read",
        Unloaded::Unfit => "the module is not one this engine runs; the library's log says why",
        Unloaded::MakesNothing => "the module makes no actor type",
    }
}

/// `bytes` in lower-case hexadecimal, written in a buffer of `pool`'s and copied once into the `Str`.
fn hex(bytes: &[u8], pool: &mut Pool<'_>) -> Str {
    let mut text = pool.utf8(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }

    text.into_str()
}

/// A call refused, for the agent to read.
fn refused(why: Str) -> Called {
    Called::Refused(why)
}
