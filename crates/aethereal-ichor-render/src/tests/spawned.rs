//! Stages that an actor stood up beneath itself, in a program that has none of its own and no baker.

use super::figure;
use crate::desk::{Easel, HEIGHT, Picture, Studio, WIDTH, draws, from_above};
use crate::{
    BakerSource, Direct, Enter, Entered, EntityId, Look, OutputTexture, SetTimeScale, Stage, StageConfig, StageTarget,
    StorybookMood,
};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Refused, Render, Tick, Turn, actor};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_ichor_mesh::{BakerConfig, DEFAULT_CACHE_BYTES, Pace};
use aethereal_ichor_rig::Intent;
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::Vec3;
use aethereal_render::Renderer;
use aethereal_render::frame::Size;
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_substrate::Host;
use aethereal_substrate::harness::Unheard;
use aethereal_window::Windows;
use core::time::Duration;

pub const FRAME: Duration = Duration::from_micros(16_667);

/// The easel's own size, which a [`Picture`] is read at.
pub const TARGET: StageTarget =
    StageTarget::Texture { size: Size { width: WIDTH, height: HEIGHT }, format: TextureFormat::Rgba8Srgb };

/// A baker of the stage's own, whose slab a tick is a whole figure of these tests.
pub const OWNED: BakerSource =
    BakerSource::Owned(BakerConfig { pace: Pace::EachTick, slab_cells: 1 << 22, cache_bytes: DEFAULT_CACHE_BYTES });

/// The fault of a gallery or a room whose child was refused.
#[derive(Plain)]
#[kind(name = "ichor.render.test.not_hung")]
struct NotHung {
    why: Str,
}

fn hang<T>(spawned: Result<T, Refused>) -> Result<T, Fault> {
    match spawned {
        Ok(child) => Ok(child),
        Err(refused) => Err(Fault::new(&NotHung { why: text!("{refused}") })?),
    }
}

/// Stands up a room for each stage it is to show.
#[derive(Bound)]
#[kind(name = "ichor.render.test.gallery")]
pub struct Gallery {
    rooms: Vec<ActorRef<Room>>,
}

/// What a gallery begins with: what the stage of each room begins with.
#[derive(Bound)]
#[kind(name = "ichor.render.test.exhibits")]
pub struct Exhibits {
    stages: Vec<StageConfig>,
}

#[actor(spawns(Room))]
impl Gallery {
    fn begin(exhibits: Exhibits, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut rooms = Vec::new();
        for (key, stage) in (0..).zip(exhibits.stages) {
            rooms.push(hang(turn.spawn::<Room>(&key, stage))?);
        }

        Ok(Self { rooms })
    }
}

/// The parent of one stage, which knows nothing else of the program it is in.
#[derive(Bound)]
#[kind(name = "ichor.render.test.room")]
pub struct Room {
    stage: ActorRef<Stage>,
}

/// Ends a room, which tells its stage nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.test.depart")]
pub enum Depart {
    Closing,
    Failing,
}

#[actor(key = u64, parent = Gallery, spawns(Stage))]
impl Room {
    fn begin(config: StageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { stage: hang(turn.spawn::<Stage>(&(), config))? })
    }

    #[tell]
    fn depart(&mut self, depart: Depart, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match depart {
            Depart::Closing => {
                turn.close();
                Ok(())
            }
            Depart::Failing => Err(Fault::new(&depart)?),
        }
    }
}

/// The rooms of a program that is [`hung`].
pub fn rooms(studio: &mut Studio) -> Result<Vec<ActorRef<Room>>, Unheard> {
    let gallery = studio.harness.root::<Gallery>();
    Ok(studio.harness.state(gallery)?.rooms.clone())
}

/// A program of a window and a renderer, and a gallery of `stages` with the reference of each.
pub fn hung(stages: Vec<StageConfig>) -> Result<(Studio, Vec<ActorRef<Stage>>), Unheard> {
    let program = Easel::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(Studio::engine())
        .root::<Windows>()
        .root::<Renderer>();
    let mut studio = Studio::over(program.build().map_err(|error| Unheard::Program(error.to_string()))?)?;
    studio.harness.add_root::<Gallery>(&(), Exhibits { stages })?;
    studio.harness.settle_blocking();

    let stages = rooms(&mut studio)?
        .into_iter()
        .map(|room| Ok(studio.harness.state(room)?.stage))
        .collect::<Result<_, Unheard>>()?;

    Ok((studio, stages))
}

pub fn exhibit(look: Look, baker: BakerSource) -> StageConfig {
    StageConfig { target: TARGET, mood: StorybookMood::default(), look, baker }
}

/// Enters the walker of the tests at the origin of `stage`.
pub fn enter(studio: &mut Studio, stage: ActorRef<Stage>) -> Result<(), Unheard> {
    let character = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    let asked = studio.harness.ask(stage, &Enter { entity: EntityId(1), at: RigidPose::IDENTITY, character })?;
    assert_eq!(studio.hear(asked)?, Answered::Yes(Entered::Entered(EntityId(1))));

    Ok(())
}

pub fn texture(studio: &mut Studio, stage: ActorRef<Stage>) -> Result<TextureId, Unheard> {
    let asked = studio.harness.ask(stage, &OutputTexture)?;
    match studio.hear(asked)? {
        Answered::Yes(output) => Ok(output.texture().unwrap_or_else(|| panic!("a texture is handed out: {output:?}"))),
        Answered::No(why) => panic!("the stage answers: {why:?}"),
    }
}

/// How many pixels differ by more than the grain and the rounding do.
fn changed(one: &Picture, other: &Picture) -> usize {
    let is_apart = |(one, other): &(&[u8; 4], &[u8; 4])| one.iter().zip(*other).any(|(a, b)| a.abs_diff(*b) > 24);
    one.0.iter().zip(&other.0).filter(is_apart).count()
}

#[test]
fn a_spawned_stage_bakes_and_paints_what_a_root_does() -> Result<(), Unheard> {
    // Catches a stage or a performer that still looks for a root baker, an own baker that is never ticked, and a texture
    // left undrawn as the program lists no stage to draw.
    if !draws() {
        return Ok(());
    }
    let (mut studio, stages) = hung(vec![exhibit(Look::default(), OWNED)])?;
    let shown = texture(&mut studio, stages[0])?;
    let bare = studio.picture_in(shown)?;
    enter(&mut studio, stages[0])?;
    let spawned = studio.picture_in(shown)?;
    assert!(changed(&spawned, &bare) > 5_000, "the figure shows: {}", changed(&spawned, &bare));

    let mut rooted = Studio::offscreen(Size { width: WIDTH, height: HEIGHT }, TextureFormat::Rgba8Srgb)?;
    let stage = rooted.harness.root::<Stage>();
    let shown = texture(&mut rooted, stage)?;
    rooted.picture_in(shown)?;
    enter(&mut rooted, stage)?;
    let apart = changed(&rooted.picture_in(shown)?, &spawned);
    assert!(apart < 50, "{apart} pixels differ from a root stage's");

    Ok(())
}

#[test]
fn two_spawned_stages_keep_their_own_pictures_and_their_own_time() -> Result<(), Unheard> {
    // Catches frames or entities of one number that two stages of an engine share, a camera that both take, and
    // a pause that holds the other.
    if !draws() {
        return Ok(());
    }
    let above = from_above(4.0);
    let (mut studio, stages) = hung(vec![exhibit(Look::default(), OWNED), exhibit(above, OWNED)])?;
    let [paused, running] = stages[..] else {
        panic!("a stage for each room: {stages:?}");
    };
    enter(&mut studio, paused)?;
    enter(&mut studio, running)?;
    let (paused_in, running_in) = (texture(&mut studio, paused)?, texture(&mut studio, running)?);
    assert_ne!(paused_in, running_in);

    studio.harness.tell(paused, &SetTimeScale { scale: 0.0 })?;
    for stage in [paused, running] {
        let intent = Intent { velocity: Vec3::X, facing: Vec3::X, ..Intent::REST };
        studio.harness.tell(stage, &Direct { entity: EntityId(1), intent })?;
    }
    studio.cycle(FRAME);
    let before = (studio.picture_in(paused_in)?, studio.picture_in(running_in)?);
    assert!(changed(&before.0, &before.1) > 5_000, "each is seen from where its own camera is");

    for _ in 0..40 {
        studio.pass(FRAME);
    }
    let after = (studio.picture_in(paused_in)?, studio.picture_in(running_in)?);
    assert_eq!(after.0.most_apart(&before.0).map(|(most, _)| most), Some(0), "she stands where time does");
    assert!(changed(&after.1, &before.1) > 1_000, "she walks where it goes on");

    Ok(())
}
