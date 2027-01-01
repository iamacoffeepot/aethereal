//! What is left of a stage once it closes: nothing beneath it, and nothing the renderer made for it.

use super::figure;
use super::spawned::{Depart, FRAME, enter, exhibit, hung, rooms};
use crate::desk::Studio;
use crate::{
    BakerSource, Close, Enter, Entered, EntityId, Grounded, Look, Medium, Replace, Replaced, SetBaker, SetGround, Stage,
};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, ProtocolRef, Unanswered, actor};
use aethereal_ichor_mesh::{self as mesh, Baker, BakerConfig, Baking, Pace};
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
        // Disable caching here so EntityId(2) with the same form still spawns an in-flight BakeWorker to tear down.
        let uncached = BakerSource::Owned(BakerConfig { pace: Pace::EachTick, slab_cells: 1 << 22, cache_bytes: 0 });
        let (mut studio, stages) = hung(vec![exhibit(Look::default(), uncached)])?;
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
        assert!(Steps::engine(studio.harness.host()).table().is_live(baker.id()));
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
fn baker_of(studio: &mut Studio, stage: ActorRef<Stage>) -> Result<ProtocolRef<Baking>, Unheard> {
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

/// Holds an independent replacement [`Baker`] for testing [`SetBaker`] handoff.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.ichor.spare_baker")]
struct SpareBaker {
    baker: ActorRef<Baker>,
}

#[actor(spawns(Baker))]
impl SpareBaker {
    fn begin(config: BakerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let baker = turn.spawn::<Baker>(&(), config).expect("spare baker spawns");

        Ok(Self { baker })
    }
}

#[test]
fn a_stage_with_at_baker_swaps_to_a_fresh_baker_via_set_baker() -> Result<(), Unheard> {
    // Catches `BakerSource::At(ProtocolRef<Baking>)` or `SetBaker` failing to update `Stage`, `Company`, or existing
    // `Performer`s when an external baker generation stops and is replaced by a fresh one.
    let mut studio = Studio::offscreen(Size { width: 160, height: 120 }, TextureFormat::Rgba8Srgb)?;
    let stage = studio.harness.root::<Stage>();
    let first_baker = studio.harness.root::<Baker>();
    assert_eq!(baker_of(&mut studio, stage)?.id(), first_baker.id());

    // Enter EntityId(1) using the initial `BakerSource::At` baker.
    enter(&mut studio, stage)?;

    // Stand up a replacement baker and close the original one (simulating daemon generation handoff).
    studio.harness.add_root::<SpareBaker>(&(), BakerConfig::default())?;
    studio.harness.settle();
    let spare = studio.harness.root::<SpareBaker>();
    let replacement = studio.harness.state(spare)?.baker.protocol::<Baking>();
    studio.harness.tell(stage, &SetBaker { baker: replacement })?;
    studio.harness.tell(first_baker, &mesh::Close)?;
    studio.harness.settle_blocking();

    assert!(studio.harness.state(first_baker).is_err(), "original baker closed");
    assert_eq!(baker_of(&mut studio, stage)?.id(), replacement.id());

    // Both replacing the existing performer (EntityId(1)) and entering a new entity (EntityId(2)) succeed via the
    // swapped baker without recreating the stage.
    let replacement_character = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    let replaced = studio.harness.ask(stage, &Replace { entity: EntityId(1), character: replacement_character })?;
    assert_eq!(studio.hear(replaced)?, Answered::Yes(Replaced::Replaced(EntityId(1))));

    let newcomer = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    let entered =
        studio.harness.ask(stage, &Enter { entity: EntityId(2), at: RigidPose::IDENTITY, character: newcomer })?;
    assert_eq!(studio.hear(entered)?, Answered::Yes(Entered::Entered(EntityId(2))));

    Ok(())
}
