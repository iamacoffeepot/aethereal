//! Prompt submission, queued message dispatch, and attachment chip handlers for [`Desk`].

use crate::Desk;
use crate::items::{
    CHIP_PAYLOAD_MASK, DrawerTab, PIN_CHIP_TAG, REC_CHIP_TAG, STROKE_CHIP_TAG, strip_one_token_from_draft,
    strip_token_from_draft,
};
use crate::outgoing::Markup;
use aethereal_actor::{Fault, Turn};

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
        self.send(queued, Markup::Taken, turn)?;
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
        let running = self.is_active_chat_running();
        if running && !self.ready_to_send() {
            self.stop_active_turn(turn)?;
            self.focus_line();
            return Ok(());
        }
        // A slash command acts on the desk or the agent itself, so it runs now whether or not a turn does.
        if self.try_accept_slash_palette_on_enter() {
            return Ok(());
        }
        if self.try_local_slash_command(turn)? {
            return self.sync_chat_clock_timer(turn);
        }
        if self.active_agent.is_none() {
            self.ensure_draft_for_immediate_send();
        }
        if !self.ready_to_send() {
            return Ok(());
        }

        let message = self.take_outgoing();
        if running {
            self.queue_outgoing(message, turn)
        } else {
            self.send(message, Markup::OnScreen, turn)
        }
    }
}
