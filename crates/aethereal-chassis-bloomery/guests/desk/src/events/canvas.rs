//! Stage step recording and markup canvas interaction handlers for [`Desk`].

use crate::Desk;
use crate::desk_state::PenPreview;
use crate::items::{RecordedSequence, RecordingSession};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::canvas::{StageCanvasAction, ToolMode};
use aethereal_bloomery_views::Stroke;
use aethereal_data::{Str, text};
use aethereal_ui::EventData;
use core::mem;

#[aethereal_ui::events]
impl Desk {
    pub fn toggle_step_recording(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.active_stage_supports_playback() {
            return Ok(());
        }
        if !self.recording.active {
            let id = self.next_recording_id;
            self.next_recording_id = self.next_recording_id.saturating_add(1);
            let stage = self.active_stage_id();
            self.recording = RecordingSession { active: true, id, stage, frames: Vec::new() };
            turn.subscribe::<Tick>();
            return Ok(());
        }
        if self.recording.frames.is_empty() {
            self.record_step_frame(Str::from_static("snapshot"), turn)?;
        }
        let completed = mem::take(&mut self.recording);
        self.recordings.push(RecordedSequence { id: completed.id, stage: completed.stage, frames: completed.frames });
        self.settle_focus();
        Ok(())
    }

    /// Handles typed stage click, pin, and stroke annotation actions raised by `MarkupCanvas`.
    pub fn on_stage_canvas(
        &mut self,
        turn: &mut Turn<'_, Self>,
        action: EventData<StageCanvasAction>,
    ) -> Result<(), Fault> {
        match action.0 {
            StageCanvasAction::StageClick => {
                self.close_popovers();
                let _ = self.ui.clear_focus();
                if self.active_stage_supports_playback() && self.active_stage_paused() {
                    self.set_stage_paused(false, turn)?;
                }
            }
            StageCanvasAction::Pin(pt) => {
                let pin_id = self.drop_spot(pt);
                self.maybe_probe_active_viewer_pin(pin_id, pt, turn)?;
                if self.recording.active {
                    let label = self.pins.last().map_or_else(|| Str::from_static("pin"), |h| h.pin.label.clone());
                    self.record_step_frame(text!("pin {label}"), turn)?;
                }
            }
            StageCanvasAction::StrokeDown(pt) => {
                self.pen_preview = match self.tool {
                    ToolMode::Pen => PenPreview::Drawing(Stroke::Pen { ink: self.ink, points: vec![pt] }),
                    ToolMode::Arrow => PenPreview::Drawing(Stroke::Arrow { ink: self.ink, start: pt, end: pt }),
                    ToolMode::Box => PenPreview::Drawing(Stroke::Box { ink: self.ink, start: pt, end: pt }),
                    ToolMode::None | ToolMode::Pick | ToolMode::Inspect => PenPreview::Idle,
                };
            }
            StageCanvasAction::StrokeMove(pt) => match &mut self.pen_preview {
                PenPreview::Drawing(Stroke::Pen { points, .. }) => points.push(pt),
                PenPreview::Drawing(Stroke::Arrow { end, .. } | Stroke::Box { end, .. }) => *end = pt,
                PenPreview::Idle => {}
            },
            StageCanvasAction::StrokeUp(pt) => {
                if let Some(mut done) = self.pen_preview.finish() {
                    let stroke_kind = match &mut done {
                        Stroke::Pen { points, .. } => {
                            points.push(pt);
                            "Pen"
                        }
                        Stroke::Arrow { end, .. } => {
                            *end = pt;
                            "Arrow"
                        }
                        Stroke::Box { end, .. } => {
                            *end = pt;
                            "Box"
                        }
                    };
                    self.strokes.push(done);
                    self.undone_strokes.clear();
                    self.drawer_cache.markup_history.push(crate::MarkupHistoryEntry::Stroke);
                    self.drawer_cache.markup_undone.clear();
                    if self.recording.active {
                        self.record_step_frame(text!("markup {stroke_kind}"), turn)?;
                    }
                }
            }
        }
        Ok(())
    }
}
