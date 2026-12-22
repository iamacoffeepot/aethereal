//! Live runtime wiring for [`Desk`]: appends [`DeskRequested`] and [`SessionCancelled`] into `Journal`, listens for
//! journal advances, queries [`GenesisView`] and [`SessionView`] through `Reactors`, subscribes to live
//! [`AcpStreamEvent`]s from `AcpSessions`, and captures viewport/stage snapshots for annotated prompts and interactive
//! step-recording frames.
//!
//! When `Desk` runs inside a standalone UI test bench without `Journal`, `Reactors`, or `AcpSessions` mounted, every
//! unanswered ask degrades gracefully without faulting so pure UI tests keep working unchanged.

use super::desk_state::{AgentConnectionNotice, FileIndexRoot, OpenFile, SessionModelChoice, StageRectSync};
use super::{Desk, FileEntry, Moment, Reported, StageLens, ToolStatus};
use aethereal_acp::protocol::{AuthMethod, SessionUpdate};
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Level, Turn, path};
use aethereal_bloomery_acp::{
    AcpSessions, AcpStreamEvent, AcpStreamEvents, HibernateSession, ReportedModels, SessionConfig, SetSessionConfig,
    SetThoughtLevel, StreamEvent, SubscribeStream, ThoughtLevel, UnsubscribeStream,
};
use aethereal_bloomery_bundle::InspectBloom;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, GetHead, HeadIs, Journal, Listen, ReadArtifact, Ref, Seq,
    Stage as StageArtifact, StagePayload, Staged,
};
use aethereal_bloomery_llm::{
    IdError, MediaRef, MediaType, ModelId, Role, SessionAnswer, SessionCancelled, SessionId, SessionQuery,
    SessionState, SessionStatus, SessionView,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried};
use aethereal_bloomery_stage::{StageBus, StageBusCommand, StageRect, SubscribeObserver};
use aethereal_bloomery_tree::{Node, Tree};
use aethereal_bloomery_views::{
    AgentAnswer, BranchQuery, BranchSnapshot, BranchView, DEPLOYED_SOURCE, DeskId, DeskLife, DeskRequested,
    DeskSession, DeskSessions, GenesisQuery, GenesisSnapshot, GenesisView, MAIN_SOURCE, format_attachment_badge,
};
use aethereal_data::{Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_render::{CAPTURE_WAIT_NANOS, Capture};
use aethereal_tools::{CallTool, Called, Caller, Sheets, Subscribe as SubscribeTools, ToolSpec as _, Tools};
use aethereal_window::WindowId;
use core::fmt::Write as _;
use core::mem;
use core::str;

/// Maximum longer-side pixels requested when capturing an annotated viewport frame for the agent.
const CAPTURE_LONGEST_PIXELS: u32 = 1280;

/// Time `capture_frame` is given past its wait for a drawn frame to read back and encode PNG bytes.
const CAPTURE_ENCODE_NANOS: u64 = 4_000_000_000;

/// ADR-0041 deadline on `Desk`'s `capture_frame` tool ask.
const CAPTURE_TIMEOUT_NANOS: u64 = CAPTURE_WAIT_NANOS + CAPTURE_ENCODE_NANOS;

/// Context kept while asking `Tools` to run `capture_frame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.tool_call")]
pub enum DeskToolCall {
    /// Annotated viewport PNG capture for a submitted prompt.
    Capture,
    /// Snapshot PNG capture for one interactive step-recording frame.
    RecordFrame { session_id: u64, frame_index: u32 },
    /// Static inspection of a `.bloom` project bundle before execution.
    InspectBloom,
    /// Importing a `.bloom` project bundle after user capability approval.
    ImportBloom,
    /// Packing and exporting a project as a portable `.bloom` bundle.
    ExportBloom,
}

/// Context kept while staging a captured PNG blob into `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.stage_media")]
pub enum DeskStageMedia {
    /// Staging an annotated viewport PNG for an in-flight prompt submission.
    Prompt,
    /// Staging a captured PNG for one interactive step-recording frame.
    RecordFrame { session_id: u64, frame_index: u32 },
}

/// Context kept while asking `Journal` for its current head ahead of appending an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.head")]
pub struct DeskHead;

/// Context kept while asking `Journal` to append a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.append")]
pub struct DeskAppend;

/// Context kept while asking `Reactors` for a view answer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.query")]
pub enum DeskQuery {
    /// Querying [`GenesisView`] for the desk's sessions.
    Genesis,
    /// Querying [`SessionView`] for `session`'s folded state and conversation turns.
    Session { session: SessionId },
    /// Querying [`BranchView`] to populate the generalized Drawer File Viewer.
    Branches,
    /// Querying `AgentView` for one agent's append-only timeline (dock or full-stage `StageLens::Agent`).
    AgentDetail { agent_id: u64, for_stage: bool },
}

/// Context kept while asking `Journal` to read a Merkle tree directory or file blob for the Drawer File Viewer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.artifact_read")]
pub enum DeskArtifactRead {
    /// Reading a directory [`Tree`] artifact.
    Tree { label: Str, tree: Ref<Tree>, push_stack: bool },
    /// Recursively indexing a branch [`Tree`] artifact for branch-wide file search.
    IndexTree { branch_root: Ref<Tree>, prefix: Str },
    /// Reading a file [`Blob`] artifact.
    File { path: Str },
}

/// Context kept while asking `Windows` to toggle the Studio window's mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.window_mode")]
pub struct DeskWindowMode;

/// Context kept while asking `Windows` to close the Studio window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.window_close")]
pub struct DeskWindowClose;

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

    /// The session the desk's next request goes to: its latest while that runs, else the one after, else its first.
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
        if let Self::Following { sessions, .. } = self {
            if sessions.last == told.last && told.life == DeskLife::Ended {
                sessions.life = DeskLife::Ended;
            }
        }
    }
}

/// One outbound journal event queued on [`Desk`]'s sequential CAS append lane.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.pending_event")]
enum PendingJournalEvent {
    Requested(DeskRequested),
    Cancelled(SessionCancelled),
}

/// Live runtime connection state kept inside [`Desk`] (preserved across hot-reloads).
#[derive(Debug, Clone, PartialEq, Default, Plain)]
#[kind(name = "bloomery.desk.link")]
#[allow(clippy::struct_excessive_bools, reason = "independent capability and status flags on DeskLink")]
pub struct DeskLink {
    append_phase: AppendPhase,
    capture_phase: CapturePhase,
    tools_revision: u64,
    has_capture_tool: bool,
    has_bundle_tools: bool,
    pending: Vec<PendingJournalEvent>,
    session: SessionLink,
    settled_turns: u32,
    auth_notice_shown: bool,
}

impl DeskLink {
    /// Latest `Tools` revision received from `SubscribeTools`.
    #[must_use]
    pub const fn tools_revision(&self) -> u64 {
        self.tools_revision
    }

    /// Whether `BundleTools` (`inspect_bloom` / `import_bloom` / `export_bloom`) are offered by `Tools`.
    #[must_use]
    pub const fn has_bundle_tools(&self) -> bool {
        self.has_bundle_tools
    }
}

impl Desk {
    /// Subscribes to `Journal` advances, `Tools`, and `StageBus`, and asks [`GenesisView`] for `desk`'s sessions.
    pub fn connect_runtime(
        desk: &DeskId,
        initial_stage_rect: Option<StageRect>,
        theme_dark: bool,
        turn: &mut Beginning<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Tools>(())).send(&SubscribeTools)?;
        turn.to(path::<StageBus>(())).send(&SubscribeObserver)?;
        turn.to(path::<StageBus>(())).send(&StageBusCommand::SetStageRect(initial_stage_rect))?;
        turn.to(path::<StageBus>(())).send(&StageBusCommand::SetPaused(false))?;
        turn.to(path::<StageBus>(())).send(&StageBusCommand::SetThemeDark(theme_dark))?;
        if let Ok(query_bytes) = to_bytes(&GenesisQuery::ForDesk(desk.clone())) {
            if let Ok(query) = turn.put(query_bytes) {
                turn.to(path::<Reactors>(()))
                    .ask(&QueryView { view: GenesisView::NAME, query }, &DeskQuery::Genesis)?;
            }
        }

        Ok(())
    }

    /// Records the latest `Tools` sheets so [`Desk`] knows whether `capture_frame` is offered and its revision.
    pub fn on_tools_sheets(&mut self, sheets: &Sheets) {
        self.link.tools_revision = sheets.revision;
        self.link.has_capture_tool = sheets.tools.iter().any(|sheet| sheet.name.as_str() == Capture::NAME);
        self.link.has_bundle_tools = sheets.tools.iter().any(|sheet| sheet.name.as_str() == InspectBloom::NAME);
    }

    /// Requests an asynchronous viewport PNG snapshot for one interactive step-recording frame when `capture_frame` is
    /// offered.
    pub fn capture_recording_frame(
        &mut self,
        session_id: u64,
        frame_index: u32,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(window) = self.window.id() else {
            return Ok(());
        };
        if !self.link.has_capture_tool {
            return Ok(());
        }
        let capture = Capture { window, crop: None, longest: Some(CAPTURE_LONGEST_PIXELS) };
        let Some(input) = Self::put_encoded(&capture, turn) else {
            return Ok(());
        };

        let call = CallTool {
            tool: Str::from_static(Capture::NAME),
            revision: self.link.tools_revision,
            input,
            caller: Caller::Owner,
        };
        let due = aethereal_actor::Time::from_nanos(turn.now().nanos().saturating_add(CAPTURE_TIMEOUT_NANOS));
        turn.to(path::<Tools>(())).within(due).ask(&call, &DeskToolCall::RecordFrame { session_id, frame_index })?;
        Ok(())
    }

    /// Handles `Tools::CallTool` reply for an interactive step-recording frame snapshot.
    pub fn on_record_frame_called(
        session_id: u64,
        frame_index: u32,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(Called::Image { png, .. }) = answered {
            turn.to(path::<Journal>(())).ask(
                &StageArtifact { payload: StagePayload::Bytes(png) },
                &DeskStageMedia::RecordFrame { session_id, frame_index },
            )?;
        } else if let Answered::Yes(Called::Refused(why)) = answered {
            turn.log(Level::Warn, format_args!("step-recording frame capture refused: {why}"));
        }
        Ok(())
    }

    /// Handles `Journal::Stage` reply for a recorded step frame PNG and stores the [`MediaRef`] on that frame.
    pub fn on_record_frame_staged(&mut self, session_id: u64, frame_index: u32, answered: &Answered<Staged>) {
        let Answered::Yes(Staged::Stored { reference, .. }) = answered else {
            return;
        };
        let Some(data) = reference.typed::<Blob>() else {
            return;
        };
        let media = MediaRef { data, media_type: MediaType::ImagePng };
        self.attach_media_to_recorded_frame(session_id, frame_index, media);
    }

    /// Starts an annotated-viewport `capture_frame` when markup is present and `capture_frame` is offered; otherwise
    /// clears markup and enqueues `requested` directly.
    pub fn submit_or_capture(
        &mut self,
        user_message_id: u64,
        requested: DeskRequested,
        window: Option<WindowId>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let has_markup = !requested.strokes.is_empty() || !requested.pins.is_empty();
        if has_markup && self.link.has_capture_tool {
            if let Some(window) = window {
                let capture = Capture { window, crop: None, longest: Some(CAPTURE_LONGEST_PIXELS) };
                if let Some(input) = Self::put_encoded(&capture, turn) {
                    self.flush_in_flight_capture(turn)?;
                    self.link.capture_phase = CapturePhase::Capturing { user_message_id, requested };
                    let call = CallTool {
                        tool: Str::from_static(Capture::NAME),
                        revision: self.link.tools_revision,
                        input,
                        caller: Caller::Owner,
                    };
                    let due =
                        aethereal_actor::Time::from_nanos(turn.now().nanos().saturating_add(CAPTURE_TIMEOUT_NANOS));
                    turn.to(path::<Tools>(())).within(due).ask(&call, &DeskToolCall::Capture)?;
                    return Ok(());
                }
            }
        }

        self.clear_submitted_markup();
        self.enqueue_request(requested, turn)
    }

    /// Handles `Tools::CallTool` reply for `capture_frame`: clears the viewport markup and stages the PNG blob in
    /// `Journal`, or degrades cleanly to submitting without media.
    pub fn on_capture_called(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let CapturePhase::Capturing { user_message_id, requested } = mem::take(&mut self.link.capture_phase) else {
            return Ok(());
        };
        self.clear_submitted_markup();
        if let Answered::Yes(Called::Image { png, .. }) = answered {
            self.link.capture_phase = CapturePhase::Staging { user_message_id, requested };
            turn.to(path::<Journal>(()))
                .ask(&StageArtifact { payload: StagePayload::Bytes(png) }, &DeskStageMedia::Prompt)?;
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
    pub fn on_media_staged(&mut self, answered: &Answered<Staged>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let CapturePhase::Staging { user_message_id, mut requested } = mem::take(&mut self.link.capture_phase) else {
            return Ok(());
        };
        let staged_blob = match answered {
            Answered::Yes(Staged::Stored { reference, .. }) => reference.typed::<Blob>(),
            _ => None,
        };
        if let Some(data) = staged_blob {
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
    ///
    /// In sandbox mode (`Frame::Texture`), echoes locally in memory without mutating live `Journal` or `AcpSessions`.
    pub fn enqueue_request(&mut self, requested: DeskRequested, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return self.submit_sandbox_prompt(&requested, turn);
        }
        self.link.auth_notice_shown = false;
        self.enqueue_journal_event(PendingJournalEvent::Requested(requested), turn)
    }

    /// Enqueues a [`SessionCancelled`] event onto [`Desk`]'s journal append lane.
    fn enqueue_cancel(&mut self, cancelled: SessionCancelled, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.enqueue_journal_event(PendingJournalEvent::Cancelled(cancelled), turn)
    }

    /// Pushes `event` onto the sequential journal append lane and kicks off `GetHead` when idle.
    fn enqueue_journal_event(&mut self, event: PendingJournalEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.link.pending.push(event);
        if self.link.append_phase == AppendPhase::Idle {
            self.link.append_phase = AppendPhase::ReadingHead;
            turn.to(path::<Journal>(())).ask(&GetHead, &DeskHead)?;
        }

        Ok(())
    }

    /// Cancels the active agent turn by appending [`SessionCancelled`] for the followed session and settling cleanly
    /// while keeping queued outbound messages intact.
    pub fn stop_active_turn(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cancel_active_turn_with_reason("stopped by user", true, turn)
    }

    /// Interrupts the active agent turn so a queued message can be dispatched immediately on a fresh session.
    pub fn interrupt_active_turn(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cancel_active_turn_with_reason("interrupted by user", false, turn)
    }

    fn cancel_active_turn_with_reason(
        &mut self,
        reason: &'static str,
        post_notice: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let now_seconds = turn.wall_time().secs();
        self.wall_now_secs = now_seconds;
        if !matches!(self.link.capture_phase, CapturePhase::Idle) {
            self.link.capture_phase = CapturePhase::Idle;
            self.clear_submitted_markup();
        }
        self.link.pending.retain(|event| matches!(event, PendingJournalEvent::Cancelled(_)));

        let was_running = self.is_active_chat_running();
        match self.active_agent {
            super::desk_state::ActiveAgent::Agent(agent_id) => {
                self.send_stage_command(
                    &StageBusCommand::Agent(aethereal_bloomery_stage::StageAgentAction::Stop { agent_id }),
                    turn,
                )?;
            }
            super::desk_state::ActiveAgent::Main | super::desk_state::ActiveAgent::Draft(_) => {
                let session_to_cancel = if let SessionLink::Following { sessions, id } = &mut self.link.session {
                    sessions.life = DeskLife::Ended;
                    Some(id.clone())
                } else {
                    None
                };
                if !self.is_sandbox() {
                    if let Some(session) = session_to_cancel {
                        self.enqueue_cancel(SessionCancelled { session, reason: Str::from_static(reason) }, turn)?;
                    }
                }
            }
        }

        if was_running {
            if post_notice {
                self.thread.notice(Str::from_static("*Stopped by user.*"), now_seconds);
            }
            self.end_turn(Str::empty(), now_seconds);
        }

        Ok(())
    }

    /// Handles `Journal::GetHead` reply: stages and appends the front queued journal event.
    pub fn on_head_is(&mut self, answered: &Answered<HeadIs>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            self.link.append_phase = AppendPhase::Idle;
            self.link.pending.clear();
            return Ok(());
        };
        self.send_front_append(*head, turn)
    }

    /// Handles `Journal::Append` reply: retries on `HeadMoved`, advances the queue on `Committed`.
    pub fn on_appended(&mut self, answered: &Answered<Appended>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    /// Encodes the front queued journal event into a `Batch` and asks `Journal` to append it at `expect_head`.
    fn send_front_append(&mut self, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(pending) = self.link.pending.first() else {
            self.link.append_phase = AppendPhase::Idle;
            return Ok(());
        };
        let mut batch = Batch::new();
        let encoded_event = match pending {
            PendingJournalEvent::Requested(requested) => batch.event(requested, Cause::Seed),
            PendingJournalEvent::Cancelled(cancelled) => batch.event(cancelled, Cause::Seed),
        };
        if let Err(error) = encoded_event {
            turn.log(Level::Error, format_args!("desk journal event encode failed: {error}"));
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
    pub fn request_session(&mut self, turn: &mut Turn<'_, Self>) -> Result<Result<DeskSession, IdError>, Fault> {
        let session = self.link.session.next_request(&self.id);
        if self.is_sandbox() {
            return Ok(Ok(session));
        }
        let id = match session.id() {
            Ok(id) => id,
            Err(refused) => return Ok(Err(refused)),
        };
        self.follow(DeskSessions { last: session.clone(), life: DeskLife::Live }, id, turn)?;

        Ok(Ok(session))
    }

    /// Pushes an explicit user-selected effort level to `AcpSessions` for the desk's session.
    pub fn push_effort_level(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.push_session_config(turn)
    }

    /// Pushes the active model and reasoning effort configuration to `AcpSessions` for Main's session.
    pub fn push_session_config(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let session = match &self.link.session {
            SessionLink::Following { id, .. } => id.clone(),
            SessionLink::Asking | SessionLink::Unopened => {
                let Ok(id) = self.link.session.next_request(&self.id).id() else {
                    return Ok(());
                };
                id
            }
        };
        let level_wire = Str::from_static(self.effort.thought_level_value());
        turn.to(path::<AcpSessions>(())).send(&SetThoughtLevel { session: session.clone(), level: level_wire })?;
        if let Some(level) = ThoughtLevel::parse(self.effort.thought_level_value()) {
            turn.to(path::<AcpSessions>(()))
                .send(&SetSessionConfig { session: session.clone(), config: SessionConfig::ThoughtLevel(level) })?;
        }
        if let Some(raw_model) = self.selected_model.as_str() {
            if let Ok(model_id) = ModelId::parse(raw_model) {
                turn.to(path::<AcpSessions>(()))
                    .send(&SetSessionConfig { session, config: SessionConfig::Model(model_id) })?;
            }
        }
        Ok(())
    }

    /// Marks Main's active desk session ended so the next turn opens a fresh generation (used by `/compact`).
    pub fn mark_main_session_ended(&mut self) {
        if let SessionLink::Following { sessions, .. } = &mut self.link.session {
            sessions.life = DeskLife::Ended;
        }
    }

    /// Sends [`HibernateSession`] for Main's current session so its idle ACP subprocess stops cleanly.
    pub fn hibernate_main_session(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if let SessionLink::Following { id, .. } = &self.link.session {
            turn.to(path::<AcpSessions>(())).send(&HibernateSession { session: id.clone() })?;
        }
        Ok(())
    }

    /// Follows `sessions`' latest, `id`, subscribing to its stream, unless the desk follows it already.
    fn follow(&mut self, sessions: DeskSessions, id: SessionId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.link.session.follows(&id) {
            return Ok(());
        }
        let listener = turn.me().protocol::<AcpStreamEvents>();
        if let SessionLink::Following { id: prev, .. } = &self.link.session {
            turn.to(path::<AcpSessions>(())).send(&UnsubscribeStream { session: prev.clone(), listener })?;
        }
        turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: id.clone(), listener })?;
        self.link.session = SessionLink::Following { sessions, id };
        self.link.settled_turns = 0;

        Ok(())
    }

    /// Re-subscribes to Main's desk session and refreshes its transcript when switching back from another agent.
    pub fn resubscribe_main_session(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if let SessionLink::Following { id, .. } = &self.link.session {
            let listener = turn.me().protocol::<AcpStreamEvents>();
            turn.to(path::<AcpSessions>(())).send(&SubscribeStream { session: id.clone(), listener })?;
        }
        self.query_genesis(turn)
    }

    /// Handles `Journal`'s `Advanced` notification by refreshing [`GenesisView`], coalescing bursts while one query
    /// is already in flight.
    pub fn on_journal_advanced(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.query_genesis(turn)
    }

    /// Asks `Reactors` for the desk's latest [`GenesisSnapshot`], coalescing overlapping requests.
    fn query_genesis(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.runtime_sync.genesis_in_flight {
            self.runtime_sync.genesis_dirty = true;
            return Ok(());
        }
        if let Some(query) = Self::put_encoded(&GenesisQuery::ForDesk(self.id.clone()), turn) {
            self.runtime_sync.genesis_in_flight = true;
            turn.to(path::<Reactors>(())).ask(&QueryView { view: GenesisView::NAME, query }, &DeskQuery::Genesis)?;
        }

        Ok(())
    }

    /// Handles `Reactors::QueryView` answers for [`GenesisView`] and [`SessionView`].
    pub fn on_view_queried(
        &mut self,
        answered: Answered<ViewQueried>,
        querying: DeskQuery,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if querying == DeskQuery::Genesis {
            self.runtime_sync.genesis_in_flight = false;
        }
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = answered else {
            match querying {
                DeskQuery::Genesis => {
                    if self.link.session == SessionLink::Asking {
                        self.link.session = SessionLink::Unopened;
                    }
                    if self.runtime_sync.genesis_dirty {
                        self.runtime_sync.genesis_dirty = false;
                        self.query_genesis(turn)?;
                    }
                }
                DeskQuery::Session { session } => {
                    let matches_main = self.active_agent.is_main() && self.link.session.follows(&session);
                    let matches_agent = !self.active_agent.is_main() && self.followed_agent_session.matches(&session);
                    if (matches_main || matches_agent) && self.is_waiting() {
                        let reason = match &answered {
                            Answered::Yes(ViewQueried::Faulted) => Str::from_static(
                                "Session view faulted in journal — restart Bloomery to refresh active reactors.",
                            ),
                            Answered::Yes(ViewQueried::NotDeployed) => {
                                Str::from_static("Session view is not deployed yet.")
                            }
                            Answered::Yes(ViewQueried::Fault { detail }) => {
                                let msg = turn.read_utf8(detail);
                                text!("Session view query faulted: {msg}")
                            }
                            _ => Str::from_static("Session view did not answer."),
                        };
                        let now_seconds = turn.wall_time().millis() / 1000;
                        self.agent_notice = AgentConnectionNotice::Detached { reason: reason.clone() };
                        self.thread.notice(text!("**Session error:** {reason}"), now_seconds);
                        self.end_turn(Str::empty(), now_seconds);
                    }
                }
                DeskQuery::AgentDetail { .. } | DeskQuery::Branches => {}
            }
            return Ok(());
        };
        let bytes = turn.read(&payload);

        match querying {
            DeskQuery::Genesis => {
                if let Ok(snapshot) = from_bytes::<GenesisSnapshot>(bytes, &mut Budget::new(1 << 20)) {
                    self.apply_genesis_snapshot(snapshot, turn)?;
                }
                if self.runtime_sync.genesis_dirty {
                    self.runtime_sync.genesis_dirty = false;
                    self.query_genesis(turn)?;
                }
            }
            DeskQuery::Session { session } => {
                let Ok(answer) = from_bytes::<SessionAnswer>(bytes, &mut Budget::new(1 << 22)) else {
                    return Ok(());
                };
                let matches_main = self.active_agent.is_main() && self.link.session.follows(&session);
                let matches_agent = !self.active_agent.is_main() && self.followed_agent_session.matches(&session);
                if matches_main || matches_agent {
                    if let SessionAnswer::Session(state) = answer {
                        self.apply_session_state(&state, turn)?;
                    }
                }
            }
            DeskQuery::AgentDetail { agent_id, for_stage } => {
                let Ok(answer) = from_bytes::<AgentAnswer>(bytes, &mut Budget::new(1 << 22)) else {
                    return Ok(());
                };
                if let AgentAnswer::Detail(Some(detail)) = answer {
                    self.apply_agent_detail(agent_id, for_stage, &detail, turn)?;
                }
            }
            DeskQuery::Branches => {
                let Ok(snapshot) = from_bytes::<BranchSnapshot>(bytes, &mut Budget::new(1 << 20)) else {
                    self.file_status = Str::from_static("Could not decode branches");
                    return Ok(());
                };
                self.file_branches =
                    snapshot.heads.iter().map(|head| (Str::copy_str(head.head.as_str()), head.tree)).collect();
                let head = snapshot
                    .heads
                    .iter()
                    .find(|item| item.head.as_str() == self.file_branch.as_str())
                    .or_else(|| snapshot.get(DEPLOYED_SOURCE.symbol()))
                    .or_else(|| snapshot.get(MAIN_SOURCE.symbol()))
                    .or_else(|| snapshot.heads.first());
                let Some(head) = head else {
                    self.file_status = Str::from_static("No source branches found");
                    return Ok(());
                };
                self.file_branch = Str::copy_str(head.head.as_str());
                self.file_dir_stack.clear();
                self.request_branch_index(head.tree, turn)?;
                self.request_tree_artifact(Str::from_static("root"), head.tree, true, turn)?;
            }
        }

        Ok(())
    }

    /// Queries [`BranchView`] to load the root workspace tree into the Drawer File Viewer.
    pub fn request_file_browser_root(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_status = Str::from_static("Loading workspace tree…");
        if let Some(query) = Self::put_encoded(&BranchQuery::All, turn) {
            turn.to(path::<Reactors>(())).ask(&QueryView { view: BranchView::NAME, query }, &DeskQuery::Branches)?;
        }
        Ok(())
    }

    /// Starts a bounded recursive Merkle walk of `branch_root` so branch-wide file search resolves nested paths.
    pub fn request_branch_index(&mut self, branch_root: Ref<Tree>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_branch_index.clear();
        self.file_index_root = FileIndexRoot::Indexing(branch_root);
        self.file_index_dirs_visited = 0;
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: branch_root.digest() },
            &DeskArtifactRead::IndexTree { branch_root, prefix: Str::empty() },
        )?;
        Ok(())
    }

    /// Reads one directory [`Tree`] artifact from `Journal` for the Drawer File Viewer.
    pub fn request_tree_artifact(
        &mut self,
        label: Str,
        tree: Ref<Tree>,
        push_stack: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.file_status = text!("Reading {label}…");
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: tree.digest() }, &DeskArtifactRead::Tree { label, tree, push_stack })?;
        Ok(())
    }

    /// Reads one file [`Blob`] artifact from `Journal` for the Drawer File Viewer.
    pub fn request_file_artifact(
        &mut self,
        file_path: Str,
        blob: Ref<Blob>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let short_name = file_path.rsplit_once('/').map_or(file_path.as_str(), |(_, name)| name);
        self.file_status = text!("Opening {short_name}…");
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: blob.digest() }, &DeskArtifactRead::File { path: file_path })?;
        Ok(())
    }

    /// Handles `Journal::ReadArtifact` responses for the Drawer File Viewer.
    pub fn on_artifact_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        reading: DeskArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) {
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
            self.file_status = Str::from_static("Artifact unavailable");
            return;
        };
        let bytes = turn.read(&payload);
        match reading {
            DeskArtifactRead::Tree { label, tree, push_stack } => {
                let Ok(dir) = from_bytes::<Tree>(bytes, &mut Budget::new(1 << 21)) else {
                    self.file_status = Str::from_static("Could not decode directory");
                    return;
                };
                if push_stack {
                    self.file_dir_stack.push((label, tree));
                }
                let mut dirs = Vec::new();
                let mut files = Vec::new();
                for (name, node) in dir.entries {
                    let name_str = Str::copy_str(name.as_str());
                    match node {
                        Node::Directory(sub) => dirs.push((name_str, sub)),
                        Node::File(blob) | Node::Executable(blob) => files.push((name_str, blob)),
                        Node::Symlink(_) => {}
                    }
                }
                let mut entries = Vec::with_capacity(dirs.len() + files.len());
                let mut idx = 0_u64;
                for (name, sub) in dirs {
                    entries.push(FileEntry {
                        index: idx,
                        name,
                        kind_label: Str::from_static("DIR"),
                        is_dir: true,
                        tree: Some(sub),
                        blob: None,
                    });
                    idx += 1;
                }
                for (name, blob) in files {
                    let ext = file_kind_badge_label(name.as_str());
                    entries.push(FileEntry {
                        index: idx,
                        name,
                        kind_label: Str::from_static(ext),
                        is_dir: false,
                        tree: None,
                        blob: Some(blob),
                    });
                    idx += 1;
                }
                self.file_status = text!("{} items", entries.len());
                self.file_entries = entries;
            }
            DeskArtifactRead::IndexTree { branch_root, prefix } => {
                if let Ok(dir) = from_bytes::<Tree>(bytes, &mut Budget::new(1 << 21)) {
                    self.index_branch_tree_artifact(branch_root, &prefix, dir, turn);
                }
            }
            DeskArtifactRead::File { path: file_path } => {
                let Ok(blob) = from_bytes::<Blob>(bytes, &mut Budget::new(1 << 22)) else {
                    self.file_status = Str::from_static("Could not decode file blob");
                    return;
                };
                if let Ok(text_body) = str::from_utf8(&blob.0) {
                    let max_lines = 400_usize;
                    let total_lines = text_body.lines().count();
                    let mut lines: Vec<Str> = text_body.lines().take(max_lines).map(Str::copy_str).collect();
                    if total_lines > max_lines {
                        lines.push(text!("… ({} more lines truncated)", total_lines - max_lines));
                    }
                    self.file_open = OpenFile::Open(file_path);
                    self.file_open_lines = lines;
                    self.refresh_file_view_cache();
                    self.file_status = text!("{total_lines} lines · {} B", blob.0.len());
                } else {
                    self.file_open = OpenFile::Open(file_path);
                    self.file_open_lines = vec![text!("<binary file · {} bytes>", blob.0.len())];
                    self.refresh_file_view_cache();
                    self.file_status = text!("Binary · {} B", blob.0.len());
                }
                let _ = self.set_active_lens(StageLens::File, turn);
                let _ = self.sync_stage_rect(turn);
            }
        }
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
        if !self.active_agent.is_main() {
            return Ok(());
        }
        let SessionLink::Following { id, .. } = &self.link.session else {
            return Ok(());
        };
        let session = id.clone();

        if let Some(query) = Self::put_encoded(&SessionQuery::BySession(session.clone()), turn) {
            turn.to(path::<Reactors>(()))
                .ask(&QueryView { view: SessionView::NAME, query }, &DeskQuery::Session { session })?;
        }

        Ok(())
    }

    /// Synchronizes folded [`SessionState`] into [`Desk`]'s visible chat turns and waiting state.
    fn apply_session_state(&mut self, state: &SessionState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_seconds = turn.wall_time().secs();
        let history = state.messages();
        let status = state.status();
        let turns = state.turns_completed();
        if let SessionLink::Following { sessions, .. } = &mut self.link.session {
            if matches!(status, SessionStatus::Cancelled { .. } | SessionStatus::Faulted { .. }) {
                sessions.life = DeskLife::Ended;
            }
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
            return Ok(());
        }

        if matches!(status, SessionStatus::Idle) && turns > self.link.settled_turns {
            let replied = history.last().is_some_and(|message| message.role == Role::Assistant);
            let committed = if replied {
                state.last_text()
            } else {
                Str::empty()
            };
            self.link.settled_turns = turns;
            self.agent_notice = AgentConnectionNotice::Healthy;
            self.end_turn(committed, now_seconds);
            self.flush_pending_agent_config(turn)?;
            self.dispatch_next_queued(turn)?;
            return Ok(());
        }

        if self.state.waits() {
            match status {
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

        Ok(())
    }

    /// Ends the turn being worked on, the agent's whole reply `committed`.
    pub fn end_turn(&mut self, committed: Str, now_seconds: u64) {
        self.thread.end_turn(committed, self.moment(now_seconds));
        self.state.settle();
    }

    /// `now_seconds` on the wall clock, beside the desk's own clock as the latest `Tick` set it.
    const fn moment(&self, now_seconds: u64) -> Moment {
        Moment { wall_seconds: now_seconds, nanos: self.now_nanos }
    }

    /// Handles a live [`AcpStreamEvent`] streamed from `AcpSessions` outside the journal.
    pub fn on_stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) {
        let matches_main = self.active_agent.is_main() && self.link.session.follows(&event.session);
        let matches_agent = !self.active_agent.is_main() && self.followed_agent_session.matches(&event.session);
        if !matches_main && !matches_agent {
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
                self.agent_notice = AgentConnectionNotice::AuthRequired { detail: detail.clone() };
                self.thread.notice(format_auth_notice(&methods, detail.as_str()), now_seconds);
                self.end_turn(Str::empty(), now_seconds);
            }
            StreamEvent::SessionConnected { profile, models, .. } => {
                self.agent_notice = AgentConnectionNotice::Healthy;
                self.session_capabilities.profile = Str::copy_str(profile.as_str());
                if let ReportedModels::Known { current, available } = models {
                    let current_str = Str::copy_str(current.as_str());
                    self.session_capabilities.current_model = SessionModelChoice::Explicit(current_str);
                    self.session_capabilities.available_models =
                        available.into_iter().map(|model| Str::copy_str(model.as_str())).collect();
                }
            }
            StreamEvent::SessionHibernated => {
                self.agent_notice = AgentConnectionNotice::Hibernated;
            }
            StreamEvent::SessionDetached { detail, .. } => {
                let note = if detail.is_empty() {
                    Str::from_static(
                        "**Session detached** — provider no longer lists this session. Start a new chat to continue.",
                    )
                } else {
                    text!("**Session detached:** {detail}")
                };
                self.agent_notice = AgentConnectionNotice::Detached { reason: detail };
                self.thread.notice(note, now_seconds);
                self.end_turn(Str::empty(), now_seconds);
            }
            StreamEvent::ProviderUnavailable { profile, detail } => {
                let note = if detail.is_empty() {
                    text!("**Provider `{profile}` unavailable** — check that the CLI is installed and on `PATH`.")
                } else {
                    text!("**Provider `{profile}` unavailable:** {detail}")
                };
                self.agent_notice = AgentConnectionNotice::ProviderUnavailable { detail };
                self.thread.notice(note, now_seconds);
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

impl Desk {
    /// Sends a [`StageBusCommand`] to live [`StageBus`], or applies it purely locally in sandbox mode.
    pub fn send_stage_command(&mut self, command: &StageBusCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            self.apply_sandbox_stage_command(command);
            return Ok(());
        }
        turn.to(path::<StageBus>(())).send(command)?;
        Ok(())
    }

    /// Broadcasts the active Sumi Dark / Washi Light theme flag to [`StageBus`] so `VoidBackdrop` switches immediately.
    pub fn sync_theme_to_stage_bus(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_dark = self.theme.is_dark();
        self.send_stage_command(&StageBusCommand::SetThemeDark(is_dark), turn)
    }

    /// Sets the active stage's pause/input-gate state via [`StageBus`].
    pub fn set_stage_paused(&mut self, paused: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let active = Str::copy_str(self.active_stage_id());
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.paused = paused;
        }
        self.send_stage_command(&StageBusCommand::SetPaused(paused), turn)
    }

    /// Synchronizes the logical-pixel [`StageRect`] with [`StageBus`] whenever framing state or viewport size changes.
    pub fn sync_stage_rect(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let next = self.computed_stage_rect();
        if self.stage_rect_sync.matches_rect(next) {
            return Ok(());
        }
        self.stage_rect_sync = StageRectSync::from_rect(next);
        self.send_stage_command(&StageBusCommand::SetStageRect(next), turn)
    }

    pub fn put_encoded<T: Plain>(value: &T, turn: &mut Turn<'_, Self>) -> Option<Bytes> {
        let encoded = to_bytes(value).ok()?;
        turn.put(encoded).ok()
    }
}

/// Short monospace file-kind badge shown beside each entry in the Drawer File Viewer.
fn file_kind_badge_label(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    match ext {
        "rs" => "RS",
        "toml" => "TOML",
        "md" => "MD",
        "json" => "JSON",
        "svg" => "SVG",
        "wgsl" => "WGSL",
        "sh" => "SH",
        "txt" => "TXT",
        _ => "FILE",
    }
}

const MAX_INDEXED_FILES: usize = 8192;
const MAX_INDEXED_DIRS: u32 = 2048;
const INDEX_BIT: u64 = 1_u64 << 63;

impl Desk {
    fn index_branch_tree_artifact(
        &mut self,
        branch_root: Ref<Tree>,
        prefix: &Str,
        dir: Tree,
        turn: &mut Turn<'_, Self>,
    ) {
        if !self.file_index_root.matches(branch_root) {
            return;
        }
        for (name, node) in dir.entries {
            let rel_path = if prefix.is_empty() {
                Str::copy_str(name.as_str())
            } else {
                text!("{}/{}", prefix.as_str(), name.as_str())
            };
            match node {
                Node::Directory(sub) => {
                    let ignored = matches!(name.as_str(), ".git" | "target" | "node_modules");
                    if !ignored && self.file_index_dirs_visited < MAX_INDEXED_DIRS {
                        self.file_index_dirs_visited = self.file_index_dirs_visited.saturating_add(1);
                        let _ = turn.to(path::<Journal>(())).ask(
                            &ReadArtifact { digest: sub.digest() },
                            &DeskArtifactRead::IndexTree { branch_root, prefix: rel_path },
                        );
                    }
                }
                Node::File(blob) | Node::Executable(blob) => {
                    if self.file_branch_index.len() < MAX_INDEXED_FILES {
                        let idx = INDEX_BIT | (self.file_branch_index.len() as u64);
                        let ext = file_kind_badge_label(rel_path.as_str());
                        self.file_branch_index.push(FileEntry {
                            index: idx,
                            name: rel_path,
                            kind_label: Str::from_static(ext),
                            is_dir: false,
                            tree: None,
                            blob: Some(blob),
                        });
                    }
                }
                Node::Symlink(_) => {}
            }
        }
    }
}
