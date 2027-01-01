//! The actors and protocol that bake for whoever asks them, and how a program sets them up (ICDR-0001, ICDR-0002).

mod bakes;
#[cfg(feature = "host")]
mod bootstrap;
mod cache;
mod daemon;
#[cfg(all(test, feature = "host"))]
mod tests;
mod worker;

pub use cache::{BakeCache, BakeKey, DEFAULT_CACHE_BYTES, DetailKey};
pub use daemon::{BakerDaemon, BakerDaemonConfig};
pub use worker::BakeWorker;

use crate::{Baked, Detail};
use aethereal_actor::{
    ActorRef, Answered, Anywhere, Beginning, Bytes, Ended, ErasedActorRef, Fault, Held, Portability, Reply, Tick, Turn,
    Upgrades, actor, protocol,
};
use aethereal_data::{Bound, Ephemeral, Plain};
use bakes::{BakerCore, prepare_begin};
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

/// What [`Baker`] and [`BakerDaemon`] are set up with, by a program that knows its host.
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
    /// Maximum bytes of baked meshes retained in the content-addressed GDSF cache (`0` disables caching).
    #[flag]
    pub cache_bytes: u64,
}

impl Default for BakerConfig {
    /// For a host with a crew: about 5 milliseconds a slab on a desktop's core, with a 128 MiB bake cache.
    fn default() -> Self {
        Self { pace: Pace::Eager, slab_cells: 4096, cache_bytes: DEFAULT_CACHE_BYTES }
    }
}

/// Asks a baker speaking [`Baking`] for the meshes of a form and of what it wears. Answered with [`Baked`].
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

/// Asks a baker speaking [`Baking`] for the ground's mesh, a cell's two triangles as `Heights` cuts them. Answered
/// with [`Baked`].
///
/// An asker's newer one takes the place of its last, as with [`Bake`], and neither takes the place of the other.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "ichor.mesh.bake_ground")]
pub struct BakeGround {
    /// A `Terrain`, as plain data.
    pub terrain: Bytes,
}

/// Protocol spoken by every baking actor ([`Baker`] and [`BakerDaemon`]).
#[protocol(Bake(answers = Baked), BakeGround(answers = Baked))]
pub struct Baking;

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
    baking: Vec<InFlight>,
    /// The number of the next bake.
    #[upgrade(required)]
    next: u64,
    /// Content-addressed GDSF cache of baked forms; rebuilt cleanly after upgrade.
    #[upgrade(reset = Ephemeral::new(BakeCache::new(config.cache_bytes)))]
    cache: Ephemeral<BakeCache>,
}

/// One caller waiting on an in-flight bake.
#[derive(Bound)]
struct Waiter {
    asker: ErasedActorRef,
    held: Held<Baked>,
}

/// A bake being made, possibly coalescing multiple waiting askers onto one [`BakeWorker`].
#[derive(Bound)]
struct InFlight {
    number: u64,
    key: BakeKey,
    document: Document,
    waiters: Vec<Waiter>,
    worker: ActorRef<BakeWorker>,
    slab: Slab,
    slabs_done: u64,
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

impl Baker {
    fn core(&mut self) -> BakerCore<'_> {
        BakerCore { config: &self.config, baking: &mut self.baking, next: &mut self.next, cache: &mut self.cache }
    }
}

#[actor(parent = Anywhere, spawns(BakeWorker))]
impl Baker {
    fn begin(config: BakerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let cache = prepare_begin(config, turn)?;
        // A root has none, and stands as long as its program does. One that is beginning too is not in the engine's
        // table yet, and a watch asked now would show it as ended.
        if turn.parent().is_some() {
            turn.to(turn.me()).send(&WatchParent)?;
        }

        Ok(Self { config, baking: Vec::new(), next: 0, cache })
    }

    #[request]
    fn bake(&mut self, bake: Bake, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.core().handle_bake(bake, turn)
    }

    #[request]
    fn bake_ground(&mut self, bake: BakeGround, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.core().handle_bake_ground(bake, turn)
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
        self.core().stand_down(turn)
    }

    #[on]
    fn tick(&mut self, _: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.core().handle_tick(turn)
    }

    /// A slab is done, or its worker ended.
    #[answer]
    fn slabbed(&mut self, slab: (Answered<Slabbed>, Slabbing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.core().handle_slabbed(slab, turn)
    }

    /// An asker, a worker, or the parent ended.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_orphaned = turn.parent().is_some_and(|parent| parent.id() == ended.actor().id());
        if is_orphaned {
            return self.core().stand_down(turn);
        }

        self.core().handle_ended(&ended, turn)
    }
}
