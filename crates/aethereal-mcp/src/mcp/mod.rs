//! The MCP capability's root (ADR-0037): a handler a stack asks each request on `/mcp` of (ADR-0035).

#[cfg(test)]
mod tests;

use crate::McpSettings;
use crate::front::{self, Routed};
use aethereal_actor::{Answered, Ended, Fault, Held, Turn, actor};
use aethereal_data::{Bound, Json, Plain};
use aethereal_http::Status;
use aethereal_http::stack::{FromStack, Gathered, Request, Response};
use aethereal_substrate::Bootstrap;
use aethereal_tools::{
    Call, Called, Caller, HeldTool, Holder, Offer, OfferScoped, Offered, Output, ReplaceOffer, ReplaceOfferScoped,
    ScopedTables, Table, ToolScope, ToolSheet, Withdraw, WithdrawScoped,
};
use core::time::Duration;
use std::collections::BTreeMap;

/// What the root keeps for a call it asked of a worker: which it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.mcp.calling")]
pub struct Calling {
    number: u64,
}

/// What the root keeps while a request's body is gathered: the answer it holds for the request, and the request itself,
/// whose headers the answer is checked against and whose caller its call names.
#[derive(Bound)]
#[kind(name = "aether.mcp.reading")]
pub struct Reading {
    held: Held<Response>,
    request: Request<Caller, ()>,
}

/// A request the root holds until its worker answers, its JSON-RPC id, and what the tool's sheet says it answers with.
#[derive(Bound)]
struct Waiting {
    held: Held<Response>,
    id: Json,
    output: Output,
}

/// The MCP capability: forwards each call of a tool to the worker that offered it (ADR-0037). An actor asks it to
/// [`Offer`] at its typed path, `path::<Mcp>(())`.
///
/// It is a handler of a stack (ADR-0035): asked each `POST /mcp` a stack's layers pass, with who sent it attached as a
/// [`Caller`], which it forwards with each call. A worker reads who called from [`Call::caller`], which no caller
/// writes, and decides what that caller may do. It never sees a credential: the stack's layers read them, and a request
/// carries none.
///
/// It holds a global table, which the owner and every session see, and a table for each scope offered to with
/// [`OfferScoped`], which only a caller of that scope, [`Caller::Scoped`], sees: a scope's caller is never shown the
/// global table, nor another scope's, and a scope that holds no tool is an empty table. A scope is minted by the
/// actor that offers to it, `ToolScope::of`, never by `Mcp`. `most_tools` bounds every table together, and so the
/// scopes, as a scope with no tool is not kept.
///
/// Mail it cannot read never fails it (ADR-0017): an offer past the engine's `read_limit` is answered `Unreadable`, and
/// a tool's answer past it refuses that call. A program sets `read_limit` above what its offers hold and what its tools
/// answer, so that each is served.
#[derive(Bound, Bootstrap)]
#[kind(name = "aether.mcp")]
pub struct Mcp {
    settings: McpSettings,
    table: Table,
    /// The table of each scope that holds a tool.
    scoped: ScopedTables,
    waiting: BTreeMap<u64, Waiting>,
    next: u64,
}

/// It holds the tools a hub's own program offers.
impl Holder for Mcp {}

#[actor]
impl Mcp {
    fn begin(settings: McpSettings) -> Result<Self, Fault> {
        Ok(Self { settings, table: Table::new(), scoped: ScopedTables::new(), waiting: BTreeMap::new(), next: 0 })
    }

    /// A request from an origin it does not take is answered `403` unread; any other is held, and its body gathered
    /// whole.
    #[request]
    fn request(
        &mut self,
        request: Request<Caller, ()>,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<aethereal_actor::Reply<Response>, Fault> {
        if !front::is_from_allowed(&request, &self.settings.origins) {
            return Ok(aethereal_actor::Reply::Now(Response::empty(Status::Forbidden)));
        }
        let gather = request.body.whole(self.settings.most_body_bytes);
        let gatherer = request.body.gatherer;
        let (held, later) = turn.hold();
        let reading = Reading { held, request };
        turn.to(gatherer).ask(&gather, &reading)?;

        Ok(aethereal_actor::Reply::Later(later))
    }

    /// The body is read: the request is answered now, or its call is forwarded to its tool's worker and the request
    /// held until the worker answers. A body past `most_body_bytes` is answered `413`; one the stack could not read is
    /// answered `400`, which the stack passes over when it has closed the connection or answers in its place.
    #[answer]
    fn gathered(
        &mut self,
        (gathered, Reading { held, request }): (Answered<Gathered>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let body = match gathered {
            Answered::Yes(Gathered::Whole(body)) => body,
            Answered::Yes(Gathered::TooLarge) => {
                return Ok(turn.answer(held, &Response::empty(Status::ContentTooLarge))?);
            }
            Answered::Yes(_) | Answered::No(_) => return Ok(turn.answer(held, &Response::empty(Status::BadRequest))?),
        };
        // The table the caller sees routes the request and names the call's worker, so a scope reaches nothing else.
        let table = self.table_of(request.attached);
        let (id, tool, input) = match front::route(&request, turn.read(&body), table) {
            Routed::Respond(reply) => {
                let response = reply.into_response(turn);
                return Ok(turn.answer(held, &response)?);
            }
            Routed::Call { id, tool, input } => (id, tool, input),
        };
        let Some(HeldTool { worker, output, .. }) = table.tool(&tool) else {
            let response = front::refused(&id, "the tool has gone").into_response(turn);
            return Ok(turn.answer(held, &response)?);
        };
        let (worker, output) = (*worker, output.sheet());
        let room = usize::try_from(self.settings.most_calls).unwrap_or(usize::MAX);
        if self.waiting.len() >= room {
            let response = front::refused(&id, "too many calls are out").into_response(turn);
            return Ok(turn.answer(held, &response)?);
        }
        let Ok(input) = turn.put(input) else {
            let response = front::refused(&id, "the engine had no room to hold the arguments").into_response(turn);
            return Ok(turn.answer(held, &response)?);
        };
        let number = self.next;
        self.next += 1;
        let due = turn.now() + Duration::from_millis(u64::from(self.settings.call_within_millis));
        let call = Call { tool, input, caller: request.attached };
        turn.to(worker).within(due).ask(&call, &Calling { number })?;
        self.waiting.insert(number, Waiting { held, id, output });

        Ok(())
    }

    /// Holds the offer in the global table, when it fits beside every table's tools.
    #[request]
    fn offer(&mut self, offer: Offer, turn: &mut Turn<'_, Self>) -> Result<Offered, Fault> {
        let room = self.room_beside(self.table.len());
        let offered = self.table.take(offer.tools, offer.worker, room);
        if offered == Offered::Yes {
            turn.watch(offer.worker);
        }

        Ok(offered)
    }

    #[tell]
    fn withdraw(&mut self, withdraw: Withdraw) -> Result<(), Fault> {
        self.table.withdraw(&withdraw.tool, withdraw.worker);

        Ok(())
    }

    /// Holds the offer in its scope's table, when it fits beside every table's tools.
    #[request]
    fn offer_scoped(&mut self, offer: OfferScoped, turn: &mut Turn<'_, Self>) -> Result<Offered, Fault> {
        let OfferScoped { scope, tools, worker } = offer;
        let room = self.room_beside(self.scoped.table(scope).map_or(0, Table::len));
        let offered = self.scoped.take(scope, tools, worker, room);
        if offered == Offered::Yes {
            turn.watch(worker);
        }

        Ok(offered)
    }

    /// Stops holding a tool of a scope, when the worker named holds it there; a scope left with none is dropped.
    #[tell]
    fn withdraw_scoped(&mut self, withdraw: WithdrawScoped) -> Result<(), Fault> {
        self.scoped.withdraw(withdraw.scope, &withdraw.tool, withdraw.worker);

        Ok(())
    }

    /// Replaces every tool `worker` holds in the global table with `tools`, all or none, when they fit beside every
    /// table's tools.
    #[request]
    fn replace_offer(&mut self, offer: ReplaceOffer, turn: &mut Turn<'_, Self>) -> Result<Offered, Fault> {
        let ReplaceOffer { tools, worker } = offer;
        let is_non_empty = !tools.is_empty();
        let room = self.room_beside(self.table.len());
        let offered = self.table.replace(tools, worker, room);
        if offered == Offered::Yes && is_non_empty {
            turn.watch(worker);
        }

        Ok(offered)
    }

    /// Replaces every tool `worker` holds in `scope`'s table with `tools`, all or none, when they fit beside every
    /// table's tools; a scope left with none is dropped.
    #[request]
    fn replace_offer_scoped(&mut self, offer: ReplaceOfferScoped, turn: &mut Turn<'_, Self>) -> Result<Offered, Fault> {
        let ReplaceOfferScoped { scope, tools, worker } = offer;
        let is_non_empty = !tools.is_empty();
        let room = self.room_beside(self.scoped.table(scope).map_or(0, Table::len));
        let offered = self.scoped.replace(scope, tools, worker, room);
        if offered == Offered::Yes && is_non_empty {
            turn.watch(worker);
        }

        Ok(offered)
    }

    #[answer]
    fn called(
        &mut self,
        (answered, Calling { number }): (Answered<Called>, Calling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Waiting { held, id, output }) = self.waiting.remove(&number) else {
            return Ok(());
        };
        let reply = match (answered, output) {
            (Answered::Yes(Called::Output(bytes)), Output::Value(schema) | Output::ValueOrImage(schema)) => {
                match front::value(&id, &schema, turn.read(&bytes)) {
                    Ok(value) => {
                        let buffer = Vec::from(turn.buffer(front::output_room(&id, &value)));
                        front::output(&id, &value, buffer)
                    }
                    Err(refused) => refused,
                }
            }
            (
                Answered::Yes(Called::Image { png, text }),
                Output::Image | Output::ValueOrImage(_) | Output::JsonOrImage,
            ) => {
                let length = turn.read(&png).len();
                let buffer = Vec::from(turn.buffer(front::image_room(&id, length, &text)));
                front::image(&id, turn.read(&png), &text, buffer)
            }
            (Answered::Yes(Called::Output(bytes)), Output::Json | Output::JsonOrImage) => {
                match front::json_text(&id, turn.read(&bytes)) {
                    Ok(value) => {
                        let value = String::from(value);
                        let buffer = Vec::from(turn.buffer(front::output_room(&id, &value)));
                        front::output(&id, &value, buffer)
                    }
                    Err(refused) => refused,
                }
            }
            (Answered::Yes(Called::Output(_)), Output::Image) => {
                front::refused(&id, "the tool answered a value, and its sheet says an image")
            }
            (Answered::Yes(Called::Image { .. }), Output::Value(_) | Output::Json) => {
                front::refused(&id, "the tool answered an image, and its sheet says a value")
            }
            (Answered::Yes(Called::Refused(why)), _) => front::refused(&id, &why),
            (Answered::No(why), _) => front::refused(&id, &format!("the tool did not answer: {why:?}")),
        };
        let response = reply.into_response(turn);
        turn.answer(held, &response)?;

        Ok(())
    }

    /// Drops every tool of a worker that has ended, from every table, and every scope left with none.
    #[ended]
    fn ended(&mut self, ended: Ended) -> Result<(), Fault> {
        let actor = ended.actor();
        self.table.ended(actor);
        self.scoped.ended(actor);

        Ok(())
    }
}

/// The table of a scope that holds no tool.
static EMPTY: Table = Table::new();

impl Mcp {
    /// The tool sheets currently held for `scope`, in name order (empty when `scope` holds no tools).
    #[must_use]
    pub fn scoped_tools(&self, scope: ToolScope) -> Vec<ToolSheet> {
        self.scoped.table(scope).map_or_else(Vec::new, Table::sheets)
    }

    /// The table `caller` sees: the global one for the owner and each session, and its scope's alone for a scoped
    /// caller, empty when its scope holds no tool.
    fn table_of(&self, caller: Caller) -> &Table {
        match caller {
            Caller::Owner | Caller::Session { .. } => &self.table,
            Caller::Scoped { scope } => self.scoped.table(scope).unwrap_or(&EMPTY),
        }
    }

    /// How many tools every table holds together.
    fn held(&self) -> usize {
        self.table.len().saturating_add(self.scoped.tool_count())
    }

    /// The most tools a table that holds `own` of them may hold, so that every table together holds no more than
    /// `most_tools`.
    fn room_beside(&self, own: usize) -> usize {
        let most = usize::try_from(self.settings.most_tools).unwrap_or(usize::MAX);

        most.saturating_sub(self.held().saturating_sub(own))
    }
}
