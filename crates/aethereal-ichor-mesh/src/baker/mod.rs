//! The actor that bakes for whoever asks it, and how a program sets it up (ICDR-0001, ICDR-0002).

mod bakes;
#[cfg(feature = "host")]
mod bootstrap;
#[cfg(all(test, feature = "host"))]
mod tests;
mod worker;

pub use worker::BakeWorker;

use crate::{Baked, Detail};
use aethereal_actor::{
    ActorRef, Answered, Anywhere, Beginning, Bytes, Ended, ErasedActorRef, Fault, Held, Portability, Reply, Tick, Turn,
    Upgrades, actor,
};
use aethereal_data::{Bound, Plain};
use worker::Slabbed;

/// When a bake's next slab is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "ichor.mesh.pace")]
pub enum Pace {
    /// As the last is answered: for a host whose crew runs blocking turns apart from its frames.
    #[default]
    Eager,
    /// One at the most each `Tick`, whatever is being baked: for a host with one thread, as a browser has.
    EachTick,
}

/// What [`Baker`] is set up with, by a program that knows its host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.baker_config")]
#[settings]
pub struct BakerConfig {
    /// When a bake's next slab is asked for.
    #[flag]
    pub pace: Pace,
    /// How many cells a slab has, which is refused at 0. One counts for 64 bytes of a sculpt.
    #[flag]
    pub slab_cells: u32,
}

impl Default for BakerConfig {
    /// For a host with a crew: about 5 milliseconds a slab on a desktop's core.
    fn default() -> Self {
        Self { pace: Pace::Eager, slab_cells: 4096 }
    }
}

/// Asks [`Baker`] for the meshes of a form and of what it wears. Answered with [`Baked`].
///
/// An asker's newer one takes the place of its last, which is answered `Interrupted` if it was not made yet.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "ichor.mesh.bake")]
pub struct Bake {
    /// A `Form`, as plain data.
    pub form: Bytes,
    /// Files of sculpts, each worn with the form's bones, expressions, and materials.
    pub sculpts: Vec<Bytes>,
    /// How finely the form is cut.
    pub detail: Detail,
}

/// Asks [`Baker`] for the ground's mesh, a cell's two triangles as `Heights` cuts them. Answered with [`Baked`].
///
/// An asker's newer one takes the place of its last, as with [`Bake`], and neither takes the place of the other.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "ichor.mesh.bake_ground")]
pub struct BakeGround {
    /// A `Terrain`, as plain data.
    pub terrain: Bytes,
}

/// Told to [`Baker`]: closes it. Each bake it still makes is stopped with its worker, and answered `Interrupted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.close")]
pub struct Close;

/// Told by a baker to itself as it begins beneath a parent: to watch it, once whatever began in the same step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.watch_parent")]
pub struct WatchParent;

/// Bakes forms and grounds for whoever asks, each on a blocking child of its own, a slab a turn (ADR-0072).
///
/// It is a root, or any actor's child, and is asked through a reference held, as it stands in no one place. A guest
/// that spawns one lists it and [`BakeWorker`] in its `guest!`. It stands until it is told to [`Close`], and a child
/// closes as well once its parent has ended, however that came about.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "ichor.mesh.baker")]
pub struct Baker {
    #[upgrade(required)]
    config: BakerConfig,
    /// The oldest first.
    #[upgrade(required)]
    baking: Vec<Baking>,
    /// The number of the next bake.
    #[upgrade(required)]
    next: u64,
}

/// A bake being made.
#[derive(Bound)]
struct Baking {
    number: u64,
    asker: ErasedActorRef,
    document: Document,
    held: Held<Baked>,
    worker: ActorRef<BakeWorker>,
    slab: Slab,
}

/// What a bake is made from. An asker has one of each at the most.
#[derive(Debug, Clone, PartialEq, Bound)]
pub enum Document {
    Form { form: Bytes, sculpts: Vec<Bytes>, detail: Detail },
    Ground { terrain: Bytes },
}

/// Where a bake's next slab stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Slab {
    /// The worker has been asked for it.
    Asked,
    /// It waits for a `Tick`.
    Waits,
}

/// What the baker keeps for a slab it asked for: which bake it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.slabbing")]
pub struct Slabbing {
    number: u64,
}

#[actor(parent = Anywhere, spawns(BakeWorker))]
impl Baker {
    fn begin(config: BakerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[request]
    fn bake(&mut self, bake: Bake, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.handle_bake(bake, turn)
    }

    #[request]
    fn bake_ground(&mut self, bake: BakeGround, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.handle_bake_ground(bake, turn)
    }

    #[tell]
    fn watch_parent(&mut self, _: WatchParent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(parent) = turn.parent() {
            turn.watch(parent);
        }

        Ok(())
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stand_down(turn)
    }

    #[on]
    fn tick(&mut self, _: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_tick(turn)
    }

    /// A slab is done, or its worker ended.
    #[answer]
    fn slabbed(&mut self, slab: (Answered<Slabbed>, Slabbing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_slabbed(slab, turn)
    }

    /// An asker ended, or the parent did.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ended(&ended, turn)
    }
}
