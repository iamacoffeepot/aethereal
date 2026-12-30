//! What is left of a stage once it closes: nothing beneath it, and nothing the renderer made for it.

use super::figure;
use super::spawned::{Depart, FRAME, OWNED, enter, exhibit, hung, rooms};
use crate::desk::Studio;
use crate::{Close, Enter, EntityId, Grounded, Look, Medium, SetGround, Stage};
use aethereal_actor::{ActorRef, Answered, Unanswered};
use aethereal_ichor_mesh::Baker;
use aethereal_ichor_sdf::RigidPose;
use aethereal_render::Renderer;
use aethereal_render::frame::Size;
use aethereal_render::stats::{FrameStats, SubscribeFrameStats, UnsubscribeFrameStats};
use aethereal_render::texture::TextureFormat;
use aethereal_substrate::harness::{Steps, Turned, Unheard};
use std::collections::BTreeSet;

/// What the renderer counts of the next cycle, and of all it holds.
pub fn counted(studio: &mut Studio) -> Result<FrameStats, Unheard> {
    let renderer = studio.harness.root::<Renderer>();
    studio.harness.tell(renderer, &SubscribeFrameStats)?;
    studio.cycle(FRAME);
    let stats = studio.harness.heard()?;
    studio.harness.tell(renderer, &UnsubscribeFrameStats)?;
    studio.harness.settle();

    Ok(stats)
}

/// The paths of the actors at a stage or beneath one that took a turn of `turns` and are live yet.
fn living(studio: &mut Studio, turns: &[Turned]) -> BTreeSet<String> {
    let table = Steps::engine(studio.harness.host()).table();
    let live = turns.iter().filter(|turned| table.is_live(turned.actor.id));

    live.map(|turned| turned.path.to_string()).filter(|path| path.contains("ichor.render.stage")).collect()
}

/// How an actor above ends a stage, or the stage is told to.
#[derive(Debug, Clone, Copy)]
enum Ends {
    Told,
    Orphaned(Depart),
}

#[test]
fn nothing_outlives_a_stage_however_it_ends() -> Result<(), Unheard> {
    // Catches a stage that outlives its screen, a performer, a baker, or a worker at a bake that outlives its stage, an
    // asker left waiting, and frames that the renderer runs for nobody.
    let (mut empty, _) = hung(Vec::new())?;
    let bare = counted(&mut empty)?;

    for ends in [Ends::Told, Ends::Orphaned(Depart::Closing), Ends::Orphaned(Depart::Failing)] {
        let (mut studio, stages) = hung(vec![exhibit(Look::default(), OWNED)])?;
        let stage = stages[0];
        enter(&mut studio, stage)?;
        let terrain = studio.document(&figure::slope(0.0))?;
        let ground = SetGround { terrain, materials: figure::plain(Medium::Stone) };
        let laid = studio.harness.ask(stage, &ground)?;
        assert_eq!(studio.hear(laid)?, Answered::Yes(Grounded::Set));

        let character = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
        let entering = Enter { entity: EntityId(2), at: RigidPose::IDENTITY, character };
        let entering = studio.harness.ask(stage, &entering)?;
        studio.harness.settle();
        // The worker takes its first turn at the next `Tick`.
        studio.harness.advance(FRAME);
        studio.harness.settle();
        let baker = baker_of(&mut studio, stage)?;
        assert!(studio.harness.state(baker).is_ok());
        let mut turns = studio.turned();
        let stood = living(&mut studio, &turns);
        assert_eq!(stood.len(), 6, "a stage, its baker, a worker, the ground, and two who stand or enter: {stood:?}");

        match ends {
            Ends::Told => studio.harness.tell(stage, &Close)?,
            Ends::Orphaned(depart) => {
                let room = rooms(&mut studio)?[0];
                studio.harness.tell(room, &depart)?;
            }
        }
        studio.harness.settle_blocking();

        turns.extend(studio.turned());
        assert_eq!(living(&mut studio, &turns), BTreeSet::new(), "{ends:?}");
        let blocking = Steps::engine(studio.harness.host()).blocking_in_flight().len();
        assert_eq!(blocking, 0, "{ends:?}: no slab is away");

        assert_eq!(studio.harness.answer(entering)?, Answered::No(Unanswered::Ended), "{ends:?}");
        let left = counted(&mut studio)?;
        assert_eq!((left.alive, left.memory), (bare.alive, bare.memory), "{ends:?}");
    }

    Ok(())
}

/// The baker that `stage` asks.
fn baker_of(studio: &mut Studio, stage: ActorRef<Stage>) -> Result<ActorRef<Baker>, Unheard> {
    Ok(studio.harness.state(stage)?.baker())
}

#[test]
fn a_stage_leaves_the_baker_it_was_handed() -> Result<(), Unheard> {
    // Catches a stage that closes a baker which other stages ask, and a root that takes itself for orphaned.
    let mut studio = Studio::offscreen(Size { width: 160, height: 120 }, TextureFormat::Rgba8Srgb)?;
    let stage = studio.harness.root::<Stage>();
    enter(&mut studio, stage)?;
    let baker = studio.harness.root::<Baker>();
    studio.harness.tell(stage, &Close)?;
    studio.harness.settle_blocking();

    let turns = studio.turned();
    assert_eq!(living(&mut studio, &turns), BTreeSet::new());
    assert!(studio.harness.state(baker).is_ok(), "the baker goes on");

    Ok(())
}
