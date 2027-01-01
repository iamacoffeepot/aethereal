//! The `Guest` actor wrapper implementing `Runs` and `Moving` for wasm guest actors (ADR-0015, ADR-0054).

use super::answering::{Answering, Given};
use super::calls_out::{Checking, lending};
use super::instance::{Instance, stoppable};
use super::replay::{record, replay};
use super::{NO_HANDLE, Running, absent};

use aethereal_actor::records::{Kept, OutHead, StoodRecord, TurnEnds};
use aethereal_actor::{
    BlobId, Broke, Broken, Bytes, Check, DeclaredRef, Fault, HolderSet, Holds, Instances, Item, Keeping, Level, Moving,
    NoDefers, Preparing, Reads, Runs, Seated, Staged, StoodUp, Turning, Unstaged, Upgrade,
};
use aethereal_data::to_bytes;
use std::iter;
use std::mem;

/// An actor whose code runs in a guest's instance, as the engine holds it: the instance is its part's, which it
/// takes from what its part lends each batch and turn.
pub(super) struct Guest {
    pub(super) running: Running,
    pub(super) me: Seated,
    pub(super) lives: Lives,
    pub(crate) declared: DeclaredRef,
    /// What the guest's turns of the batch prepared last asked for, and how far its host has handed them back.
    pub(super) ran: Ran,
    /// What the host gave the batch prepared last, not yet handed to the engine.
    pub(super) given: Given,
}

/// Where a guest actor's state is.
pub(super) enum Lives {
    /// In its part's instance, the one numbered `instance`, under the handle the guest knows it by.
    In { handle: u32, instance: u64 },
    /// Taken out of an instance, as its path and state written at `Within`, with the pins on the blobs they refer to:
    /// out of the one it began in, another part's, or out of its own part's as its move onto its kind's head was
    /// staged (ADR-0054). Taken into its own part's instance at its next batch.
    Out { state: Vec<u8>, carried: Vec<Bytes> },
}

/// What a guest's batch left to hand back.
#[derive(Clone, Copy)]
pub(super) enum Ran {
    /// No batch yet.
    Nothing,
    /// Its turns' records lie where `head` says in the guest's memory: the `next` is to be handed back, and the turns
    /// before it end where `before` says.
    At { head: OutHead, next: u32, before: TurnEnds },
    /// The call that ran them broke, for why it says: every turn of the batch fails.
    Broke(Broke),
    /// The instance the actor lived in is gone, as a trap in a call of another actor dropped it: every turn of the
    /// batch fails, and nothing of the part's instance of its code, made since, is touched (ADR-0015).
    Lost,
}

impl Guest {
    /// Whether the instance the actor lived in is gone, as a trap dropped it: its part has no instance of its code, or
    /// one made since, which does not hold it. It runs nothing there (ADR-0015).
    pub(super) fn is_lost(&self, instances: &mut Instances) -> bool {
        let Lives::In { instance, .. } = self.lives else {
            return false;
        };

        instances.get::<Instance>(self.running.code.key).is_none_or(|held| held.number != instance)
    }

    /// The actor's state, taken out of the code it runs, at `Within`, with a pin on each blob it refers to: out of its
    /// part's instance, which `instances` holds, or as it was taken out of another part's instance it began in.
    ///
    /// # Errors
    ///
    /// Why the call that took it out broke.
    pub(super) fn take_out_state(&mut self, instances: &mut Instances) -> Result<(Vec<u8>, Vec<Bytes>), Broke> {
        let handle = match &self.lives {
            Lives::In { handle, .. } => *handle,
            Lives::Out { state, carried } => return Ok((state.clone(), carried.clone())),
        };
        // An actor in its part's instance is kept there, which only a trap drops, and that ends it.
        let held = instances.get::<Instance>(self.running.code.key).ok_or(Broke::Trapped)?;
        let Lives::Out { state, carried } = held.take_out(handle)? else {
            return Err(Broke::Garbled);
        };
        held.actors.retain(|actor| *actor != self.me);

        Ok((state, carried))
    }

    /// Leaves the instance of the code the actor ran, which drops it when no other actor runs in it (ADR-0015).
    pub(super) fn leave(&self, instances: &mut Instances) {
        let key = self.running.code.key;
        let is_last = instances.get::<Instance>(key).is_some_and(|held| held.actors.is_empty());
        if is_last {
            instances.drop_instance::<Instance>(key);
        }
    }

    /// The actors that end as a call into the instance of the code the actor runs broke, for why `broke` says: the
    /// actor, and every other actor of the instance, which the part drops (ADR-0015).
    pub(super) fn ended(&self, broke: Broke, instances: &mut Instances) -> Vec<(Seated, Fault)> {
        let key = self.running.code.key;
        let others = instances.get::<Instance>(key).map(|held| held.actors.clone()).unwrap_or_default();
        let others = others.into_iter().filter(|actor| *actor != self.me);
        let ended = iter::once(self.me).chain(others).map(|actor| (actor, broke.fault())).collect();
        instances.drop_instance::<Instance>(key);

        ended
    }

    /// The handle the guest keeps the actor under in `held`, its part's instance: taken in first when it was taken out
    /// of another part's.
    ///
    /// # Errors
    ///
    /// Why the call that took it in broke.
    pub(super) fn handle_in(&mut self, held: &mut Instance) -> Result<u32, Broke> {
        let handle = match &self.lives {
            Lives::In { handle, .. } => *handle,
            Lives::Out { state, carried } => {
                // The actor's type is one its code makes, as it began from that code.
                let (of, _) = self.running.code.made_of(self.declared.id()).ok_or(Broke::Garbled)?;
                let handle = held.take_in(of, self.me, state, carried)?;
                held.actors.push(self.me);
                self.lives = Lives::In { handle, instance: held.number };
                handle
            }
        };

        Ok(handle)
    }

    /// Ends in the guest each child the turn between `was` and `ran` stood up and the guest kept in the instance, as the
    /// turn failed: the engine drops it with the rest of what the turn asked for and never ends it, though the guest
    /// still holds its state. Kept out of line, as turns seldom fail.
    #[cold]
    #[inline(never)]
    pub(super) fn end_unkept(&self, was: Ran, ran: Ran, instances: &mut Instances) {
        let (Ran::At { head, before, .. }, Ran::At { before: ends, .. }) = (was, ran) else {
            return;
        };
        let Some(held) = instances.get::<Instance>(self.running.code.key) else {
            return;
        };
        let data = held.memory.data(&held.store);
        let kept: Vec<u32> = (before.stood..ends.stood)
            .filter_map(|index| StoodRecord::read(record(data, head.stood_at, index, StoodRecord::BYTES)?))
            .filter_map(|stood| match stood.held {
                Kept::Here { handle } if handle != NO_HANDLE => Some(handle),
                _ => None,
            })
            .collect();
        for handle in kept {
            held.drop_actor(handle);
        }
    }
}

impl Runs for Guest {
    fn declared(&self) -> DeclaredRef {
        self.declared.clone()
    }

    /// Always: a guest's code is costly to enter, so it runs each batch's turns in one call.
    fn prepares(&self) -> bool {
        true
    }

    /// Runs every turn of the batch in the guest, in one call into its instance, its calls out answered from what the
    /// batch was lent, and keeps what they asked for for [`Self::turn`] to hand back. The guest stops after a turn that
    /// fails or closes it, as the engine does. An actor taken out of the instance it began in, another part's, is
    /// first taken into this part's.
    ///
    /// A blocking turn's call is stopped apart from its code as the turn is asked to stop, its instance trapped at its
    /// next look at its engine's epoch, and the turn fails for it (ADR-0072).
    fn prepare(&mut self, preparing: Preparing<'_>) {
        let cancels = preparing.cancels();
        let (batch, instances, reads, sent) = preparing.hosted();
        // An actor a trap ended runs nothing more, though its ending is folded only once the step is.
        let is_lost = self.is_lost(instances);
        if is_lost {
            self.ran = Ran::Lost;
            return;
        }
        // The engine prepares no batch while a call into a guest is under way, so the instance is never lent out here.
        let read_limit = instances.read_limit();
        let Ok(mut held) =
            instances.lend(self.running.code.key, |number| Instance::load(&self.running.code, read_limit, number))
        else {
            self.ran = Ran::Broke(Broke::Trapped);
            return;
        };
        let handle = match self.handle_in(&mut held) {
            Ok(handle) => handle,
            Err(broke) => {
                instances.put_back(self.running.code.key, held);
                self.ran = Ran::Broke(broke);
                return;
            }
        };
        let (items, len) = held.hand_in(batch, &mut self.given.offered);
        let mut holdings = mem::take(&mut held.holdings);
        let sent_as = mem::take(&mut held.sent_as);
        let Reads { table, made, seats, puts, holds, most_kept_bytes } = reads;
        let lent = Reads { table, made, seats: &mut *seats, puts, holds, most_kept_bytes };
        let lending_with = (&holdings, &sent_as[..], StoodUp::NONE);
        // A batch's guest stands up its own children, whose types its host reads in the call's records.
        let (running, given, spawner) = (&self.running, &mut self.given, &mut NoDefers);
        let mut answering =
            Answering::of(lent, &mut *instances, running, given, lending_with, spawner, self.me).cancelled_by(cancels);
        let Instance { store, memory, turns, last_trap, .. } = &mut *held;
        let called = stoppable(store, cancels, last_trap, |store| {
            lending((store, *memory), &mut answering, |store| turns.call(store, (handle, items, len, sent)))
        });
        let wrote = called.and_then(|out| held.out_head(out));
        // The references a child taken out of the instance in the call holds go with it, so their pins are offered
        // to its turn before the call's own changes, which drop the instance's references to them, are taken in.
        let given = &mut self.given;
        let wrote = wrote.and_then(|wrote| held.offer_taken_out(&wrote, &holdings, given).map(|()| wrote));
        let wrote = wrote.and_then(|wrote| held.take_pins(&wrote, &mut holdings, given).map(|()| wrote));
        let wrote = wrote.and_then(|wrote| held.take_holders(&wrote, &[]).map(|()| wrote));
        held.holdings = holdings;
        held.sent_as = sent_as;
        instances.put_back(self.running.code.key, held);
        self.ran = match wrote {
            Ok(wrote) => Ran::At { head: wrote, next: 0, before: TurnEnds::default() },
            Err(broke) => {
                // Nothing the broken call stood up will be handed to the engine, so every seat it took goes back now.
                given.give_back(|seat| seats.give_back(seat));
                Ran::Broke(broke)
            }
        };
    }

    /// Hands back the next turn [`Self::prepare`] ran: what it asked for, each send checked as a native send is at its
    /// call, and each child it stood up. When the call that ran it broke, the turn fails for why it broke, every
    /// other actor in the instance ends with it, and the part drops the instance (ADR-0015). A turn
    /// that fails gives back the seats the batch took for children it never handed to the engine.
    fn turn(&mut self, _item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault> {
        let (mut hosted, instances) = turning.hosted(&self.declared);
        let replayed = match self.ran {
            Ran::At { head, next, before } => {
                let Instance { number, store, memory, actors, holdings, .. } = self.running.code.instance(instances);
                let data = memory.data(&*store);
                let living = (*number, actors);
                replay(data, &self.running, &head, next, before, &mut self.given, holdings, living, &mut hosted)
                    .map(|(replayed, ends)| (replayed, Ran::At { head, next: next + 1, before: ends }))
            }
            // The engine hands back no turn of a batch it did not prepare: were it to, no record of the turn would be
            // there to read.
            Ran::Nothing => Err(Broke::Garbled),
            Ran::Broke(broke) => Err(broke),
            // The trap that dropped its instance ended every actor of it.
            Ran::Lost => return Err(Broke::Trapped.fault()),
        };
        let (replayed, ran) = match replayed {
            Ok(replayed) => replayed,
            Err(broke) => {
                self.ran = Ran::Broke(broke);
                self.given.give_back(|seat| hosted.give_back(seat));
                // What the broken call left in the instance's memory cannot be trusted, so nothing runs in it again.
                if let Some(held) = instances.get::<Instance>(self.running.code.key) {
                    if let Some(detail) = held.last_trap.take() {
                        hosted.log(self.me, Level::Error, &detail);
                    }
                    hosted.broken(broke, held.actors.iter().copied());
                }
                instances.drop_instance::<Instance>(self.running.code.key);
                return Err(broke.fault());
            }
        };
        let was = mem::replace(&mut self.ran, ran);
        let is_last = matches!(ran, Ran::At { head, next, .. } if next == head.ran);
        let is_failed = replayed.is_err();
        if is_failed {
            self.end_unkept(was, ran, instances);
        }
        let gives_back = !self.given.is_empty() && (is_failed || is_last);
        if gives_back {
            self.given.give_back(|seat| hosted.give_back(seat));
        }

        replayed
    }

    /// Runs the actor's closing turn in its part's instance, each send checked as a native send is at its call,
    /// and drops the instance when it was the last actor in it. An actor taken out of another part's instance is
    /// taken into this part's first. An instance a trap dropped is not loaded again, so an actor of one runs no
    /// closing turn: the trap left its state half changed (ADR-0015).
    fn end(mut self: Box<Self>, closing: aethereal_actor::Closing<'_>) -> Result<(), Fault> {
        let declared = self.declared.clone();
        let (mut hosted, why, instances) = closing.hosted(&declared);
        let key = self.running.code.key;
        let was_trapped = self.is_lost(instances);
        if was_trapped {
            return Ok(());
        }
        // The engine runs no closing turn while a call into a guest is under way, so the instance is never lent out
        // here.
        let read_limit = instances.read_limit();
        let Ok(mut held) = instances.lend(key, |number| Instance::load(&self.running.code, read_limit, number)) else {
            return Ok(());
        };
        let handle = match self.handle_in(&mut held) {
            Ok(handle) => handle,
            Err(broke) => {
                // A call that broke taking the actor in ends every actor in the instance, as a closing turn that
                // broke does.
                if let Some(detail) = held.last_trap.take() {
                    hosted.log(self.me, Level::Error, &detail);
                }
                hosted.broken(broke, held.actors.iter().copied());
                instances.drop_instance::<Instance>(key);
                return Err(broke.fault());
            }
        };
        let mut given = Given::default();
        let mut holdings = mem::take(&mut held.holdings);
        let most_kept_bytes = hosted.most_kept_bytes();
        let (table, seats, puts) = hosted.lent();
        // A closing turn spawns nothing, so no resource is handed on in a call out of it.
        let (mut keeping, mut gifts) = (Keeping::default(), Vec::new());
        let holds = Holds { keeping: &mut keeping, gifts: &mut gifts };
        let reads = Reads { table, made: &(), seats, puts, holds, most_kept_bytes };
        // A closing turn runs no batch, so no sender's type is asked of it.
        let (lent, spawner) = ((&holdings, &[][..], StoodUp::NONE), &mut NoDefers);
        let mut answering = Answering::of(reads, instances, &self.running, &mut given, lent, spawner, self.me);
        let wrote = held.end(handle, why, &mut answering);
        let wrote = wrote.and_then(|wrote| held.take_pins(&wrote, &mut holdings, &given).map(|()| wrote));
        let wrote = wrote.and_then(|wrote| held.take_holders(&wrote, &[]).map(|()| wrote));
        held.holdings = holdings;
        held.actors.retain(|actor| *actor != self.me);
        let replayed = wrote.and_then(|wrote| {
            let Instance { number, store, memory, actors, holdings, .. } = &mut *held;
            let data = memory.data(&*store);
            let living = (*number, actors);
            replay(data, &self.running, &wrote, 0, TurnEnds::default(), &mut given, holdings, living, &mut hosted)
        });
        let (ended, _) = match replayed {
            Ok(replayed) => replayed,
            Err(broke) => {
                // A closing turn that broke ends every other actor in the instance, as a turn that broke does
                // (ADR-0015).
                if let Some(detail) = held.last_trap.take() {
                    hosted.log(self.me, Level::Error, &detail);
                }
                hosted.broken(broke, held.actors.iter().copied());
                instances.drop_instance::<Instance>(key);
                return Err(broke.fault());
            }
        };
        let is_last = held.actors.is_empty();
        if is_last {
            instances.drop_instance::<Instance>(key);
        } else {
            instances.put_back(key, held);
        }

        ended
    }

    fn discard(self: Box<Self>, instances: &mut Instances) {
        let key = self.running.code.key;
        if let Lives::In { handle, instance } = self.lives
            && let Some(held) = instances.get::<Instance>(key)
            && held.number == instance
        {
            held.drop_actor(handle);
            held.actors.retain(|actor| *actor != self.me);
        }
        self.leave(instances);
    }

    /// Always: a guest's code moves onto its kind's head with its publish's group (ADR-0054).
    fn moving(&mut self) -> Option<&mut dyn Moving> {
        Some(self)
    }

    fn state_pins(&self, instances: &mut Instances, visit: &mut dyn FnMut(BlobId)) {
        match &self.lives {
            Lives::Out { carried, .. } => {
                for pin in carried {
                    visit(pin.id());
                }
            }
            Lives::In { .. } => {
                if let Some(held) = instances.get::<Instance>(self.running.code.key) {
                    for &id in held.holdings.blobs.keys() {
                        visit(id);
                    }
                }
            }
        }
    }
}

/// What a guest's move keeps of its new code once it is staged: the code and the head's blob, and the handle the new
/// code's instance, the one numbered `instance` in its part, keeps the actor's new state under (ADR-0054).
pub(super) struct Onto {
    running: Running,
    handle: u32,
    instance: u64,
}

impl Moving for Guest {
    fn is_behind(&mut self, head: BlobId, instances: &mut Instances) -> bool {
        head != self.running.pin.id() && !self.is_lost(instances)
    }

    /// Asks in a call into its instance, which takes it in first when it was taken out of another part's.
    fn ask(&mut self, instances: &mut Instances) -> Result<Upgrade, Broken> {
        let key = self.running.code.key;
        let read_limit = instances.read_limit();
        let instance = instances.get_or_load(key, |number| Instance::load(&self.running.code, read_limit, number));
        let answer = self.handle_in(instance).and_then(|handle| instance.upgrade(handle));

        answer.map_err(|broke| Broken { ended: self.ended(broke, instances) })
    }

    /// Its state is taken out of the code it runs at `Within`, and kept out as it was taken: it runs its old code from
    /// it, taken back in at its next turn, unless its move is committed. Into the head's instance in its part it goes as
    /// it is, when the old and new kinds are the same, or through its new type's `take_over` when their layouts differ;
    /// the new code's instance keeps it apart from the actors that live there until the move is committed. The new
    /// code then reads what it holds again, in a call of its own that makes no call out but a read's proof.
    fn stage(&mut self, head: &Bytes, instances: &mut Instances, check: Check<'_>) -> Result<Staged, Unstaged> {
        let codes = self.running.code.codes.upgrade();
        let code = codes.as_deref().and_then(|codes| codes.read().ok()?.get(&head.id()).cloned());
        let onto = code.and_then(|code| {
            let made = code.of_kind(self.declared.name())?;
            let (of, declared) = code.made_of(made.declared.id())?;
            Some((code, made, of, declared))
        });
        let Some((code, made, of, declared)) = onto else {
            // A head is published only for a blob that makes its kind, so this is code its host lost track of.
            let reason = String::from("the head is not code that makes the kind");
            return Err(Unstaged::Refused { reason, ended: Vec::new() });
        };
        let (state, carried) = match self.take_out_state(instances) {
            Ok(taken) => taken,
            Err(broke) => return Err(Unstaged::Broke(Broken { ended: self.ended(broke, instances) })),
        };

        let old = self.declared.state().nodes();
        let new = declared.state().nodes();
        let read_limit = instances.read_limit();
        let fresh = instances.get_or_load(code.key, |number| Instance::load(&code, read_limit, number));
        let is_same = declared.id() == self.declared.id();
        let taken = if is_same {
            fresh.take_in(of, self.me, &state, &carried).map(Ok)
        } else {
            to_bytes(&*old)
                .map_err(|_| Broke::Garbled)
                .and_then(|schema| fresh.take_over(of, self.me, (&schema, &state), &carried, read_limit))
        };
        let mut checking = Checking { check, relies: HolderSet::default() };
        let checked = match taken {
            Ok(Ok(handle)) => fresh.reread((handle, self.me), check.asks(), &mut checking, read_limit).map(|read| {
                // A new state that does not hold what it must is dropped from the new code's instance.
                if read.is_err() {
                    fresh.drop_actor(handle);
                }
                read.map(|tickets| (handle, tickets))
            }),
            Ok(Err(reason)) => Ok(Err(reason)),
            Err(broke) => Err(broke),
        };
        let instance = fresh.number;
        let is_empty = fresh.actors.is_empty();
        self.lives = Lives::Out { state, carried };

        match checked {
            Ok(Ok((handle, tickets))) => {
                checking
                    .relies
                    .hold_depends(&declared, |path, key, replaceable| checking.check.found(path, key, replaceable));
                let running = Running { code, pin: head.clone() };
                let onto = Onto { running, handle, instance };
                let holds = (checking.relies, tickets);

                Ok(Staged::new(made, absent(&old, &new), holds, Box::new(onto)))
            }
            Ok(Err(reason)) => {
                if is_empty {
                    instances.drop_instance::<Instance>(code.key);
                }
                Err(Unstaged::Refused { reason, ended: Vec::new() })
            }
            Err(broke) => {
                // What the call left in the new code's instance cannot be trusted, so nothing runs in it again
                // (ADR-0015).
                let ended = instances
                    .get::<Instance>(code.key)
                    .map(|held| held.actors.iter().map(|actor| (*actor, broke.fault())).collect())
                    .unwrap_or_default();
                instances.drop_instance::<Instance>(code.key);
                let reason = format!("its new code broke taking it over or reading what it holds: {broke:?}");

                Err(Unstaged::Refused { reason, ended })
            }
        }
    }

    /// Its new state lives in the new code's instance from now on, and the instance of its old code is dropped when no
    /// other actor lives there.
    fn commit(&mut self, staged: Staged, instances: &mut Instances) {
        let declared = staged.made().declared.clone();
        let Ok(onto) = staged.into_host().downcast::<Onto>() else {
            return;
        };
        let Onto { running, handle, instance } = *onto;
        if let Some(fresh) = instances.get::<Instance>(running.code.key) {
            fresh.actors.push(self.me);
        }
        self.leave(instances);
        self.lives = Lives::In { handle, instance };
        self.running = running;
        self.declared = declared;
    }

    /// Its new state is dropped from the new code's instance, which is dropped in turn when no actor lives there.
    /// Nothing when a trap dropped the instance, its new state with it.
    fn unstage(&mut self, staged: Staged, instances: &mut Instances) {
        let Ok(onto) = staged.into_host().downcast::<Onto>() else {
            return;
        };
        let key = onto.running.code.key;
        let Some(fresh) = instances.get::<Instance>(key) else {
            return;
        };
        if fresh.number != onto.instance {
            return;
        }
        fresh.drop_actor(onto.handle);
        if fresh.actors.is_empty() {
            instances.drop_instance::<Instance>(key);
        }
    }
}
