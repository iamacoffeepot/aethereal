//! Hub visual tickets capability: persists paint-annotated screenshots, vector markup, reproducibility context, labels,
//! written tickets, and discussion comments from trusted engines, keeping every file through `Files` in its `Save`
//! mount, syncs live updates to linked engines, and serves a pull/update MCP API (`list_tickets`, `read_ticket`,
//! `update_ticket`, `delete_ticket`) on both the owner's and sessions' ports.

mod bridge;
mod saves;
mod settings;
#[cfg(test)]
mod tests;
mod tools;

pub use bridge::TicketsToHub;
pub use settings::TicketsSettings;
pub use tools::TicketsTools;

use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Fault, Guard, Held, Later, Level, ProtocolRef, Speaks, Subscribers, Turn, actor,
    path,
};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_files::{FileRead, FileRemoved, FileWritten, Files, Mount, ReadFile, RemoveFile, WriteFile, Writes};
use aethereal_link::{TicketAction, TicketComment, TicketEvent, TicketJoined, TicketRow, TicketStatus, Ticketed};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Done, ToolImage, ToolSpec};
use core::mem;
use saves::TicketIndex;
use std::collections::BTreeMap;

/// Default maximum tickets returned by `list_tickets` when `limit` is omitted.
const DEFAULT_LIST_LIMIT: u32 = 50;

/// Compact summary of one ticket returned by `list_tickets` (keeps agent context small before pulling images/context).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.ticket_summary")]
pub struct TicketSummary {
    pub id: u64,
    pub created_unix_secs: u64,
    pub engine: Str,
    pub labels: Vec<Str>,
    pub ticket: Str,
    pub status: TicketStatus,
    pub resolution: Str,
    pub width: u32,
    pub height: u32,
    pub image_bytes: u64,
    pub markup_count: u32,
    pub comment_count: u32,
}

impl TicketSummary {
    fn of(row: &TicketRow) -> Self {
        Self {
            id: row.id,
            created_unix_secs: row.created_unix_secs,
            engine: row.engine.clone(),
            labels: row.labels.clone(),
            ticket: row.ticket.clone(),
            status: row.status,
            resolution: row.resolution.clone(),
            width: row.width,
            height: row.height,
            image_bytes: row.image_bytes,
            markup_count: u32::try_from(row.context.markup.len()).unwrap_or(u32::MAX),
            comment_count: u32::try_from(row.comments.len()).unwrap_or(u32::MAX),
        }
    }
}

/// Request asking [`Tickets`] to list tickets filtered by label/status/limit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.hub.list_tickets")]
#[tool(
    output = TicketsListed,
    doc = "Lists saved visual tickets (newest first) as compact summaries without image bytes. Filter by `label`, \
           `status` (`\"open\"` for open + in_progress, `\"in_progress\"`, `\"resolved\"`, or `\"all\"`; defaults to \
           `\"open\"`), and `limit` (defaults to 50).",
)]
pub struct ListTickets {
    pub label: Option<Str>,
    pub status: Option<Str>,
    pub limit: Option<u32>,
}

/// Answer to [`ListTickets`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_listed")]
pub struct TicketsListed {
    pub tickets: Vec<TicketSummary>,
    pub omitted: u32,
}

/// Request asking [`Tickets`] for one ticket, its full reproducibility context & comments, and its PNG screenshot bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.hub.read_ticket")]
#[tool(
    output = ToolImage,
    doc = "Reads one visual ticket by `id`, returning its full metadata, vector markup coordinates, active screen \
           revisions, recent warnings, optional scene snapshot, discussion comments, and annotated PNG screenshot \
           inline as an image.",
)]
pub struct ReadTicket {
    pub id: u64,
}

/// Answer to [`ReadTicket`].
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.hub.ticket_got")]
pub enum TicketGot {
    WithImage { ticket: TicketRow, png: Bytes },
    TextOnly { ticket: TicketRow },
    Missing,
    Failed,
}

/// Request asking [`Tickets`] to edit, re-tag, claim, resolve, reopen, or comment on a ticket.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.hub.update_ticket")]
#[tool(
    output = TicketRow,
    doc = "Updates an existing visual ticket's text, labels (`add_labels` / `remove_labels`), `status` \
           (`\"open\"`, `\"in_progress\"`, or `\"resolved\"`), `resolution` summary, or appends a `comment` (with \
           optional `author` label) to its discussion thread, syncing live to linked engines.",
)]
pub struct UpdateTicket {
    pub id: u64,
    pub ticket: Option<Str>,
    pub add_labels: Option<Vec<Str>>,
    pub remove_labels: Option<Vec<Str>>,
    pub status: Option<Str>,
    pub resolution: Option<Str>,
    pub comment: Option<Str>,
    pub author: Option<Str>,
}

/// Internal request from [`TicketsTools`] pairing [`UpdateTicket`] with the caller's author tag (`"owner"` / `"session:N"`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.apply_update_ticket")]
pub struct ApplyUpdateTicket {
    pub author: Str,
    pub update: UpdateTicket,
}

/// Answer to [`ApplyUpdateTicket`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.hub.ticket_updated")]
pub enum TicketUpdated {
    Updated(Box<TicketRow>),
    Missing,
    Invalid(Str),
}

/// Request asking [`Tickets`] to delete a ticket and its stored screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.hub.delete_ticket")]
#[tool(
    output = Done,
    doc = "Deletes a visual ticket and its stored screenshot by `id`, syncing removal live to linked engines.",
)]
pub struct DeleteTicket {
    pub id: u64,
}

/// Answer to [`DeleteTicket`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.ticket_deleted")]
pub enum TicketDeleted {
    Deleted,
    Missing,
}

/// What the store keeps for a read of one of its files through `Files`: which file it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_reading")]
pub enum Reading {
    /// The index, read as the store starts.
    Index,
    /// A ticket's screenshot, for the request numbered `request`.
    Image { request: u64 },
}

/// What the store keeps for a write of one of its files through `Files`: which file it is, named should it not land.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_persisting")]
pub enum Persisting {
    /// The index.
    Index,
    /// The screenshot of the ticket numbered `id`.
    Image { id: u64 },
}

/// What the store keeps for a removal of a deleted ticket's screenshot through `Files`: whose it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_removing")]
pub struct Removing {
    id: u64,
}

/// Why the store did not start: its index was not taken in, so it cannot tell which tickets it holds, and starting
/// empty would write over every one on disk with its first save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_unloaded")]
pub enum Unloaded {
    /// `Files` could not read the index, had nowhere to read it from, or answered nothing.
    Unread,
    /// The index was read, and is not the store's JSON.
    Undecodable,
}

/// In-flight image read waiting on `Files`.
#[derive(Bound)]
enum WaitingImage {
    Tool { ticket: Box<TicketRow>, held: Held<TicketGot> },
    Engine { id: u64, engine: ProtocolRef<(TicketEvent,)> },
}

/// Where the store stands: reading its index, or holding it.
#[derive(Bound)]
enum Phase {
    /// Its index is read through `Files`, and `waiting` is what it was asked meanwhile, taken in the order asked once
    /// it holds the index, so nothing it writes can write over the tickets on disk before it knows them.
    Loading { waiting: Vec<Waiting> },
    /// It holds its index, and keeps it written through `Files`.
    Ready,
}

/// What the store was asked while it read its index.
#[derive(Bound)]
enum Waiting {
    Ticketed { engine: ProtocolRef<(TicketEvent,)>, name: Str, action: TicketAction },
    List { held: Held<TicketsListed>, query: ListTickets },
    Read { held: Held<TicketGot>, id: u64 },
    Update { held: Held<TicketUpdated>, update: ApplyUpdateTicket },
    Delete { held: Held<TicketDeleted>, id: u64 },
}

/// Root actor owning the hub's persistent visual tickets store and live engine subscriptions. It keeps its files in
/// `Files`' `Save` mount ([`saves`]), reads its index as it begins, and answers nothing until it has: an index that
/// is not there starts it empty, and one that cannot be taken in fails it, as a root that fails while the program boots
/// stops the program (ADR-0029), before it writes anything.
#[derive(Bound)]
#[kind(name = "aether.hub.tickets")]
pub struct Tickets {
    settings: TicketsSettings,
    phase: Phase,
    next_id: u64,
    rows: BTreeMap<u64, TicketRow>,
    engines: Subscribers<(TicketEvent,)>,
    reads: BTreeMap<u64, WaitingImage>,
    next_read: u64,
}

impl<H: Host> Bootstrap<H> for Tickets {
    const SECTION: &'static str = "tickets";
    type Settings = TicketsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: TicketsSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;

        Ok(())
    }
}

#[actor(depends(Files))]
impl Tickets {
    /// Reads its index through `Files`.
    fn begin(settings: TicketsSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let index = ReadFile { mount: Mount::save(), path: saves::INDEX };
        turn.to(path::<Files>(())).ask(&index, &Reading::Index)?;

        Ok(Self {
            settings,
            phase: Phase::Loading { waiting: Vec::new() },
            next_id: 1,
            rows: BTreeMap::new(),
            engines: Subscribers::new(),
            reads: BTreeMap::new(),
            next_read: 0,
        })
    }

    #[answer]
    fn file_read(
        &mut self,
        (answered, reading): (Answered<FileRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match reading {
            Reading::Index => self.index_read(answered, turn),
            Reading::Image { request } => self.image_read(request, answered, turn),
        }
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn file_written(
        &mut self,
        (answered, persisting): (Answered<FileWritten>, Persisting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered != Answered::Yes(FileWritten::Written) {
            turn.log(Level::Warn, format_args!("a ticket file was not written, {persisting:?}: {answered:?}"));
        }

        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn file_removed(
        &mut self,
        (answered, Removing { id }): (Answered<FileRemoved>, Removing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        // A screenshot already gone leaves nothing to remove: the ticket is deleted all the same.
        if let Answered::Yes(FileRemoved::Removed | FileRemoved::Missing) = answered {
            return Ok(());
        }
        turn.log(Level::Warn, format_args!("ticket #{id}'s screenshot was not removed: {answered:?}"));

        Ok(())
    }

    #[tell]
    fn ticket_joined(
        &mut self,
        _joined: TicketJoined,
        turn: &mut Turn<'_, Self, Speaks<(TicketEvent,)>>,
    ) -> Result<(), Fault> {
        let engine = *turn.from();
        let added = self.engines.subscribe(turn, engine);
        // While the index is read, the list sent to every engine as the store starts is the engine's first.
        let is_ready = matches!(self.phase, Phase::Ready);
        if added && is_ready {
            turn.to(engine).send(&TicketEvent::Listed { tickets: self.sorted_rows() })?;
        }

        Ok(())
    }

    #[tell]
    fn ticketed(&mut self, ticketed: Ticketed, turn: &mut Turn<'_, Self, Speaks<(TicketEvent,)>>) -> Result<(), Fault> {
        let engine = *turn.from();
        let Ticketed { name, action, .. } = ticketed;

        self.take(turn, Waiting::Ticketed { engine, name, action })
    }

    #[request]
    fn list_tickets(&mut self, query: ListTickets, turn: &mut Turn<'_, Self>) -> Result<Later<TicketsListed>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::List { held, query })?;

        Ok(later)
    }

    #[request]
    fn read_ticket(
        &mut self,
        ReadTicket { id }: ReadTicket,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<TicketGot>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Read { held, id })?;

        Ok(later)
    }

    #[request]
    fn update_ticket(
        &mut self,
        update: ApplyUpdateTicket,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<TicketUpdated>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Update { held, update })?;

        Ok(later)
    }

    #[request]
    fn delete_ticket(
        &mut self,
        DeleteTicket { id }: DeleteTicket,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<TicketDeleted>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Delete { held, id })?;

        Ok(later)
    }

    #[ended]
    #[allow(clippy::unnecessary_wraps, reason = "actor ended handler returns Result")]
    fn engine_ended(&mut self, ended: Ended) -> Result<(), Fault> {
        self.engines.ended(&ended);

        Ok(())
    }
}

enum StatusFilter {
    Active,
    Exact(TicketStatus),
    All,
}

impl Tickets {
    /// The index read as `answered`: none there starts the store empty, as on its first run, and what it was asked
    /// meanwhile is taken. One that could not be read, or that does not decode, fails the store before it writes
    /// anything, so the tickets on disk are never written over.
    fn index_read(&mut self, answered: Answered<FileRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let index = match answered {
            Answered::Yes(FileRead::Read { bytes }) => {
                let Some(index) = saves::decode_index(turn.read(&bytes)) else {
                    return unloaded(turn, Unloaded::Undecodable, "it is not the store's JSON");
                };
                index
            }
            Answered::Yes(FileRead::Missing) => TicketIndex { next_id: 1, tickets: Vec::new() },
            Answered::Yes(FileRead::Unavailable) => {
                return unloaded(turn, Unloaded::Unread, "Files has nowhere to read it from");
            }
            Answered::Yes(FileRead::Failed) => return unloaded(turn, Unloaded::Unread, "Files could not read it"),
            Answered::No(why) => {
                return unloaded(turn, Unloaded::Unread, &format!("Files answered nothing: {why:?}"));
            }
        };
        let highest = index.tickets.iter().map(|row| row.id).max().unwrap_or(0).max(index.next_id.saturating_sub(1));
        self.next_id = highest + 1;
        self.rows = index.tickets.into_iter().map(|row| (row.id, row)).collect();
        let waiting = match mem::replace(&mut self.phase, Phase::Ready) {
            Phase::Loading { waiting } => waiting,
            Phase::Ready => Vec::new(),
        };
        self.broadcast_list(turn)?;

        for asked in waiting {
            self.take(turn, asked)?;
        }

        Ok(())
    }

    /// The screenshot read for the request numbered `request` as `answered`, given to whoever waits on it.
    fn image_read(
        &mut self,
        request: u64,
        answered: Answered<FileRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(waiting) = self.reads.remove(&request) else {
            return Ok(());
        };
        match waiting {
            WaitingImage::Tool { ticket, held } => {
                let ticket = *ticket;
                let got = match answered {
                    Answered::Yes(FileRead::Read { bytes }) => TicketGot::WithImage { ticket, png: bytes },
                    Answered::Yes(FileRead::Missing) => TicketGot::TextOnly { ticket },
                    Answered::Yes(FileRead::Unavailable | FileRead::Failed) | Answered::No(_) => TicketGot::Failed,
                };
                turn.answer(held, &got)?;
            }
            WaitingImage::Engine { id, engine } => {
                if let Answered::Yes(FileRead::Read { bytes }) = answered {
                    turn.to(engine).send(&TicketEvent::Image { id, png: bytes })?;
                }
            }
        }

        Ok(())
    }

    /// Takes `asked`: held while the store reads its index, and done now once it holds it.
    fn take<F: Guard<Self>>(&mut self, turn: &mut Turn<'_, Self, F>, asked: Waiting) -> Result<(), Fault> {
        if let Phase::Loading { waiting } = &mut self.phase {
            waiting.push(asked);
            return Ok(());
        }
        match asked {
            Waiting::Ticketed { engine, name, action } => self.act(engine, name, action, turn)?,
            Waiting::List { held, query } => turn.answer(held, &self.listed(&query))?,
            Waiting::Read { held, id } => self.read(held, id, turn)?,
            Waiting::Update { held, update } => {
                let updated = self.update(update, turn)?;
                turn.answer(held, &updated)?;
            }
            Waiting::Delete { held, id } => {
                let deleted = self.delete(id, turn)?;
                turn.answer(held, &deleted)?;
            }
        }

        Ok(())
    }

    /// What the trusted engine `engine`, named `name`, did at its tickets, as `action` says.
    fn act<F: Guard<Self>>(
        &mut self,
        engine: ProtocolRef<(TicketEvent,)>,
        name: Str,
        action: TicketAction,
        turn: &mut Turn<'_, Self, F>,
    ) -> Result<(), Fault> {
        match action {
            TicketAction::Save { labels, ticket, png, width, height, context } => {
                let image_bytes = png.as_ref().map_or(0, |blob| u64::try_from(turn.read(blob).len()).unwrap_or(0));
                if image_bytes > self.settings.most_image_bytes {
                    turn.to(engine).send(&TicketEvent::Declined {
                        reason: text!(
                            "screenshot ({image_bytes} bytes) exceeds tickets.most_image_bytes ({})",
                            self.settings.most_image_bytes
                        ),
                    })?;
                    return Ok(());
                }
                let id = self.next_id;
                self.next_id += 1;
                let row = TicketRow {
                    id,
                    created_unix_secs: turn.wall_time().secs(),
                    engine: name,
                    labels: normalize_labels(labels.iter().map(Str::as_str)),
                    ticket: ticket.trim(),
                    status: TicketStatus::Open,
                    resolution: Str::empty(),
                    width,
                    height,
                    image_bytes,
                    context,
                    comments: Vec::new(),
                };
                self.rows.insert(id, row.clone());
                if let Some(png) = png {
                    write_image(id, png, turn)?;
                }
                self.write_index(turn)?;
                turn.to(engine).send(&TicketEvent::Saved { ticket: Box::new(row) })?;
                self.broadcast_list(turn)?;
            }
            TicketAction::Update { id, labels, ticket, status } => {
                let Some(entry) = self.rows.get_mut(&id) else {
                    turn.to(engine).send(&TicketEvent::Declined { reason: text!("ticket #{id} was not found") })?;
                    return Ok(());
                };
                entry.labels = normalize_labels(labels.iter().map(Str::as_str));
                entry.ticket = ticket.trim();
                entry.status = status;
                self.write_index(turn)?;
                self.broadcast_list(turn)?;
            }
            TicketAction::Comment { id, body } => {
                let trimmed = body.trim();
                if trimmed.is_empty() {
                    return Ok(());
                }
                let Some(entry) = self.rows.get_mut(&id) else {
                    turn.to(engine).send(&TicketEvent::Declined { reason: text!("ticket #{id} was not found") })?;
                    return Ok(());
                };
                entry.comments.push(TicketComment {
                    author: text!("owner"),
                    created_unix_secs: turn.wall_time().secs(),
                    body: trimmed,
                });
                self.write_index(turn)?;
                self.broadcast_list(turn)?;
            }
            TicketAction::Delete { id } => {
                let deleted = self.delete(id, turn)?;
                if deleted == TicketDeleted::Missing {
                    turn.to(engine).send(&TicketEvent::Declined { reason: text!("ticket #{id} was not found") })?;
                }
            }
            TicketAction::ReadImage { id } => {
                let Some(entry) = self.rows.get(&id) else {
                    turn.to(engine).send(&TicketEvent::Declined { reason: text!("ticket #{id} was not found") })?;
                    return Ok(());
                };
                if entry.image_bytes == 0 {
                    return Ok(());
                }
                self.read_image(id, WaitingImage::Engine { id, engine }, turn)?;
            }
        }

        Ok(())
    }

    /// The tickets `query` lists.
    fn listed(&self, query: &ListTickets) -> TicketsListed {
        let filter = match query.status.as_deref().map(str::trim) {
            Some("in_progress" | "InProgress") => StatusFilter::Exact(TicketStatus::InProgress),
            Some("resolved" | "Resolved") => StatusFilter::Exact(TicketStatus::Resolved),
            Some("all" | "All") => StatusFilter::All,
            _ => StatusFilter::Active,
        };
        let label_filter = query.label.as_deref().map(str::trim).filter(|label| !label.is_empty());
        let limit = usize::try_from(query.limit.unwrap_or(DEFAULT_LIST_LIMIT)).unwrap_or(usize::MAX);

        let matching: Vec<TicketRow> = self
            .sorted_rows()
            .into_iter()
            .filter(|row| match filter {
                StatusFilter::Active => row.status != TicketStatus::Resolved,
                StatusFilter::Exact(want) => row.status == want,
                StatusFilter::All => true,
            })
            .filter(|row| label_filter.is_none_or(|want| row.labels.iter().any(|l| l.eq_ignore_ascii_case(want))))
            .collect();
        let omitted = u32::try_from(matching.len().saturating_sub(limit)).unwrap_or(u32::MAX);
        let tickets: Vec<TicketSummary> = matching.into_iter().take(limit).map(|row| TicketSummary::of(&row)).collect();

        TicketsListed { tickets, omitted }
    }

    /// Answers `held` with the ticket numbered `id`, reading its screenshot through `Files` first when it has one.
    fn read<F: Guard<Self>>(
        &mut self,
        held: Held<TicketGot>,
        id: u64,
        turn: &mut Turn<'_, Self, F>,
    ) -> Result<(), Fault> {
        let Some(ticket) = self.rows.get(&id).cloned() else {
            turn.answer(held, &TicketGot::Missing)?;
            return Ok(());
        };
        if ticket.image_bytes == 0 {
            turn.answer(held, &TicketGot::TextOnly { ticket })?;
            return Ok(());
        }

        self.read_image(id, WaitingImage::Tool { ticket: Box::new(ticket), held }, turn)
    }

    /// Reads the screenshot of the ticket numbered `id` through `Files`, for `waiting`.
    fn read_image<F: Guard<Self>>(
        &mut self,
        id: u64,
        waiting: WaitingImage,
        turn: &mut Turn<'_, Self, F>,
    ) -> Result<(), Fault> {
        let request = self.next_read;
        self.next_read += 1;
        self.reads.insert(request, waiting);
        let read = ReadFile { mount: Mount::save(), path: saves::image(id)? };
        turn.to(path::<Files>(())).ask(&read, &Reading::Image { request })?;

        Ok(())
    }

    /// Edits, re-tags, claims, resolves, reopens, or comments on a ticket as `update` says, for its author.
    fn update<F: Guard<Self>>(
        &mut self,
        ApplyUpdateTicket { author, update }: ApplyUpdateTicket,
        turn: &mut Turn<'_, Self, F>,
    ) -> Result<TicketUpdated, Fault> {
        let parsed_status = match update.status.as_deref().map(str::trim) {
            None => None,
            Some("open" | "Open") => Some(TicketStatus::Open),
            Some("in_progress" | "InProgress") => Some(TicketStatus::InProgress),
            Some("resolved" | "Resolved") => Some(TicketStatus::Resolved),
            Some(other) => {
                return Ok(TicketUpdated::Invalid(text!(
                    "unknown status `{other}` (expected `open`, `in_progress`, or `resolved`)"
                )));
            }
        };
        let Some(entry) = self.rows.get_mut(&update.id) else {
            return Ok(TicketUpdated::Missing);
        };
        if let Some(ticket) = update.ticket {
            entry.ticket = ticket.trim();
        }
        if let Some(add) = update.add_labels {
            let combined = entry.labels.iter().map(Str::as_str).chain(add.iter().map(Str::as_str));
            entry.labels = normalize_labels(combined);
        }
        if let Some(remove) = update.remove_labels {
            entry.labels.retain(|l| !remove.iter().any(|d| d.as_str().trim().eq_ignore_ascii_case(l)));
        }
        if let Some(status) = parsed_status {
            entry.status = status;
        }
        if let Some(resolution) = update.resolution {
            entry.resolution = resolution.trim();
        }
        let comment_author = update.author.as_ref().map(Str::trim).filter(|name| !name.is_empty()).unwrap_or(author);
        if let Some(comment) = update.comment {
            let trimmed = comment.trim();
            if !trimmed.is_empty() {
                entry.comments.push(TicketComment {
                    author: comment_author,
                    created_unix_secs: turn.wall_time().secs(),
                    body: trimmed,
                });
            }
        }
        let updated = entry.clone();
        self.write_index(turn)?;
        self.broadcast_list(turn)?;

        Ok(TicketUpdated::Updated(Box::new(updated)))
    }

    /// Deletes the ticket numbered `id`: its screenshot removed through `Files`, and the index written without it.
    fn delete<F: Guard<Self>>(&mut self, id: u64, turn: &mut Turn<'_, Self, F>) -> Result<TicketDeleted, Fault> {
        let Some(row) = self.rows.remove(&id) else {
            return Ok(TicketDeleted::Missing);
        };
        if row.image_bytes > 0 {
            let remove = RemoveFile { mount: Mount::save(), path: saves::image(id)? };
            turn.to(path::<Files>(())).ask(&remove, &Removing { id })?;
        }
        self.write_index(turn)?;
        self.broadcast_list(turn)?;

        Ok(TicketDeleted::Deleted)
    }

    fn sorted_rows(&self) -> Vec<TicketRow> {
        self.rows.values().rev().cloned().collect()
    }

    /// Writes the index of every ticket it holds, whole, through `Files`, which lands each write of it after the one
    /// asked before. One that cannot be made is logged, and the next change writes every ticket again.
    fn write_index<F: Guard<Self>>(&self, turn: &mut Turn<'_, Self, F>) -> Result<(), Fault> {
        let index = TicketIndex { next_id: self.next_id, tickets: self.rows.values().cloned().collect() };
        let Some(json) = saves::encode_index(&index) else {
            turn.log(Level::Error, "the tickets' index is past its budget, so it is not written");
            return Ok(());
        };
        let Ok(bytes) = turn.put(json) else {
            turn.log(Level::Error, "the engine has no room for the tickets' index, so it is not written");
            return Ok(());
        };
        let write = WriteFile { mount: Mount::save(), path: saves::INDEX, bytes, how: Writes::Whole };
        turn.to(path::<Files>(())).ask(&write, &Persisting::Index)?;

        Ok(())
    }

    fn broadcast_list<F: Guard<Self>>(&self, turn: &mut Turn<'_, Self, F>) -> Result<(), Fault> {
        if self.engines.references().is_empty() {
            return Ok(());
        }
        let listed = TicketEvent::Listed { tickets: self.sorted_rows() };
        for engine in self.engines.references() {
            turn.to(*engine).send(&listed)?;
        }

        Ok(())
    }
}

/// Writes `png`, the screenshot of the ticket numbered `id`, through `Files`.
fn write_image<F: Guard<Tickets>>(id: u64, png: Bytes, turn: &mut Turn<'_, Tickets, F>) -> Result<(), Fault> {
    let write = WriteFile { mount: Mount::save(), path: saves::image(id)?, bytes: png, how: Writes::Whole };
    turn.to(path::<Files>(())).ask(&write, &Persisting::Image { id })?;

    Ok(())
}

/// The store's failure to start, its index not taken in as `unloaded` says, for `why`: it starts neither empty nor at
/// all, so nothing it would write can write over the tickets on disk.
fn unloaded(turn: &mut Turn<'_, Tickets>, unloaded: Unloaded, why: &str) -> Result<(), Fault> {
    turn.log(Level::Error, format_args!("the tickets' index `{}` was not taken in: {why}", saves::INDEX));

    Err(Fault::new(&unloaded)?)
}

/// Trims, deduplicates (case-insensitively), and drops empty labels while preserving first-seen order.
fn normalize_labels<'a>(labels: impl IntoIterator<Item = &'a str>) -> Vec<Str> {
    let mut out: Vec<Str> = Vec::new();
    for raw in labels {
        for piece in raw.split(',') {
            let trimmed = piece.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !out.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
                out.push(Str::copy_str(trimmed));
            }
        }
    }

    out
}
