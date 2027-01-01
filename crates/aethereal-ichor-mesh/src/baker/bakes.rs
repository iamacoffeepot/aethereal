//! Shared baking logic for [`Baker`](super::Baker) and [`BakerDaemon`](super::BakerDaemon): content-addressed GDSF
//! caching, in-flight request coalescing, superseding, and worker lifecycle management.

use super::cache::{BakeCache, BakeKey, DetailKey};
use super::worker::{BakeSlab, BakeWorker, BakeWorkerConfig, Slabbed};
use super::{Bake, BakeGround, BakerConfig, Document, InFlight, Pace, Slab, Slabbing, Waiter};
use crate::{BakeRefused, Baked};
use aethereal_actor::{
    Actor, ActorRef, Answered, Askable, Beginning, Ended, Fault, ListsChild, On, Receives, Reply, Spawn, Tick, Turn,
};
use aethereal_data::{ActorId, Ephemeral, Plain};

/// Why a baker does not begin: a slab of no cells would never end a bake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.no_cells")]
pub struct NoCells;

/// Validates `config`, subscribes to [`Tick`] when pacing each tick, and creates an ephemeral [`BakeCache`].
pub(super) fn prepare_begin<A>(config: BakerConfig, turn: &mut Beginning<'_, A>) -> Result<Ephemeral<BakeCache>, Fault>
where
    A: Actor + Receives<On<Tick>>,
{
    if config.slab_cells == 0 {
        return Err(Fault::new(&NoCells)?);
    }
    if config.pace == Pace::EachTick {
        turn.subscribe::<Tick>();
    }

    Ok(Ephemeral::new(BakeCache::new(config.cache_bytes)))
}

/// Borrowed view of the shared mutable state owned by both [`Baker`](super::Baker) and
/// [`BakerDaemon`](super::BakerDaemon).
pub(super) struct BakerCore<'a> {
    pub config: &'a BakerConfig,
    pub baking: &'a mut Vec<InFlight>,
    pub next: &'a mut u64,
    pub cache: &'a mut BakeCache,
}

impl BakerCore<'_> {
    pub fn handle_bake<A, I, J>(&mut self, bake: Bake, turn: &mut Turn<'_, A>) -> Result<Reply<Baked>, Fault>
    where
        A: Actor + Receives<Ended>,
        A::Spawns: ListsChild<A, BakeWorker, I>,
        ActorRef<BakeWorker>: Askable<A, BakeSlab, Slabbing, J, Answer = Slabbed>,
    {
        self.begin_bake(Document::Form { form: bake.form, sculpts: bake.sculpts, detail: bake.detail }, turn)
    }

    pub fn handle_bake_ground<A, I, J>(
        &mut self,
        bake: BakeGround,
        turn: &mut Turn<'_, A>,
    ) -> Result<Reply<Baked>, Fault>
    where
        A: Actor + Receives<Ended>,
        A::Spawns: ListsChild<A, BakeWorker, I>,
        ActorRef<BakeWorker>: Askable<A, BakeSlab, Slabbing, J, Answer = Slabbed>,
    {
        self.begin_bake(Document::Ground { terrain: bake.terrain }, turn)
    }

    fn begin_bake<A, I, J>(&mut self, document: Document, turn: &mut Turn<'_, A>) -> Result<Reply<Baked>, Fault>
    where
        A: Actor + Receives<Ended>,
        A::Spawns: ListsChild<A, BakeWorker, I>,
        ActorRef<BakeWorker>: Askable<A, BakeSlab, Slabbing, J, Answer = Slabbed>,
    {
        let asker = turn.sender();
        self.supersede(asker.id(), &document, turn)?;

        let key = key_of(&document, turn);
        if let Some(cached) = self.cache.get(&key) {
            return Ok(Reply::Now(Baked::Made(cached)));
        }

        if let Some(existing) = self.baking.iter_mut().find(|entry| entry.key == key) {
            turn.watch(asker);
            let (held, later) = turn.hold();
            existing.waiters.push(Waiter { asker, held });
            return Ok(Reply::Later(later));
        }

        let number = *self.next;
        *self.next = self.next.saturating_add(1);
        let config = BakeWorkerConfig { slab_cells: self.config.slab_cells };
        let Ok(worker) = turn.spawn::<BakeWorker>(&number, config) else {
            return Ok(Reply::Now(Baked::Refused(BakeRefused::Interrupted)));
        };
        turn.watch(asker);
        turn.watch(worker);
        let (held, later) = turn.hold();
        let slab = match self.config.pace {
            Pace::Eager => {
                turn.to(worker).ask(&BakeSlab { document: document.clone() }, &Slabbing { number })?;
                Slab::Asked
            }
            Pace::EachTick => Slab::Waits,
        };
        self.baking.push(InFlight {
            number,
            key,
            document,
            waiters: vec![Waiter { asker, held }],
            worker,
            slab,
            slabs_done: 0,
        });

        Ok(Reply::Later(later))
    }

    /// Supersedes any existing in-flight waiter from `asker_id` for the same document family, stopping a worker only
    /// when its last waiter is removed.
    fn supersede<A: Actor>(
        &mut self,
        asker_id: ActorId,
        document: &Document,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault> {
        let mut index = 0;
        while index < self.baking.len() {
            if self.baking[index].document.is_like(document) {
                let mut removed = Vec::new();
                let mut waiter_index = 0;
                while waiter_index < self.baking[index].waiters.len() {
                    if self.baking[index].waiters[waiter_index].asker.id() == asker_id {
                        removed.push(self.baking[index].waiters.remove(waiter_index));
                    } else {
                        waiter_index += 1;
                    }
                }
                for waiter in removed {
                    turn.answer(waiter.held, &Baked::Refused(BakeRefused::Interrupted))?;
                }
                if self.baking[index].waiters.is_empty() {
                    let orphaned = self.baking.remove(index);
                    turn.interrupt(orphaned.worker)?;
                    continue;
                }
            }
            index += 1;
        }

        Ok(())
    }

    /// Asks for the next slab of the oldest bake, unless one is still being made.
    pub fn handle_tick<A, J>(&mut self, turn: &mut Turn<'_, A>) -> Result<(), Fault>
    where
        A: Actor,
        ActorRef<BakeWorker>: Askable<A, BakeSlab, Slabbing, J, Answer = Slabbed>,
    {
        let is_busy = self.baking.iter().any(|entry| entry.slab == Slab::Asked);
        if is_busy {
            return Ok(());
        }

        if let Some(oldest) = self.baking.first_mut() {
            let slab = BakeSlab { document: oldest.document.clone() };
            turn.to(oldest.worker).ask(&slab, &Slabbing { number: oldest.number })?;
            oldest.slab = Slab::Asked;
        }

        Ok(())
    }

    pub fn handle_slabbed<A, J>(
        &mut self,
        (answered, Slabbing { number }): (Answered<Slabbed>, Slabbing),
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor,
        ActorRef<BakeWorker>: Askable<A, BakeSlab, Slabbing, J, Answer = Slabbed>,
    {
        // One that was let go is no longer here.
        let Some(place) = self.baking.iter().position(|entry| entry.number == number) else {
            return Ok(());
        };
        let baked = match answered {
            Answered::Yes(Slabbed::More) => {
                let entry = &mut self.baking[place];
                entry.slabs_done = entry.slabs_done.saturating_add(1);
                match self.config.pace {
                    Pace::Eager => {
                        let slab = BakeSlab { document: entry.document.clone() };
                        turn.to(entry.worker).ask(&slab, &Slabbing { number })?;
                    }
                    Pace::EachTick => entry.slab = Slab::Waits,
                }
                return Ok(());
            }
            Answered::Yes(Slabbed::Done(baked)) => baked,
            // A worker that did not answer may stand yet, and nobody else would close it.
            Answered::No(_) => return self.baking.remove(place).stop(turn),
        };
        let entry = self.baking.remove(place);
        let cost = entry.slabs_done.saturating_add(1);
        if let Baked::Made(ref form) = baked {
            let size_bytes = form.byte_len(|blob| turn.read(blob).len());
            self.cache.insert(entry.key, form.clone(), size_bytes, cost);
        }
        for waiter in entry.waiters {
            turn.answer(waiter.held, &baked)?;
        }

        Ok(())
    }

    /// Stops every active bake, drops the cache, and closes.
    pub fn stand_down<A: Actor>(&mut self, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
        for entry in self.baking.drain(..) {
            entry.stop(turn)?;
        }
        self.cache.clear();
        turn.close();

        Ok(())
    }

    /// Handles an asker or a [`BakeWorker`] ending.
    pub fn handle_ended<A: Actor>(&mut self, ended: &Ended, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
        let gone = ended.actor().id();

        let mut index = 0;
        while index < self.baking.len() {
            if self.baking[index].worker.id() == gone {
                let entry = self.baking.remove(index);
                for waiter in entry.waiters {
                    turn.answer(waiter.held, &Baked::Refused(BakeRefused::Interrupted))?;
                }
                continue;
            }

            self.baking[index].waiters.retain(|waiter| waiter.asker.id() != gone);
            if self.baking[index].waiters.is_empty() {
                let orphaned = self.baking.remove(index);
                turn.interrupt(orphaned.worker)?;
                continue;
            }

            index += 1;
        }

        Ok(())
    }
}

impl InFlight {
    /// Ends its worker, whatever it is at, and answers every waiting asker `Interrupted`.
    fn stop<A: Actor>(self, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
        turn.interrupt(self.worker)?;
        for waiter in self.waiters {
            turn.answer(waiter.held, &Baked::Refused(BakeRefused::Interrupted))?;
        }

        Ok(())
    }
}

impl Document {
    /// Whether an asker's newer one of these takes the place of the other.
    const fn is_like(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Form { .. }, Self::Form { .. }) | (Self::Ground { .. }, Self::Ground { .. }))
    }
}

/// Computes the content-addressed [`BakeKey`] of `document` via `turn.hash`, without reading blob bytes.
fn key_of<A>(document: &Document, turn: &mut Turn<'_, A>) -> BakeKey {
    match document {
        Document::Form { form, sculpts, detail } => BakeKey::Form {
            form: turn.hash(form),
            sculpts: sculpts.iter().map(|sculpt| turn.hash(sculpt)).collect(),
            detail: DetailKey::from_detail(*detail),
        },
        Document::Ground { terrain } => BakeKey::Ground { terrain: turn.hash(terrain) },
    }
}
