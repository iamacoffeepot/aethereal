//! What `Engines` is asked to place in the `Code` of an engine it spawned, and how the ask reaches the store
//! (ADR-0040, ADR-0054).

use super::{Came, Engines, Linked, Spawned, Standing};
use aethereal_actor::{ActorRef, Fault, Held, Reply, Turn};
use aethereal_data::{Bound, Plain};
use aethereal_store::{Module, Placed};

/// What the agent asks of the hub's `place_modules`: stored modules copied into the `Code` of the engine linked as
/// `engine`, which the hub spawned, each at the path it names, for the engine's own `publish` to name. A spawn is asked
/// it by `Engines` as it was asked.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.place_modules")]
pub struct PlaceModules {
    /// The engine whose `Code` the modules go in, by its id.
    #[flag(position)]
    pub engine: u32,
    /// Each stored binary, by a name or its 64-digit hash, and the path in `Code` it is placed at.
    #[flag]
    pub modules: Vec<Module>,
}

/// What `Engines` and a spawn keep for the place they asked on: the request, answered as the place was.
#[derive(Debug, Bound)]
#[kind(name = "aether.link.placing")]
pub struct Placing {
    pub held: Held<Placed>,
}

impl Engines {
    /// Asks the spawn of the engine linked as `place.engine` to place its modules, holding the request until it
    /// answers; an id no engine the hub spawned is linked under is answered `NotLaunched` at once.
    #[allow(clippy::needless_pass_by_value, reason = "a handler's body, it takes and answers what its handler does")]
    pub(super) fn handle_place_modules(
        &mut self,
        place: PlaceModules,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Placed>, Fault> {
        let Some(spawned) = self.linked.get(&place.engine).and_then(Linked::spawned) else {
            return Ok(Reply::Now(Placed::NotLaunched));
        };
        let (held, later) = turn.hold();
        turn.to(spawned).ask(&place, &Placing { held })?;

        Ok(Reply::Later(later))
    }
}

impl Linked {
    /// Its spawn, when the hub spawned it and its token was taken: none for an engine started outside the hub or one
    /// not yet linked.
    fn spawned(&self) -> Option<ActorRef<Spawned>> {
        match &self.standing {
            Standing::Linked { came: Came::Spawned { spawned, .. }, .. } => Some(*spawned),
            Standing::Linked { came: Came::External { .. }, .. } | Standing::Unproven => None,
        }
    }
}
