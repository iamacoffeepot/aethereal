//! A single reaction run as an instanced child actor beneath [`Reactors`]: it executes its compiled reactor bundle
//! directly on the engine's worker threads, fans out artifact reads to [`Journal`] and view queries to each serving
//! [`ViewRunner`], verifies its output, packs its terminal batch with its reactor's advance, tells [`Reactors`] when it
//! finishes, and closes (ADR-0065, §4, §6).

use super::{Outcome, Reactors};
use crate::host::cut;
use crate::host::executor::{
    InPlaceReactionStep, ReactionLimits, ReactorBundleCode, ReactorExecutionStep, ReactorNeed, SuspendedReaction,
};
use crate::host::jobs::unpack;
use crate::host::mail::{QueryView, ViewQueried};
use crate::host::runner::ViewRunner;
use crate::{
    Emission, ReactorAdvanced, ReactorFault, ReactorFaultReason, ReactorName, ReactorRef, ReactorResume, ReactorStart,
    ViewName, ViewQueryReply, verify_reaction_output,
};
use aethereal_actor::guard::Parent;
use aethereal_actor::{ActorRef, Answered, Beginning, Bytes, Fault, Given, Handle, Stop, Turn, Utf8, actor, path};
use aethereal_data::{Bound, KindId, KindKey, Plain, Str, text, to_bytes};
use aethereal_mobius_journal::{ArtifactRead, Batch, Cause, Entry, ErasedRef, Journal, ReadArtifact, Seq};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::mem;

/// Configuration handed to a spawned [`Reaction`] child actor.
#[derive(Bound)]
#[kind(name = "mobius.reactor.reaction_config")]
pub struct ReactionConfig {
    /// The root's unique number for this reaction.
    pub number: u64,
    /// The deployed reactor's name.
    pub reactor: ReactorName,
    /// The reactor's bundle and exported name.
    pub reference: ReactorRef,
    /// The sequence number of the entry reacted to.
    pub seq: Seq,
    /// The plain-encoded [`Entry`] reacted to (carried as a blob across actors per ADR-0042).
    pub entry: Bytes,
    /// The views the reactor's manifest declares it reads.
    pub reads: Vec<ViewName>,
    /// What the reactor's manifest declares it may emit.
    pub emits: Vec<Emission>,
    /// Pre-fetched plain bytes of the static config artifact bound on `ReactorRef::config`, if any.
    pub config: Option<Bytes>,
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

/// Starts a spawned [`Reaction`] on its own worker partition so bursts fan out across workers instead of running
/// inside [`Reactors`]'s dispatch turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.reactor.start_reaction")]
pub struct StartReaction;

/// Tells a running [`Reaction`] that the serving version of `view` failed, so any query waiting on it faults as
/// unavailable rather than waiting for a replacement that swaps in only between reactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.reactor.view_failed")]
pub struct ViewFailed {
    /// The view whose serving version failed.
    pub view: ViewName,
}

/// Told by a [`Reaction`] child to [`Reactors`] once its verified batch or fault batch is packed and ready to
/// commit, right before the child closes.
#[derive(Bound)]
#[kind(name = "mobius.reactor.reaction_finished")]
pub struct ReactionFinished {
    /// The root's unique number for this reaction.
    pub number: u64,
    /// The plain-encoded [`Batch`] holding the reaction's intents or fault together with its [`ReactorAdvanced`].
    pub batch: Bytes,
    /// Whether `batch` carries the reaction's output or its fault.
    pub outcome: Outcome,
}

/// What a [`Reaction`] keeps for a read of an artifact in its current round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.reactor.reading_artifact")]
pub struct ReadingArtifact {
    /// Position of the read within the current round.
    pub index: u32,
}

/// What a [`Reaction`] keeps for a query of a view in its current round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "mobius.reactor.asking_view")]
pub struct AskingView {
    /// Position of the query within the current round.
    pub index: u32,
}

/// One reaction's isolated child actor, keyed by its unique `u64` number beneath [`Reactors`] (ADR-0065).
#[derive(Bound)]
#[kind(name = "mobius.reactor.reaction")]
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
    stage: Stage,
}

/// Maximum concurrent `Journal::ReadArtifact` asks a single reaction keeps in flight during one read round.
const MOST_INFLIGHT_READS: u32 = 64;

/// Where a [`Reaction`] stands.
#[derive(Bound)]
enum Stage {
    /// Spawned and waiting for [`StartReaction`] on its own partition.
    Ready { code: Handle<ReactorBundleCode>, entry: Bytes, config: Option<Bytes> },
    /// Waiting for artifact reads in the current round.
    Reading { run: Handle<SuspendedReaction>, targets: Vec<ErasedRef>, slots: Vec<Slot>, next_ask: u32, remaining: u32 },
    /// Waiting for view queries in the current round.
    Querying { run: Handle<SuspendedReaction>, queried_views: Vec<ViewName>, answers: Vec<Answer> },
    /// Finished or stopping; every resource handle has been released.
    Done,
}

/// One read of a reaction's round.
#[derive(Bound)]
enum Slot {
    Waiting,
    Found(Bytes),
    Missing,
}

/// One query of a reaction's round.
#[derive(Bound)]
enum Answer {
    Waiting,
    Got(ViewAnswer),
}

/// One view's reply to a reaction's query.
#[derive(Bound)]
enum ViewAnswer {
    Answer { kind_key: KindKey, kind_id: KindId, payload: Bytes },
    Fault { detail: Utf8 },
}

#[actor(key = u64, parent = Reactors, depends(Journal))]
impl Reaction {
    /// Takes the shared compiled bundle handle and subscribes to `Stop`, doing no WebAssembly work inside the parent's
    /// spawn turn.
    fn begin(config: ReactionConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let code = turn.take(config.code)?;
        turn.subscribe::<Stop>();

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
            stage: Stage::Ready { code, entry: config.entry, config: config.config },
        })
    }

    /// Instantiates the reaction and runs its first WebAssembly step on this actor's own worker thread.
    #[tell]
    fn start(&mut self, _: StartReaction, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        let Stage::Ready { code, entry, config } = mem::replace(&mut self.stage, Stage::Done) else {
            return Ok(());
        };
        let Ok(entry) = unpack::<Entry>(turn.read(&entry)) else {
            let _ = turn.give(code)?;
            return turn.unguarded(|turn| {
                self.finish_fault(ReactorFaultReason::Failed, text!("the reaction's entry does not read"), turn)
            });
        };
        let config = config.map(|bytes| turn.read(&bytes).to_vec());
        let limits = ReactionLimits {
            fuel_per_reaction: self.fuel_limit,
            memory_limit_bytes: usize::try_from(self.memory_limit_bytes).unwrap_or(usize::MAX),
        };
        let step = turn.resource(&code)?.start(ReactorStart { name: self.reference.name, entry, config }, limits);
        let _ = turn.give(code)?;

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
    fn view_failed(&mut self, ViewFailed { view }: ViewFailed, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        self.views.remove(&view);
        let waits_on_view = matches!(
            &self.stage,
            Stage::Querying { queried_views, .. } if queried_views.contains(&view)
        );
        if !waits_on_view {
            return Ok(());
        }
        let stage = mem::replace(&mut self.stage, Stage::Done);
        turn.unguarded(|turn| {
            release(stage, turn)?;
            self.finish_fault(ReactorFaultReason::ViewUnavailable, text!("a view the reactor queries failed"), turn)
        })
    }

    /// The program is stopping: release any held resource handles and close immediately.
    #[on]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let stage = mem::replace(&mut self.stage, Stage::Done);
        release(stage, turn)?;
        turn.close();

        Ok(())
    }

    /// An artifact read of the current round was answered by the journal.
    #[answer]
    fn artifact_read(
        &mut self,
        (answered, ReadingArtifact { index }): (Answered<ArtifactRead>, ReadingArtifact),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::Reading { targets, slots, next_ask, remaining, .. } = &mut self.stage else {
            return Ok(());
        };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let (Some(target), Some(slot)) = (targets.get(index).copied(), slots.get_mut(index)) else {
            return Ok(());
        };
        let resolved = match answered {
            Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload })
                if kind_key == target.kind_key() && kind_id == target.kind_id() =>
            {
                Slot::Found(payload)
            }
            Answered::Yes(ArtifactRead::Found { .. } | ArtifactRead::Missing) => Slot::Missing,
            Answered::Yes(ArtifactRead::Corrupt) => {
                let stage = mem::replace(&mut self.stage, Stage::Done);
                release(stage, turn)?;
                return self.finish_fault(
                    ReactorFaultReason::Failed,
                    text!("an artifact the reaction read is corrupt"),
                    turn,
                );
            }
            Answered::Yes(ArtifactRead::Failed) => {
                let stage = mem::replace(&mut self.stage, Stage::Done);
                release(stage, turn)?;
                return self.finish_fault(
                    ReactorFaultReason::Failed,
                    text!("an artifact the reaction read could not be read"),
                    turn,
                );
            }
            Answered::No(why) => {
                let stage = mem::replace(&mut self.stage, Stage::Done);
                release(stage, turn)?;
                let detail = text!("an artifact the reaction read could not be read: {why:?}");
                return self.finish_fault(ReactorFaultReason::Failed, detail, turn);
            }
        };
        if matches!(slot, Slot::Waiting) {
            *slot = resolved;
            *remaining = remaining.saturating_sub(1);
        }
        if let Some(next_target) = usize::try_from(*next_ask).ok().and_then(|pos| targets.get(pos).copied()) {
            let ask_index = *next_ask;
            *next_ask = next_ask.saturating_add(1);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: next_target.digest() }, &ReadingArtifact { index: ask_index })?;
        }

        self.resume_when_answered(turn)
    }

    /// A view query of the current round was answered by its runner.
    #[answer]
    fn view_queried(
        &mut self,
        (answered, AskingView { index }): (Answered<ViewQueried>, AskingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(self.stage, Stage::Querying { .. }) {
            return Ok(());
        }
        let reply = match answered {
            Answered::Yes(ViewQueried::Answer { kind_key, kind_id, payload }) => {
                ViewAnswer::Answer { kind_key, kind_id, payload }
            }
            Answered::Yes(ViewQueried::Fault { detail }) => ViewAnswer::Fault { detail },
            Answered::Yes(ViewQueried::NotDeployed | ViewQueried::Faulted) => {
                let stage = mem::replace(&mut self.stage, Stage::Done);
                release(stage, turn)?;
                return self.finish_fault(
                    ReactorFaultReason::ViewUnavailable,
                    text!("a view the reactor queries did not answer"),
                    turn,
                );
            }
            Answered::No(why) => {
                let stage = mem::replace(&mut self.stage, Stage::Done);
                release(stage, turn)?;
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

        self.resume_when_answered(turn)
    }
}

impl Reaction {
    /// Resumes the suspended reaction in place once every read or query of its round has answered.
    fn resume_when_answered(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_answered = match &self.stage {
            Stage::Reading { remaining, .. } => *remaining == 0,
            Stage::Querying { answers, .. } => answers.iter().all(|answer| !matches!(answer, Answer::Waiting)),
            Stage::Ready { .. } | Stage::Done => false,
        };
        if !is_answered {
            return Ok(());
        }

        let (run, input) = match mem::replace(&mut self.stage, Stage::Done) {
            Stage::Reading { run, slots, .. } => {
                let artifacts = slots
                    .into_iter()
                    .map(|slot| match slot {
                        Slot::Found(payload) => Some(turn.read(&payload).to_vec()),
                        Slot::Missing | Slot::Waiting => None,
                    })
                    .collect();
                (run, ReactorResume::Artifacts(artifacts))
            }
            Stage::Querying { run, answers, .. } => {
                let replies = answers
                    .into_iter()
                    .filter_map(|answer| match answer {
                        Answer::Got(ViewAnswer::Answer { kind_key, kind_id, payload }) => {
                            Some(ViewQueryReply::Answer { kind_key, kind_id, payload: turn.read(&payload).to_vec() })
                        }
                        Answer::Got(ViewAnswer::Fault { detail }) => {
                            Some(ViewQueryReply::Fault(Str::copy_str(turn.read_utf8(&detail))))
                        }
                        Answer::Waiting => None,
                    })
                    .collect();
                (run, ReactorResume::Answers(replies))
            }
            stage @ (Stage::Ready { .. } | Stage::Done) => {
                self.stage = stage;
                return Ok(());
            }
        };

        self.resume_loop(run, &input, turn)
    }

    /// Resumes `run` in place with `input` and continues fanning out reads or queries (resuming inline when a round is
    /// empty) until the reaction waits on I/O or finishes.
    fn resume_loop(
        &mut self,
        mut run: Handle<SuspendedReaction>,
        input: &ReactorResume,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match turn.open(&mut run)?.resume_in_place(input) {
            InPlaceReactionStep::Done { batch } => {
                let _ = turn.give(run)?;
                self.finish_done(batch, turn)
            }
            InPlaceReactionStep::Fault { reason, detail } => {
                let _ = turn.give(run)?;
                self.finish_fault(reason, detail, turn)
            }
            InPlaceReactionStep::Suspended { need } => self.advance(run, need, turn),
        }
    }

    /// Fans out reads or queries for `need`, resuming inline if a round is empty.
    fn advance(
        &mut self,
        mut run: Handle<SuspendedReaction>,
        mut need: ReactorNeed,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        loop {
            let empty_input = match &need {
                ReactorNeed::Read(targets) if targets.is_empty() => Some(ReactorResume::Artifacts(Vec::new())),
                ReactorNeed::Query(calls) if calls.is_empty() => Some(ReactorResume::Answers(Vec::new())),
                ReactorNeed::Read(_) | ReactorNeed::Query(_) => None,
            };
            if let Some(input) = empty_input {
                match turn.open(&mut run)?.resume_in_place(&input) {
                    InPlaceReactionStep::Suspended { need: next } => {
                        need = next;
                        continue;
                    }
                    InPlaceReactionStep::Done { batch } => {
                        let _ = turn.give(run)?;
                        return self.finish_done(batch, turn);
                    }
                    InPlaceReactionStep::Fault { reason, detail } => {
                        let _ = turn.give(run)?;
                        return self.finish_fault(reason, detail, turn);
                    }
                }
            }

            match need {
                ReactorNeed::Read(targets) => {
                    let Ok(total) = u32::try_from(targets.len()) else {
                        let _ = turn.give(run)?;
                        return self.finish_fault(
                            ReactorFaultReason::Failed,
                            text!("the reaction asked to read too many artifacts"),
                            turn,
                        );
                    };
                    let initial = total.min(MOST_INFLIGHT_READS);
                    for index in 0..initial {
                        let target = targets[usize::try_from(index).unwrap_or(usize::MAX)];
                        turn.to(path::<Journal>(()))
                            .ask(&ReadArtifact { digest: target.digest() }, &ReadingArtifact { index })?;
                    }
                    let slots = targets.iter().map(|_| Slot::Waiting).collect();
                    self.stage = Stage::Reading { run, targets, slots, next_ask: initial, remaining: total };
                    return Ok(());
                }
                ReactorNeed::Query(calls) => {
                    if let Some(call) = calls.iter().find(|call| !self.reads.contains(&call.view)) {
                        let detail =
                            text!("the reactor queries the view {}, which its manifest does not read", call.view);
                        let _ = turn.give(run)?;
                        return self.finish_fault(ReactorFaultReason::UndeclaredView, detail, turn);
                    }
                    let runners: Option<Vec<_>> =
                        calls.iter().map(|call| self.views.get(&call.view).copied()).collect();
                    let Some(runners) = runners else {
                        let _ = turn.give(run)?;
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
                            let _ = turn.give(run)?;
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
    fn finish_done(&mut self, mut batch: Batch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
        turn: &mut Turn<'_, Self>,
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

/// Releases any resource handle held by `stage`.
fn release(stage: Stage, turn: &mut Turn<'_, Reaction>) -> Result<(), Fault> {
    match stage {
        Stage::Ready { code, .. } => {
            let _ = turn.give(code)?;
        }
        Stage::Reading { run, .. } | Stage::Querying { run, .. } => {
            let _ = turn.give(run)?;
        }
        Stage::Done => {}
    }

    Ok(())
}
