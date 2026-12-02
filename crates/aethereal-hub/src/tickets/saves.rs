//! Where [`Tickets`](super::Tickets) keeps its tickets: `Files`' `Save` namespace, asked as any other actor asks it
//! (ADR-0032, ADR-0039). `tickets/index.json` holds every ticket and the next id, written whole each time a ticket
//! changes; `tickets/<id>.png` holds a ticket's screenshot, written once as it is saved and removed as it is deleted.
//! `Files` lands the writes of one file in the order they were asked, so the index on disk is always the last one sent.

use aethereal_data::{
    Budget, DecodeError, FilePath, Plain, Schema, SchemaNodes, from_bytes, from_json, to_bytes, to_json,
};
use aethereal_link::TicketRow;

/// The file that holds every ticket.
pub const INDEX: FilePath = FilePath::new("tickets/index.json");

/// The most bytes the index may take as it is written or read back: 16 MiB.
const INDEX_BUDGET_BYTES: usize = 16 << 20;

/// Every ticket the store keeps, and the id the next one saved takes: what the index file holds.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "aether.hub.ticket_index")]
pub struct TicketIndex {
    pub next_id: u64,
    pub tickets: Vec<TicketRow>,
}

/// The file that holds the screenshot of the ticket numbered `id`.
pub fn image(id: u64) -> Result<FilePath, DecodeError> {
    FilePath::parse(format!("tickets/{id}.png"))
}

/// `index` as the index file's UTF-8 JSON: none when it does not fit the index's budget.
#[must_use]
pub fn encode_index(index: &TicketIndex) -> Option<Vec<u8>> {
    let raw = to_bytes(index).ok()?;
    let schema = SchemaNodes::of(&TicketIndex::SHAPE);
    let json = to_json(&schema, &raw, &mut Budget::new(INDEX_BUDGET_BYTES)).ok()?;

    Some(json.into_bytes())
}

/// The index the index file's `bytes` hold: none when they are not its JSON, as a file cut off or written by something
/// else is not.
#[must_use]
pub fn decode_index(bytes: &[u8]) -> Option<TicketIndex> {
    let text = str::from_utf8(bytes).ok()?;
    let schema = SchemaNodes::of(&TicketIndex::SHAPE);
    let raw = from_json(&schema, text, &mut Budget::new(INDEX_BUDGET_BYTES)).ok()?;

    from_bytes(&raw, &mut Budget::new(INDEX_BUDGET_BYTES)).ok()
}
