//! Live Mobius wiring for [`Desk`]: appends [`DeskRequested`] into `Journal`, listens for journal advances, queries
//! [`GenesisView`] and [`SessionView`] through `Reactors`, and subscribes to live [`AcpStreamEvent`]s from
//! `AcpSessions`.
//!
//! When `Desk` runs inside a standalone UI test bench without `Journal`, `Reactors`, or `AcpSessions` mounted, every
//! unanswered ask degrades gracefully without faulting so pure UI tests keep working unchanged.

use super::{ChatMessage, ChatRole, Desk};
use aethereal_acp::protocol::{AuthMethod, SessionUpdate};
use aethereal_actor::{Answered, Beginning, Fault, Level, Turn, path};
use aethereal_bloomery_views::{DeskRequested, GenesisQuery, GenesisSnapshot, GenesisView, format_attachment_badge};
use aethereal_data::Rope;
use aethereal_data::{Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_mobius_acp::{AcpSessions, AcpStreamEvent, AcpStreamEvents, StreamEvent, SubscribeStream};
use aethereal_mobius_journal::{
    Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, Listen, Seq, Stage as StageArtifact, StagePayload,
    Staged,
};
use aethereal_mobius_llm::{
    ContentBlock, MediaRef, MediaType, Message, Role, SessionAnswer, SessionId, SessionQuery, SessionState,
    SessionStatus, SessionView,
};
use aethereal_mobius_reactor::{QueryView, Reactors, View, ViewQueried};
use aethereal_render::Capture;
use aethereal_tools::{CallTool, Called, Caller, Sheets, Subscribe as SubscribeTools, ToolSpec as _, Tools};
use aethereal_ui::markdown::Document;
use aethereal_window::WindowId;
use core::fmt::Write as _;
use core::mem;

/// Maximum longer-side pixels requested when capturing an annotated viewport frame for the agent.
const CAPTURE_LONGEST_PIXELS: u32 = 1280;

/// ADR-0041 deadline on `Desk`'s `capture_frame` tool ask (3s — slightly above `CaptureTool`'s 2s wait cap so the
/// tool's descriptive refusal arrives first, while guaranteeing a stalled tool never strands a submitted prompt).
const CAPTURE_TIMEOUT_NANOS: u64 = 3_000_000_000;

/// Context kept while asking `Tools` to run `capture_frame` for an annotated [`DeskRequested`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.capture_tool")]
pub struct DeskCaptureTool;

/// Context kept while staging a captured viewport PNG blob into `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.stage_media")]
pub struct DeskStageMedia;

/// Context kept while asking `Journal` for its current head ahead of appending a [`DeskRequested`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.head")]
pub struct DeskHead;

/// Context kept while appending a [`DeskRequested`] batch into `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.append")]
pub struct DeskAppend;

/// Context kept while querying a Mobius view through `Reactors`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.query")]
pub enum DeskQuery {
    /// Querying [`GenesisView`] for the active release, `engine/main`, and desk session identifier.
    Genesis,
    /// Querying [`SessionView`] for `session`'s folded state and conversation turns.
    Session { session: SessionId },
}

/// Where [`DeskLink`]'s sequential journal-append lane stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.append_phase")]
pub enum AppendPhase {
    #[default]
    Idle,
    ReadingHead,
    Appending,
}

/// Where [`Desk`]'s annotated-viewport screenshot capture pipeline stands.
#[derive(Debug, Clone, PartialEq, Default, Plain)]
#[kind(name = "bloomery.desk.capture_phase")]
pub enum CapturePhase {
    #[default]
    Idle,
    Capturing {
        user_message_id: u64,
        requested: DeskRequested,
    },
    Staging {
        user_message_id: u64,
        requested: DeskRequested,
    },
}

/// Whether the current turn's partner bubble has started receiving streamed prose chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.reply_stream")]
pub enum ReplyStream {
    /// No prose chunks have arrived for the current turn yet; a `ToolCall` status line may occupy the bubble and will
    /// be replaced when the first prose chunk arrives.
    #[default]
    AwaitingProse,
    /// Prose chunks are streaming into the active partner bubble and subsequent chunks append incrementally.
    StreamingProse,
}

/// Live Mobius connection state kept inside [`Desk`] (preserved across hot-reloads).
#[derive(Debug, Clone, PartialEq, Default, Plain)]
#[kind(name = "bloomery.desk.link")]
pub struct DeskLink {
    append_phase: AppendPhase,
    capture_phase: CapturePhase,
    tools_revision: u64,
    has_capture_tool: bool,
    pending: Vec<DeskRequested>,
    tracked_session: Option<SessionId>,
    subscribed_session: Option<SessionId>,
    settled_assistant_turns: u32,
    reply_stream: ReplyStream,
    auth_notice_shown: bool,
}

impl Desk {
    /// Subscribes to `Journal` advances and queries [`GenesisView`] on startup to rehydrate any existing session.
    pub(super) fn connect_mobius(turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Tools>(())).send(&SubscribeTools)?;
        if let Ok(query_bytes) = to_bytes(&GenesisQuery::Current)
            && let Ok(query) = turn.put(query_bytes)
        {
            turn.to(path::<Reactors>(())).ask(&QueryView { view: GenesisView::NAME, query }, &DeskQuery::Genesis)?;
        }

        Ok(())
    }

    /// Records the latest `Tools` sheets so [`Desk`] knows whether `capture_frame` is offered and its revision.
    pub(super) fn on_tools_sheets(&mut self, sheets: &Sheets) {
        self.link.tools_revision = sheets.revision;
        self.link.has_capture_tool = sheets.tools.iter().any(|sheet| sheet.name.as_str() == Capture::NAME);
    }

    /// Starts an annotated-viewport `capture_frame` when markup is present and `capture_frame` is offered; otherwise
    /// clears markup and enqueues `requested` directly.
    pub(super) fn submit_or_capture(
        &mut self,
        user_message_id: u64,
        requested: DeskRequested,
        window: Option<WindowId>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let has_markup = !requested.strokes.is_empty() || !requested.pins.is_empty();
        if let Some(window) = window
            && has_markup
            && self.link.has_capture_tool
            && let Ok(encoded) = to_bytes(&Capture { window, crop: None, longest: Some(CAPTURE_LONGEST_PIXELS) })
            && let Ok(input) = turn.put(encoded)
        {
            // Flush any older in-flight capture without media so no prior submission is dropped.
            self.flush_in_flight_capture(turn)?;
            self.link.capture_phase = CapturePhase::Capturing { user_message_id, requested };
            let call = CallTool {
                tool: Str::from_static(Capture::NAME),
                revision: self.link.tools_revision,
                input,
                caller: Caller::Owner,
            };
            let due = aethereal_actor::Time::from_nanos(turn.now().nanos().saturating_add(CAPTURE_TIMEOUT_NANOS));
            turn.to(path::<Tools>(())).within(due).ask(&call, &DeskCaptureTool)?;
            return Ok(());
        }

        self.clear_submitted_markup();
        self.enqueue_request(requested, turn)
    }

    /// Handles `Tools::CallTool` reply for `capture_frame`: clears the viewport markup and stages the PNG blob in
    /// `Journal`, or degrades cleanly to submitting without media.
    pub(super) fn on_capture_called(
        &mut self,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let CapturePhase::Capturing { user_message_id, requested } = mem::take(&mut self.link.capture_phase) else {
            return Ok(());
        };
        self.clear_submitted_markup();
        if let Answered::Yes(Called::Image { png, .. }) = answered {
            self.link.capture_phase = CapturePhase::Staging { user_message_id, requested };
            turn.to(path::<Journal>(())).ask(&StageArtifact { payload: StagePayload::Bytes(png) }, &DeskStageMedia)?;
            return Ok(());
        }
        match answered {
            Answered::Yes(Called::Refused(why)) => {
                turn.log(Level::Warn, format_args!("viewport markup capture refused: {why}"));
            }
            Answered::No(why) => {
                turn.log(Level::Warn, format_args!("viewport markup capture unanswered: {why:?}"));
            }
            Answered::Yes(Called::Output(_) | Called::Image { .. }) => {}
        }

        self.enqueue_request(requested, turn)
    }

    /// Handles `Journal::Stage` reply for the captured PNG blob: attaches the [`MediaRef`] and appends
    /// [`DeskRequested`].
    pub(super) fn on_media_staged(
        &mut self,
        answered: &Answered<Staged>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let CapturePhase::Staging { user_message_id, mut requested } = mem::take(&mut self.link.capture_phase) else {
            return Ok(());
        };
        if let Answered::Yes(Staged::Stored { reference, .. }) = answered
            && let Some(data) = reference.typed::<Blob>()
        {
            requested.media.push(MediaRef { data, media_type: MediaType::ImagePng });
            let badge = format_attachment_badge(requested.strokes.len(), requested.pins.len(), requested.media.len());
            self.sent_attachments = badge.clone();
            if let Some(message) = self.messages.iter_mut().find(|msg| msg.id == user_message_id) {
                message.attachments = badge;
            }
        } else {
            turn.log(Level::Warn, format_args!("viewport screenshot staging failed: {answered:?}"));
        }

        self.enqueue_request(requested, turn)
    }

    /// Enqueues any in-flight captured request without media if a newer capture supersedes it.
    fn flush_in_flight_capture(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match mem::take(&mut self.link.capture_phase) {
            CapturePhase::Idle => Ok(()),
            CapturePhase::Capturing { requested, .. } | CapturePhase::Staging { requested, .. } => {
                self.enqueue_request(requested, turn)
            }
        }
    }

    /// Enqueues `requested` onto [`Desk`]'s journal append lane and kicks off `GetHead` when idle.
    pub(super) fn enqueue_request(&mut self, requested: DeskRequested, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.link.reply_stream = ReplyStream::AwaitingProse;
        self.link.auth_notice_shown = false;
        self.link.pending.push(requested);
        if self.link.append_phase == AppendPhase::Idle {
            self.link.append_phase = AppendPhase::ReadingHead;
            turn.to(path::<Journal>(())).ask(&GetHead, &DeskHead)?;
        }

        Ok(())
    }

    /// Handles `Journal::GetHead` reply: stages and appends the front queued [`DeskRequested`].
    pub(super) fn on_head_is(&mut self, answered: &Answered<HeadIs>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            self.link.append_phase = AppendPhase::Idle;
            self.link.pending.clear();
            return Ok(());
        };
        self.send_front_append(*head, turn)
    }

    /// Handles `Journal::Append` reply: retries on `HeadMoved`, advances the queue on `Committed`.
    pub(super) fn on_appended(
        &mut self,
        answered: &Answered<Appended>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Appended::Committed { .. }) => {
                if !self.link.pending.is_empty() {
                    self.link.pending.remove(0);
                }
                if self.link.pending.is_empty() {
                    self.link.append_phase = AppendPhase::Idle;
                } else {
                    self.link.append_phase = AppendPhase::ReadingHead;
                    turn.to(path::<Journal>(())).ask(&GetHead, &DeskHead)?;
                }
            }
            Answered::Yes(Appended::HeadMoved { actual }) => {
                return self.send_front_append(*actual, turn);
            }
            Answered::Yes(refused) => {
                turn.log(Level::Warn, format_args!("desk request append refused: {refused:?}"));
                self.link.append_phase = AppendPhase::Idle;
                self.link.pending.clear();
            }
            Answered::No(_) => {
                self.link.append_phase = AppendPhase::Idle;
                self.link.pending.clear();
            }
        }

        Ok(())
    }

    /// Encodes the front queued [`DeskRequested`] into a `Batch` and asks `Journal` to append it at `expect_head`.
    fn send_front_append(&mut self, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(requested) = self.link.pending.first() else {
            self.link.append_phase = AppendPhase::Idle;
            return Ok(());
        };
        let mut batch = Batch::new();
        if let Err(error) = batch.event(requested, Cause::Seed) {
            turn.log(Level::Error, format_args!("desk request encode failed: {error}"));
            self.link.append_phase = AppendPhase::Idle;
            self.link.pending.clear();
            return Ok(());
        }
        let Ok(encoded) = to_bytes(&batch) else {
            self.link.append_phase = AppendPhase::Idle;
            self.link.pending.clear();
            return Ok(());
        };
        let Ok(handle) = turn.put(encoded) else {
            self.link.append_phase = AppendPhase::Idle;
            self.link.pending.clear();
            return Ok(());
        };
        self.link.append_phase = AppendPhase::Appending;
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch: handle }, &DeskAppend)?;

        Ok(())
    }

    /// Handles `Journal`'s `Advanced` notification by refreshing [`GenesisView`].
    pub(super) fn on_journal_advanced(turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Self::query_genesis(turn)
    }

    /// Asks `Reactors` for the latest [`GenesisSnapshot`].
    fn query_genesis(turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Ok(encoded) = to_bytes(&GenesisQuery::Current)
            && let Ok(query) = turn.put(encoded)
        {
            turn.to(path::<Reactors>(())).ask(&QueryView { view: GenesisView::NAME, query }, &DeskQuery::Genesis)?;
        }

        Ok(())
    }

    /// Handles `Reactors::QueryView` answers for [`GenesisView`] and [`SessionView`].
    pub(super) fn on_view_queried(
        &mut self,
        answered: Answered<ViewQueried>,
        querying: DeskQuery,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = answered else {
            return Ok(());
        };
        let bytes = turn.read(&payload);

        match querying {
            DeskQuery::Genesis => {
                let Ok(snapshot) = from_bytes::<GenesisSnapshot>(bytes, &mut Budget::new(1 << 20)) else {
                    return Ok(());
                };
                self.apply_genesis_snapshot(snapshot, turn)?;
            }
            DeskQuery::Session { session } => {
                let Ok(answer) = from_bytes::<SessionAnswer>(bytes, &mut Budget::new(1 << 22)) else {
                    return Ok(());
                };
                if self.link.tracked_session.as_ref() == Some(&session)
                    && let SessionAnswer::Session(state) = answer
                {
                    self.apply_session_state(&state, turn.wall_time().secs());
                }
            }
        }

        Ok(())
    }

    /// Subscribes to any newly opened active desk session and queries [`SessionView`] for the current session.
    fn apply_genesis_snapshot(&mut self, snapshot: GenesisSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(active) = &snapshot.active_session
            && self.link.subscribed_session.as_ref() != Some(active)
        {
            let listener = turn.me().protocol::<AcpStreamEvents>();
            turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: active.clone(), listener })?;
            self.link.subscribed_session = Some(active.clone());
        }

        let Some(target) = snapshot.active_session.or(snapshot.last_session) else {
            return Ok(());
        };
        if self.link.tracked_session.as_ref() != Some(&target) {
            self.link.tracked_session = Some(target.clone());
            self.link.settled_assistant_turns = 0;
        }

        if let Ok(encoded) = to_bytes(&SessionQuery::BySession(target.clone()))
            && let Ok(query) = turn.put(encoded)
        {
            turn.to(path::<Reactors>(()))
                .ask(&QueryView { view: SessionView::NAME, query }, &DeskQuery::Session { session: target })?;
        }

        Ok(())
    }

    /// Synchronizes folded [`SessionState`] into [`Desk`]'s visible chat turns and waiting state.
    fn apply_session_state(&mut self, state: &SessionState, now_seconds: u64) {
        let history = state.messages();
        let status = state.status();
        let assistant_turns = count_assistant_messages(&history);

        if !self.state.waits() && self.messages.is_empty() && !history.is_empty() {
            self.rehydrate_messages(&history, now_seconds);
            self.link.settled_assistant_turns = assistant_turns;
            if matches!(status, SessionStatus::Idle | SessionStatus::Cancelled { .. } | SessionStatus::Faulted { .. }) {
                self.state.dock_idle();
            }
            return;
        }

        if self.state.waits() {
            match status {
                SessionStatus::Idle if assistant_turns > self.link.settled_assistant_turns => {
                    let committed = state.last_text();
                    if !committed.is_empty() {
                        self.set_last_partner_text(committed, now_seconds);
                    }
                    if let Some(partner) = self.active_partner_mut() {
                        partner.text.freeze();
                    }
                    self.link.settled_assistant_turns = assistant_turns;
                    self.link.reply_stream = ReplyStream::AwaitingProse;
                    self.state.settle();
                }
                SessionStatus::Faulted { detail } => {
                    if !self.link.auth_notice_shown {
                        self.set_last_partner_text(text!("**Session faulted:** {detail}"), now_seconds);
                    }
                    self.link.reply_stream = ReplyStream::AwaitingProse;
                    self.state.settle();
                }
                SessionStatus::Cancelled { reason } => {
                    self.set_last_partner_text(text!("*Cancelled:* {reason}"), now_seconds);
                    self.link.reply_stream = ReplyStream::AwaitingProse;
                    self.state.settle();
                }
                _ => {}
            }
        }
    }

    /// Handles a live [`AcpStreamEvent`] streamed from `AcpSessions` outside the journal.
    pub(super) fn on_stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) {
        if let Some(tracked) = &self.link.tracked_session
            && *tracked != event.session
        {
            return;
        }
        let now_seconds = turn.wall_time().secs();
        match event.event {
            StreamEvent::Update(SessionUpdate::AgentMessageChunk { text: chunk, .. }) => {
                if !chunk.is_empty() {
                    self.append_last_partner_chunk(chunk, now_seconds);
                }
            }
            StreamEvent::Update(SessionUpdate::ToolCall { name, title, .. }) => {
                if self.link.reply_stream == ReplyStream::AwaitingProse {
                    let label = name.as_deref().unwrap_or(title.as_str());
                    self.set_last_partner_text(text!("*Running `{label}`…*"), now_seconds);
                }
            }
            StreamEvent::AuthRequired { methods, detail } => {
                self.link.auth_notice_shown = true;
                self.link.reply_stream = ReplyStream::AwaitingProse;
                self.set_last_partner_text(format_auth_notice(&methods, detail.as_str()), now_seconds);
                self.state.settle();
            }
            StreamEvent::Update(_) | StreamEvent::StderrLine(_) => {}
        }
    }

    /// Appends a streamed `chunk` incrementally into the active partner bubble's [`Document`] with zero prefix copy.
    fn append_last_partner_chunk(&mut self, chunk: Str, now_seconds: u64) {
        if self.link.reply_stream == ReplyStream::StreamingProse
            && let Some(partner) = self.active_partner_mut()
        {
            if now_seconds != 0 {
                partner.sent_wall_secs = now_seconds;
            }
            partner.text.push(chunk);
            return;
        }
        self.set_last_partner_text(chunk, now_seconds);
        self.link.reply_stream = ReplyStream::StreamingProse;
    }

    /// Updates the latest partner bubble's [`Document`] incrementally, or appends a new partner bubble if none exists.
    fn set_last_partner_text(&mut self, body: Str, now_seconds: u64) {
        if let Some(partner) = self.active_partner_mut() {
            partner.text.set_str(body);
            if now_seconds != 0 {
                partner.sent_wall_secs = now_seconds;
            }
            return;
        }
        let id = self.next_msg.max(1);
        self.next_msg = id.saturating_add(1);
        self.messages.push(ChatMessage {
            id,
            role: ChatRole::Partner,
            text: Document::from_rope(Rope::from_str_chunk(body)),
            attachments: Str::empty(),
            sent_wall_secs: now_seconds,
        });
        self.chat_open = true;
    }

    /// Populates [`Desk::messages`] from a persisted session's folded [`Message`] history on restart.
    fn rehydrate_messages(&mut self, history: &[Message], now_seconds: u64) {
        for message in history {
            let role = match message.role {
                Role::User => ChatRole::User,
                Role::Assistant => ChatRole::Partner,
            };
            let body = message_text(message);
            if body.is_empty() {
                continue;
            }
            let id = self.next_msg.max(1);
            self.next_msg = id.saturating_add(1);
            self.messages.push(ChatMessage {
                id,
                role,
                text: Document::from_rope(Rope::from_str_chunk(body)),
                attachments: Str::empty(),
                sent_wall_secs: now_seconds,
            });
        }
        if !self.messages.is_empty() {
            self.chat_open = true;
        }
    }
}

/// Counts how many assistant messages have been folded into `history`.
fn count_assistant_messages(history: &[Message]) -> u32 {
    let count = history.iter().filter(|message| message.role == Role::Assistant).count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Joins all [`ContentBlock::Text`] parts of `message`.
fn message_text(message: &Message) -> Str {
    let mut combined = String::new();
    for block in &message.content {
        if let ContentBlock::Text(chunk) = block {
            combined.push_str(chunk.as_str());
        }
    }

    Str::from_owned(combined)
}

/// Formats an actionable Markdown onboarding notice when the ACP agent requires sign-in (`-32000`).
fn format_auth_notice(methods: &[AuthMethod], detail: &str) -> Str {
    let mut out = String::from(
        "**Sign-in required** (`agy`)\n\nRun `agy acp --login` in your terminal to authenticate, then send your message again.",
    );
    if !methods.is_empty() {
        out.push_str("\n\nAvailable authentication methods:");
        for method in methods {
            let _ = write!(out, "\n- **{}** (`{}`)", method.name.as_str(), method.id.as_str());
        }
    } else if !detail.is_empty() {
        let _ = write!(out, "\n\nDetails: {detail}");
    }

    Str::from_owned(out)
}
