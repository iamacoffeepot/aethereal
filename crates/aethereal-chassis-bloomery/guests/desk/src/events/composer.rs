//! Prompt submission, queued message dispatch, and attachment chip handlers for [`Desk`].

use crate::Desk;
use crate::desk_state::ActiveAgent;
use crate::items::{
    CHIP_PAYLOAD_MASK, DrawerTab, PIN_CHIP_TAG, QueuedMessage, REC_CHIP_TAG, STROKE_CHIP_TAG,
    strip_one_token_from_draft, strip_token_from_draft,
};
use crate::live::PendingPromptSubmission;
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::canvas::ToolMode;
use aethereal_bloomery_desk_ui::state::Submission;
use aethereal_bloomery_llm::MediaRef;
use aethereal_bloomery_stage::AgentId;
use aethereal_bloomery_views::{DeskRequested, format_markup_prompt};
use aethereal_data::{Str, text};
use aethereal_ui::markdown::Document;

#[aethereal_ui::events]
impl Desk {
    pub fn send_queued_message_now(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(pos) = self.queued_messages.iter().position(|item| item.id == id) else {
            return Ok(());
        };
        if self.link.mark_queued_capture_dispatch(id) {
            if self.is_waiting() {
                self.interrupt_active_turn(turn)?;
            }
            self.focus_line();
            return Ok(());
        }
        let queued = self.queued_messages.remove(pos);
        if self.is_waiting() {
            self.interrupt_active_turn(turn)?;
        }
        self.dispatch_queued_message(queued, turn)?;
        self.focus_line();
        Ok(())
    }

    pub fn remove_attachment_chip(&mut self, encoded_id: u64) {
        let tag = encoded_id & !CHIP_PAYLOAD_MASK;
        let payload = encoded_id & CHIP_PAYLOAD_MASK;
        if tag == PIN_CHIP_TAG {
            if let Ok(pin_id) = u32::try_from(payload) {
                if let Some(pos) = self.pins.iter().position(|held| held.pin.id == pin_id) {
                    let removed = self.pins.remove(pos);
                    let still_has_label = self.pins.iter().any(|held| held.pin.label == removed.pin.label);
                    let cleaned = if still_has_label {
                        strip_one_token_from_draft(self.state.draft(), removed.pin.label.as_str())
                    } else {
                        strip_token_from_draft(self.state.draft(), removed.pin.label.as_str())
                    };
                    self.state.type_line(cleaned);
                    self.sync_draft_doc();
                }
            }
        } else if tag == STROKE_CHIP_TAG {
            if let Ok(index) = usize::try_from(payload) {
                if index < self.strokes.len() {
                    let _ = self.strokes.remove(index);
                }
            }
        } else if tag == REC_CHIP_TAG {
            self.recordings.retain(|seq| (seq.id & CHIP_PAYLOAD_MASK) != payload);
        }
        self.settle_focus();
    }

    /// Clears all markup strokes, recordings, and pins while stripping every pin `:token:` cleanly from the draft.
    pub fn clear_markup(&mut self) {
        let mut cleaned = String::from(self.state.draft());
        for held in self.pins.drain(..) {
            cleaned = strip_token_from_draft(&cleaned, held.pin.label.as_str());
        }
        self.strokes.clear();
        self.undone_strokes.clear();
        self.drawer_cache.markup_history.clear();
        self.drawer_cache.markup_undone.clear();
        self.pen_preview.clear();
        self.recordings.clear();
        self.state.type_line(cleaned);
        self.sync_draft_doc();
        self.settle_focus();
    }

    /// Stops the active agent turn from the always-visible Stop button without discarding drafted composer text.
    pub fn stop_active_turn_clicked(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_active_chat_running() {
            self.stop_active_turn(turn)?;
        }
        self.focus_line();
        Ok(())
    }

    /// Opens a queued patch directly into Live Preview from an inline Chat card CTA.
    pub fn preview_chat_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.open_patch_stage(turn, id)?;
        Ok(())
    }

    /// Opens a queued patch in full-stage Review and highlights the Queue drawer from an inline Chat card CTA.
    pub fn review_chat_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Queue;
        self.queue_open = true;
        self.open_patch_stage(turn, id)
    }

    pub fn submitted(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_active_chat_running() {
            if !self.ready_to_send() {
                self.stop_active_turn(turn)?;
                self.focus_line();
                return Ok(());
            }
            let attachments = self.format_attachments();
            let text = self.compose_outbound_text();
            let strokes = self.strokes.clone();
            let pins = self.picked_pins();
            let pin_sources = self.picked_pin_sources();
            let pin_viewers = self.picked_pin_viewers();
            let media = self.collect_recording_media();
            let stroke_count = u32::try_from(strokes.len()).unwrap_or(u32::MAX);
            let pin_count = u32::try_from(pins.len()).unwrap_or(u32::MAX);
            let id = self.next_queued_message_id;
            self.next_queued_message_id = self.next_queued_message_id.saturating_add(1);
            self.queued_messages.push(QueuedMessage {
                id,
                text,
                attachments,
                strokes,
                pins,
                pin_sources,
                pin_viewers,
                media,
            });
            self.state.type_line(String::new());
            self.draft_doc = Document::default();
            self.tool = ToolMode::None;
            self.pen_preview.clear();
            let submission =
                PendingPromptSubmission::Queued { queued_id: id, dispatch_when_ready: false, stroke_count, pin_count };
            self.submit_or_capture(0, submission, self.window.id(), turn)?;
            return Ok(());
        }

        if self.try_accept_slash_palette_on_enter() {
            return Ok(());
        }

        if self.try_local_slash_command(turn)? {
            self.sync_chat_clock_timer(turn)?;
            return Ok(());
        }

        if self.active_agent.is_none() {
            self.ensure_draft_for_immediate_send();
        }

        let attachments = self.format_attachments();
        let recording_media = self.collect_recording_media();
        if (!self.state.has_draft() && self.has_attachments()) || !self.recordings.is_empty() {
            self.state.type_line(String::from(self.compose_outbound_text().as_str()));
        }
        let sent_text = Str::copy_str(self.state.draft().trim());
        if self.state.submit() == Submission::Asked {
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.draft_doc = Document::default();
            let user_id = self.thread.asked(sent_text.clone(), attachments.clone(), now_secs);
            self.sync_chat_clock_timer(turn)?;
            if let ActiveAgent::Draft(draft_id) = self.active_agent {
                return self.submit_to_draft(draft_id, user_id, &sent_text, attachments, recording_media, turn);
            }
            if let ActiveAgent::Agent(agent_id) = self.active_agent {
                return self.prompt_agent(agent_id, user_id, &sent_text, attachments, recording_media, turn);
            }
            let session = match self.request_session(turn)? {
                Ok(session) => session,
                Err(refused) => {
                    self.thread.notice(text!("**This desk cannot open a session:** {refused}"), now_secs);
                    self.state.settle();
                    self.sync_chat_clock_timer(turn)?;
                    return Ok(());
                }
            };
            let requested = DeskRequested {
                session,
                text: self.outbound_request_text(&sent_text),
                viewport: self.ui.logical_size(),
                strokes: self.strokes.clone(),
                pins: self.picked_pins(),
                media: recording_media,
                pin_sources: self.picked_pin_sources(),
                pin_viewers: self.picked_pin_viewers(),
            };
            self.chat_open = true;
            self.sent_attachments = attachments;
            self.tool = ToolMode::None;
            self.pen_preview.clear();
            turn.subscribe::<Tick>();
            self.submit_or_capture(user_id, PendingPromptSubmission::Desk(requested), self.window.id(), turn)?;
        }

        Ok(())
    }

    /// Sends the active agent what was typed, with viewport markup screenshots and recording media.
    fn prompt_agent(
        &mut self,
        agent_id: AgentId,
        user_id: u64,
        sent_text: &Str,
        attachments: Str,
        recording_media: Vec<MediaRef>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let pins = self.picked_pins();
        let pin_sources = self.picked_pin_sources();
        let pin_viewers = self.picked_pin_viewers();
        let strokes = self.strokes.clone();
        let sources = pin_sources
            .iter()
            .map(|entry| aethereal_ui::SourceLocation {
                file: entry.source.file.clone(),
                line: entry.source.line,
                style: entry.source.style.clone(),
            })
            .collect();
        let base_content = self.outbound_request_text(sent_text);
        let content = format_markup_prompt(
            &base_content,
            self.ui.logical_size(),
            &strokes,
            &pins,
            &pin_sources,
            &pin_viewers,
            &[],
        );
        self.chat_open = true;
        self.sent_attachments = attachments;
        self.tool = ToolMode::None;
        self.pen_preview.clear();
        if self.is_sandbox() {
            let requested = DeskRequested {
                session: aethereal_bloomery_views::DeskSession::first(self.id.clone()),
                text: base_content,
                viewport: self.ui.logical_size(),
                strokes,
                pins,
                media: recording_media,
                pin_sources,
                pin_viewers,
            };
            self.clear_submitted_markup();
            return self.submit_sandbox_prompt(&requested, turn);
        }
        let submission = PendingPromptSubmission::Agent {
            agent_id,
            content,
            sources,
            media: recording_media,
            stroke_count: u32::try_from(strokes.len()).unwrap_or(u32::MAX),
            pin_count: u32::try_from(pins.len()).unwrap_or(u32::MAX),
        };
        turn.subscribe::<Tick>();
        self.submit_or_capture(user_id, submission, self.window.id(), turn)
    }

    /// Forwards viewport markup screenshots and recording media while promoting a pending draft tab into a live agent.
    fn submit_to_draft(
        &mut self,
        draft_id: u64,
        user_id: u64,
        sent_text: &Str,
        attachments: Str,
        recording_media: Vec<MediaRef>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let pins = self.picked_pins();
        let pin_sources = self.picked_pin_sources();
        let pin_viewers = self.picked_pin_viewers();
        let strokes = self.strokes.clone();
        let base_content = self.outbound_request_text(sent_text);
        let content = format_markup_prompt(
            &base_content,
            self.ui.logical_size(),
            &strokes,
            &pins,
            &pin_sources,
            &pin_viewers,
            &[],
        );
        self.chat_open = true;
        self.sent_attachments = attachments;
        self.tool = ToolMode::None;
        self.pen_preview.clear();
        if self.is_sandbox() {
            let requested = DeskRequested {
                session: aethereal_bloomery_views::DeskSession::first(self.id.clone()),
                text: base_content,
                viewport: self.ui.logical_size(),
                strokes,
                pins,
                media: recording_media.clone(),
                pin_sources,
                pin_viewers,
            };
            self.clear_submitted_markup();
            self.initialize_draft_on_first_send(draft_id, sent_text, &content, recording_media, turn)?;
            return self.submit_sandbox_prompt(&requested, turn);
        }
        let submission = PendingPromptSubmission::Draft {
            draft_id,
            title_prompt: sent_text.clone(),
            content,
            media: recording_media,
            stroke_count: u32::try_from(strokes.len()).unwrap_or(u32::MAX),
            pin_count: u32::try_from(pins.len()).unwrap_or(u32::MAX),
        };
        turn.subscribe::<Tick>();
        self.submit_or_capture(user_id, submission, self.window.id(), turn)
    }
}
