//! Viewport and step-recording screenshot capture pipeline for [`Desk`].

use super::{CapturePhase, DeskStageMedia, DeskToolCall};
use crate::Desk;
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Blob, Journal, Stage as StageArtifact, StagePayload, Staged};
use aethereal_bloomery_llm::{MediaRef, MediaType};
use aethereal_bloomery_views::{DeskRequested, format_attachment_badge};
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
}
