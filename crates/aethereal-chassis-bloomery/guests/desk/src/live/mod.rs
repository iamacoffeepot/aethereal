//! Live runtime wiring for [`Desk`]: appends [`DeskRequested`] and [`SessionCancelled`] into `Journal`, listens for
//! journal advances, queries [`GenesisView`] and [`SessionView`](aethereal_bloomery_llm::SessionView) through `Reactors`, subscribes to live
//! [`AcpStreamEvent`](aethereal_bloomery_acp::AcpStreamEvent)s from `AcpSessions`, and captures viewport/stage snapshots for annotated prompts and interactive
//! step-recording frames.
//!
//! When `Desk` runs inside a standalone UI test bench without `Journal`, `Reactors`, or `AcpSessions` mounted, every
//! unanswered ask degrades gracefully without faulting so pure UI tests keep working unchanged.

mod capture;
pub(crate) mod files;
mod journal;
mod session;
mod stream;

use crate::desk_state::StageRectSync;
use crate::{Desk, Moment};
use aethereal_actor::{Beginning, Bytes, Fault, Turn, path};
use aethereal_bloomery_acp::{AcpSessions, QueryProfileModels};
use aethereal_bloomery_journal::{Journal, Listen, Ref};
use aethereal_bloomery_llm::{AgentProfileName, MediaRef, SessionCancelled, SessionId};
use aethereal_bloomery_reactor::{QueryView, Reactors, View};
use aethereal_bloomery_stage::{
    AgentId, StageBus, StageBusCommand, StageRect, SubscribeColonyDirectives, SubscribeObserver,
};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{DeskId, DeskLife, DeskRequested, DeskSession, DeskSessions, GenesisQuery, GenesisView};
use aethereal_data::{Digest, Plain, Str, to_bytes};
use aethereal_render::Capture;
use aethereal_tools::{Sheets, Subscribe as SubscribeTools, ToolSpec as _, Tools};

/// Context kept while asking `Tools` to run `capture_frame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.tool_call")]
pub enum DeskToolCall {
    /// Annotated viewport PNG capture for a submitted prompt.
    Capture,
    /// Snapshot PNG capture for one interactive step-recording frame.
    RecordFrame { session_id: u64, frame_index: u32 },
    /// Listing mounted cross-branch Merkle links and their live freshness status for the active Files branch.
    ListLinks,
    /// Syncing a stale cross-branch link to its upstream head's current Merkle hash.
    SyncLink,
    /// Toggling `follow` mode on a mounted cross-branch link.
    ToggleLinkFollow,
    /// Computing a read-only unified diff of the inspected Files branch against `engine/main`.
    DiffBranch,
    /// Running host-accelerated project-wide `search_tree` against the active project branch root.
    SearchTree { generation: u64 },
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
    /// Querying [`SessionView`](aethereal_bloomery_llm::SessionView) for `session`'s folded state and conversation turns.
    Session { session: SessionId },
    /// Querying [`BranchView`](aethereal_bloomery_views::BranchView) to populate the generalized Drawer File Viewer.
    Branches,
    /// Querying `AgentView` for one agent's append-only timeline (dock or full-stage `StageLens::Agent`).
    AgentDetail { agent_id: AgentId, for_stage: bool },
}

/// Context kept while asking `AcpSessions` for one provider profile's live model catalog.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.model_query")]
pub struct DeskModelQuery {
    pub profile: Str,
}

/// Context kept while asking `StageBus` -> `QueueBridge` to load one omitted/truncated patch file's full diff.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.patch_file_diff")]
pub struct DeskPatchFileDiff {
    pub patch_id: u64,
    pub path: Str,
}

/// Context kept while asking `Journal` to read a Merkle tree directory or file blob for the Drawer File Viewer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.artifact_read")]
pub enum DeskArtifactRead {
    /// Reading a directory [`Tree`] artifact.
    Tree { label: Str, tree: Ref<Tree>, push_stack: bool },
    /// Reading one folder [`Tree`] artifact on demand when expanding a folder in the collapsible Tree view.
    TreeDir { branch_root: Ref<Tree>, dir_path: Str },
    /// Recursively indexing a branch [`Tree`] artifact for branch-wide file tree and filename search.
    IndexTree { branch_root: Ref<Tree>, prefix: Str },
    /// Reading a file [`Blob`](aethereal_bloomery_journal::Blob) artifact into an instanced file tab.
    File { path: Str, branch: Str, target_line: Option<u32> },
    /// Walking a Merkle [`Tree`] path segment-by-segment to open a project search match before indexing finishes.
    ResolveFilePath { full_path: Str, remaining: Str, branch: Str, target_line: Option<u32> },
    /// Peeking a candidate binary [`Blob`](aethereal_bloomery_journal::Blob) artifact for its framed / `Envelope` kind
    /// badge in the Files tree.
    PeekKind { digest: Digest },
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

/// Prompt payload held while an annotated viewport PNG is captured and staged before dispatch.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.pending_prompt_submission")]
pub enum PendingPromptSubmission {
    /// Legacy plain-Desk session prompt appended directly as [`DeskRequested`].
    Desk(DeskRequested),
    /// Active agent prompt dispatched via `StageAgentAction::Prompt`.
    Agent {
        agent_id: AgentId,
        content: Str,
        sources: Vec<aethereal_ui::SourceLocation>,
        media: Vec<MediaRef>,
        stroke_count: u32,
        pin_count: u32,
    },
    /// First prompt to a Draft agent tab dispatched via `StageAgentAction::Create`.
    Draft { draft_id: u64, title_prompt: Str, content: Str, media: Vec<MediaRef>, stroke_count: u32, pin_count: u32 },
    /// Queued message waiting for its annotated viewport screenshot to finish capturing and staging.
    Queued { queued_id: u64, dispatch_when_ready: bool, stroke_count: u32, pin_count: u32 },
}

impl PendingPromptSubmission {
    pub(super) const fn has_markup(&self) -> bool {
        match self {
            Self::Desk(requested) => !requested.strokes.is_empty() || !requested.pins.is_empty(),
            Self::Agent { stroke_count, pin_count, .. }
            | Self::Draft { stroke_count, pin_count, .. }
            | Self::Queued { stroke_count, pin_count, .. } => *stroke_count > 0 || *pin_count > 0,
        }
    }

    pub(super) const fn is_queued(&self) -> bool {
        matches!(self, Self::Queued { .. })
    }
}

/// Where [`Desk`]'s annotated-viewport screenshot capture pipeline stands.
#[derive(Debug, Clone, PartialEq, Default, Plain)]
#[kind(name = "bloomery.desk.capture_phase")]
pub enum CapturePhase {
    #[default]
    Idle,
    Capturing {
        user_message_id: u64,
        submission: PendingPromptSubmission,
    },
    Staging {
        user_message_id: u64,
        submission: PendingPromptSubmission,
    },
}

impl CapturePhase {
    pub(super) const fn is_idle_or_queued(&self) -> bool {
        match self {
            Self::Idle => true,
            Self::Capturing { submission, .. } | Self::Staging { submission, .. } => submission.is_queued(),
        }
    }

    pub(super) fn mark_queued_dispatch(&mut self, id: u64) -> bool {
        match self {
            Self::Capturing {
                submission: PendingPromptSubmission::Queued { queued_id, dispatch_when_ready, .. },
                ..
            }
            | Self::Staging {
                submission: PendingPromptSubmission::Queued { queued_id, dispatch_when_ready, .. },
                ..
            } if *queued_id == id => {
                *dispatch_when_ready = true;
                true
            }
            _ => false,
        }
    }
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

    /// Marks an in-flight queued screenshot capture for `id` so it dispatches immediately once staged.
    pub fn mark_queued_capture_dispatch(&mut self, id: u64) -> bool {
        self.capture_phase.mark_queued_dispatch(id)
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
        turn.to(path::<StageBus>(())).send(&SubscribeColonyDirectives)?;
        turn.to(path::<StageBus>(())).send(&StageBusCommand::SetStageRect(initial_stage_rect))?;
        turn.to(path::<StageBus>(())).send(&StageBusCommand::SetPaused(false))?;
        turn.to(path::<StageBus>(())).send(&StageBusCommand::SetThemeDark(theme_dark))?;
        if let Ok(query_bytes) = to_bytes(&GenesisQuery::ForDesk(desk.clone())) {
            if let Ok(query) = turn.put(query_bytes) {
                turn.to(path::<Reactors>(()))
                    .ask(&QueryView { view: GenesisView::NAME, query }, &DeskQuery::Genesis)?;
            }
        }
        if let Ok(profile) = AgentProfileName::parse("agy") {
            turn.to(path::<AcpSessions>(()))
                .ask(&QueryProfileModels { profile }, &DeskModelQuery { profile: Str::from_static("agy") })?;
        }

        Ok(())
    }

    /// Records the latest `Tools` sheets so [`Desk`] knows whether `capture_frame` is offered and its revision.
    pub fn on_tools_sheets(&mut self, sheets: &Sheets) {
        self.link.tools_revision = sheets.revision;
        self.link.has_capture_tool = sheets.tools.iter().any(|sheet| sheet.name.as_str() == Capture::NAME);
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

    /// Ends the turn being worked on, the agent's whole reply `committed`.
    pub fn end_turn(&mut self, committed: Str, now_seconds: u64) {
        self.thread.end_turn(committed, self.moment(now_seconds));
        if matches!(self.drawer_cache.active_thread_sync.stream, crate::agents::ThreadStreamCompleteness::Streaming) {
            self.drawer_cache.active_thread_sync.stream = crate::agents::ThreadStreamCompleteness::Complete;
        }
        self.state.settle();
    }

    /// `now_seconds` on the wall clock, beside the desk's own clock as the latest `Tick` set it.
    const fn moment(&self, now_seconds: u64) -> Moment {
        Moment { wall_seconds: now_seconds, nanos: self.now_nanos }
    }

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
        if !self.active_stage_supports_playback() {
            return Ok(());
        }
        if let crate::items::StageLens::StageTab(tab_id) = self.active_lens {
            if let Some(tab) = self.stage_hub.viewer.open_stages.iter_mut().find(|item| item.tab_id == tab_id) {
                tab.paused = paused;
            }
            return self.send_stage_command(
                &StageBusCommand::Viewer(aethereal_bloomery_stage::StageViewerAction::PlaybackStageTab {
                    pane: aethereal_bloomery_stage::PaneId::PRIMARY,
                    tab_id,
                    playback: aethereal_bloomery_stage::StagePlayback::SetPaused(paused),
                }),
                turn,
            );
        }
        let active = self.active_stage_id();
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.paused = paused;
        }
        self.send_stage_command(&StageBusCommand::SetPaused(paused), turn)
    }

    /// Notifies [`StageBus`] when an opaque center-stage overlay covers or reveals the back-layer void backdrop.
    pub fn sync_backdrop_visibility(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let visible = !self.has_stage_well_overlay() && !self.is_standalone_stage_tab_active();
        if self.backdrop_visible == visible {
            return Ok(());
        }
        self.backdrop_visible = visible;
        self.send_stage_command(&StageBusCommand::SetBackdropVisible(visible), turn)
    }

    /// Synchronizes the logical-pixel [`StageRect`] with [`StageBus`] whenever framing state or viewport size changes.
    pub fn sync_stage_rect(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sync_backdrop_visibility(turn)?;
        self.sync_chat_clock_timer(turn)?;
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
