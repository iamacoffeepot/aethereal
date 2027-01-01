//! Shared replaceable baking daemon supervised by [`Daemons`] (ADR-0075, ADR-0076).

use super::bakes::{BakerCore, prepare_begin};
use super::cache::BakeCache;
use super::worker::{BakeWorker, Slabbed};
use super::{Bake, BakeGround, BakerConfig, InFlight, Pace, Slabbing};
use crate::Baked;
use aethereal_actor::{Answered, Beginning, Ended, Fault, Portability, Reply, Tick, Turn, Upgrades, actor};
use aethereal_daemons::{Daemons, Stop};
use aethereal_data::{Bound, Ephemeral, Plain};

/// Configuration overrides for [`BakerDaemon`] when launched by [`Daemons`].
///
/// `Daemons` encodes missing configuration as `{}` via JSON schema decoding, so every field is optional at this
/// ingress boundary and resolves immediately to [`BakerConfig`] in `begin`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "ichor.mesh.baker_daemon_config")]
pub struct BakerDaemonConfig {
    /// When a bake's next slab is asked for.
    pub pace: Option<Pace>,
    /// How many cells a slab has, which is refused at 0.
    pub slab_cells: Option<u32>,
    /// Maximum bytes of baked meshes retained in the content-addressed GDSF cache (`0` disables caching).
    pub cache_bytes: Option<u64>,
}

impl BakerDaemonConfig {
    /// Resolves omitted fields against [`BakerConfig::default`].
    #[must_use]
    pub fn resolve(self) -> BakerConfig {
        let defaults = BakerConfig::default();
        BakerConfig {
            pace: self.pace.unwrap_or(defaults.pace),
            slab_cells: self.slab_cells.unwrap_or(defaults.slab_cells),
            cache_bytes: self.cache_bytes.unwrap_or(defaults.cache_bytes),
        }
    }
}

impl From<BakerConfig> for BakerDaemonConfig {
    fn from(config: BakerConfig) -> Self {
        Self { pace: Some(config.pace), slab_cells: Some(config.slab_cells), cache_bytes: Some(config.cache_bytes) }
    }
}

/// Shared replaceable baking daemon supervised by [`Daemons`] (ADR-0075, ADR-0076).
///
/// Speaks [`Baking`](super::Baking) and [`Supervised`](aethereal_daemons::Supervised), sharing a content-addressed
/// GDSF [`BakeCache`] and in-flight request coalescing across every caller.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "ichor.mesh.baker_daemon")]
pub struct BakerDaemon {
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

impl BakerDaemon {
    fn core(&mut self) -> BakerCore<'_> {
        BakerCore { config: &self.config, baking: &mut self.baking, next: &mut self.next, cache: &mut self.cache }
    }
}

#[actor(parent = Daemons, replaceable, spawns(BakeWorker))]
impl BakerDaemon {
    fn begin(config: BakerDaemonConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let config = config.resolve();
        let cache = prepare_begin(config, turn)?;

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
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

    /// An asker or a worker ended.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.core().handle_ended(&ended, turn)
    }
}
