//! The host's handler of the engine's tools: it serves a sampled program's [`ListToolsRequest`] and [`CallToolRequest`]
//! effects over the engine's [`Tools`] root, as any actor of the engine asks it (ADR-0053; ADR-0064, §7).
//!
//! [`ToolsEffects`] registers with the [`Driver`] for both requests' kinds as it begins, and subscribes to `Tools`, so
//! it holds the revision of the set as `Tools` last sent it. Each effect the driver relays to it is asked of `Tools`,
//! and answered with what `Tools` answered: a listing as the set's descriptors, a call as its outcome. A call is asked
//! on the engine's own side, as its owner's; one that names no revision is asked of the revision last heard.

#[cfg(test)]
mod tests;

use crate::handling;
use crate::tools::{CallToolRequest, ListToolsRequest, ToolDescriptor, ToolOutcome, ToolsListed};
use aethereal_actor::{Answered, Beginning, Fault, Held, NativeActor, Turn, actor, path};
use aethereal_bloomery_program::{
    Driver, EffectDecodeError, EffectHandled, HandleEffect, ProgramRun, RegisterCapability, decode_effect_request,
};
use aethereal_data::{Bound, KindId, Plain};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, Subscribe, ToolInput, ToolSheet, Tools};
use std::collections::BTreeMap;

/// What [`ToolsEffects`] is made from: nothing, as what bounds the tools is `Tools`'s settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.effects_config")]
pub struct ToolsEffectsConfig;

/// What the handler keeps for a listing it asked of `Tools`: which effect it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.listing")]
pub struct ToolsListing {
    number: u64,
}

/// What the handler keeps for a call it asked of `Tools`: which effect it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.tools.calling")]
pub struct ToolsCalling {
    number: u64,
}

/// An effect the handler serves, read from its call.
enum Asked {
    List,
    Call(CallToolRequest),
}

impl Asked {
    /// The effect the plain bytes of a call, `bytes`, ask for.
    fn read(bytes: &[u8]) -> Result<Self, EffectDecodeError> {
        match decode_effect_request::<ListToolsRequest>(bytes) {
            Ok(ListToolsRequest) => Ok(Self::List),
            Err(EffectDecodeError::WrongKind { .. }) => decode_effect_request::<CallToolRequest>(bytes).map(Self::Call),
            Err(error) => Err(error),
        }
    }
}

/// The handler of a sampled program's [`ListToolsRequest`] and [`CallToolRequest`] effects (ADR-0064, §7): a singleton
/// root at its typed path, `path::<ToolsEffects>(())`, which registers with the [`Driver`] for both kinds, and
/// subscribes to [`Tools`], as it begins.
///
/// Each effect is asked of `Tools` as its own ask, so effects of many runs are served at once, each answered with what
/// its own ask came to. An effect `Tools` does not answer is failed, so no run waits on it for good.
#[derive(Bound)]
#[kind(name = "bloomery.effects.tools.effects")]
pub struct ToolsEffects {
    /// The revision of the set `Tools` last sent: what a call that names none is asked of.
    revision: u64,
    /// Each effect being served, by its number.
    serving: BTreeMap<u64, Held<EffectHandled>>,
    next: u64,
}

/// It stands up on every host that holds its tools in `Tools`.
impl<H: Host> Bootstrap<H> for ToolsEffects {
    const SECTION: &'static str = "tools_effects";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ToolsEffectsConfig)?;

        Ok(())
    }
}

#[actor(depends(Tools, Driver))]
impl ToolsEffects {
    /// Subscribes to the engine's tools, and registers with the driver for both requests' kinds, taking the place of
    /// any handler registered for them before.
    fn begin(_: ToolsEffectsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Tools>(())).send(&Subscribe)?;
        let handler = turn.me().protocol();
        for kind_id in [KindId::of::<ListToolsRequest>(), KindId::of::<CallToolRequest>()] {
            turn.to(path::<Driver>(())).send(&RegisterCapability { kind_id, handler })?;
        }

        Ok(Self { revision: 0, serving: BTreeMap::new(), next: 0 })
    }

    /// The engine's tools as `Tools` now holds them: their revision is kept, for a call that names none.
    #[tell]
    fn sheets(&mut self, sheets: Sheets) -> Result<(), Fault> {
        self.revision = sheets.revision;

        Ok(())
    }

    /// An effect the driver relays: a listing or a call it asks of `Tools`, or refuses. Only the program's own driver
    /// is admitted: any other actor would otherwise call the engine's tools as their owner.
    #[request]
    fn handle_effect(
        &mut self,
        effect: HandleEffect,
        turn: &mut Turn<'_, Self, NativeActor<ProgramRun>>,
    ) -> Result<aethereal_actor::Reply<EffectHandled>, Fault> {
        let asked = match Asked::read(turn.read(&effect.call)) {
            Ok(asked) => asked,
            Err(EffectDecodeError::WrongKind { .. }) => {
                return Ok(handling::denied("the effect is neither a listing nor a call of the engine's tools", turn));
            }
            Err(EffectDecodeError::Unreadable(_)) => {
                return Ok(handling::failed("the effect's call does not read", turn));
            }
        };
        let number = self.next;
        self.next += 1;
        match asked {
            Asked::List => {
                turn.to(path::<Tools>(())).ask(&ListTools, &ToolsListing { number })?;
            }
            Asked::Call(CallToolRequest { tool, revision, input }) => {
                let Ok(input) = turn.put(input) else {
                    return Ok(handling::failed("the engine had no room to hold the call's input", turn));
                };
                let revision = revision.unwrap_or(self.revision);
                let call = CallTool { tool, revision, input, caller: Caller::Owner };
                turn.to(path::<Tools>(())).ask(&call, &ToolsCalling { number })?;
            }
        }
        let (held, later) = turn.hold();
        self.serving.insert(number, held);

        Ok(aethereal_actor::Reply::Later(later))
    }

    /// `Tools` answered a listing: the effect is answered with its set, or failed when it did not answer.
    #[answer]
    fn listed(
        &mut self,
        (answered, ToolsListing { number }): (Answered<Sheets>, ToolsListing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.serving.remove(&number) else {
            return Ok(());
        };
        let Answered::Yes(Sheets { revision, tools }) = answered else {
            return handling::fail(held, "the engine's tools did not answer the listing", turn);
        };
        let listed = ToolsListed { revision, tools: tools.into_iter().filter_map(descriptor).collect() };

        handling::answer::<ListToolsRequest, _>(held, &listed, turn)
    }

    /// `Tools` answered a call: the effect is answered with what the call came to, its blobs read out, or failed when
    /// it did not answer.
    #[answer]
    fn called(
        &mut self,
        (answered, ToolsCalling { number }): (Answered<Called>, ToolsCalling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.serving.remove(&number) else {
            return Ok(());
        };
        let outcome = match answered {
            Answered::Yes(Called::Output(output)) => ToolOutcome::Output(turn.read(&output).to_vec()),
            Answered::Yes(Called::Image { png, text }) => ToolOutcome::Image { png: turn.read(&png).to_vec(), text },
            Answered::Yes(Called::Refused(why)) => ToolOutcome::Refused(why),
            Answered::No(_) => return handling::fail(held, "the engine's tools did not answer the call", turn),
        };

        handling::answer::<CallToolRequest, _>(held, &outcome, turn)
    }
}

/// The descriptor of the tool `sheet` describes: what a program reads of it, without the flags its command line is
/// typed with. None for a tool whose input a JSON Schema describes, as a program writes a tool's input by its schema.
fn descriptor(sheet: ToolSheet) -> Option<ToolDescriptor> {
    let ToolSheet { name, description, input, output, .. } = sheet;
    let ToolInput::Schema(input) = input else {
        return None;
    };

    Some(ToolDescriptor { name, description, input, output })
}
