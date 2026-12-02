//! Visual tickets shared between trusted engines and the hub over the link: paint-annotated screenshots, vector markup,
//! reproducibility context, labels, written tickets, and a back-and-forth comment thread persisted by the hub and pulled
//! by agents through MCP.
//!
//! Across the TCP link, PNG bytes travel inline in [`TicketActionWire`] and [`TicketEventWire`] (`Plain`); between actors
//! inside an engine or hub they cross as zero-copy [`Bytes`] blobs in [`TicketAction`] and [`TicketEvent`] (ADR-0042).

use aethereal_actor::{Bytes, ProtocolRef, Turn, protocol};
use aethereal_data::{Bound, Plain};

/// Lifecycle status of a visual ticket so owners and concurrent agents can coordinate work cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.ticket_status")]
pub enum TicketStatus {
    /// Open and waiting to be picked up.
    Open,
    /// Claimed / actively being worked on by an agent.
    InProgress,
    /// Marked addressed by the owner or an agent.
    Resolved,
}

impl TicketStatus {
    /// Lowercase text spelling of this status.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::Resolved => "resolved",
        }
    }
}

/// One vector annotation drawn on the frame, stored in normalized `[0.0, 1.0]` viewport coordinates so agents know
/// exact regions and directions without relying on pixel eyeballing alone.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.link.ticket_markup")]
pub enum TicketMarkup {
    /// Bounding box of a freehand brush stroke.
    Freehand { colour: String, min_x: f32, min_y: f32, max_x: f32, max_y: f32, points: u32 },
    /// Rectangle outline callout.
    Box { colour: String, min_x: f32, min_y: f32, max_x: f32, max_y: f32 },
    /// Directed arrow from `(start_x, start_y)` to `(end_x, end_y)`.
    Arrow { colour: String, start_x: f32, start_y: f32, end_x: f32, end_y: f32 },
}

/// Automatic reproducibility context captured when a ticket is saved.
#[derive(Debug, Clone, Default, PartialEq, Plain)]
#[kind(name = "aether.link.ticket_context")]
pub struct TicketContext {
    pub logical_width: f32,
    pub logical_height: f32,
    pub scale: f32,
    pub paused: bool,
    pub engine_nanos: u64,
    pub markup: Vec<TicketMarkup>,
    /// JSON snapshot of `list_screens` at capture time, when available.
    pub screens_json: String,
    /// JSON snapshot of `upgrades` at capture time, when available.
    pub upgrades_json: String,
    /// Recent `Warn`/`Error` engine log lines around capture time, when available.
    pub recent_logs: Vec<String>,
    /// Optional game-specific JSON snapshot from `describe_scene`, when offered by the engine.
    pub scene_json: String,
}

/// One message in a ticket's back-and-forth discussion thread.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.ticket_comment")]
pub struct TicketComment {
    pub author: String,
    pub created_unix_secs: u64,
    pub body: String,
}

/// Complete metadata and discussion record of one stored visual ticket (without its PNG bytes).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.link.ticket_row")]
pub struct TicketRow {
    pub id: u64,
    pub created_unix_secs: u64,
    pub engine: String,
    pub labels: Vec<String>,
    pub ticket: String,
    pub status: TicketStatus,
    pub resolution: String,
    pub width: u32,
    pub height: u32,
    pub image_bytes: u64,
    pub context: TicketContext,
    pub comments: Vec<TicketComment>,
}

/// Action sent between actors inside an engine or hub (PNG held as a [`Bytes`] blob per ADR-0042).
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.link.ticket_action")]
pub enum TicketAction {
    /// Creates a new ticket with its annotated PNG screenshot blob and automatic reproducibility context.
    Save { labels: Vec<String>, ticket: String, png: Option<Bytes>, width: u32, height: u32, context: TicketContext },
    /// Retroactively edits an existing ticket's labels, body text, or status.
    Update { id: u64, labels: Vec<String>, ticket: String, status: TicketStatus },
    /// Appends a reply from the engine's owner to a ticket's discussion thread.
    Comment { id: u64, body: String },
    /// Removes an existing ticket and its stored screenshot.
    Delete { id: u64 },
    /// Requests the stored PNG bytes of `id` so the engine can preview it.
    ReadImage { id: u64 },
}

/// Wire form of [`TicketAction`] carried inside [`Up::Ticket`](crate::Up::Ticket) across the TCP link.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.link.ticket_action_wire")]
pub enum TicketActionWire {
    Save { labels: Vec<String>, ticket: String, png: Vec<u8>, width: u32, height: u32, context: TicketContext },
    Update { id: u64, labels: Vec<String>, ticket: String, status: TicketStatus },
    Comment { id: u64, body: String },
    Delete { id: u64 },
    ReadImage { id: u64 },
}

impl TicketActionWire {
    /// Reads any PNG blob out of `action` so it can be written into an [`Up`](crate::Up) frame.
    #[must_use]
    pub fn of<A>(action: TicketAction, turn: &Turn<'_, A>) -> Self {
        match action {
            TicketAction::Save { labels, ticket, png, width, height, context } => {
                let png = png.map_or_else(Vec::new, |blob| turn.read(&blob).to_vec());
                Self::Save { labels, ticket, png, width, height, context }
            }
            TicketAction::Update { id, labels, ticket, status } => Self::Update { id, labels, ticket, status },
            TicketAction::Comment { id, body } => Self::Comment { id, body },
            TicketAction::Delete { id } => Self::Delete { id },
            TicketAction::ReadImage { id } => Self::ReadImage { id },
        }
    }

    /// Puts any PNG bytes into a blob so the action can cross between actors, returning `None` if the blob store is full.
    pub fn into_actor<A>(self, turn: &mut Turn<'_, A>) -> Option<TicketAction> {
        match self {
            Self::Save { labels, ticket, png, width, height, context } => {
                let png = if png.is_empty() {
                    None
                } else {
                    Some(turn.put(png).ok()?)
                };
                Some(TicketAction::Save { labels, ticket, png, width, height, context })
            }
            Self::Update { id, labels, ticket, status } => Some(TicketAction::Update { id, labels, ticket, status }),
            Self::Comment { id, body } => Some(TicketAction::Comment { id, body }),
            Self::Delete { id } => Some(TicketAction::Delete { id }),
            Self::ReadImage { id } => Some(TicketAction::ReadImage { id }),
        }
    }
}

/// Event sent between actors inside an engine or hub (PNG held as a [`Bytes`] blob per ADR-0042).
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.link.ticket_event")]
pub enum TicketEvent {
    /// Full list of tickets, newest first, sent on join and after every mutation.
    Listed { tickets: Vec<TicketRow> },
    /// Confirmation of a newly saved ticket.
    Saved { ticket: Box<TicketRow> },
    /// Stored PNG bytes answering [`TicketAction::ReadImage`].
    Image { id: u64, png: Bytes },
    /// Refusal of an action, with the reason to display.
    Declined { reason: String },
}

/// Wire form of [`TicketEvent`] carried inside [`Down::Ticket`](crate::Down::Ticket) across the TCP link.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.link.ticket_event_wire")]
pub enum TicketEventWire {
    Listed { tickets: Vec<TicketRow> },
    Saved { ticket: Box<TicketRow> },
    Image { id: u64, png: Vec<u8> },
    Declined { reason: String },
}

impl TicketEventWire {
    /// Reads any PNG blob out of `event` so it can be written into a [`Down`](crate::Down) frame.
    #[must_use]
    pub fn of<A>(event: TicketEvent, turn: &Turn<'_, A>) -> Self {
        match event {
            TicketEvent::Listed { tickets } => Self::Listed { tickets },
            TicketEvent::Saved { ticket } => Self::Saved { ticket },
            TicketEvent::Image { id, png } => Self::Image { id, png: turn.read(&png).to_vec() },
            TicketEvent::Declined { reason } => Self::Declined { reason },
        }
    }

    /// Puts any PNG bytes into a blob so the event can cross between actors, returning `None` if the blob store is full.
    pub fn into_actor<A>(self, turn: &mut Turn<'_, A>) -> Option<TicketEvent> {
        match self {
            Self::Listed { tickets } => Some(TicketEvent::Listed { tickets }),
            Self::Saved { ticket } => Some(TicketEvent::Saved { ticket }),
            Self::Image { id, png } => Some(TicketEvent::Image { id, png: turn.put(png).ok()? }),
            Self::Declined { reason } => Some(TicketEvent::Declined { reason }),
        }
    }
}

/// Tells the hub's tickets actor that trusted engine `engine` (`name`) is linked and ready to receive [`TicketEvent`]s.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.ticket_joined")]
pub struct TicketJoined {
    pub engine: u32,
    pub name: String,
}

/// Tells the hub's tickets actor that trusted engine `engine` (`name`) performed `action`.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.link.ticketed")]
pub struct Ticketed {
    pub engine: u32,
    pub name: String,
    pub action: TicketAction,
}

/// Protocol spoken by the hub's tickets actor to receive join notices and ticket actions from trusted [`Engine`](crate::Engine)s.
#[protocol(TicketJoined, Ticketed)]
pub struct Ticketing;

/// Tells a hub's [`Engine`](crate::Engine) where to forward its trusted ticket traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.link.ticket_to")]
pub struct TicketTo {
    pub to: ProtocolRef<Ticketing>,
}

/// Protocol spoken by an engine actor (such as `TicketsRelay`) listening for [`TicketEvent`]s from [`Link`](crate::Link).
#[protocol(TicketEvent)]
pub struct TicketsListening;

/// Subscribes an engine actor speaking [`TicketsListening`] to [`TicketEvent`]s from [`Link`](crate::Link).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.listen_tickets")]
pub struct ListenTickets;
