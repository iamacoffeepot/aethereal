//! A reaction's way through the root: its loop guard, the executor's steps and the reads and queries between them,
//! the check of what it emitted, and its commit with its reactor's advance (ADR-0065, §4, §6).

use super::{
    Answer, Asking, Bundle, Commit, Fetching, Form, Outcome, Reacting, Reaction, Reactors, Slot, Stage, Step, ViewSlot,
    release,
};
use crate::host::executor::SuspendedReaction;
use crate::host::jobs::{Reacted, ReactionResumed, Replied, ResumeReaction, StartReaction, unpack};
use crate::host::mail::{QueryView, ViewQueried};
use crate::{
    ReactorAdvanced, ReactorFault, ReactorFaultReason, ReactorName, ReactorStart, ViewName, ViewQueryCall,
    verify_reaction_output,
};
use aethereal_actor::{Answered, Fault, Handle, Turn, path};
use aethereal_data::to_bytes;
use aethereal_journal::{ArtifactRead, Batch, Cause, Entry, ErasedRef, Journal, ReadArtifact};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

impl Reactors {
    /// Starts the reactions waiting for the entry while fewer than `most_concurrent_reactions` are under way.
    pub(super) fn dispatch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = self.config.most_concurrent_reactions;
        loop {
            let Step::Reacting { entry, queue, running } = &mut self.step else {
                return Ok(());
            };
            if *running >= most {
                return Ok(());
            }
            let Some(reactor) = queue.pop_front() else {
                return Ok(());
            };
            *running += 1;
            let entry = entry.clone();
            self.start(reactor, entry, turn)?;
        }
    }

    /// Starts the reaction of `reactor` to `entry`: refused as a loop when the entry is deeper in causes than
    /// `most_causal_depth`.
    fn start(&mut self, reactor: ReactorName, entry: Entry, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.next;
        self.next += 1;
        let Some(deployed) = self.deployed.get(&reactor) else {
            return Ok(());
        };
        let Form::Ready { manifest } = &deployed.live.form else {
            return Ok(());
        };
        let reference = deployed.live.reference;
        let reads = manifest.reads.clone();
        let seq = entry.seq;
        self.reactions.insert(number, Reaction { reactor, seq, reads, stage: Stage::Stepping });

        let depth = self.depths.depth(seq);
        if depth > self.config.most_causal_depth {
            let detail = format!(
                "the entry stands behind {depth} causes, past the {} a reaction may",
                self.config.most_causal_depth
            );
            return self.fault(number, ReactorFaultReason::LoopLimit, &detail, turn);
        }

        let digest = reference.bundle.digest();
        let Some(Bundle::Known { wasm, .. }) = self.bundles.get(&digest) else {
            return self.fault(number, ReactorFaultReason::BundleMissing, "the reactor's bundle is not held", turn);
        };
        let wasm = wasm.clone();
        let Ok(start) = turn.put(to_bytes(&ReactorStart { name: reference.name, entry })?) else {
            let detail = "the entry is larger than the engine's budget for blobs";
            return self.fault(number, ReactorFaultReason::Failed, detail, turn);
        };
        let start = StartReaction {
            bundle_digest: digest,
            bundle_wasm: wasm,
            start,
            fuel_per_reaction: self.config.reactor_fuel_limit,
            memory_limit_bytes: self.config.reactor_memory_limit_bytes,
            most_fault_detail_bytes: self.config.most_fault_detail_bytes,
        };
        turn.run(&start, &Reacting { number })?;

        Ok(())
    }

    /// The executor took a step of the reaction `number`.
    pub(super) fn step_reaction(
        &mut self,
        number: u64,
        answered: Answered<Reacted>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        // A reaction let go as the program stopped: a suspended reaction the step hands is not taken, so it is dropped
        // as the turn ends.
        let Some(Reaction { stage: Stage::Stepping, .. }) = self.reactions.get(&number) else {
            return Ok(());
        };
        let Answered::Yes(reacted) = answered else {
            return self.fault(number, ReactorFaultReason::Failed, "the executor's job did not finish", turn);
        };

        match reacted {
            Reacted::NeedRead { run, targets } => {
                let run = turn.take(run)?;
                self.read(number, run, targets, turn)
            }
            Reacted::NeedQuery { run, calls } => {
                let run = turn.take(run)?;
                let Ok(calls) = unpack::<Vec<ViewQueryCall>>(turn.read(&calls)) else {
                    let _ = turn.give(run)?;
                    return self.fault(number, ReactorFaultReason::Failed, "the reaction's queries do not read", turn);
                };
                self.query(number, run, calls, turn)
            }
            Reacted::Done { batch } => {
                let Ok(batch) = unpack::<Batch>(turn.read(&batch)) else {
                    let detail = "the reaction's output does not read as a batch";
                    return self.fault(number, ReactorFaultReason::Failed, detail, turn);
                };
                self.done(number, batch, turn)
            }
            Reacted::Fault { reason, detail } => {
                let detail = String::from_utf8_lossy(turn.read(&detail)).into_owned();
                self.fault(number, reason, &detail, turn)
            }
        }
    }

    /// Reads `targets` for the reaction `number`, suspended as `run`, all at once.
    fn read(
        &mut self,
        number: u64,
        run: Handle<SuspendedReaction>,
        targets: Vec<ErasedRef>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        for (index, target) in targets.iter().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: target.digest() }, &Fetching::Read { number, index })?;
        }
        let slots = targets.iter().map(|_| Slot::Waiting).collect();
        self.set(number, Stage::Reading { run, targets, slots });

        self.resume_when_answered(number, turn)
    }

    /// The `index`th read of the reaction `number`'s round was answered: an artifact of another kind than the one asked
    /// for reads as none.
    pub(super) fn artifact_read(
        &mut self,
        number: u64,
        index: u32,
        read: ArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Reaction { stage: Stage::Reading { targets, slots, .. }, .. }) = self.reactions.get_mut(&number)
        else {
            return Ok(());
        };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let (Some(target), Some(slot)) = (targets.get(index), slots.get_mut(index)) else {
            return Ok(());
        };
        *slot = match read {
            ArtifactRead::Found { kind_key, kind_id, payload }
                if kind_key == target.kind_key() && kind_id == target.kind_id() =>
            {
                Slot::Found(payload)
            }
            ArtifactRead::Found { .. } | ArtifactRead::Missing => Slot::Missing,
            // What the journal failed to read is not what it lacks: the reaction is not handed an answer it would not
            // get again, and is let go.
            ArtifactRead::Corrupt | ArtifactRead::Failed => {
                let detail = "an artifact the reaction read could not be read";
                return self.fault(number, ReactorFaultReason::Failed, detail, turn);
            }
        };

        self.resume_when_answered(number, turn)
    }

    /// Asks the views `calls` name for the reaction `number`, suspended as `run`, all at once: a query of a view its
    /// manifest does not read fails it as undeclared, and one of a view not deployed, or serving no version, as
    /// unavailable.
    fn query(
        &mut self,
        number: u64,
        run: Handle<SuspendedReaction>,
        calls: Vec<ViewQueryCall>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(reaction) = self.reactions.get(&number) else {
            let _ = turn.give(run)?;
            return Ok(());
        };
        let undeclared = calls.iter().find(|call| !reaction.reads.contains(&call.view));
        if let Some(call) = undeclared {
            let detail = format!("the reactor queries the view {}, which its manifest does not read", call.view);
            let _ = turn.give(run)?;
            return self.fault(number, ReactorFaultReason::UndeclaredView, &detail, turn);
        }
        let runners: Option<Vec<_>> =
            calls.iter().map(|call| self.views.get(&call.view).and_then(ViewSlot::serving)).collect();
        let Some(runners) = runners else {
            let _ = turn.give(run)?;
            return self.fault(
                number,
                ReactorFaultReason::ViewUnavailable,
                "a view the reactor queries is not deployed, or serves no version",
                turn,
            );
        };

        let count = calls.len();
        for (index, (call, runner)) in calls.into_iter().zip(runners).enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            let Ok(query) = turn.put(call.payload) else {
                let _ = turn.give(run)?;
                let detail = "a query is larger than the engine's budget for blobs";
                return self.fault(number, ReactorFaultReason::Failed, detail, turn);
            };
            turn.to(runner).ask(&QueryView { view: call.view, query }, &Asking::Reaction { number, index })?;
        }
        let answers = (0..count).map(|_| Answer::Waiting).collect();
        self.set(number, Stage::Querying { run, answers });

        self.resume_when_answered(number, turn)
    }

    /// The `index`th query of the reaction `number`'s round was answered: one the view did not answer fails the
    /// reaction as unavailable.
    pub(super) fn query_answered(
        &mut self,
        number: u64,
        index: u32,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Reaction { stage: Stage::Querying { .. }, .. }) = self.reactions.get(&number) else {
            return Ok(());
        };
        let replied = match answered {
            Answered::Yes(ViewQueried::Answer { kind_key, kind_id, payload }) => {
                Replied::Answer { kind_key, kind_id, payload }
            }
            Answered::Yes(ViewQueried::Fault { detail }) => {
                let detail = turn.read_utf8(&detail).as_bytes().to_vec();
                let Ok(detail) = turn.put(detail) else {
                    return Err(Fault::new(&super::Unput)?);
                };
                Replied::Fault { detail }
            }
            Answered::Yes(ViewQueried::NotDeployed | ViewQueried::Faulted) | Answered::No(_) => {
                let detail = "a view the reactor queries did not answer";
                return self.fault(number, ReactorFaultReason::ViewUnavailable, detail, turn);
            }
        };
        let Some(Reaction { stage: Stage::Querying { answers, .. }, .. }) = self.reactions.get_mut(&number) else {
            return Ok(());
        };
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        if let Some(answer) = answers.get_mut(index) {
            *answer = Answer::Got(replied);
        }

        self.resume_when_answered(number, turn)
    }

    /// Resumes the reaction `number` once every read or query of its round is answered.
    fn resume_when_answered(&mut self, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(reaction) = self.reactions.get_mut(&number) else {
            return Ok(());
        };
        let is_answered = match &reaction.stage {
            Stage::Reading { slots, .. } => slots.iter().all(|slot| !matches!(slot, Slot::Waiting)),
            Stage::Querying { answers, .. } => answers.iter().all(|answer| !matches!(answer, Answer::Waiting)),
            Stage::Stepping | Stage::Committing => false,
        };
        if !is_answered {
            return Ok(());
        }

        let (run, input) = match mem::replace(&mut reaction.stage, Stage::Stepping) {
            Stage::Reading { run, slots, .. } => {
                let artifacts = slots
                    .into_iter()
                    .map(|slot| match slot {
                        Slot::Found(payload) => Some(payload),
                        Slot::Missing | Slot::Waiting => None,
                    })
                    .collect();
                (run, ReactionResumed::Artifacts(artifacts))
            }
            Stage::Querying { run, answers } => {
                let answers = answers
                    .into_iter()
                    .filter_map(|answer| match answer {
                        Answer::Got(replied) => Some(replied),
                        Answer::Waiting => None,
                    })
                    .collect();
                (run, ReactionResumed::Answers(answers))
            }
            stage @ (Stage::Stepping | Stage::Committing) => {
                reaction.stage = stage;
                return Ok(());
            }
        };
        let run = turn.give(run)?;
        let most_fault_detail_bytes = self.config.most_fault_detail_bytes;
        turn.run(&ResumeReaction { run, input, most_fault_detail_bytes }, &Reacting { number })?;

        Ok(())
    }

    /// The reaction `number` finished with `batch`: committed with its reactor's advance when it holds to what a
    /// reaction's output must, and as a fault when it does not.
    fn done(&mut self, number: u64, mut batch: Batch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Reaction { reactor, seq, .. }) = self.reactions.get(&number) else {
            return Ok(());
        };
        let (reactor, seq) = (*reactor, *seq);
        let most = usize::try_from(self.config.most_intents_per_reaction).unwrap_or(usize::MAX);
        if let Err(error) = verify_reaction_output(&batch, seq, most) {
            return self.fault(number, error.reason(), &format!("{error}"), turn);
        }

        batch.event(&ReactorAdvanced { reactor, through: seq }, Cause::Entry(seq))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            let detail = "the reaction's output is larger than the engine's budget for blobs";
            return self.fault(number, ReactorFaultReason::Failed, detail, turn);
        };
        self.set(number, Stage::Committing);
        self.commits.push_back(Commit::Reaction { number, batch, outcome: Outcome::Output });

        Ok(())
    }

    /// The reaction `number` failed, for `reason`: committed as a fault, its detail cut to `most_fault_detail_bytes`,
    /// with its reactor's advance through the entry, so the entry is not reacted to again. What it held suspended is
    /// let go.
    pub(super) fn fault(
        &mut self,
        number: u64,
        reason: ReactorFaultReason,
        detail: &str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let detail = self.cut(detail);
        let Some(reaction) = self.reactions.get_mut(&number) else {
            return Ok(());
        };
        let (reactor, seq) = (reaction.reactor, reaction.seq);
        release(mem::replace(&mut reaction.stage, Stage::Committing), turn)?;

        let mut batch = Batch::new();
        batch.event(&ReactorFault { reactor, entry: seq, reason, detail }, Cause::Entry(seq))?;
        batch.event(&ReactorAdvanced { reactor, through: seq }, Cause::Entry(seq))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return Err(Fault::new(&super::Unput)?);
        };
        self.commits.push_back(Commit::Reaction { number, batch, outcome: Outcome::Fault });

        Ok(())
    }

    /// The version serving the view `view` failed: each reaction that reads it and waits on its queries fails as
    /// unavailable, as the runner may hold what it asked for a version warming, which swaps in only between reactions.
    pub(super) fn abandon_queries(&mut self, view: ViewName, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let waiting: Vec<u64> =
            self.reactions.iter().filter(|(_, reaction)| reaction.awaits(&view)).map(|(number, _)| *number).collect();
        for number in waiting {
            self.fault(number, ReactorFaultReason::ViewUnavailable, "a view the reactor queries failed", turn)?;
        }

        Ok(())
    }

    /// The reaction `number` is over, its commit landed: it is no longer under way.
    pub(super) fn finished(&mut self, number: u64) {
        if self.reactions.remove(&number).is_none() {
            return;
        }
        if let Step::Reacting { running, .. } = &mut self.step {
            *running = running.saturating_sub(1);
        }
    }

    /// Moves the reaction `number` to `stage`.
    fn set(&mut self, number: u64, stage: Stage) {
        if let Some(reaction) = self.reactions.get_mut(&number) {
            reaction.stage = stage;
        }
    }
}
