//! A single reaction run as an instanced blocking child actor beneath [`Reactors`] (ADR-0065, §4, §6, ADR-0072):
//! it executes its compiled reactor bundle on the host's blocking crew off the step barrier, reads journal artifacts
//! in chunked `ReadArtifacts` batches, queries serving [`ViewRunner`]s, verifies its output, packs its terminal batch
//! with its reactor's advance, tells [`Reactors`] when it finishes, and closes.

use super::{Outcome, Reactors};
use crate::host::cut;
use crate::host::executor::{
    InPlaceReactionStep, ReactionLimits, ReactorBundleCode, ReactorExecutionStep, ReactorNeed, SuspendedReaction,
};
use crate::host::mail::{QueryView, ViewQueried};
use crate::host::runner::ViewRunner;
use crate::host::unpack;
use crate::{
    Emission, ReactorAdvanced, ReactorFault, ReactorFaultReason, ReactorName, ReactorRef, ReactorResume, ReactorStart,
    ViewName, ViewQueryReply, verify_reaction_output,
};
use aethereal_actor::guard::Parent;
use aethereal_actor::{ActorRef, Answered, Beginning, BlockingTurn, Bytes, Fault, Given, Handle, actor, path};
use aethereal_bloomery_journal::{
    ArtifactRead, ArtifactsRead, Batch, Cause, Entry, ErasedRef, Journal, ReadArtifacts, Seq,
};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::mem;

/// Configuration handed to a spawned [`Reaction`] child actor.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reaction_config")]
pub struct ReactionConfig {
    /// The root's unique number for this reaction.
    pub number: u64,
    /// The deployed reactor's name.
    pub reactor: ReactorName,
    /// The reactor's bundle and exported name.
    pub reference: ReactorRef,
    /// The sequence number of the entry reacted to.
    pub seq: Seq,
    /// The views the reactor's manifest declares it reads.
    pub reads: Vec<ViewName>,
    /// What the reactor's manifest declares it may emit.
    pub emits: Vec<Emission>,
    /// Each currently serving view's runner, keyed by view name.
    pub views: BTreeMap<ViewName, ActorRef<ViewRunner>>,
    /// The compiled bundle resource, shared across every reaction of this bundle.
    pub code: Given<ReactorBundleCode>,
    /// The fuel limit for the reaction across all its steps.
    pub fuel_per_reaction: u64,
    /// The memory limit in bytes for the reaction's linear memory.
    pub memory_limit_bytes: u64,
    /// The most intents the reaction may emit.
    pub most_intents_per_reaction: u32,
    /// The most bytes kept of a fault's detail.
    pub most_fault_detail_bytes: u32,
}

/// Starts a spawned [`Reaction`] on its blocking worker, carrying the entry and optional static config blobs so the
/// blocking turn reads them directly from its arriving item (ADR-0072).
#[derive(Bound)]
#[kind(name = "bloomery.reactor.start_reaction")]
pub struct StartReaction {
    /// The plain-encoded [`Entry`] reacted to.
    pub entry: Bytes,
    /// Pre-fetched plain bytes of the static config artifact bound on `ReactorRef::config`, if any.
    pub config: Option<Bytes>,
}

/// Tells a running [`Reaction`] that [`Reactors`] is stopping so it closes at once without committing output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.cancel_reaction")]
pub struct CancelReaction;

/// Tells a running [`Reaction`] that the serving version of `view` failed, so any query waiting on it faults as
/// unavailable rather than waiting for a replacement that swaps in only between reactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_failed")]
pub struct ViewFailed {
    /// The view whose serving version failed.
    pub view: ViewName,
}

/// Told by a [`Reaction`] child to [`Reactors`] once its verified batch or fault batch is packed and ready to
/// commit, right before the child closes.
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reaction_finished")]
pub struct ReactionFinished {
    /// The root's unique number for this reaction.
    pub number: u64,
    /// The plain-encoded [`Batch`] holding the reaction's intents or fault together with its [`ReactorAdvanced`].
    pub batch: Bytes,
    /// Whether `batch` carries the reaction's output or its fault.
    pub outcome: Outcome,
}

/// What a [`Reaction`] keeps for a batched read of artifacts in its current round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.reading_batch")]
pub struct ReadingBatch {
    /// Starting offset in `targets` of the requested batch.
    pub offset: u32,
}

/// What a [`Reaction`] keeps for a view query in its current round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.asking_view")]
pub struct AskingView {
    /// Position of the query within the current round.
    pub index: u32,
}

/// One reaction's isolated blocking child actor, keyed by its unique `u64` number beneath [`Reactors`] (ADR-0065,
/// ADR-0072).
#[derive(Bound)]
#[kind(name = "bloomery.reactor.reaction")]
pub struct Reaction {
    number: u64,
    reactor: ReactorName,
    reference: ReactorRef,
    seq: Seq,
    reads: Vec<ViewName>,
    emits: Vec<Emission>,
    views: BTreeMap<ViewName, ActorRef<ViewRunner>>,
    fuel_limit: u64,
    memory_limit_bytes: u64,
    most_intents: u32,
    most_fault_detail_bytes: u32,
    /// The compiled bundle it runs, held until it closes, which drops it with the reaction's suspended run.
    code: Handle<ReactorBundleCode>,
    stage: Stage,
}

/// Maximum number of artifact digests requested in one batched `Journal::ReadArtifacts` ask.
const MOST_BATCH_READS: usize = 64;

/// Where a [`Reaction`] stands.
#[derive(Bound)]
enum Stage {
    /// Spawned and waiting for [`StartReaction`] on its blocking worker.
    Ready,
    /// Waiting for chunked artifact reads in the current round.
    Reading { run: Handle<SuspendedReaction>, targets: Vec<ErasedRef>, fetched: Vec<Option<Vec<u8>>>, next_offset: u32 },
    /// Waiting for view queries in the current round.
    Querying { run: Handle<SuspendedReaction>, queried_views: Vec<ViewName>, answers: Vec<Answer> },
    /// Finished or stopping: it closes, and what it holds is dropped with it (ADR-0010).
    Done,
}

/// One query of a reaction's round, decoded as its reply arrives so no blob handle is read across blocking turns.
#[derive(Plain)]
enum Answer {
    Waiting,
    Got(ViewQueryReply),
}

#[actor(blocking, key = u64, parent = Reactors, depends(Journal))]
impl Reaction {
    /// Takes the shared compiled bundle handle, doing no WebAssembly work inside the parent's spawn turn.
    fn begin(config: ReactionConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let code = turn.take(config.code)?;

        Ok(Self {
            number: config.number,
            reactor: config.reactor,
            reference: config.reference,
            seq: config.seq,
            reads: config.reads,
            emits: config.emits,
            views: config.views,
            fuel_limit: config.fuel_per_reaction,
            memory_limit_bytes: config.memory_limit_bytes,
            most_intents: config.most_intents_per_reaction,
            most_fault_detail_bytes: config.most_fault_detail_bytes,
            code,
            stage: Stage::Ready,
        })
    }

    /// Instantiates the reaction and runs its first WebAssembly step on this blocking actor's worker thread.
    #[tell]
    fn start(
        &mut self,
        StartReaction { entry, config }: StartReaction,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<(), Fault> {
        if turn.is_cancelled() {
            self.stage = Stage::Done;
            turn.close();
            return Ok(());
        }
        let Stage::Ready = mem::replace(&mut self.stage, Stage::Done) else {
            return Ok(());
        };
        let Ok(entry) = unpack::<Entry>(turn.read(&entry)) else {
            return turn.unguarded(|turn| {
                self.finish_fault(ReactorFaultReason::Failed, text!("the reaction's entry does not read"), turn)
            });
        };
        let config = config.map(|bytes| turn.read(&bytes).to_vec());
        let limits = ReactionLimits {
            fuel_per_reaction: self.fuel_limit,
            memory_limit_bytes: usize::try_from(self.memory_limit_bytes).unwrap_or(usize::MAX),
        };
        let cancel = turn.cancel_hook();
        let step =
            turn.resource(&self.code)?.start(ReactorStart { name: self.reference.name, entry, config }, limits, cancel);
        if turn.is_cancelled() {
            self.stage = Stage::Done;
            turn.close();
            return Ok(());
        }

        turn.unguarded(|turn| match step {
            ReactorExecutionStep::Done { batch } => self.finish_done(batch, turn),
            ReactorExecutionStep::Fault { reason, detail } => self.finish_fault(reason, detail, turn),
            ReactorExecutionStep::Suspended { need, run } => {
                let run = turn.keep(run)?;
                self.advance(run, need, turn)
            }
        })
    }

    /// The serving version of `view` failed: forget its runner, and if this reaction currently waits on it, fault as
    /// unavailable immediately.
    #[tell]
    fn view_failed(
        &mut self,
        ViewFailed { view }: ViewFailed,
        turn: &mut BlockingTurn<'_, Self, Parent>,
    ) -> Result<(), Fault> {
        self.views.remove(&view);
        let waits_on_view = matches!(
            &self.stage,
            Stage::Querying { queried_views, .. } if queried_views.contains(&view)
        );
        if !waits_on_view {
            return Ok(());
        }
        turn.unguarded(|turn| {
            self.finish_fault(ReactorFaultReason::ViewUnavailable, text!("a view the reactor queries failed"), turn)
        })
    }

    /// [`Reactors`] is stopping: close at once, dropping what it holds.
    #[tell]
    fn cancel(&mut self, _: CancelReaction, turn: &mut BlockingTurn<'_, Self, Parent>) -> Result<(), Fault> {
        self.stage = Stage::Done;
        turn.close();

        Ok(())
    }

    /// A batched artifact read of the current round was answered by the journal.
    #[answer]
    fn artifacts_read(
        &mut self,
        (answered, ReadingBatch { offset }): (Answered<ArtifactsRead>, ReadingBatch),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if turn.is_cancelled() {
            self.stage = Stage::Done;
            turn.close();
            return Ok(());
        }
        let Stage::Reading { targets, fetched, next_offset, .. } = &mut self.stage else {
            return Ok(());
        };
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let end = usize::try_from(*next_offset).unwrap_or(usize::MAX).min(targets.len());
        let expected_len = end.saturating_sub(start);
        let items = match answered {
            Answered::Yes(ArtifactsRead::Read { items }) if items.len() == expected_len => items,
            Answered::Yes(ArtifactsRead::Read { .. } | ArtifactsRead::Failed) => {
                return self.finish_fault(
                    ReactorFaultReason::Failed,
                    text!("an artifact the reaction read could not be read"),
                    turn,
                );
            }
            Answered::No(why) => {
                let detail = text!("an artifact the reaction read could not be read: {why:?}");
                return self.finish_fault(ReactorFaultReason::Failed, detail, turn);
            }
        };

        for (target, item) in targets[start..end].iter().copied().zip(items) {
            let resolved = match item {
                ArtifactRead::Found { kind_key, kind_id, payload }
                    if kind_key == target.kind_key() && kind_id == target.kind_id() =>
                {
                    Some(turn.read(&payload).to_vec())
                }
                ArtifactRead::Found { .. } | ArtifactRead::Missing => None,
                ArtifactRead::Corrupt => {
                    return self.finish_fault(
                        ReactorFaultReason::Failed,
                        text!("an artifact the reaction read is corrupt"),
                        turn,
                    );
                }
                ArtifactRead::Failed => {
                    return self.finish_fault(
                        ReactorFaultReason::Failed,
                        text!("an artifact the reaction read could not be read"),
                        turn,
                    );
                }
            };
            fetched.push(resolved);
        }

        if end < targets.len() {
            let batch_end = end.saturating_add(MOST_BATCH_READS).min(targets.len());
            let digests = targets[end..batch_end].iter().map(ErasedRef::digest).collect();
            let batch_offset = u32::try_from(end).unwrap_or(u32::MAX);
            *next_offset = u32::try_from(batch_end).unwrap_or(u32::MAX);
            turn.to(path::<Journal>(())).ask(&ReadArtifacts { digests }, &ReadingBatch { offset: batch_offset })?;
            return Ok(());
        }

        let Stage::Reading { run, fetched, .. } = mem::replace(&mut self.stage, Stage::Done) else {
            return Ok(());
        };

        self.resume_loop(run, &ReactorResume::Artifacts(fetched), turn)
    }

    /// A view query of the current round was answered by its runner.
    #[answer]
    fn view_queried(
        &mut self,
        (answered, AskingView { index }): (Answered<ViewQueried>, AskingView),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if turn.is_cancelled() {
            self.stage = Stage::Done;
            turn.close();
            return Ok(());
        }
        if !matches!(self.stage, Stage::Querying { .. }) {
            return Ok(());
        }
        let reply = match answered {
            Answered::Yes(ViewQueried::Answer { kind_key, kind_id, payload }) => {
                ViewQueryReply::Answer { kind_key, kind_id, payload: turn.read(&payload).to_vec() }
            }
            Answered::Yes(ViewQueried::Fault { detail }) => {
                ViewQueryReply::Fault(Str::copy_str(turn.read_utf8(&detail)))
            }
            Answered::Yes(ViewQueried::NotDeployed | ViewQueried::Faulted) => {
                return self.finish_fault(
                    ReactorFaultReason::ViewUnavailable,
                    text!("a view the reactor queries did not answer"),
                    turn,
                );
            }
            Answered::No(why) => {
                let detail = text!("a view the reactor queries did not answer: {why:?}");
                return self.finish_fault(ReactorFaultReason::ViewUnavailable, detail, turn);
            }
        };
        let Stage::Querying { answers, .. } = &mut self.stage else {
            return Ok(());
        };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        if let Some(slot) = answers.get_mut(index) {
            *slot = Answer::Got(reply);
        }

        let is_answered = answers.iter().all(|answer| !matches!(answer, Answer::Waiting));
        if !is_answered {
            return Ok(());
        }
        let Stage::Querying { run, answers, .. } = mem::replace(&mut self.stage, Stage::Done) else {
            return Ok(());
        };
        let replies: Vec<ViewQueryReply> = answers
            .into_iter()
            .filter_map(|answer| match answer {
                Answer::Got(reply) => Some(reply),
                Answer::Waiting => None,
            })
            .collect();

        self.resume_loop(run, &ReactorResume::Answers(replies), turn)
    }
}

impl Reaction {
    /// Resumes `run` in place with `input` and handles its resulting step without cloning the handle.
    fn resume_loop(
        &mut self,
        mut run: Handle<SuspendedReaction>,
        input: &ReactorResume,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if turn.is_cancelled() {
            self.stage = Stage::Done;
            turn.close();
            return Ok(());
        }
        let cancel = turn.cancel_hook();
        let step = turn.open(&mut run)?.resume_in_place(input, cancel);
        if turn.is_cancelled() {
            self.stage = Stage::Done;
            turn.close();
            return Ok(());
        }
        match step {
            InPlaceReactionStep::Done { batch } => self.finish_done(batch, turn),
            InPlaceReactionStep::Fault { reason, detail } => self.finish_fault(reason, detail, turn),
            InPlaceReactionStep::Suspended { need } => self.advance(run, need, turn),
        }
    }

    /// Drives a suspended `run` given its `need`: empty rounds resume immediately in place, otherwise requests are
    /// dispatched to [`Journal`] in chunked batches or to each serving [`ViewRunner`].
    fn advance(
        &mut self,
        mut run: Handle<SuspendedReaction>,
        mut need: ReactorNeed,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        loop {
            if turn.is_cancelled() {
                self.stage = Stage::Done;
                turn.close();
                return Ok(());
            }
            let empty_input = match &need {
                ReactorNeed::Read(targets) if targets.is_empty() => Some(ReactorResume::Artifacts(Vec::new())),
                ReactorNeed::Query(calls) if calls.is_empty() => Some(ReactorResume::Answers(Vec::new())),
                ReactorNeed::Read(_) | ReactorNeed::Query(_) => None,
            };
            if let Some(input) = empty_input {
                let cancel = turn.cancel_hook();
                let step = turn.open(&mut run)?.resume_in_place(&input, cancel);
                if turn.is_cancelled() {
                    self.stage = Stage::Done;
                    turn.close();
                    return Ok(());
                }
                match step {
                    InPlaceReactionStep::Done { batch } => return self.finish_done(batch, turn),
                    InPlaceReactionStep::Fault { reason, detail } => return self.finish_fault(reason, detail, turn),
                    InPlaceReactionStep::Suspended { need: next } => {
                        need = next;
                        continue;
                    }
                }
            }

            match need {
                ReactorNeed::Read(targets) => {
                    let Ok(batch_end_u32) = u32::try_from(targets.len().min(MOST_BATCH_READS)) else {
                        return self.finish_fault(
                            ReactorFaultReason::Failed,
                            text!("the reaction asked to read too many artifacts"),
                            turn,
                        );
                    };
                    if u32::try_from(targets.len()).is_err() {
                        return self.finish_fault(
                            ReactorFaultReason::Failed,
                            text!("the reaction asked to read too many artifacts"),
                            turn,
                        );
                    }
                    let batch_end = usize::try_from(batch_end_u32).unwrap_or(usize::MAX);
                    let digests = targets[..batch_end].iter().map(ErasedRef::digest).collect();
                    turn.to(path::<Journal>(())).ask(&ReadArtifacts { digests }, &ReadingBatch { offset: 0 })?;
                    let fetched = Vec::with_capacity(targets.len());
                    self.stage = Stage::Reading { run, targets, fetched, next_offset: batch_end_u32 };
                    return Ok(());
                }
                ReactorNeed::Query(calls) => {
                    if let Some(call) = calls.iter().find(|call| !self.reads.contains(&call.view)) {
                        let detail =
                            text!("the reactor queries the view {}, which its manifest does not read", call.view);
                        return self.finish_fault(ReactorFaultReason::UndeclaredView, detail, turn);
                    }
                    let runners: Option<Vec<_>> =
                        calls.iter().map(|call| self.views.get(&call.view).copied()).collect();
                    let Some(runners) = runners else {
                        return self.finish_fault(
                            ReactorFaultReason::ViewUnavailable,
                            text!("a view the reactor queries is not deployed, or serves no version"),
                            turn,
                        );
                    };

                    let count = calls.len();
                    let queried_views: Vec<ViewName> = calls.iter().map(|call| call.view).collect();
                    for (index, (call, runner)) in calls.into_iter().zip(runners).enumerate() {
                        let index = u32::try_from(index).unwrap_or(u32::MAX);
                        let Ok(query) = turn.put(call.payload) else {
                            return self.finish_fault(
                                ReactorFaultReason::Failed,
                                text!("a query is larger than the engine's budget for blobs"),
                                turn,
                            );
                        };
                        turn.to(runner).ask(&QueryView { view: call.view, query }, &AskingView { index })?;
                    }
                    let answers = (0..count).map(|_| Answer::Waiting).collect();
                    self.stage = Stage::Querying { run, queried_views, answers };
                    return Ok(());
                }
            }
        }
    }

    /// Verifies `batch`, appends [`ReactorAdvanced`], reports [`ReactionFinished`] to [`Reactors`], and closes.
    fn finish_done(&mut self, mut batch: Batch, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let most = usize::try_from(self.most_intents).unwrap_or(usize::MAX);
        if let Err(error) = verify_reaction_output(&batch, self.seq, most, &self.emits) {
            return self.finish_fault(error.reason(), text!("{error}"), turn);
        }

        batch.event(&ReactorAdvanced { reactor: self.reactor, through: self.seq }, Cause::Entry(self.seq))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            let detail = text!("the reaction's output is larger than the engine's budget for blobs");
            return self.finish_fault(ReactorFaultReason::Failed, detail, turn);
        };
        turn.to(turn.parent()).send(&ReactionFinished { number: self.number, batch, outcome: Outcome::Output })?;
        self.stage = Stage::Done;
        turn.close();

        Ok(())
    }

    /// Packs a [`ReactorFault`] + [`ReactorAdvanced`] batch, reports [`ReactionFinished`] to [`Reactors`], and closes.
    fn finish_fault(
        &mut self,
        reason: ReactorFaultReason,
        detail: Str,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let most = usize::try_from(self.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let detail = cut(detail, most);
        let mut batch = Batch::new();
        batch
            .event(&ReactorFault { reactor: self.reactor, entry: self.seq, reason, detail }, Cause::Entry(self.seq))?;
        batch.event(&ReactorAdvanced { reactor: self.reactor, through: self.seq }, Cause::Entry(self.seq))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return Err(Fault::new(&super::Unput)?);
        };
        turn.to(turn.parent()).send(&ReactionFinished { number: self.number, batch, outcome: Outcome::Fault })?;
        self.stage = Stage::Done;
        turn.close();

        Ok(())
    }
}
