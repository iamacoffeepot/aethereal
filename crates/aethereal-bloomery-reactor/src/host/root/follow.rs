//! The root's reading of the log, and its barrier: each entry a reactor reacts to, or that moves the deployment's head,
//! is reached by every view the reactions to it read before they run, and nothing moves past it until they are
//! committed (ADR-0065, §6).

use super::{Fetching, Form, Paging, PagingLog, Phase, Reactors, Startup, Step, Unfolded, Warm};
use crate::host::mail::{Advance, Swap};
use crate::host::unpack;
use crate::{ReactorName, ReactorSet, matches_subscriptions};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{EntriesRead, Entry, ErasedRef, HeadMoved, Journal, ReadArtifact, ReadEntries, Seq};
use aethereal_data::{Kind, KindId, text};
use alloc::collections::{BTreeSet, VecDeque};
use alloc::vec::Vec;
use core::mem;

/// The most entries the root asks for in one read of the log.
const PAGE_ENTRIES: u32 = 256;

impl Reactors {
    /// Reads the next page of the log: up to the head it began at while it folds, and then, once what it read is all
    /// past the barrier, on from where it read last.
    pub(super) fn follow(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Startup::At(startup) = self.startup else {
            return Ok(());
        };

        if self.phase == Phase::Folding && self.cursors.cursor() >= startup {
            self.phase = Phase::Feeding;
        }

        let since = match self.phase {
            Phase::Folding => self.cursors.cursor(),
            Phase::Feeding if self.pending.is_empty() => self.read,
            Phase::Feeding | Phase::Stopping => return Ok(()),
        };
        let is_idle = self.paging == Paging::Idle;
        let is_behind = since < self.lane.head();
        if is_idle && is_behind {
            turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit: PAGE_ENTRIES }, &PagingLog)?;
            self.paging = Paging::Asked;
        }

        Ok(())
    }

    /// A page of the log was read: each entry not yet folded is folded into the cursors and depths, and as the root
    /// feeds, every entry is kept for the barrier.
    pub(super) fn page_read(
        &mut self,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.paging = Paging::Idle;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            turn.log(Level::Error, format_args!("the reactors' read of the log failed"));
            return Err(Fault::new(&Unfolded { seq: self.cursors.cursor() })?);
        };
        self.lane.advanced(head);
        let Ok(entries) = unpack::<Vec<Entry>>(turn.read(&entries)) else {
            turn.log(Level::Error, format_args!("the reactors' page of the log does not read"));
            return Err(Fault::new(&Unfolded { seq: self.cursors.cursor() })?);
        };

        for entry in entries {
            if entry.seq > self.cursors.cursor() {
                let folded = self.cursors.apply(&entry).map_err(|error| text!("{error}"));
                let folded = folded.and_then(|()| self.depths.apply(&entry).map_err(|error| text!("{error}")));
                if let Err(error) = folded {
                    turn.log(Level::Error, format_args!("the reactors cannot fold the log: {error}"));
                    return Err(Fault::new(&Unfolded { seq: self.cursors.cursor() })?);
                }
            }

            if self.phase == Phase::Feeding && entry.seq > self.read {
                self.read = entry.seq;
                self.pending.push_back(entry);
            }
        }

        Ok(())
    }

    /// Moves the barrier as far as it goes: past entries nothing reacts to at once, to the next that something does,
    /// through its reactions once the views they read have reached it, and through the deployment it makes.
    pub(super) fn drive(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.phase != Phase::Feeding {
            return Ok(());
        }

        loop {
            match &self.step {
                Step::Idle => {
                    self.order_swaps(turn)?;
                    if self.pending.is_empty() {
                        return Ok(());
                    }
                    let stop = self.pending.iter().position(|entry| self.is_barrier(entry));
                    let Some(stop) = stop else {
                        let last = self.pending.back().map_or(self.barrier, |entry| entry.seq);
                        self.pending.clear();
                        self.advance_views(last, turn)?;
                        self.barrier = last;
                        continue;
                    };
                    self.pending.drain(..stop);
                    let Some(entry) = self.pending.pop_front() else {
                        return Ok(());
                    };
                    self.advance_views(entry.seq, turn)?;
                    self.step = Step::Advancing { entry };
                }
                Step::Advancing { .. } => {
                    self.order_swaps(turn)?;
                    if !self.react_when_reached() {
                        return Ok(());
                    }
                }
                Step::Reacting { queue, running, .. } => {
                    if !queue.is_empty() || *running > 0 {
                        return self.dispatch(turn);
                    }
                    self.finish_entry(turn)?;
                }
                Step::Deploying { .. } => return Ok(()),
            }
        }
    }

    /// Whether the barrier stops at `entry`: it moves the deployment's head, or a reactor reacts to it.
    fn is_barrier(&self, entry: &Entry) -> bool {
        self.deployment(entry).is_some() || !self.triggered(entry).is_empty()
    }

    /// The set the deployment's head moves to at `entry`, when it moves it.
    pub(super) fn deployment(&self, entry: &Entry) -> Option<ErasedRef> {
        let is_move = entry.kind_key == HeadMoved::KEY && entry.kind_id == KindId::of::<HeadMoved>();
        if !is_move {
            return None;
        }
        let moved = aethereal_bloomery_program::decode::<HeadMoved>(&entry.payload).ok()?;
        let is_head = moved.symbol == self.config.reactor_set_symbol;
        let is_set = moved.to.kind_key() == ReactorSet::KEY && moved.to.kind_id() == KindId::of::<ReactorSet>();

        (is_head && is_set).then_some(moved.to)
    }

    /// The reactors that react to `entry`: each deployed whose version reacting subscribes to its kind and has not
    /// reacted to it, as its cursor says, nor was added at or after it.
    pub(super) fn triggered(&self, entry: &Entry) -> Vec<ReactorName> {
        self.deployed
            .iter()
            .filter(|(name, deployed)| {
                let Form::Ready { manifest, .. } = &deployed.live.form else {
                    return false;
                };
                let floor = self.cursors.get(name).unwrap_or(Seq::ZERO).max(deployed.activated);
                let subscribes = matches_subscriptions(entry, &manifest.subscribes);
                let unreacted = entry.seq > floor;

                subscribes && unreacted
            })
            .map(|(name, _)| *name)
            .collect()
    }

    /// Tells every view running to fold up to `to`: those retiring too, so a reactor's old version that still reads
    /// one sees it at the entry it reacts to.
    fn advance_views(&mut self, to: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for slot in self.views.values().filter(|slot| slot.active().is_some()) {
            turn.to(slot.runner).send(&Advance { to })?;
        }

        Ok(())
    }

    /// Tells each runner whose new version has warmed to swap it in: only between entries' reactions, so no reaction
    /// sees a view change under it.
    fn order_swaps(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for slot in self.views.values_mut() {
            if let Warm::Warmed(view) = slot.warm {
                turn.to(slot.runner).send(&Swap { view })?;
                slot.warm = Warm::Swapping(view);
            }
        }

        Ok(())
    }

    /// Queues the reactions to the entry the views move to, once no view is swapping and every view they read has
    /// reached it: answers whether it moved on.
    fn react_when_reached(&mut self) -> bool {
        let Step::Advancing { entry } = &self.step else {
            return false;
        };
        let swapping = self.views.values().any(|slot| matches!(slot.warm, Warm::Swapping(_)));
        if swapping {
            return false;
        }

        // The reactors are found again here, not as the barrier stopped: a reactor upgraded as its view swapped in
        // reacts as its new version.
        let triggered = self.triggered(entry);
        let reads: BTreeSet<_> = triggered
            .iter()
            .filter_map(|name| self.deployed.get(name))
            .flat_map(|deployed| deployed.live.reads().iter().copied())
            .collect();
        let unreached = reads.iter().filter_map(|name| self.views.get(name)).any(|slot| {
            let is_active = slot.active().is_some();
            let is_behind = slot.reached < entry.seq;

            is_active && is_behind
        });
        if unreached {
            return false;
        }

        let Step::Advancing { entry } = mem::replace(&mut self.step, Step::Idle) else {
            return false;
        };
        self.step = Step::Reacting { entry, queue: VecDeque::from(triggered), running: 0 };

        true
    }

    /// Every reaction to the entry is committed: the deployment it makes is read, and otherwise the barrier moves to it.
    fn finish_entry(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Step::Reacting { entry, .. } = mem::replace(&mut self.step, Step::Idle) else {
            return Ok(());
        };
        let Some(set) = self.deployment(&entry) else {
            self.barrier = entry.seq;
            return Ok(());
        };
        let seq = entry.seq;
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: set.digest() }, &Fetching::Set { seq })?;
        self.step = Step::Deploying { seq, stage: super::Deploying::Set { reference: set.typed() } };

        Ok(())
    }
}
