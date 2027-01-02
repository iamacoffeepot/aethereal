//! Viewport and step-recording screenshot capture pipeline for [`Desk`].

use super::{CapturePhase, DeskStageMedia, DeskToolCall, PendingPromptSubmission};
use crate::Desk;
use crate::outgoing::Markup;
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Blob, Journal, Stage as StageArtifact, StagePayload, Staged};
use aethereal_bloomery_llm::{MediaRef, MediaType};
use aethereal_bloomery_stage::StageAgentAction;
use aethereal_bloomery_views::format_attachment_badge;
use aethereal_data::Str;
use aethereal_render::{CAPTURE_WAIT_NANOS, Capture};
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};
use aethereal_window::WindowId;
use core::mem;

/// Maximum longer-side pixels requested when capturing an annotated viewport frame for the agent.
const CAPTURE_LONGEST_PIXELS: u32 = 1280;

/// Time `capture_frame` is given past its wait for a drawn frame to read back and encode PNG bytes.
const CAPTURE_ENCODE_NANOS: u64 = 4_000_000_000;

/// ADR-0041 deadline on `Desk`'s `capture_frame` tool ask.
const CAPTURE_TIMEOUT_NANOS: u64 = CAPTURE_WAIT_NANOS + CAPTURE_ENCODE_NANOS;

impl Desk {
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
    /// clears markup and dispatches `submission` directly.
    pub fn submit_or_capture(
        &mut self,
        user_message_id: u64,
        submission: PendingPromptSubmission,
        window: Option<WindowId>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if submission.has_markup() && self.link.has_capture_tool && !self.is_sandbox() {
            if let Some(window) = window {
                let capture = Capture { window, crop: None, longest: Some(CAPTURE_LONGEST_PIXELS) };
                if let Some(input) = Self::put_encoded(&capture, turn) {
                    self.flush_in_flight_capture(turn)?;
                    self.link.capture_phase = CapturePhase::Capturing { user_message_id, submission };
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
        self.dispatch_submission(submission, turn)
    }

    /// Handles `Tools::CallTool` reply for `capture_frame`: clears the viewport markup and stages the PNG blob in
    /// `Journal`, or degrades cleanly to dispatching without the captured screenshot.
    pub fn on_capture_called(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let CapturePhase::Capturing { user_message_id, submission } = mem::take(&mut self.link.capture_phase) else {
            return Ok(());
        };
        self.clear_submitted_markup();
        if let Answered::Yes(Called::Image { png, .. }) = answered {
            self.link.capture_phase = CapturePhase::Staging { user_message_id, submission };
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

        self.dispatch_submission(submission, turn)
    }

    /// Handles `Journal::Stage` reply for the captured PNG blob: attaches the [`MediaRef`] and dispatches the
    /// held submission.
    pub fn on_media_staged(&mut self, answered: &Answered<Staged>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let CapturePhase::Staging { user_message_id, mut submission } = mem::take(&mut self.link.capture_phase) else {
            return Ok(());
        };
        let staged_blob = match answered {
            Answered::Yes(Staged::Stored { reference, .. }) => reference.typed::<Blob>(),
            _ => None,
        };
        if let Some(data) = staged_blob {
            let media_ref = MediaRef { data, media_type: MediaType::ImagePng };
            match &mut submission {
                PendingPromptSubmission::Desk(requested) => {
                    requested.media.push(media_ref);
                    let badge =
                        format_attachment_badge(requested.strokes.len(), requested.pins.len(), requested.media.len());
                    self.sent_attachments = badge.clone();
                    self.thread.attach(user_message_id, badge);
                }
                PendingPromptSubmission::Agent { media, stroke_count, pin_count, .. }
                | PendingPromptSubmission::Draft { media, stroke_count, pin_count, .. } => {
                    media.push(media_ref);
                    let (strokes, pins) = marks(*stroke_count, *pin_count);
                    let badge = format_attachment_badge(strokes, pins, media.len());
                    self.sent_attachments = badge.clone();
                    self.thread.attach(user_message_id, badge);
                }
                PendingPromptSubmission::Queued { queued_id, stroke_count, pin_count, .. } => {
                    if let Some(queued) = self.queued_messages.iter_mut().find(|item| item.id == *queued_id) {
                        queued.media.push(media_ref);
                        let (strokes, pins) = marks(*stroke_count, *pin_count);
                        queued.attachments = format_attachment_badge(strokes, pins, queued.media.len());
                    }
                }
            }
        } else {
            turn.log(Level::Warn, format_args!("viewport screenshot staging failed: {answered:?}"));
        }

        self.dispatch_submission(submission, turn)
    }

    /// Dispatches one finalized [`PendingPromptSubmission`] to `Journal` or `StageBus`.
    pub fn dispatch_submission(
        &mut self,
        submission: PendingPromptSubmission,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match submission {
            PendingPromptSubmission::Desk(requested) => self.enqueue_request(requested, turn),
            PendingPromptSubmission::Agent { content, stroke_count, pin_count, .. } if self.is_sandbox() => {
                self.submit_sandbox_prompt(&content, marks(stroke_count, pin_count), turn)
            }
            PendingPromptSubmission::Agent { agent_id, content, sources, media, .. } => {
                self.presubscribe_agent_prompt_session(agent_id, turn)?;
                let action = StageAgentAction::Prompt { agent_id, content, media, sources };
                self.send_review_action(&aethereal_bloomery_stage::ReviewAction::Agent(action), turn)
            }
            PendingPromptSubmission::Draft { draft_id, title_prompt, content, media, stroke_count, pin_count } => {
                self.initialize_draft_on_first_send(draft_id, &title_prompt, &content, media, turn)?;
                if self.is_sandbox() {
                    return self.submit_sandbox_prompt(&content, marks(stroke_count, pin_count), turn);
                }

                Ok(())
            }
            PendingPromptSubmission::Queued { queued_id, dispatch_when_ready, .. } => {
                if dispatch_when_ready {
                    if let Some(pos) = self.queued_messages.iter().position(|item| item.id == queued_id) {
                        let queued = self.queued_messages.remove(pos);
                        self.send(queued, Markup::Taken, turn)?;
                    }
                }
                Ok(())
            }
        }
    }

    /// Dispatches any in-flight captured submission without the superseded screenshot if a newer capture begins.
    fn flush_in_flight_capture(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match mem::take(&mut self.link.capture_phase) {
            CapturePhase::Idle => Ok(()),
            CapturePhase::Capturing { submission, .. } | CapturePhase::Staging { submission, .. } => {
                self.dispatch_submission(submission, turn)
            }
        }
    }
}

/// A submission's counts of strokes and pins, as lengths.
fn marks(stroke_count: u32, pin_count: u32) -> (usize, usize) {
    let length = |count| usize::try_from(count).unwrap_or(usize::MAX);

    (length(stroke_count), length(pin_count))
}
