//! MCP tools for pulling, updating, and deleting hub visual tickets: `list_tickets`, `read_ticket`, `update_ticket`, and
//! `delete_ticket`, served on both the owner's and the sessions' MCP ports.

use super::{
    ApplyUpdateTicket, DeleteTicket, ListTickets, ReadTicket, TicketDeleted, TicketGot, TicketUpdated, Tickets,
    TicketsListed, UpdateTicket,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_data::{Bound, Budget, Plain, Schema, SchemaNodes, Str, from_bytes, text, to_bytes, to_json};
use aethereal_link::TicketRow;
use aethereal_tools::{Call, Called, Caller, Done, Output, Tool, ToolSheet, Tooling};
use std::collections::BTreeMap;

const LIST_TICKETS: &str = "list_tickets";
const READ_TICKET: &str = "read_ticket";
const UPDATE_TICKET: &str = "update_ticket";
const DELETE_TICKET: &str = "delete_ticket";

/// Maximum size of a tool input payload (64 KiB for long ticket edits).
const INPUT_BYTES: usize = 64 * 1024;
/// Maximum budget for formatting ticket metadata as JSON beside a PNG.
const TEXT_BUDGET: usize = 128 * 1024;

/// Context kept for each in-flight request to [`Tickets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_tools_asking")]
pub struct Asking {
    number: u64,
}

/// Configuration for [`TicketsTools`]: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_tools_config")]
pub struct TicketsToolsConfig;

enum Order {
    List(ListTickets),
    Read(ReadTicket),
    Update(UpdateTicket),
    Delete(DeleteTicket),
}

/// Hub MCP worker exposing `list_tickets`, `read_ticket`, `update_ticket`, and `delete_ticket`.
#[derive(Bound)]
#[kind(name = "aether.hub.tickets_tools")]
pub struct TicketsTools {
    calls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

#[actor(parent = Anywhere, depends(Tickets))]
impl TicketsTools {
    fn begin(_: TicketsToolsConfig) -> Result<Self, Fault> {
        Ok(Self { calls: BTreeMap::new(), next: 0 })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let order = match parse_order(&call.tool, turn.read(&call.input)) {
            Ok(order) => order,
            Err(refusal) => return Ok(Reply::Now(refusal)),
        };
        let author = match call.caller {
            Caller::Owner => text!("agent"),
            Caller::Session { session } => text!("session:{session}"),
            // The hub's tickets are the owner's and its sessions', and a scoped caller is neither.
            Caller::Scoped { .. } => {
                let refusal = text!("the hub's tickets are reached only by the owner and its sessions");
                return Ok(Reply::Now(Called::Refused(refusal)));
            }
        };
        let (held, later) = turn.hold();
        let asking = Asking { number: self.next };
        self.next += 1;
        let tickets = path::<Tickets>(());
        match order {
            Order::List(req) => turn.to(tickets).ask(&req, &asking)?,
            Order::Read(req) => turn.to(tickets).ask(&req, &asking)?,
            Order::Update(update) => turn.to(tickets).ask(&ApplyUpdateTicket { author, update }, &asking)?,
            Order::Delete(req) => turn.to(tickets).ask(&req, &asking)?,
        };
        self.calls.insert(asking.number, held);

        Ok(Reply::Later(later))
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, Asking { number }): (Answered<TicketsListed>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(listed) => Called::output(turn, to_bytes(&listed)?),
            Answered::No(_) => unanswered(),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn got(
        &mut self,
        (answered, Asking { number }): (Answered<TicketGot>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(TicketGot::WithImage { ticket, png }) => {
                let text = format_ticket_text(&ticket);
                Called::Image { png, text }
            }
            Answered::Yes(TicketGot::TextOnly { ticket }) => {
                let text = format_ticket_text(&ticket);
                Called::Refused(text!("ticket #{} has no screenshot; metadata:\n{text}", ticket.id))
            }
            Answered::Yes(TicketGot::Missing) => refused(text!("no ticket with that id")),
            Answered::Yes(TicketGot::Failed) => refused(text!("could not read the ticket's screenshot from disk")),
            Answered::No(_) => unanswered(),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn updated(
        &mut self,
        (answered, Asking { number }): (Answered<TicketUpdated>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(TicketUpdated::Updated(ticket)) => Called::output(turn, to_bytes(&ticket)?),
            Answered::Yes(TicketUpdated::Missing) => refused(text!("no ticket with that id")),
            Answered::Yes(TicketUpdated::Invalid(reason)) => refused(reason),
            Answered::No(_) => unanswered(),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn deleted(
        &mut self,
        (answered, Asking { number }): (Answered<TicketDeleted>, Asking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(TicketDeleted::Deleted) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(TicketDeleted::Missing) => refused(text!("no ticket with that id")),
            Answered::No(_) => unanswered(),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for TicketsTools {
    fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::json::<ListTickets>(
                Str::from_static(LIST_TICKETS),
                text!(
                    "Lists saved visual tickets (newest first) as compact summaries without image bytes. Filter by \
                 `label`, `status` (`\"open\"` for open + in_progress, `\"in_progress\"`, `\"resolved\"`, or \
                 `\"all\"`; defaults to `\"open\"`), and `limit` (defaults to 50)."
                ),
                Output::Value(SchemaNodes::of(&TicketsListed::SHAPE)),
            ),
            ToolSheet::json::<ReadTicket>(
                Str::from_static(READ_TICKET),
                text!(
                    "Reads one visual ticket by `id`, returning its full metadata, vector markup coordinates, active \
                 screen revisions, recent warnings, optional scene snapshot, discussion comments, and annotated PNG \
                 screenshot inline as an image."
                ),
                Output::Image,
            ),
            ToolSheet::json::<UpdateTicket>(
                Str::from_static(UPDATE_TICKET),
                text!(
                    "Updates an existing visual ticket's text, labels (`add_labels` / `remove_labels`), `status` \
                 (`\"open\"`, `\"in_progress\"`, or `\"resolved\"`), `resolution` summary, or appends a `comment` \
                 (with optional `author` label) to its discussion thread, syncing live to linked engines."
                ),
                Output::Value(SchemaNodes::of(&TicketRow::SHAPE)),
            ),
            ToolSheet::json::<DeleteTicket>(
                Str::from_static(DELETE_TICKET),
                text!(
                    "Deletes a visual ticket and its stored screenshot by `id`, syncing removal live to linked engines."
                ),
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

fn parse_order(tool: &str, input: &[u8]) -> Result<Order, Called> {
    let mut budget = Budget::new(INPUT_BYTES);
    match tool {
        LIST_TICKETS => from_bytes::<ListTickets>(input, &mut budget).map(Order::List).map_err(|_| bad_input()),
        READ_TICKET => from_bytes::<ReadTicket>(input, &mut budget).map(Order::Read).map_err(|_| bad_input()),
        UPDATE_TICKET => from_bytes::<UpdateTicket>(input, &mut budget).map(Order::Update).map_err(|_| bad_input()),
        DELETE_TICKET => from_bytes::<DeleteTicket>(input, &mut budget).map(Order::Delete).map_err(|_| bad_input()),
        _ => Err(refused(text!("unknown tickets tool `{tool}`"))),
    }
}

fn format_ticket_text(ticket: &TicketRow) -> Str {
    let schema = SchemaNodes::of(&TicketRow::SHAPE);
    if let Ok(raw) = to_bytes(ticket)
        && let Ok(json) = to_json(&schema, &raw, &mut Budget::new(TEXT_BUDGET))
    {
        return Str::from_owned(json);
    }

    text!("ticket #{} [{}] ({}): {}", ticket.id, ticket.labels.join(", "), ticket.status.as_str(), ticket.ticket)
}

fn bad_input() -> Called {
    refused(text!("the input did not match the tool's schema"))
}

fn refused(reason: Str) -> Called {
    Called::Refused(reason)
}

fn unanswered() -> Called {
    refused(text!("the hub's tickets actor did not answer"))
}
