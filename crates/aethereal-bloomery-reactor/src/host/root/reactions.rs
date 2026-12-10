//! Reaction dispatch, one-time bundle compilation caching, child actor spawning, view-failure cancellation, and
//! commit completion on [`Reactors`] (ADR-0065, §4, §6).

use super::reaction::{Reaction, ReactionConfig, ReactionFinished, StartReaction, ViewFailed};
use super::{
    ActiveReaction, ActiveState, Bundle, Commit, Compiled, Compiling, Form, Outcome, PendingSpawn, Phase, Reactors,
    Step,
};
use crate::host::compiler::{
    CompileReactorBundle, ReactorBundleCompiled, ReactorBundleCompiler, ReactorBundleCompilerConfig,
};
use crate::{ReactorAdvanced, ReactorFault, ReactorFaultReason, ReactorName, ViewName};
use aethereal_actor::{Answered, Bytes, Ended, ErasedActorRef, Fault, Spawn, Turn};
use aethereal_bloomery_journal::{Batch, Cause, Entry};
use aethereal_data::{Digest, Str, text, to_bytes};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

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

    /// Starts the reaction of `reactor` to `entry`: refused as a loop when `reactor` already appears on the entry's
    /// causal chain more than `most_loop_iterations` times or when the entry is deeper in causes than
    /// `most_causal_depth`, otherwise compiling its bundle once if needed and spawning a [`Reaction`] child actor.
    fn start(&mut self, reactor: ReactorName, entry: Entry, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.next;
        self.next += 1;
        let Some(deployed) = self.deployed.get(&reactor) else {
            return Ok(());
        };
        let Form::Ready { manifest, config } = &deployed.live.form else {
            return Ok(());
        };
        let reference = deployed.live.reference;
        let loop_budget = deployed.live.loop_budget;
        let reads = manifest.reads.clone();
        let emits = manifest.emits.clone();
        let config = config.clone();
        let seq = entry.seq;
        self.reactions
            .insert(number, ActiveReaction { reactor, seq, reads: reads.clone(), state: ActiveState::Compiling });

        let iterations = self.depths.reentries(seq, reactor);
        if iterations > loop_budget {
            let detail = text!(
                "the reactor {reactor} already ran {iterations} times on this causal chain, past the {loop_budget} loop limit"
            );
            return self.fault(number, ReactorFaultReason::LoopLimit, detail, turn);
        }

        let depth = self.depths.depth(seq);
        if depth > self.config.most_causal_depth {
            let detail = text!(
                "the entry stands behind {depth} causes, past the {} causal depth limit",
                self.config.most_causal_depth
            );
            return self.fault(number, ReactorFaultReason::LoopLimit, detail, turn);
        }

        let digest = reference.bundle.digest();
        let pending = PendingSpawn { number, reactor, reference, entry, reads, emits, config };

        match self.compiled.get_mut(&digest) {
            Some(Compiled::Ready(_)) => self.spawn_reaction(digest, pending, turn),
            Some(Compiled::Compiling { waiting }) => {
                waiting.push(pending);
                Ok(())
            }
            None => {
                let Some(Bundle::Known { wasm, .. }) = self.bundles.get(&digest) else {
                    return self.fault(
                        number,
                        ReactorFaultReason::BundleMissing,
                        text!("the reactor's bundle is not held"),
                        turn,
                    );
                };
                let wasm = wasm.clone();
                self.compile(digest, wasm, pending, turn)
            }
        }
    }

    /// Compiles the reactor bundle `wasm`, whose digest is `digest`, for `pending` and those that come to wait on it,
    /// on a compiler of its own apart from the steps, which answers once it has: the reaction faults at once on a host
    /// that compiles no reactor bundle, or when the compiler is refused its seat (ADR-0072).
    fn compile(
        &mut self,
        digest: Digest,
        wasm: Bytes,
        pending: PendingSpawn,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(compiler) = &self.reactor_compiler else {
            let detail = text!("the host serves no reactor executor");
            return self.fault(pending.number, ReactorFaultReason::Failed, detail, turn);
        };
        let share = turn.resource(compiler)?.share();
        let kept = turn.keep(share)?;
        let given = turn.give(kept)?;
        let key = self.compilers;
        self.compilers += 1;
        let config = ReactorBundleCompilerConfig { compiler: given };
        let child = match turn.spawn::<ReactorBundleCompiler>(&key, config) {
            Ok(child) => child,
            Err(refused) => {
                let detail = text!("the reactor bundle's compiler was refused: {refused:?}");
                return self.fault(pending.number, ReactorFaultReason::Failed, detail, turn);
            }
        };
        let most_fault_detail_bytes = self.config.most_fault_detail_bytes;
        let compile = CompileReactorBundle { bundle_digest: digest, bundle_wasm: wasm, most_fault_detail_bytes };
        turn.to(child).ask(&compile, &Compiling { digest })?;
        self.compiled.insert(digest, Compiled::Compiling { waiting: Vec::from([pending]) });

        Ok(())
    }

    /// One-time compilation of the reactor bundle `digest` finished: cache the shareable resource and spawn every
    /// waiting reaction, or fault them all when compilation failed.
    pub(super) fn bundle_compiled(
        &mut self,
        digest: Digest,
        answered: Answered<ReactorBundleCompiled>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Compiled::Compiling { waiting }) = self.compiled.remove(&digest) else {
            return Ok(());
        };
        if self.phase == Phase::Stopping {
            return Ok(());
        }
        let compiled = match answered {
            Answered::Yes(compiled) => compiled,
            Answered::No(why) => {
                let detail = text!("compiling the reactor bundle did not finish: {why:?}");
                for pending in waiting {
                    self.fault(pending.number, ReactorFaultReason::Failed, detail.clone(), turn)?;
                }
                return Ok(());
            }
        };

        match compiled {
            ReactorBundleCompiled::Ready { code } => {
                let code = turn.take(code)?;
                self.compiled.insert(digest, Compiled::Ready(code));
                for pending in waiting {
                    self.spawn_reaction(digest, pending, turn)?;
                }
                Ok(())
            }
            ReactorBundleCompiled::Fault { reason, detail } => {
                let detail = Str::copy_str(&String::from_utf8_lossy(turn.read(&detail)));
                for pending in waiting {
                    self.fault(pending.number, reason, detail.clone(), turn)?;
                }
                Ok(())
            }
        }
    }

    /// Spawns a [`Reaction`] child actor for `pending` using the cached compiled bundle `digest` and tells it to
    /// start on its own worker partition.
    fn spawn_reaction(
        &mut self,
        digest: Digest,
        pending: PendingSpawn,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Compiled::Ready(code_handle)) = self.compiled.get(&digest) else {
            return self.fault(
                pending.number,
                ReactorFaultReason::BundleMissing,
                text!("the compiled reactor bundle is not held"),
                turn,
            );
        };
        let cloned = turn.resource(code_handle)?.clone();
        let child_handle = turn.keep(cloned)?;
        let code = turn.give(child_handle)?;

        let seq = pending.entry.seq;
        let Ok(entry) = turn.put(to_bytes(&pending.entry)?) else {
            let detail = text!("the entry is larger than the engine's budget for blobs");
            return self.fault(pending.number, ReactorFaultReason::Failed, detail, turn);
        };

        let views: BTreeMap<ViewName, _> =
            self.views.iter().filter_map(|(&name, slot)| slot.serving().map(|runner| (name, runner))).collect();

        let number = pending.number;
        let config = ReactionConfig {
            number,
            reactor: pending.reactor,
            reference: pending.reference,
            seq,
            entry,
            reads: pending.reads,
            emits: pending.emits,
            config: pending.config,
            views,
            code,
            fuel_per_reaction: self.config.reactor_fuel_limit,
            memory_limit_bytes: self.config.reactor_memory_limit_bytes,
            most_intents_per_reaction: self.config.most_intents_per_reaction,
            most_fault_detail_bytes: self.config.most_fault_detail_bytes,
        };
        let child = match turn.spawn::<Reaction>(&number, config) {
            Ok(child) => child,
            Err(refused) => {
                let detail = text!("the reaction actor was not spawned: {refused:?}");
                return self.fault(number, ReactorFaultReason::Failed, detail, turn);
            }
        };
        turn.watch(child);
        turn.to(child).send(&StartReaction)?;
        if let Some(active) = self.reactions.get_mut(&number) {
            active.state = ActiveState::Running { child };
        }

        Ok(())
    }

    /// A [`Reaction`] child finished and sent its terminal batch: queue it on the append lane.
    pub(super) fn on_reaction_finished(&mut self, ReactionFinished { number, batch, outcome }: ReactionFinished) {
        let Some(active) = self.reactions.get_mut(&number) else {
            return;
        };
        if !matches!(active.state, ActiveState::Running { .. }) {
            return;
        }
        active.state = ActiveState::Committing;
        self.lane.push(batch, Commit::Reaction { number, outcome });
    }

    /// A watched [`Reaction`] child ended before sending [`ReactionFinished`]: commit a fault so the barrier does
    /// not stall.
    pub(super) fn on_child_ended(&mut self, ended: &Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.phase == Phase::Stopping {
            return Ok(());
        }
        let crashed = self.reactions.iter().find_map(|(&number, active)| match active.state {
            ActiveState::Running { child } if ErasedActorRef::from(child) == ended.actor() => Some(number),
            ActiveState::Compiling | ActiveState::Running { .. } | ActiveState::Committing => None,
        });
        if let Some(number) = crashed {
            self.fault(number, ReactorFaultReason::Failed, text!("the reaction ended before answering"), turn)?;
        }

        Ok(())
    }

    /// The reaction `number` failed, for `reason`: committed as a fault, its detail cut to `most_fault_detail_bytes`,
    /// with its reactor's advance through the entry, so the entry is not reacted to again.
    pub(super) fn fault(
        &mut self,
        number: u64,
        reason: ReactorFaultReason,
        detail: Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let detail = self.cut(detail);
        let Some(active) = self.reactions.get_mut(&number) else {
            return Ok(());
        };
        let (reactor, seq) = (active.reactor, active.seq);
        active.state = ActiveState::Committing;

        let mut batch = Batch::new();
        batch.event(&ReactorFault { reactor, entry: seq, reason, detail }, Cause::Entry(seq))?;
        batch.event(&ReactorAdvanced { reactor, through: seq }, Cause::Entry(seq))?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return Err(Fault::new(&super::Unput)?);
        };
        self.lane.push(batch, Commit::Reaction { number, outcome: Outcome::Fault });

        Ok(())
    }

    /// The version serving the view `view` failed: notify each running reaction child that reads `view` so any query
    /// waiting on it fails as unavailable instead of waiting for a replacement that swaps in only between reactions.
    pub(super) fn abandon_queries(&mut self, view: ViewName, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let children: Vec<_> = self
            .reactions
            .values()
            .filter_map(|active| match active.state {
                ActiveState::Running { child } if active.reads.contains(&view) => Some(child),
                ActiveState::Compiling | ActiveState::Running { .. } | ActiveState::Committing => None,
            })
            .collect();
        for child in children {
            turn.to(child).send(&ViewFailed { view })?;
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
}
