//! The worker of the library's tools, `LibraryTool`: modules of `Code` published for an agent, and what the engine
//! records of the moves onto every kind's head, read when the agent asks.

mod record;
#[cfg(test)]
mod tests;

use super::{HolderRecord, ModuleRecord, Publish, PublishRecord, ReadUpgrades, Upgrading};
use crate::{Holder, Library, Made, ModulesPublished, PublishModules, Unloaded};
use aethereal_actor::{Answered, Anywhere, Fault, Moves, Pool, Reply, Turn, actor, path};
use aethereal_data::{Budget, Plain, Str, from_bytes, text};
use aethereal_tools::{Called, ForwardedCall, ToolError, ToolSpec, tools};
use core::fmt::Write as _;

/// The most bytes reading an input may take: paths.
const INPUT_BYTES: usize = 8 * 1024;
/// The most bytes reading a list the library answers in a blob may take: what each module of a group makes, a path and
/// a name for each kind, or the holders that refused it, a path and an id for each kind.
const LIST_BYTES: usize = 1 << 20;

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.library_tool_config")]
pub struct LibraryToolConfig;

/// The tools `publish` and `upgrades`. `publish` asks the [`Library`] to publish modules of `Code` as one group, and
/// answers as soon as it has: each module's hash and the kinds it makes, with the number of the publish, or the holders
/// that refused it. `upgrades` answers what the engine records of the moves onto every kind's head: each head with how
/// many moved onto it, and each running guest behind its head.
#[derive(Debug, Plain)]
#[kind(name = "aether.library.library_tool")]
pub struct LibraryTool;

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Library))]
impl LibraryTool {
    fn begin(_: LibraryToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    /// The library published the modules, or did not: the publish is answered either way.
    #[answer]
    fn modules_published(
        &mut self,
        (answered, call): (Answered<ModulesPublished>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = published(answered, turn);

        call.answer(turn, output)
    }

    #[tool(spec, flagged, input_bytes = INPUT_BYTES)]
    fn publish(publish: Publish, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Library>(()), &PublishModules { paths: publish.paths })
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn upgrades(_: ReadUpgrades, turn: &mut Turn<'_, Self>) -> Result<Upgrading, ToolError> {
        let Moves::Read(standings) = turn.moves() else {
            return Err(ToolError::refused(text!("`{}` runs where no engine's heads are read", ReadUpgrades::NAME)));
        };

        Ok(Upgrading::of(&standings))
    }
}

/// What `publish` answers for what the library answered: the group published, or the holders that refused it, as
/// output; any other refusal, refused, for the agent to read.
fn published(answered: Answered<ModulesPublished>, turn: &mut Turn<'_, LibraryTool>) -> Result<PublishRecord, Str> {
    match answered {
        Answered::Yes(ModulesPublished::Published { publish, modules, made }) => {
            let Ok(made) = from_bytes::<Vec<Made>>(turn.read(&made), &mut Budget::new(LIST_BYTES)) else {
                return Err(text!("the library's list of what the modules make does not read"));
            };
            let modules = modules.iter().zip(made).map(|(module, Made { path, kinds })| {
                let hash = turn.hash(module);
                let (_, pool) = turn.split();

                ModuleRecord { path, blob: hex(&hash.bytes(), pool), kinds }
            });
            let modules = modules.collect();

            Ok(PublishRecord::Published { publish, modules })
        }
        Answered::Yes(ModulesPublished::Dependents { holders }) => {
            let Ok(holders) = from_bytes::<Vec<Holder>>(turn.read(&holders), &mut Budget::new(LIST_BYTES)) else {
                return Err(text!("the library's list of the holders that refused the group does not read"));
            };

            let (_, pool) = turn.split();
            let holders = holders.into_iter().map(|holder| HolderRecord::of(holder, pool));

            Ok(PublishRecord::Refused { holders: holders.collect() })
        }
        Answered::Yes(ModulesPublished::Unloaded { path, why }) => {
            Err(text!("`{path}`: {}; nothing was published", unloaded_why(&why)))
        }
        Answered::Yes(ModulesPublished::Twice { kind }) => {
            Err(text!("two of the modules make `{kind}`; nothing was published"))
        }
        Answered::Yes(ModulesPublished::Refused) => {
            Err(text!("the engine refused the publish; the library's log says why"))
        }
        Answered::Yes(ModulesPublished::Nothing) => Err(text!("no module was named")),
        Answered::Yes(ModulesPublished::Unopened) => {
            Err(text!("the library is still publishing `Code` as the program starts"))
        }
        Answered::No(why) => Err(text!("the library did not answer: {why:?}")),
    }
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
