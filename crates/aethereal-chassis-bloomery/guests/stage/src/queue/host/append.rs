//! Serialized journal append lane, steering cadence, attention verdict, and project roster handlers for
//! [`ReviewQueue`].

use super::{JournalAppend, PendingJournalEvent, Recording, ReviewQueue};
use crate::{AttentionFrameId, AttentionVerdict, ProjectRosterChanged, SteeringCadence};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_build::SteeringCadenceChanged;
use aethereal_bloomery_journal::{Appended, Batch, Cause, Journal, Journaled, Landed};
use aethereal_data::{Encode, EncodeError, Kind, KindName, Str, text, to_bytes};
use aethereal_tools::Called;

impl PendingJournalEvent {
    fn stage_into(&self, batch: &mut Batch) -> Result<KindName, EncodeError> {
        fn staged<E: Kind + Encode<Journaled>>(batch: &mut Batch, event: &E) -> Result<KindName, EncodeError> {
            batch.event(event, Cause::Seed)?;
            Ok(E::NAME)
        }

        match self {
            Self::PatchQueued(event) => staged(batch, event.as_ref()),
            Self::PatchClosed(event) => staged(batch, event),
            Self::PatchMergeChecked(event) => staged(batch, event),
            Self::SteeringCadence(event) => staged(batch, event),
            Self::AttentionVerdict(event) => staged(batch, event),
            Self::AgentCreated { event } => staged(batch, event.as_ref()),
            Self::AgentRenamed(event) => staged(batch, event),
            Self::AgentRescoped(event) => staged(batch, event),
            Self::AgentPinned(event) => staged(batch, event),
            Self::AgentConfigChanged(event) => staged(batch, event.as_ref()),
            Self::AgentRosterChanged(event) => staged(batch, event),
            Self::AgentGenerationOpened(event) => staged(batch, event.as_ref()),
            Self::AgentPrompted(event) => staged(batch, event.as_ref()),
            Self::AgentPatchLinked(event) => staged(batch, event),
            Self::AgentPatchClosed(event) => staged(batch, event),
            Self::SessionCancelled(event) => staged(batch, event),
            Self::StagePinned(event) => staged(batch, event),
            Self::ProjectRosterChanged(changed) => staged(batch, changed),
            Self::DomainReviewAttached { attached, .. } => staged(batch, attached.as_ref()),
        }
    }
}

pub fn handle_journal_appended(
    queue: &mut ReviewQueue,
    answered: Answered<Appended>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let appended = match answered {
        Answered::Yes(appended) => appended,
        Answered::No(why) => {
            turn.log(Level::Error, format_args!("the journal did not answer an append: {why:?}"));
            Appended::Failed
        }
    };

    match queue.host.lane.landed(appended) {
        Landed::Committed { commit: Recording { event, .. }, .. } => {
            if let PendingJournalEvent::DomainReviewAttached { held: Some(held), output, .. } = event {
                let reply = match to_bytes(output.as_ref()) {
                    Ok(bytes) => match turn.put(bytes) {
                        Ok(blob) => Called::Output(blob),
                        Err(refused) => Called::Refused(text!("output exceeded engine budget: {refused:?}")),
                    },
                    Err(why) => Called::Refused(text!("could not encode review card output: {why}")),
                };
                turn.answer(held, &reply)?;
            }
        }
        Landed::Retried | Landed::Unasked => {}
        Landed::Refused { commit: Recording { kind, event }, appended } => {
            let why = text!("the journal refused {kind}: {appended:?}");
            turn.log(Level::Warn, format_args!("{why}"));
            unrecorded(event, why, turn)?;
        }
    }

    pump(queue, turn)
}

fn unrecorded(event: PendingJournalEvent, why: Str, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if let PendingJournalEvent::DomainReviewAttached { held: Some(held), .. } = event {
        turn.answer(held, &Called::Refused(why))?;
    }
    Ok(())
}

/// Queues `event` on [`ReviewQueue`]'s journal lane and starts pumping if idle.
pub fn record(
    queue: &mut ReviewQueue,
    event: PendingJournalEvent,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    record_with(queue, Batch::new(), event, turn)
}

/// Queues `event` alongside staged artifacts in `batch` on [`ReviewQueue`]'s journal lane.
pub fn record_with(
    queue: &mut ReviewQueue,
    mut batch: Batch,
    event: PendingJournalEvent,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let kind = match event.stage_into(&mut batch) {
        Ok(kind) => kind,
        Err(why) => return unrecorded(event, text!("the event does not stage: {why}"), turn),
    };
    let Ok(bytes) = to_bytes(&batch) else {
        return unrecorded(event, text!("the batch of {kind} does not encode"), turn);
    };
    match turn.put(bytes) {
        Ok(batch_blob) => queue.host.lane.push(batch_blob, Recording { kind, event }),
        Err(refused) => {
            return unrecorded(event, text!("the engine had no room for {kind}: {refused:?}"), turn);
        }
    }

    pump(queue, turn)
}

fn pump(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let Some(append) = queue.host.lane.next_append() else {
        return Ok(());
    };
    turn.to(path::<Journal>(())).ask(&append, &JournalAppend)?;
    Ok(())
}

pub fn record_project_roster(
    queue: &mut ReviewQueue,
    changed: ProjectRosterChanged,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if !queue.host.roster_subscribers.references().is_empty() {
        turn.to(&queue.host.roster_subscribers).send(&changed)?;
    }
    record(queue, PendingJournalEvent::ProjectRosterChanged(changed), turn)
}

pub fn set_steering_cadence(
    queue: &mut ReviewQueue,
    cadence: SteeringCadence,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.sabi.set_steering_cadence(cadence);
    record(queue, PendingJournalEvent::SteeringCadence(SteeringCadenceChanged { cadence }), turn)
}

pub fn record_attention_verdict(
    queue: &mut ReviewQueue,
    patch_id: u64,
    frame_id: &AttentionFrameId,
    fingerprint: &Str,
    verdict: AttentionVerdict,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let now_seconds = turn.wall_time().secs();
    if let Some(recorded) = queue.host.sabi.record_verdict(patch_id, frame_id, fingerprint, verdict, now_seconds) {
        record(queue, PendingJournalEvent::AttentionVerdict(recorded), turn)?;
    }
    Ok(())
}
