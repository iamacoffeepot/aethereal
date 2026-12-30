//! A guest that stands up a stage of its own beneath itself, which stands up its baker and its performers: all of Ichor
//! that runs, runs on wasm32, and the program it is loaded into lists none of it (ICDR-0001).

use aethereal_actor::{ActorRef, Beginning, Fault, Portability, Turn, Upgrades, actor};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_ichor_mesh::{BakeWorker, Baker};
use aethereal_ichor_render::{Performer, Stage, StageConfig};

/// Asks for the stage that a [`Showman`] stood up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ichor.find_stage")]
pub struct FindStage;

/// What [`FindStage`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.test.ichor.stage_found")]
pub struct StageFound {
    pub stage: ActorRef<Stage>,
}

/// Has a [`Showman`] close, and tell its stage nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ichor.depart")]
pub struct Depart;

/// The fault of a showman whose stage was refused.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.ichor.no_stage")]
pub struct NoStage {
    pub why: Str,
}

/// Has a stage of its own, which it begins as it is told to.
#[derive(Debug, Bound, Portability, Upgrades)]
#[kind(name = "aether.test.ichor.showman")]
pub struct Showman {
    #[upgrade(required)]
    stage: ActorRef<Stage>,
}

#[actor(spawns(Stage))]
impl Showman {
    fn begin(config: StageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        match turn.spawn::<Stage>(&(), config) {
            Ok(stage) => Ok(Self { stage }),
            Err(refused) => Err(Fault::new(&NoStage { why: text!("{refused}") })?),
        }
    }

    #[request]
    fn find(&mut self, _: FindStage) -> Result<StageFound, Fault> {
        Ok(StageFound { stage: self.stage })
    }

    #[tell]
    fn depart(&mut self, _: Depart, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

aethereal_actor::guest!(Showman, Stage, Performer, Baker, BakeWorker);
