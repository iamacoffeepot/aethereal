//! How the baker answers what it is asked.

use super::worker::{BakeSlab, BakeWorker, BakeWorkerConfig, Slabbed};
use super::{Bake, BakeGround, Baker, BakerConfig, Baking, Document, Pace, Slab, Slabbing, WatchParent};
use crate::{BakeRefused, Baked};
use aethereal_actor::{Answered, Beginning, Ended, Fault, Reply, Spawn, Tick, Turn};
use aethereal_data::Plain;

/// Why a baker does not begin: a slab of no cells would never end a bake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.no_cells")]
pub struct NoCells;

impl Baker {
    pub fn handle_begin(config: BakerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if config.slab_cells == 0 {
            return Err(Fault::new(&NoCells)?);
        }
        if config.pace == Pace::EachTick {
            turn.subscribe::<Tick>();
        }
        // A root has none, and stands as long as its program does. One that is beginning too is not in the engine's table
        // yet, and a watch asked now would show it as ended.
        if turn.parent().is_some() {
            turn.to(turn.me()).send(&WatchParent)?;
        }

        Ok(Self { config, baking: Vec::new(), next: 0 })
    }

    pub fn handle_bake(&mut self, bake: Bake, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.begin_bake(Document::Form { form: bake.form, sculpts: bake.sculpts, detail: bake.detail }, turn)
    }

    pub fn handle_bake_ground(&mut self, bake: BakeGround, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.begin_bake(Document::Ground { terrain: bake.terrain }, turn)
    }

    fn begin_bake(&mut self, document: Document, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        let asker = turn.sender();
        let is_last = |baking: &Baking| baking.asker.id() == asker.id() && baking.document.is_like(&document);
        let last = self.baking.iter().position(is_last);
        if let Some(last) = last {
            self.baking.remove(last).stop(turn)?;
        }

        let number = self.next;
        self.next += 1;
        let config = BakeWorkerConfig { slab_cells: self.config.slab_cells };
        let Ok(worker) = turn.spawn::<BakeWorker>(&number, config) else {
            return Ok(Reply::Now(Baked::Refused(BakeRefused::Interrupted)));
        };
        turn.watch(asker);
        let (held, later) = turn.hold();
        let slab = match self.config.pace {
            Pace::Eager => {
                turn.to(worker).ask(&BakeSlab { document: document.clone() }, &Slabbing { number })?;
                Slab::Asked
            }
            Pace::EachTick => Slab::Waits,
        };
        self.baking.push(Baking { number, asker, document, held, worker, slab });

        Ok(Reply::Later(later))
    }

    /// Asks for the next slab of the oldest bake, unless one is still being made.
    pub fn handle_tick(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_busy = self.baking.iter().any(|baking| baking.slab == Slab::Asked);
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

    pub fn handle_slabbed(
        &mut self,
        (answered, Slabbing { number }): (Answered<Slabbed>, Slabbing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        // One that was let go is no longer here.
        let Some(place) = self.baking.iter().position(|baking| baking.number == number) else {
            return Ok(());
        };
        let baked = match answered {
            Answered::Yes(Slabbed::More) => {
                let baking = &mut self.baking[place];
                match self.config.pace {
                    Pace::Eager => {
                        let slab = BakeSlab { document: baking.document.clone() };
                        turn.to(baking.worker).ask(&slab, &Slabbing { number })?;
                    }
                    Pace::EachTick => baking.slab = Slab::Waits,
                }
                return Ok(());
            }
            Answered::Yes(Slabbed::Done(baked)) => baked,
            // A worker that did not answer may stand yet, and nobody else would close it.
            Answered::No(_) => return self.baking.remove(place).stop(turn),
        };
        let baking = self.baking.remove(place);
        turn.answer(baking.held, &baked)?;

        Ok(())
    }

    /// Stops every bake, and closes.
    pub fn stand_down(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for baking in self.baking.drain(..) {
            baking.stop(turn)?;
        }
        turn.close();

        Ok(())
    }

    pub fn handle_ended(&mut self, ended: &Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let gone = ended.actor().id();
        let is_orphaned = turn.parent().is_some_and(|parent| parent.id() == gone);
        if is_orphaned {
            return self.stand_down(turn);
        }

        for baking in self.baking.extract_if(.., |baking| baking.asker.id() == gone) {
            turn.interrupt(baking.worker)?;
        }

        Ok(())
    }
}

impl Baking {
    /// Ends its worker, whatever it is at, and answers its asker `Interrupted`.
    fn stop(self, turn: &mut Turn<'_, Baker>) -> Result<(), Fault> {
        turn.interrupt(self.worker)?;
        turn.answer(self.held, &Baked::Refused(BakeRefused::Interrupted))?;

        Ok(())
    }
}

impl Document {
    /// Whether an asker's newer one of these takes the place of the other.
    const fn is_like(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Form { .. }, Self::Form { .. }) | (Self::Ground { .. }, Self::Ground { .. }))
    }
}
