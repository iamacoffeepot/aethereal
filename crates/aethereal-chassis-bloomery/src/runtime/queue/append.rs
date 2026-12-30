//! Serialized journal append queue, worker cancellation, steering controls, and `StageBus` sync for [`QueueBridge`].

use super::{JournalAppend, JournalAppendState, JournalHead, PendingJournalEvent, QueueBridge, agents, review};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_journal::{Append, Appended, Batch, Cause, GetHead, HeadIs, Journal, Seq};
use aethereal_bloomery_llm::SessionCancelled;
use aethereal_bloomery_stage::{
    AttentionFrameId, AttentionVerdict, ProjectRosterChanged, StageBus, StageQueueSync, SteeringCadence, WorkerPhase,
};
use aethereal_data::{Str, to_bytes};
use aethereal_tools::Called;

impl QueueBridge {
    pub fn handle_journal_head(
        &mut self,
        (answered, which): (Answered<HeadIs>, JournalHead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match which {
            JournalHead::Startup => {
                let read = self.follower.head_is(&answered);
                self.handle_read(read, turn)
            }
            JournalHead::Append => {
                let Answered::Yes(HeadIs { head }) = answered else {
                    return self.fail_pending_journal_events("failed to read journal head", turn);
                };
                self.send_front_journal_append(head, turn)
            }
        }
    }

    pub fn handle_journal_appended(
        &mut self,
        (answered, _): (Answered<Appended>, JournalAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Appended::Committed { .. }) => {
                match self.pending_events.pop_front() {
                    Some(PendingJournalEvent::AgentCreated { held: Some(held), output: Some(output), .. }) => {
                        let bytes = to_bytes(output.as_ref())?;
                        let called = Called::output(turn, bytes);
                        turn.answer(held, &called)?;
                    }
                    Some(PendingJournalEvent::DomainReviewAttached { attached, held, mut output, .. }) => {
                        let applied = review::apply_domain_review_attached(self, attached.as_ref());
                        output.applied_to_queued_patch = applied;
                        if applied {
                            self.sync_stage_bus(turn)?;
                        }
                        if let Some(held) = held {
                            let bytes = to_bytes(output.as_ref())?;
                            let called = Called::output(turn, bytes);
                            turn.answer(held, &called)?;
                        }
                    }
                    _ => {}
                }
                self.journal_append_state = JournalAppendState::Idle;
                self.pump_journal_append(turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => self.send_front_journal_append(actual, turn),
            _ => self.fail_pending_journal_events("journal refused event append", turn),
        }
    }

    /// Removes one worker card from `Workers` and cancels its ACP session when it is a background worker.
    pub fn cancel_worker(&mut self, id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(pos) = self.workers.iter().position(|record| record.id == id) else {
            return Ok(());
        };
        let removed = self.workers.remove(pos);
        if let Some(session) = removed.origin.background_session() {
            if !matches!(removed.job.phase, WorkerPhase::Done | WorkerPhase::Failed) {
                let cancelled = SessionCancelled { session, reason: Str::from_static("Cancelled from Bloomery Queue") };
                self.pending_events.push_back(PendingJournalEvent::SessionCancelled(cancelled));
                self.pump_journal_append(turn)?;
            }
        }
        self.sync_stage_bus(turn)
    }

    /// Journals a project moved between active, archived, and deleted, so `Boot` leaves one put away alone.
    pub fn record_project_roster(
        &mut self,
        changed: ProjectRosterChanged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.pending_events.push_back(PendingJournalEvent::ProjectRosterChanged(changed));
        self.pump_journal_append(turn)
    }

    /// Updates Bloomery's active steering cadence and broadcasts it to [`StageBus`].
    pub fn set_steering_cadence(&mut self, cadence: SteeringCadence, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sabi.set_steering_cadence(cadence);
        self.sync_stage_bus(turn)
    }

    /// Records a human Review verdict (👍 / 👎 / `TasteOnly` / Defer), nudges `TasteHead`, and appends to `Journal`.
    pub fn record_attention_verdict(
        &mut self,
        patch_id: u64,
        frame_id: &AttentionFrameId,
        fingerprint: &Str,
        verdict: AttentionVerdict,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(record) = self.patches.iter_mut().find(|record| record.patch.id == patch_id) {
            if let Some(item) = record.patch.attention.items.iter_mut().find(|item| &item.frame_id == frame_id) {
                item.verdict = verdict;
            }
        }

        let now_seconds = turn.wall_time().secs();
        if let Some(recorded) = self.sabi.record_verdict(patch_id, frame_id, fingerprint, verdict, now_seconds) {
            self.pending_events.push_back(PendingJournalEvent::AttentionVerdict(recorded));
            self.pump_journal_append(turn)?;
        }

        self.sync_stage_bus(turn)
    }

    fn fail_pending_journal_events(&mut self, reason: &'static str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.journal_append_state = JournalAppendState::Idle;
        while let Some(event) = self.pending_events.pop_front() {
            if let PendingJournalEvent::AgentCreated { held: Some(held), .. }
            | PendingJournalEvent::DomainReviewAttached { held: Some(held), .. } = event
            {
                turn.answer(held, &Called::Refused(Str::from_static(reason)))?;
            }
        }
        Ok(())
    }

    pub fn pump_journal_append(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.journal_append_state != JournalAppendState::Idle || self.pending_events.is_empty() {
            return Ok(());
        }
        self.journal_append_state = JournalAppendState::ReadingHead;
        turn.to(path::<Journal>(())).ask(&GetHead, &JournalHead::Append)?;
        Ok(())
    }

    fn send_front_journal_append(&mut self, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(front) = self.pending_events.front() else {
            self.journal_append_state = JournalAppendState::Idle;
            return Ok(());
        };

        let encoded = if let PendingJournalEvent::DomainReviewAttached { batch, .. } = front {
            let Ok(encoded) = to_bytes(batch.as_ref()) else {
                return self.drop_front_journal_event("failed to encode review card journal batch", turn);
            };
            encoded
        } else {
            let mut batch = Batch::new();
            let staged = match front {
                PendingJournalEvent::AttentionVerdict(recorded) => batch.event(recorded, Cause::Seed),
                PendingJournalEvent::AgentCreated { event, .. } => batch.event(event.as_ref(), Cause::Seed),
                PendingJournalEvent::AgentRenamed(event) => batch.event(event, Cause::Seed),
                PendingJournalEvent::AgentRescoped(event) => batch.event(event, Cause::Seed),
                PendingJournalEvent::AgentPinned(event) => batch.event(event, Cause::Seed),
                PendingJournalEvent::AgentConfigChanged(event) => batch.event(event.as_ref(), Cause::Seed),
                PendingJournalEvent::AgentRosterChanged(event) => batch.event(event, Cause::Seed),
                PendingJournalEvent::AgentGenerationOpened(event) => batch.event(event.as_ref(), Cause::Seed),
                PendingJournalEvent::AgentPrompted(event) => batch.event(event.as_ref(), Cause::Seed),
                PendingJournalEvent::AgentPatchLinked(event) => batch.event(event, Cause::Seed),
                PendingJournalEvent::AgentPatchClosed(event) => batch.event(event, Cause::Seed),
                PendingJournalEvent::SessionCancelled(cancelled) => batch.event(cancelled, Cause::Seed),
                PendingJournalEvent::StagePinned(pinned) => batch.event(pinned, Cause::Seed),
                PendingJournalEvent::ProjectRosterChanged(changed) => batch.event(changed, Cause::Seed),
                PendingJournalEvent::DomainReviewAttached { .. } => unreachable!("handled above"),
            };
            if staged.is_err() {
                return self.drop_front_journal_event("failed to stage journal event", turn);
            }
            let Ok(encoded) = to_bytes(&batch) else {
                return self.drop_front_journal_event("failed to encode journal batch", turn);
            };
            encoded
        };
        let Ok(handle) = turn.put(encoded) else {
            return self.drop_front_journal_event("engine had no room for journal batch", turn);
        };

        self.journal_append_state = JournalAppendState::Appending;
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch: handle }, &JournalAppend)?;
        Ok(())
    }

    fn drop_front_journal_event(&mut self, reason: &'static str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(
            PendingJournalEvent::AgentCreated { held: Some(held), .. }
            | PendingJournalEvent::DomainReviewAttached { held: Some(held), .. },
        ) = self.pending_events.pop_front()
        {
            turn.answer(held, &Called::Refused(Str::from_static(reason)))?;
        }
        self.journal_append_state = JournalAppendState::Idle;
        self.pump_journal_append(turn)
    }

    pub fn sync_stage_bus(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        agents::sync_agent_stage_bindings(self, turn)?;
        let sync = StageQueueSync {
            agents: agents::project_stage_agents(self),
            workers: self.workers.iter().map(|record| record.job.clone()).collect(),
            patches: self.patches.iter().map(|record| record.patch.clone()).collect(),
            steering_cadence: self.sabi.steering_cadence(),
            available_profiles: self.available_profiles.clone(),
            runtime_settings: self.runtime_settings,
        };
        turn.to(path::<StageBus>(())).send(&sync)?;
        Ok(())
    }
}
