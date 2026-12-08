//! Live runtime wiring for [`Desk`]: appends [`DeskRequested`] into `Journal`, listens for journal advances, queries
//! [`GenesisView`] and [`SessionView`] through `Reactors`, and subscribes to live [`AcpStreamEvent`]s from
//! `AcpSessions`.
//!
//! Each desk keeps sessions of its own, under its [`DeskId`], so desks pinned side by side never hear each other. The
//! desk chooses the session a request goes to itself, its latest while that runs or the one after, and subscribes to
//! that session's stream before it appends the request that opens it: `AcpSessions` keeps a subscription to a session
//! not yet opened, so the desk hears the agent from its first chunk, however far behind the views that name the session
//! are. On startup it asks [`GenesisView`] for its sessions, and picks up its latest.
//!
//! When `Desk` runs inside a standalone UI test bench without `Journal`, `Reactors`, or `AcpSessions` mounted, every
//! unanswered ask degrades gracefully without faulting so pure UI tests keep working unchanged.

use super::{Desk, Moment, Reported, ToolStatus};
use aethereal_acp::protocol::{AuthMethod, SessionUpdate};
use aethereal_actor::{Answered, Beginning, Fault, Level, Turn, path};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvent, AcpStreamEvents, StreamEvent, SubscribeStream};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, Listen, Seq, Stage as StageArtifact, StagePayload,
    Staged,
};
use aethereal_bloomery_llm::{
    IdError, MediaRef, MediaType, Role, SessionAnswer, SessionId, SessionQuery, SessionState, SessionStatus,
    SessionView,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried};
use aethereal_bloomery_views::{
    DeskId, DeskLife, DeskRequested, DeskSession, DeskSessions, GenesisQuery, GenesisSnapshot, GenesisView,
    format_attachment_badge,
};
use aethereal_data::{Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_render::{CAPTURE_WAIT_NANOS, Capture};
use aethereal_tools::{CallTool, Called, Caller, Sheets, Subscribe as SubscribeTools, ToolSpec as _, Tools};
use aethereal_window::WindowId;
use core::fmt::Write as _;
use core::mem;

/// Maximum longer-side pixels requested when capturing an annotated viewport frame for the agent.
const CAPTURE_LONGEST_PIXELS: u32 = 1280;

/// Time `capture_frame` is given past its wait for a drawn frame, to read the frame back and cut, shrink, and write it
/// as a PNG. The frame wait alone may take all of [`CAPTURE_WAIT_NANOS`], so a deadline that budgets only that lets a
/// capture whose frame came late expire mid-encoding and sends the prompt without its screenshot; an unoptimized build
/// writes a 5K frame in well under a second, and this leaves room for a busy machine several times over.
const CAPTURE_ENCODE_NANOS: u64 = 4_000_000_000;

/// ADR-0041 deadline on `Desk`'s `capture_frame` tool ask: the tool's own wait for a frame, after which it refuses
/// with a reason, then its readback and encoding, so only a stalled tool runs it out and no submitted prompt is
/// stranded.
const CAPTURE_TIMEOUT_NANOS: u64 = CAPTURE_WAIT_NANOS + CAPTURE_ENCODE_NANOS;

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

/// Context kept while querying a view through `Reactors`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.query")]
pub enum DeskQuery {
    /// Querying [`GenesisView`] for the desk's sessions.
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

/// Which session is the desk's.
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.session_link")]
enum SessionLink {
    /// [`GenesisView`] has not yet said what sessions the desk has.
    #[default]
    Asking,
    /// The desk has asked for no session yet.
    Unopened,
    /// The desk's latest session, `id`, whose stream the desk is subscribed to.
    Following { sessions: DeskSessions, id: SessionId },
}

impl SessionLink {
    /// Whether `session` is the one the desk follows.
    fn follows(&self, session: &SessionId) -> bool {
        matches!(self, Self::Following { id, .. } if id == session)
    }

    /// The session the desk's next request goes to: its latest while that runs, else the one after, else its first. A
    /// desk asked before [`GenesisView`] answers asks its first; should that one have ended, `DeskReactor` drops the
    /// request, the desk sees the session ended, and asks the one after next time.
    fn next_request(&self, desk: &DeskId) -> DeskSession {
        match self {
            Self::Asking | Self::Unopened => DeskSession::first(desk.clone()),
            Self::Following { sessions, .. } => sessions.next_request(),
        }
    }

    /// Whether [`GenesisView`]'s `told` names a later session than the one the desk follows.
    fn is_behind(&self, told: &DeskSessions) -> bool {
        match self {
            Self::Asking | Self::Unopened => true,
            Self::Following { sessions, .. } => told.last.follows(&sessions.last),
        }
    }

    /// Marks the followed session ended, when `told` says it has.
    fn ended_as(&mut self, told: &DeskSessions) {
        if let Self::Following { sessions, .. } = self
            && sessions.last == told.last
            && told.life == DeskLife::Ended
        {
            sessions.life = DeskLife::Ended;
        }
    }
}

/// Live runtime connection state kept inside [`Desk`] (preserved across hot-reloads).
#[derive(Debug, Clone, PartialEq, Default, Plain)]
#[kind(name = "bloomery.desk.link")]
pub struct DeskLink {
    append_phase: AppendPhase,
    capture_phase: CapturePhase,
    tools_revision: u64,
    has_capture_tool: bool,
    pending: Vec<DeskRequested>,
    session: SessionLink,
    /// The session's turns already settled into the chat: every turn counts, a silent one too, so a turn that ends
    /// without a word still settles.
    settled_turns: u32,
    auth_notice_shown: bool,
}

impl Desk {
    /// Subscribes to `Journal` advances, and asks [`GenesisView`] for `desk`'s sessions on startup to pick up its
    /// latest.
    pub(super) fn connect_runtime(desk: &DeskId, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Tools>(())).send(&SubscribeTools)?;
        if let Ok(query_bytes) = to_bytes(&GenesisQuery::ForDesk(desk.clone()))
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
            self.thread.attach(user_message_id, badge);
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

    /// The session the desk's next request goes to, followed from now on: its stream subscribed to before the request
    /// that opens it is appended.
    ///
    /// # Errors
    ///
    /// [`IdError`] when the desk's name is too long for the session's identifier.
    pub(super) fn request_session(&mut self, turn: &mut Turn<'_, Self>) -> Result<Result<DeskSession, IdError>, Fault> {
        let session = self.link.session.next_request(&self.id);
        let id = match session.id() {
            Ok(id) => id,
            Err(refused) => return Ok(Err(refused)),
        };
        self.follow(DeskSessions { last: session.clone(), life: DeskLife::Live }, id, turn)?;

        Ok(Ok(session))
    }

    /// Follows `sessions`' latest, `id`, subscribing to its stream, unless the desk follows it already. A session
    /// followed anew has settled none of its turns.
    fn follow(&mut self, sessions: DeskSessions, id: SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.link.session.follows(&id) {
            return Ok(());
        }
        let listener = turn.me().protocol::<AcpStreamEvents>();
        turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: id.clone(), listener })?;
        self.link.session = SessionLink::Following { sessions, id };
        self.link.settled_turns = 0;

        Ok(())
    }

    /// Handles `Journal`'s `Advanced` notification by refreshing [`GenesisView`].
    pub(super) fn on_journal_advanced(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.query_genesis(turn)
    }

    /// Asks `Reactors` for the desk's latest [`GenesisSnapshot`].
    fn query_genesis(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Ok(encoded) = to_bytes(&GenesisQuery::ForDesk(self.id.clone()))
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
            // With no view to say what sessions the desk has, as in a bench with no views deployed, it has none.
            if querying == DeskQuery::Genesis && self.link.session == SessionLink::Asking {
                self.link.session = SessionLink::Unopened;
            }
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
                if self.link.session.follows(&session)
                    && let SessionAnswer::Session(state) = answer
                {
                    self.apply_session_state(&state, turn.wall_time().secs());
                }
            }
        }

        Ok(())
    }

    /// Follows the desk's latest session as the snapshot tells of it, unless the desk follows a later one already,
    /// and queries [`SessionView`] for the session followed.
    fn apply_genesis_snapshot(&mut self, snapshot: GenesisSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match snapshot.desk {
            Some(told) if self.link.session.is_behind(&told) => {
                if let Ok(id) = told.last.id() {
                    self.follow(told, id, turn)?;
                }
            }
            Some(told) => self.link.session.ended_as(&told),
            None if self.link.session == SessionLink::Asking => self.link.session = SessionLink::Unopened,
            None => {}
        }
        let SessionLink::Following { id, .. } = &self.link.session else {
            return Ok(());
        };
        let session = id.clone();

        if let Ok(encoded) = to_bytes(&SessionQuery::BySession(session.clone()))
            && let Ok(query) = turn.put(encoded)
        {
            turn.to(path::<Reactors>(()))
                .ask(&QueryView { view: SessionView::NAME, query }, &DeskQuery::Session { session })?;
        }

        Ok(())
    }

    /// Synchronizes folded [`SessionState`] into [`Desk`]'s visible chat turns and waiting state.
    fn apply_session_state(&mut self, state: &SessionState, now_seconds: u64) {
        let history = state.messages();
        let status = state.status();
        let turns = state.turns_completed();
        if let SessionLink::Following { sessions, .. } = &mut self.link.session
            && matches!(status, SessionStatus::Cancelled { .. } | SessionStatus::Faulted { .. })
        {
            sessions.life = DeskLife::Ended;
        }

        if !self.state.waits() && self.thread.is_empty() && !history.is_empty() {
            self.thread.restore(&history, now_seconds);
            if !self.thread.is_empty() {
                self.chat_open = true;
            }
            self.link.settled_turns = turns;
            if matches!(status, SessionStatus::Idle | SessionStatus::Cancelled { .. } | SessionStatus::Faulted { .. }) {
                self.state.dock_idle();
            }
            return;
        }

        if self.state.waits() {
            match status {
                SessionStatus::Idle if turns > self.link.settled_turns => {
                    // A turn that wrote nothing adds no message, so the last is the person's own and the text before
                    // it is an earlier turn's.
                    let replied = history.last().is_some_and(|message| message.role == Role::Assistant);
                    let committed = if replied {
                        state.last_text()
                    } else {
                        Str::empty()
                    };
                    self.link.settled_turns = turns;
                    self.end_turn(committed, now_seconds);
                }
                SessionStatus::Faulted { detail } => {
                    if !self.link.auth_notice_shown {
                        self.thread.notice(text!("**Session faulted:** {detail}"), now_seconds);
                    }
                    self.end_turn(Str::empty(), now_seconds);
                }
                SessionStatus::Cancelled { reason } => {
                    self.thread.notice(text!("*Cancelled:* {reason}"), now_seconds);
                    self.end_turn(Str::empty(), now_seconds);
                }
                _ => {}
            }
        }
    }

    /// Ends the turn being worked on, the agent's whole reply `committed`: its tool groups fold closed, a turn left
    /// with nothing to show gets its note, and the desk settles.
    fn end_turn(&mut self, committed: Str, now_seconds: u64) {
        self.thread.end_turn(committed, self.moment(now_seconds));
        self.state.settle();
    }

    /// `now_seconds` on the wall clock, beside the desk's own clock as the latest `Tick` set it.
    const fn moment(&self, now_seconds: u64) -> Moment {
        Moment { wall_seconds: now_seconds, nanos: self.now_nanos }
    }

    /// Handles a live [`AcpStreamEvent`] streamed from `AcpSessions` outside the journal: kept when it is of the
    /// session the desk follows, and not of one it followed before.
    pub(super) fn on_stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) {
        if !self.link.session.follows(&event.session) {
            return;
        }
        let now_seconds = turn.wall_time().secs();
        match event.event {
            StreamEvent::Update(SessionUpdate::AgentMessageChunk { text: chunk, .. }) => {
                if !chunk.is_empty() {
                    self.thread.stream(chunk, now_seconds);
                    self.chat_open = true;
                }
            }
            StreamEvent::Update(SessionUpdate::ToolCall { tool_call_id, name, title, status, raw_input, .. }) => {
                let status = status.as_deref().map_or(ToolStatus::Running, ToolStatus::of_acp);
                let reported = Reported { name, title: Some(title), input: raw_input };
                self.thread.tool_began(tool_call_id, &reported, status, self.moment(now_seconds));
            }
            StreamEvent::Update(SessionUpdate::ToolCallUpdate { tool_call_id, name, title, status, .. }) => {
                let status = status.as_deref().map(ToolStatus::of_acp);
                let reported = Reported { name, title, input: None };
                self.thread.tool_moved(tool_call_id, &reported, status, self.moment(now_seconds));
            }
            StreamEvent::PermissionDenied { tool_call_id, tool, .. } => {
                self.thread.tool_denied(tool_call_id, &tool, self.moment(now_seconds));
                self.chat_open = true;
            }
            StreamEvent::AuthRequired { methods, detail } => {
                self.link.auth_notice_shown = true;
                self.thread.notice(format_auth_notice(&methods, detail.as_str()), now_seconds);
                self.end_turn(Str::empty(), now_seconds);
            }
            StreamEvent::Update(_) | StreamEvent::StderrLine(_) => {}
        }
    }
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
