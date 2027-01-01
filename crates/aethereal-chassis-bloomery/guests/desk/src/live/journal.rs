//! Sequential CAS journal append lane, turn cancellation, and journal-advance coalescing for [`Desk`].

use super::{AppendPhase, CapturePhase, DeskAppend, DeskHead, PendingJournalEvent, SessionLink};
use crate::Desk;
use crate::desk_state::ActiveAgent;
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Append, Appended, Batch, Cause, GetHead, HeadIs, Journal, Seq};
use aethereal_bloomery_llm::SessionCancelled;
use aethereal_bloomery_stage::{StageAgentPhase, StageBusCommand};
use aethereal_bloomery_views::{DeskLife, DeskRequested};
use aethereal_data::{Str, to_bytes};

impl Desk {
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
        if !self.link.capture_phase.is_idle_or_queued() {
            self.link.capture_phase = CapturePhase::Idle;
            self.clear_submitted_markup();
        }
        self.link.pending.retain(|event| matches!(event, PendingJournalEvent::Cancelled(_)));

        let was_running = self.is_active_chat_running();
        match self.active_agent {
            ActiveAgent::Agent(agent_id) => {
                if !self.is_sandbox() {
                    if let Some(agent) = self.stage_hub.agents.iter_mut().find(|item| item.id == agent_id) {
                        agent.phase = StageAgentPhase::Stopped;
                    }
                }
                self.send_stage_command(
                    &StageBusCommand::Agent(aethereal_bloomery_stage::StageAgentAction::Stop { agent_id }),
                    turn,
                )?;
            }
            ActiveAgent::None | ActiveAgent::Main | ActiveAgent::Draft(_) => {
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
            self.sync_chat_clock_timer(turn)?;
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

    /// Handles `Journal`'s `Advanced` notification by refreshing [`GenesisView`](aethereal_bloomery_views::GenesisView), coalescing bursts while one query
    /// is already in flight.
    pub fn on_journal_advanced(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.query_genesis(turn)
    }
}
