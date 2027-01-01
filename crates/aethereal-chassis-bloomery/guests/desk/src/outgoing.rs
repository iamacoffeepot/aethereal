//! What the composer sends: every message goes out through [`Desk::send`], typed or queued, to whichever chat is open,
//! so what travels with one travels with all.

use crate::desk_state::ActiveAgent;
use crate::live::PendingPromptSubmission;
use crate::{Desk, QueuedMessage};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::canvas::ToolMode;
use aethereal_bloomery_stage::AgentId;
use aethereal_bloomery_views::{DeskRequested, format_markup_prompt};
use aethereal_data::{Str, text};
use aethereal_ui::SourceLocation;
use aethereal_ui::markdown::Document;

/// Where the markup of a message being sent is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Markup {
    /// Still drawn over the stage, so a picture of it is taken before it is cleared.
    OnScreen,
    /// Pictured and cleared when the message was queued: what is drawn now belongs to the next one.
    Taken,
}

impl QueuedMessage {
    /// How many strokes it has, and how many pins.
    fn marks(&self) -> (u32, u32) {
        let counted = |count| u32::try_from(count).unwrap_or(u32::MAX);

        (counted(self.strokes.len()), counted(self.pins.len()))
    }

    /// Where the source of each element it pins is written.
    fn sources(&self) -> Vec<SourceLocation> {
        let located = self.pin_sources.iter().map(|entry| &entry.source);

        located
            .map(|source| SourceLocation { file: source.file.clone(), line: source.line, style: source.style.clone() })
            .collect()
    }
}

impl Desk {
    /// Takes what the composer holds as one message, clearing its line. The markup stays drawn until the message is
    /// queued or sent.
    pub fn take_outgoing(&mut self) -> QueuedMessage {
        let id = self.next_queued_message_id;
        self.next_queued_message_id = self.next_queued_message_id.saturating_add(1);
        let message = QueuedMessage {
            id,
            text: self.compose_outbound_text(),
            attachments: self.format_attachments(),
            strokes: self.strokes.clone(),
            pins: self.picked_pins(),
            pin_sources: self.picked_pin_sources(),
            pin_viewers: self.picked_pin_viewers(),
            media: self.collect_recording_media(),
        };
        self.state.type_line(String::new());
        self.draft_doc = Document::default();
        self.tool = ToolMode::None;
        self.pen_preview.clear();

        message
    }

    /// Queues `message` behind the running turn, with a picture of its markup as it is drawn now.
    pub fn queue_outgoing(&mut self, message: QueuedMessage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (stroke_count, pin_count) = message.marks();
        let queued_id = message.id;
        self.queued_messages.push(message);
        let submission =
            PendingPromptSubmission::Queued { queued_id, dispatch_when_ready: false, stroke_count, pin_count };

        self.submit_or_capture(0, submission, self.window.id(), turn)
    }

    /// Sends the message at the front of the queue, if any, once an active turn settles.
    pub fn dispatch_next_queued(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(front) = self.queued_messages.first() else {
            return Ok(());
        };
        if self.link.mark_queued_capture_dispatch(front.id) {
            return Ok(());
        }
        let next = self.queued_messages.remove(0);

        self.send(next, Markup::Taken, turn)
    }

    /// Sends `message` to the open chat as its next turn, its markup where `markup` says.
    pub fn send(&mut self, message: QueuedMessage, markup: Markup, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_secs = turn.wall_time().secs();
        self.wall_now_secs = now_secs;
        self.state.begin_waiting(message.text.clone());
        let asked = self.thread.asked(message.text.clone(), message.attachments.clone(), now_secs);
        self.sync_chat_clock_timer(turn)?;
        self.chat_open = true;
        self.sent_attachments = message.attachments.clone();
        turn.subscribe::<Tick>();
        let submission = match self.active_agent {
            ActiveAgent::Draft(draft_id) => self.draft_submission(draft_id, message),
            ActiveAgent::Agent(agent_id) => self.agent_submission(agent_id, message),
            ActiveAgent::None | ActiveAgent::Main => match self.request_session(turn)? {
                Ok(session) => PendingPromptSubmission::Desk(DeskRequested {
                    session,
                    text: self.outbound_request_text(&message.text),
                    viewport: self.ui.logical_size(),
                    strokes: message.strokes,
                    pins: message.pins,
                    media: message.media,
                    pin_sources: message.pin_sources,
                    pin_viewers: message.pin_viewers,
                }),
                Err(refused) => {
                    self.thread.notice(text!("**This desk cannot open a session:** {refused}"), now_secs);
                    self.state.settle();
                    return self.sync_chat_clock_timer(turn);
                }
            },
        };

        match markup {
            Markup::OnScreen => self.submit_or_capture(asked, submission, self.window.id(), turn),
            Markup::Taken => self.dispatch_submission(submission, turn),
        }
    }

    /// `message` as the agent `agent_id`'s next prompt.
    fn agent_submission(&self, agent_id: AgentId, message: QueuedMessage) -> PendingPromptSubmission {
        let (stroke_count, pin_count) = message.marks();

        PendingPromptSubmission::Agent {
            agent_id,
            content: self.marked_up(&message),
            sources: message.sources(),
            media: message.media,
            stroke_count,
            pin_count,
        }
    }

    /// `message` as the first prompt of the agent the draft `draft_id` becomes.
    fn draft_submission(&self, draft_id: u64, message: QueuedMessage) -> PendingPromptSubmission {
        let (stroke_count, pin_count) = message.marks();

        PendingPromptSubmission::Draft {
            draft_id,
            content: self.marked_up(&message),
            title_prompt: message.text,
            media: message.media,
            stroke_count,
            pin_count,
        }
    }

    /// The text of `message` with its markup written out after it, as an agent reads it.
    fn marked_up(&self, message: &QueuedMessage) -> Str {
        format_markup_prompt(
            &self.outbound_request_text(&message.text),
            self.ui.logical_size(),
            &message.strokes,
            &message.pins,
            &message.pin_sources,
            &message.pin_viewers,
            &[],
        )
    }
}
