//! MCP tools for pulling, updating, and deleting hub visual tickets: `list_tickets`, `read_ticket`, `update_ticket`, and
//! `delete_ticket`, served on both the owner's and the sessions' MCP ports.

use super::{
    ApplyUpdateTicket, DeleteTicket, ListTickets, ReadTicket, TicketDeleted, TicketGot, TicketUpdated, Tickets,
    TicketsListed, UpdateTicket,
};
use aethereal_actor::{Answered, Anywhere, Fault, Reply, Turn, actor, path};
use aethereal_data::{Budget, Plain, Schema, SchemaNodes, Str, text, to_bytes, to_json};
use aethereal_link::TicketRow;
use aethereal_tools::{Call, Called, Caller, Done, ForwardedCall, tools};

/// Maximum size of a tool input payload (64 KiB for long ticket edits).
const INPUT_BYTES: usize = 64 * 1024;
/// Maximum budget for formatting ticket metadata as JSON beside a PNG.
const TEXT_BUDGET: usize = 128 * 1024;

/// What a scoped caller, neither the owner nor one of its sessions, is refused every tool with.
const NOT_SCOPED: Str = text!("the hub's tickets are reached only by the owner and its sessions");
/// What a call of a ticket the store does not hold is refused with.
const MISSING: Str = text!("no ticket with that id");
/// What a call is refused with when [`Tickets`] did not answer it.
const UNANSWERED: Str = text!("the hub's tickets actor did not answer");

/// Configuration for [`TicketsTools`]: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_tools_config")]
pub struct TicketsToolsConfig;

/// Hub MCP worker exposing `list_tickets`, `read_ticket`, `update_ticket`, and `delete_ticket`.
#[derive(Debug, Plain)]
#[kind(name = "aether.hub.tickets_tools")]
pub struct TicketsTools;

#[actor(parent = Anywhere, depends(Tickets))]
impl TicketsTools {
    fn begin(_: TicketsToolsConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    /// Serves the call, unless its caller is a scoped one: the hub's tickets are the owner's and its sessions'.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        match call.caller {
            Caller::Owner | Caller::Session { .. } => self.dispatch_tool(&call, turn),
            Caller::Scoped { .. } => Ok(Reply::Now(Called::Refused(NOT_SCOPED))),
        }
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, call): (Answered<TicketsListed>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(listed) => Ok(listed),
            Answered::No(_) => Err(UNANSWERED),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn got(
        &mut self,
        (answered, call): (Answered<TicketGot>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(TicketGot::WithImage { ticket, png }) => {
                Called::Image { png, text: format_ticket_text(&ticket) }
            }
            Answered::Yes(TicketGot::TextOnly { ticket }) => {
                let text = format_ticket_text(&ticket);
                Called::Refused(text!("ticket #{} has no screenshot; metadata:\n{text}", ticket.id))
            }
            Answered::Yes(TicketGot::Missing) => Called::Refused(MISSING),
            Answered::Yes(TicketGot::Failed) => {
                Called::Refused(text!("could not read the ticket's screenshot from disk"))
            }
            Answered::No(_) => Called::Refused(UNANSWERED),
        };

        call.answer_called(turn, &called)
    }

    #[answer]
    fn updated(
        &mut self,
        (answered, call): (Answered<TicketUpdated>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(TicketUpdated::Updated(ticket)) => Ok(*ticket),
            Answered::Yes(TicketUpdated::Missing) => Err(MISSING),
            Answered::Yes(TicketUpdated::Invalid(reason)) => Err(reason),
            Answered::No(_) => Err(UNANSWERED),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn deleted(
        &mut self,
        (answered, call): (Answered<TicketDeleted>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(TicketDeleted::Deleted) => Ok(Done {}),
            Answered::Yes(TicketDeleted::Missing) => Err(MISSING),
            Answered::No(_) => Err(UNANSWERED),
        };

        call.answer(turn, output)
    }
}

#[tools(host, async)]
impl TicketsTools {
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn list_tickets(list: ListTickets, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Tickets>(()), &list)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn read_ticket(read: ReadTicket, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Tickets>(()), &read)
    }

    /// The author is who called, as the hub knows it: the owner's agent, or the session by its number.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn update_ticket(update: UpdateTicket, caller: Caller, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let author = match caller {
            Caller::Owner => text!("agent"),
            Caller::Session { session } => text!("session:{session}"),
            Caller::Scoped { .. } => return Ok(Reply::Now(Called::Refused(NOT_SCOPED))),
        };

        ForwardedCall::ask(turn, path::<Tickets>(()), &ApplyUpdateTicket { author, update })
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn delete_ticket(delete: DeleteTicket, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Tickets>(()), &delete)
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
