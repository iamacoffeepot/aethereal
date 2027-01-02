//! [`Desk`]'s appends to the journal, in the order the person asked for them, turn cancellation, and journal-advance
//! coalescing.

use super::{CapturePhase, DeskAppend, Outbound, SessionLink};
use crate::Desk;
use crate::desk_state::ActiveAgent;
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Advanced, Appended, Batch, Cause, Journal, Journaled, Landed};
use aethereal_bloomery_llm::{SessionCancelled, SessionId};
use aethereal_bloomery_stage::StageAgentPhase;
use aethereal_bloomery_views::{DeskLife, DeskRequested};
use aethereal_data::{Encode, Kind, Str, text, to_bytes};

impl Desk {
    /// Appends `requested` to the journal behind what the desk appended before it.
    ///
    /// In sandbox mode (`Frame::Texture`), echoes locally in memory without mutating live `Journal` or `AcpSessions`.
    pub fn enqueue_request(&mut self, requested: DeskRequested, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            let marks = (requested.strokes.len(), requested.pins.len());
            return self.submit_sandbox_prompt(&requested.text, marks, turn);
        }
        self.link.auth_notice_shown = false;
        let outbound = Outbound::Request { session: requested.session.clone() };
        self.record(&requested, outbound, turn)
    }

    /// Appends `session`'s cancel behind what the desk appended before it: a request of the session still on its way
    /// stands before its cancel in the log, so the cancel stops it.
    fn enqueue_cancel(
        &mut self,
        session: SessionId,
        reason: &'static str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let cancelled = SessionCancelled { session, reason: Str::from_static(reason) };
        self.record(&cancelled, Outbound::Cancel, turn)
    }

    /// Queues `event` for `outbound` in the desk's lane, and sends the lane's next append.
    fn record<K: Kind + Encode<Journaled>>(
        &mut self,
        event: &K,
        outbound: Outbound,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let mut batch = Batch::new();
        if let Err(error) = batch.event(event, Cause::Seed) {
            self.unrecorded(&outbound, &text!("{error}"), turn);
            return Ok(());
        }
        match turn.put(to_bytes(&batch)?) {
            Ok(batch) => self.link.lane.push(batch, outbound),
            Err(refused) => self.unrecorded(&outbound, &text!("the engine had no room for it: {refused:?}"), turn),
        }

        self.pump(turn)
    }

    /// Sends the lane's next append, when one waits and none is out.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.link.lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &DeskAppend)?;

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

        let was_running = self.is_active_chat_running();
        match self.active_agent {
            ActiveAgent::Agent(agent_id) => {
                if !self.is_sandbox() {
                    if let Some(agent) = self.drawer_cache.review.agents.iter_mut().find(|item| item.id == agent_id) {
                        agent.phase = StageAgentPhase::Stopped;
                    }
                }
                self.send_review_action(
                    &aethereal_bloomery_stage::ReviewAction::Agent(aethereal_bloomery_stage::StageAgentAction::Stop {
                        agent_id,
                    }),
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
                        self.enqueue_cancel(session, reason, turn)?;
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

    /// Handles `Journal::Append`'s reply: one refused is told and dropped alone, and the lane's next append goes out.
    pub fn on_appended(&mut self, answered: Answered<Appended>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(unanswered) => {
                turn.log(Level::Warn, format_args!("the journal did not answer the desk's append: {unanswered:?}"));
                Appended::Failed
            }
        };
        if let Landed::Refused { commit, appended } = self.link.lane.landed(appended) {
            self.unrecorded(&commit, &text!("the journal refused it: {appended:?}"), turn);
        }

        self.pump(turn)
    }

    /// Logs that `outbound` is not in the journal, as `why` says, and tells the person in the chat it is from: a
    /// request never recorded gets no reply, so the chat stops waiting for one.
    fn unrecorded(&mut self, outbound: &Outbound, why: &Str, turn: &mut Turn<'_, Self>) {
        turn.log(Level::Error, format_args!("the desk's {outbound:?} was not recorded: {why}"));
        if !self.active_agent.is_main() {
            return;
        }

        let now_seconds = turn.wall_time().secs();
        match outbound {
            Outbound::Request { session } => {
                self.thread.notice(text!("**This message was not sent:** {why}"), now_seconds);
                if self.link.session.is_latest(session) && self.is_waiting() {
                    self.end_turn(Str::empty(), now_seconds);
                }
            }
            Outbound::Cancel => {
                self.thread.notice(text!("**The agent was not told to stop:** {why}"), now_seconds);
            }
        }
    }

    /// Handles `Journal`'s `Advanced` notification by refreshing [`GenesisView`](aethereal_bloomery_views::GenesisView), coalescing bursts while one query
    /// is already in flight.
    pub fn on_journal_advanced(&mut self, advanced: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.link.lane.advanced(advanced.head);
        self.ensure_git_subscriptions(turn)?;
        self.query_genesis(turn)
    }
}
