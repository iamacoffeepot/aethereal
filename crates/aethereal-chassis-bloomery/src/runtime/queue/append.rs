//! Serialized journal append queue, worker cancellation, steering controls, and `StageBus` sync for [`QueueBridge`].

use super::{JournalAppend, PendingJournalEvent, QueueBridge, Recording, agents, review};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{Appended, Batch, Cause, Journal, Journaled, Landed};
use aethereal_bloomery_llm::SessionCancelled;
use aethereal_bloomery_stage::{
    AttentionFrameId, AttentionVerdict, ProjectRosterChanged, StageBus, StageQueueSync, SteeringCadence, WorkerPhase,
};
use aethereal_data::{Encode, EncodeError, Kind, KindName, Str, text, to_bytes};
use aethereal_tools::Called;

impl PendingJournalEvent {
    /// Stages the event into `batch`, and answers the kind it is staged as.
    fn stage_into(&self, batch: &mut Batch) -> Result<KindName, EncodeError> {
        match self {
            Self::AttentionVerdict(recorded) => staged(batch, recorded),
            Self::AgentCreated { event, .. } => staged(batch, event.as_ref()),
            Self::AgentRenamed(event) => staged(batch, event),
            Self::AgentRescoped(event) => staged(batch, event),
            Self::AgentPinned(event) => staged(batch, event),
            Self::AgentConfigChanged(event) => staged(batch, event.as_ref()),
            Self::AgentRosterChanged(event) => staged(batch, event),
            Self::AgentGenerationOpened(event) => staged(batch, event.as_ref()),
            Self::AgentPrompted(event) => staged(batch, event.as_ref()),
            Self::AgentPatchLinked(event) => staged(batch, event),
            Self::AgentPatchClosed(event) => staged(batch, event),
            Self::SessionCancelled(cancelled) => staged(batch, cancelled),
            Self::StagePinned(pinned) => staged(batch, pinned),
            Self::ProjectRosterChanged(changed) => staged(batch, changed),
            Self::DomainReviewAttached { attached, .. } => staged(batch, attached.as_ref()),
        }
    }
}

/// Stages `event` into `batch`, and answers its kind's name.
fn staged<K: Kind + Encode<Journaled>>(batch: &mut Batch, event: &K) -> Result<KindName, EncodeError> {
    batch.event(event, Cause::Seed)?;

    Ok(K::NAME)
}

impl QueueBridge {
    /// What became of the append that was out: one refused is dropped alone, and the lane's next goes out.
    pub fn handle_journal_appended(
        &mut self,
        answered: Answered<Appended>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(unanswered) => {
                turn.log(Level::Error, format_args!("the journal did not answer an append: {unanswered:?}"));
                Appended::Failed
            }
        };
        match self.lane.landed(appended) {
            Landed::Committed { commit, .. } => self.recorded(commit.event, turn)?,
            Landed::Refused { commit: Recording { kind, event }, appended } => {
                self.unrecorded(event, text!("the journal refused {kind}: {appended:?}"), turn)?;
            }
            Landed::Retried | Landed::Unasked => {}
        }

        self.pump(turn)
    }

    /// Goes on with `event`, which the journal now holds: the call it answers, if any, is told what came of it.
    fn recorded(&mut self, event: PendingJournalEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            PendingJournalEvent::AgentCreated { held: Some(held), output: Some(output), .. } => {
                let bytes = to_bytes(output.as_ref())?;
                let called = Called::output(turn, bytes);
                turn.answer(held, &called)?;
            }
            PendingJournalEvent::DomainReviewAttached { attached, held, mut output } => {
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

        Ok(())
    }

    /// Logs that `event` is not in the journal, as `why` says, and refuses the call it answers, if any.
    fn unrecorded(&mut self, event: PendingJournalEvent, why: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.log(Level::Error, format_args!("an event of the queue's was not recorded: {why}"));
        if let PendingJournalEvent::AgentCreated { held: Some(held), .. }
        | PendingJournalEvent::DomainReviewAttached { held: Some(held), .. } = event
        {
            turn.answer(held, &Called::Refused(why))?;
        }

        Ok(())
    }

    /// Queues `event` in the bridge's lane, and sends the lane's next append.
    pub fn record(&mut self, event: PendingJournalEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.record_with(Batch::new(), event, turn)
    }

    /// Queues `event` in the bridge's lane with the artifacts `batch` stages for it, and sends the lane's next append.
    pub fn record_with(
        &mut self,
        mut batch: Batch,
        event: PendingJournalEvent,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let kind = match event.stage_into(&mut batch) {
            Ok(kind) => kind,
            Err(why) => return self.unrecorded(event, text!("the event does not stage: {why}"), turn),
        };
        let Ok(batch) = to_bytes(&batch) else {
            return self.unrecorded(event, text!("the batch of {kind} does not encode"), turn);
        };
        match turn.put(batch) {
            Ok(batch) => self.lane.push(batch, Recording { kind, event }),
            Err(refused) => {
                return self.unrecorded(event, text!("the engine had no room for {kind}: {refused:?}"), turn);
            }
        }

        self.pump(turn)
    }

    /// Sends the lane's next append, when one waits and none is out.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &JournalAppend)?;

        Ok(())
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
                self.record(PendingJournalEvent::SessionCancelled(cancelled), turn)?;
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
        self.record(PendingJournalEvent::ProjectRosterChanged(changed), turn)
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
            self.record(PendingJournalEvent::AttentionVerdict(recorded), turn)?;
        }

        self.sync_stage_bus(turn)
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
