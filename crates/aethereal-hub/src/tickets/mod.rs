//! Hub visual tickets capability: persists paint-annotated screenshots, vector markup, reproducibility context, labels,
//! written tickets, and discussion comments from trusted engines under `[tickets]`, syncs live updates to linked engines,
//! and serves a pull/update MCP API (`list_tickets`, `read_ticket`, `update_ticket`, `delete_ticket`) on both the owner's and
//! sessions' ports.

mod bridge;
mod jobs;
mod settings;
#[cfg(test)]
mod tests;
mod tools;

pub use bridge::TicketsToHub;
pub use settings::TicketsSettings;
pub use tools::TicketsTools;

use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Fault, Guard, Held, Level, ProtocolRef, Reply, Speaks, Subscribers, Turn, actor,
};
use aethereal_data::{Bound, Plain};
use aethereal_link::{TicketAction, TicketComment, TicketEvent, TicketJoined, TicketRow, TicketStatus, Ticketed};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use jobs::{
    ImageRead, IndexLoaded, LoadIndex, Persisted, ReadImage, RemoveTicket, TicketIndex, WriteIndex, WriteTicket,
};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// Default maximum tickets returned by `list_tickets` when `limit` is omitted.
const DEFAULT_LIST_LIMIT: u32 = 50;

/// Compact summary of one ticket returned by `list_tickets` (keeps agent context small before pulling images/context).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.ticket_summary")]
pub struct TicketSummary {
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.list_tickets")]
pub struct ListTickets {
    pub label: Option<String>,
    pub status: Option<String>,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.read_ticket")]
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
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.update_ticket")]
pub struct UpdateTicket {
    pub id: u64,
    pub ticket: Option<String>,
    pub add_labels: Option<Vec<String>>,
    pub remove_labels: Option<Vec<String>>,
    pub status: Option<String>,
    pub resolution: Option<String>,
    pub comment: Option<String>,
    pub author: Option<String>,
}

/// Internal request from [`TicketsTools`] pairing [`UpdateTicket`] with the caller's author tag (`"owner"` / `"session:N"`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.apply_update_ticket")]
pub struct ApplyUpdateTicket {
    pub author: String,
    pub update: UpdateTicket,
}

/// Answer to [`ApplyUpdateTicket`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.hub.ticket_updated")]
pub enum TicketUpdated {
    Updated(Box<TicketRow>),
    Missing,
    Invalid(String),
}

/// Request asking [`Tickets`] to delete a ticket and its stored screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.delete_ticket")]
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

/// Context for the startup [`LoadIndex`] job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_loading")]
pub struct LoadingIndex;

/// Context for a disk persistence write job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_persisting")]
pub struct Persisting {
    id: u64,
}

/// Who requested an image read from disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_reading_image")]
pub struct ReadingImage {
    request: u64,
}

/// In-flight image read waiting on `ReadImage`.
#[derive(Bound)]
enum WaitingImage {
    Tool { ticket: Box<TicketRow>, held: Held<TicketGot> },
    Engine { id: u64, engine: ProtocolRef<(TicketEvent,)> },
}

/// Root actor owning the hub's persistent visual tickets store and live engine subscriptions.
#[derive(Bound)]
#[kind(name = "aether.hub.tickets")]
pub struct Tickets {
    settings: TicketsSettings,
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

#[actor]
impl Tickets {
    fn begin(settings: TicketsSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.run(&LoadIndex { dir: settings.dir.clone() }, &LoadingIndex)?;

        Ok(Self {
            settings,
            next_id: 1,
            rows: BTreeMap::new(),
            engines: Subscribers::new(),
            reads: BTreeMap::new(),
            next_read: 0,
        })
    }

    #[answer]
    fn index_loaded(
        &mut self,
        (answered, LoadingIndex): (Answered<IndexLoaded>, LoadingIndex),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(IndexLoaded { index }) = answered else {
            return Ok(());
        };
        let mut highest = index.next_id.saturating_sub(1);
        for row in index.tickets {
            highest = highest.max(row.id);
            self.rows.entry(row.id).or_insert(row);
        }
        self.next_id = self.next_id.max(highest + 1);
        self.broadcast_list(turn)
    }

    #[tell]
    fn ticket_joined(
        &mut self,
        _joined: TicketJoined,
        turn: &mut Turn<'_, Self, Speaks<(TicketEvent,)>>,
    ) -> Result<(), Fault> {
        let engine = *turn.from();
        let added = self.engines.subscribe(turn, engine);
        if added {
            turn.to(engine).send(&TicketEvent::Listed { tickets: self.sorted_rows() })?;
        }

        Ok(())
    }

    #[tell]
    fn ticketed(&mut self, ticketed: Ticketed, turn: &mut Turn<'_, Self, Speaks<(TicketEvent,)>>) -> Result<(), Fault> {
        let engine = *turn.from();
        let Ticketed { name, action, .. } = ticketed;
        match action {
            TicketAction::Save { labels, ticket, png, width, height, context } => {
                let image_bytes = png.as_ref().map_or(0, |blob| u64::try_from(turn.read(blob).len()).unwrap_or(0));
                if image_bytes > self.settings.most_image_bytes {
                    turn.to(engine).send(&TicketEvent::Declined {
                        reason: format!(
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
                    created_unix_secs: unix_secs_now(),
                    engine: name,
                    labels: normalize_labels(labels),
                    ticket: ticket.trim().to_owned(),
                    status: TicketStatus::Open,
                    resolution: String::new(),
                    width,
                    height,
                    image_bytes,
                    context,
                    comments: Vec::new(),
                };
                self.rows.insert(id, row.clone());
                self.persist_ticket(id, png, turn)?;
                turn.to(engine).send(&TicketEvent::Saved { ticket: Box::new(row) })?;
                self.broadcast_list(turn)?;
            }
            TicketAction::Update { id, labels, ticket, status } => {
                let Some(entry) = self.rows.get_mut(&id) else {
                    turn.to(engine).send(&TicketEvent::Declined { reason: format!("ticket #{id} was not found") })?;
                    return Ok(());
                };
                entry.labels = normalize_labels(labels);
                ticket.trim().clone_into(&mut entry.ticket);
                entry.status = status;
                self.persist_index(id, turn)?;
                self.broadcast_list(turn)?;
            }
            TicketAction::Comment { id, body } => {
                let trimmed = body.trim();
                if trimmed.is_empty() {
                    return Ok(());
                }
                let Some(entry) = self.rows.get_mut(&id) else {
                    turn.to(engine).send(&TicketEvent::Declined { reason: format!("ticket #{id} was not found") })?;
                    return Ok(());
                };
                entry.comments.push(TicketComment {
                    author: String::from("owner"),
                    created_unix_secs: unix_secs_now(),
                    body: trimmed.to_owned(),
                });
                self.persist_index(id, turn)?;
                self.broadcast_list(turn)?;
            }
            TicketAction::Delete { id } => {
                if self.rows.remove(&id).is_none() {
                    turn.to(engine).send(&TicketEvent::Declined { reason: format!("ticket #{id} was not found") })?;
                    return Ok(());
                }
                self.persist_remove(id, turn)?;
                self.broadcast_list(turn)?;
            }
            TicketAction::ReadImage { id } => {
                let Some(entry) = self.rows.get(&id) else {
                    turn.to(engine).send(&TicketEvent::Declined { reason: format!("ticket #{id} was not found") })?;
                    return Ok(());
                };
                if entry.image_bytes == 0 {
                    return Ok(());
                }
                let request = self.next_read;
                self.next_read += 1;
                self.reads.insert(request, WaitingImage::Engine { id, engine });
                turn.run(&ReadImage { dir: self.settings.dir.clone(), id }, &ReadingImage { request })?;
            }
        }

        Ok(())
    }

    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    fn list_tickets(&mut self, query: ListTickets) -> Result<Reply<TicketsListed>, Fault> {
        let filter = match query.status.as_deref().map(str::trim) {
            Some("in_progress" | "InProgress") => StatusFilter::Exact(TicketStatus::InProgress),
            Some("resolved" | "Resolved") => StatusFilter::Exact(TicketStatus::Resolved),
            Some("all" | "All") => StatusFilter::All,
            _ => StatusFilter::Active,
        };
        let label_filter = query.label.as_deref().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        let limit = usize::try_from(query.limit.unwrap_or(DEFAULT_LIST_LIMIT)).unwrap_or(usize::MAX);

        let matching: Vec<TicketRow> = self
            .sorted_rows()
            .into_iter()
            .filter(|row| match filter {
                StatusFilter::Active => row.status != TicketStatus::Resolved,
                StatusFilter::Exact(want) => row.status == want,
                StatusFilter::All => true,
            })
            .filter(|row| {
                label_filter.as_ref().is_none_or(|want| row.labels.iter().any(|l| l.to_ascii_lowercase() == *want))
            })
            .collect();
        let omitted = u32::try_from(matching.len().saturating_sub(limit)).unwrap_or(u32::MAX);
        let tickets: Vec<TicketSummary> = matching.into_iter().take(limit).map(|row| TicketSummary::of(&row)).collect();

        Ok(Reply::Now(TicketsListed { tickets, omitted }))
    }

    #[request]
    fn read_ticket(
        &mut self,
        ReadTicket { id }: ReadTicket,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<TicketGot>, Fault> {
        let Some(ticket) = self.rows.get(&id).cloned() else {
            return Ok(Reply::Now(TicketGot::Missing));
        };
        if ticket.image_bytes == 0 {
            return Ok(Reply::Now(TicketGot::TextOnly { ticket }));
        }
        let (held, later) = turn.hold();
        let request = self.next_read;
        self.next_read += 1;
        self.reads.insert(request, WaitingImage::Tool { ticket: Box::new(ticket), held });
        turn.run(&ReadImage { dir: self.settings.dir.clone(), id }, &ReadingImage { request })?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn update_ticket(
        &mut self,
        ApplyUpdateTicket { author, update }: ApplyUpdateTicket,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<TicketUpdated>, Fault> {
        let parsed_status = match update.status.as_deref().map(str::trim) {
            None => None,
            Some("open" | "Open") => Some(TicketStatus::Open),
            Some("in_progress" | "InProgress") => Some(TicketStatus::InProgress),
            Some("resolved" | "Resolved") => Some(TicketStatus::Resolved),
            Some(other) => {
                return Ok(Reply::Now(TicketUpdated::Invalid(format!(
                    "unknown status `{other}` (expected `open`, `in_progress`, or `resolved`)"
                ))));
            }
        };
        let Some(entry) = self.rows.get_mut(&update.id) else {
            return Ok(Reply::Now(TicketUpdated::Missing));
        };
        if let Some(ticket) = update.ticket {
            ticket.trim().clone_into(&mut entry.ticket);
        }
        if let Some(add) = update.add_labels {
            let mut combined = entry.labels.clone();
            combined.extend(add);
            entry.labels = normalize_labels(combined);
        }
        if let Some(remove) = update.remove_labels {
            let drop_set: Vec<String> = remove.into_iter().map(|l| l.trim().to_ascii_lowercase()).collect();
            entry.labels.retain(|l| !drop_set.iter().any(|d| d == &l.to_ascii_lowercase()));
        }
        if let Some(status) = parsed_status {
            entry.status = status;
        }
        if let Some(resolution) = update.resolution {
            resolution.trim().clone_into(&mut entry.resolution);
        }
        let comment_author =
            update.author.as_deref().map(str::trim).filter(|name| !name.is_empty()).map_or(author, str::to_owned);
        if let Some(comment) = update.comment {
            let trimmed = comment.trim();
            if !trimmed.is_empty() {
                entry.comments.push(TicketComment {
                    author: comment_author,
                    created_unix_secs: unix_secs_now(),
                    body: trimmed.to_owned(),
                });
            }
        }
        let updated = entry.clone();
        self.persist_index(update.id, turn)?;
        self.broadcast_list(turn)?;

        Ok(Reply::Now(TicketUpdated::Updated(Box::new(updated))))
    }

    #[request]
    fn delete_ticket(
        &mut self,
        DeleteTicket { id }: DeleteTicket,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<TicketDeleted>, Fault> {
        if self.rows.remove(&id).is_none() {
            return Ok(Reply::Now(TicketDeleted::Missing));
        }
        self.persist_remove(id, turn)?;
        self.broadcast_list(turn)?;

        Ok(Reply::Now(TicketDeleted::Deleted))
    }

    #[answer]
    fn image_read(
        &mut self,
        (answered, ReadingImage { request }): (Answered<ImageRead>, ReadingImage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(waiting) = self.reads.remove(&request) else {
            return Ok(());
        };
        match waiting {
            WaitingImage::Tool { ticket, held } => {
                let ticket = *ticket;
                let got = match answered {
                    Answered::Yes(ImageRead::Bytes(png)) => TicketGot::WithImage { ticket, png },
                    Answered::Yes(ImageRead::Missing) => TicketGot::TextOnly { ticket },
                    Answered::Yes(ImageRead::Failed) | Answered::No(_) => TicketGot::Failed,
                };
                turn.answer(held, &got)?;
            }
            WaitingImage::Engine { id, engine } => {
                if let Answered::Yes(ImageRead::Bytes(png)) = answered {
                    turn.to(engine).send(&TicketEvent::Image { id, png })?;
                }
            }
        }

        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn persisted(
        &mut self,
        (answered, Persisting { id }): (Answered<Persisted>, Persisting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered != Answered::Yes(Persisted::Ok) {
            turn.log(Level::Warn, format_args!("failed to persist ticket #{id}: {answered:?}"));
        }

        Ok(())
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
    fn sorted_rows(&self) -> Vec<TicketRow> {
        self.rows.values().rev().cloned().collect()
    }

    fn current_index_blob<F: Guard<Self>>(&self, turn: &mut Turn<'_, Self, F>) -> Option<Bytes> {
        let index = TicketIndex { next_id: self.next_id, tickets: self.rows.values().cloned().collect() };
        let json = jobs::encode_index(&index)?;

        turn.put(json).ok()
    }

    fn persist_ticket<F: Guard<Self>>(
        &self,
        id: u64,
        png: Option<Bytes>,
        turn: &mut Turn<'_, Self, F>,
    ) -> Result<(), Fault> {
        let Some(index_json) = self.current_index_blob(turn) else {
            return Ok(());
        };
        turn.run(&WriteTicket { dir: self.settings.dir.clone(), id, png, index_json }, &Persisting { id })?;

        Ok(())
    }

    fn persist_index<F: Guard<Self>>(&self, id: u64, turn: &mut Turn<'_, Self, F>) -> Result<(), Fault> {
        let Some(index_json) = self.current_index_blob(turn) else {
            return Ok(());
        };
        turn.run(&WriteIndex { dir: self.settings.dir.clone(), index_json }, &Persisting { id })?;

        Ok(())
    }

    fn persist_remove<F: Guard<Self>>(&self, id: u64, turn: &mut Turn<'_, Self, F>) -> Result<(), Fault> {
        let Some(index_json) = self.current_index_blob(turn) else {
            return Ok(());
        };
        turn.run(&RemoveTicket { dir: self.settings.dir.clone(), id, index_json }, &Persisting { id })?;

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

/// Trims, deduplicates (case-insensitively), and drops empty labels while preserving first-seen order.
fn normalize_labels(labels: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in labels {
        for piece in raw.split(',') {
            let trimmed = piece.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !out.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
                out.push(trimmed.to_owned());
            }
        }
    }

    out
}

#[allow(clippy::disallowed_methods, reason = "native hub records wall-clock creation timestamps")]
fn unix_secs_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
