//! A stage that nobody sees: nothing passes on it, nothing is drawn, and it goes on from where it was.

use super::closing::counted;
use super::figure;
use super::spawned::{FRAME, OWNED, exhibit};
use crate::desk::{Easel, Studio, draws};
use crate::{Entered, EntityId, Look, Output, Resize, SetMood, SetSuspended, Stage, StorybookMood};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Tick, actor};
use aethereal_data::Bound;
use aethereal_ichor_rig::{Intent, Wind};
use aethereal_math::Vec3;
use aethereal_render::Renderer;
use aethereal_render::frame::Size;
use aethereal_render::readback::{ReadBack, Readable};
use aethereal_render::stats::FrameDrawing;
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_substrate::Host;
use aethereal_substrate::harness::Unheard;
use aethereal_window::Windows;

const SMALL: Size = Size { width: 160, height: 120 };
const WIDE: Size = Size { width: 320, height: 180 };

/// A stage in a texture, on which a woman walks in a breeze as its mood turns.
fn walking() -> Result<Studio, Unheard> {
    let mut studio = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    let woman = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    assert_eq!(studio.enter(1, Vec3::ZERO, woman)?, Answered::Yes(Entered::Entered(EntityId(1))));
    studio.direct(1, Intent { velocity: Vec3::X, facing: Vec3::X, ..Intent::REST })?;
    studio.blow(Wind { velocity: Vec3::new(3.0, 0.0, 1.0), gusts: 0.5 })?;
    let stage = studio.harness.root::<Stage>();
    studio.harness.tell(stage, &SetMood { mood: StorybookMood::MoonlitDream, over_nanos: 2_000_000_000 })?;

    Ok(studio)
}

fn pass(studio: &mut Studio, frames: u32) {
    (0..frames).for_each(|_| studio.pass(FRAME));
}

fn texture(studio: &mut Studio) -> Result<TextureId, Unheard> {
    match studio.output()? {
        Answered::Yes(Output::Texture(texture)) => Ok(texture),
        other => panic!("a stage in a texture hands it out: {other:?}"),
    }
}

/// How many draws the next cycle takes, in which the window is drawn anew for something that is not the stage's.
pub fn draws_beside(studio: &mut Studio) -> Result<u32, Unheard> {
    let renderer = studio.harness.root::<Renderer>();
    let window = studio.harness.host().kept().window();
    let read = studio.harness.ask(renderer, &ReadBack { of: Readable::NextFrame(window) })?;
    let drawn = counted(studio)?.drawn;
    drop(studio.hear(read)?);

    match drawn {
        FrameDrawing::Drawn(drawn) => Ok(drawn.draws),
        FrameDrawing::Undrawn => panic!("the window is drawn"),
    }
}

#[test]
fn a_suspended_stage_goes_on_as_if_no_time_had_passed() -> Result<(), Unheard> {
    // Catches a rig, the air, or a mood that goes on where nobody sees it, and one that catches up at a leap on waking.
    let (mut ran, mut rested) = (walking()?, walking()?);
    pass(&mut ran, 40);
    pass(&mut rested, 20);
    let before = rested.stage()?.scene.clone();
    rested.suspend(true)?;
    pass(&mut rested, 30);
    assert_eq!(rested.stage()?.scene, before);

    rested.suspend(false)?;
    pass(&mut rested, 20);
    assert_ne!(before.footprints, ran.stage()?.scene.footprints);
    assert_eq!(rested.stage()?.scene, ran.stage()?.scene);

    Ok(())
}

#[test]
fn a_suspended_stage_costs_the_gpu_nothing_and_keeps_its_picture() -> Result<(), Unheard> {
    // Catches a frame that the renderer runs whether or not the stage writes to it, whenever anything else on a window
    // changes, a stage that gives it cause to draw by itself, and a picture lost, blank, or jumped as it wakes.
    let mut studio = walking()?;
    pass(&mut studio, 20);
    let shown = texture(&mut studio)?;
    assert!(draws_beside(&mut studio)? > 10, "each of its passes is drawn");
    let before = if draws() {
        Some(studio.picture_in(shown)?)
    } else {
        None
    };

    studio.suspend(true)?;
    studio.cycle(FRAME);
    assert_eq!(counted(&mut studio)?.drawn, FrameDrawing::Undrawn, "nothing asks for a frame");
    assert_eq!(draws_beside(&mut studio)?, 0, "the window alone is drawn");
    if let Some(before) = &before {
        let rested = studio.picture_in(shown)?;
        assert_eq!(rested.most_apart(before).map(|(most, _)| most), Some(0), "it is shown as it was");
    }

    studio.suspend(false)?;
    if let Some(before) = &before {
        let woken = studio.picture_in(shown)?;
        assert_eq!(woken.most_apart(before).map(|(most, _)| most), Some(0), "it goes on from there");
    }
    assert!(draws_beside(&mut studio)? > 10, "each of its passes is drawn again");
    assert_eq!(texture(&mut studio)?, shown);
    if let Some(before) = &before {
        (0..40).for_each(|_| studio.cycle(FRAME));
        assert!(studio.picture_in(shown)?.most_apart(before).is_some_and(|(most, _)| most > 40), "she walks on");
    }

    Ok(())
}

#[test]
fn what_is_asked_of_a_suspended_stage_is_there_as_it_wakes() -> Result<(), Unheard> {
    // Catches a frame of a new size that runs though the stage is suspended, and an entry, a size, or a step that is
    // lost, or swapped in where nobody sees it.
    let mut studio = walking()?;
    let shown = texture(&mut studio)?;
    studio.suspend(true)?;
    let still = studio.character(&figure::woman(), &figure::still(), &figure::materials())?;
    let entering = studio.ask_to_enter(2, Vec3::X, 0.0, still)?;
    let stage = studio.harness.root::<Stage>();
    let resizing = studio.harness.ask(stage, &Resize { size: WIDE })?;
    (0..10).for_each(|_| studio.cycle(FRAME));
    assert_eq!(draws_beside(&mut studio)?, 0, "neither its frame nor the next is drawn");
    assert_eq!(texture(&mut studio)?, shown);
    let scene = &studio.stage()?.scene;
    assert_eq!((scene.width, scene.footprints.len()), (SMALL.width, 1));

    studio.suspend(false)?;
    studio.cycle(FRAME);
    assert_eq!(studio.harness.answer(entering)?, Answered::Yes(Entered::Entered(EntityId(2))));
    let Answered::Yes(Output::Texture(wide)) = studio.harness.answer(resizing)? else {
        panic!("the new size is made");
    };
    assert_ne!(wide, shown);

    let scene = &studio.stage()?.scene;
    assert_eq!((scene.width, scene.footprints.len()), (WIDE.width, 2));
    assert!(draws_beside(&mut studio)? > 10, "the new frame is drawn");

    Ok(())
}

/// Stands up a stage that is not to be seen yet.
#[derive(Bound)]
#[kind(name = "ichor.render.test.attic")]
struct Attic {
    stage: ActorRef<Stage>,
}

#[actor(spawns(Stage))]
impl Attic {
    fn begin(config: crate::StageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let stage = turn.spawn::<Stage>(&(), config).unwrap_or_else(|refused| panic!("a stage stands: {refused}"));
        turn.to(stage).send(&SetSuspended { suspended: true })?;

        Ok(Self { stage })
    }
}

#[test]
fn a_stage_suspended_before_its_frames_are_made_draws_none() -> Result<(), Unheard> {
    // Catches frames that run from when they are made, as the stage had none to pause when it was told.
    let program = Easel::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(Studio::engine())
        .root::<Windows>()
        .root::<Renderer>();
    let mut studio = Studio::over(program.build().map_err(|error| Unheard::Program(error.to_string()))?)?;
    studio.harness.add_root::<Attic>(&(), exhibit(Look::default(), OWNED))?;
    studio.harness.settle_blocking();
    assert_eq!(draws_beside(&mut studio)?, 0);

    let attic = studio.harness.root::<Attic>();
    let stage = studio.harness.state(attic)?.stage;
    studio.harness.tell(stage, &SetSuspended { suspended: false })?;
    studio.cycle(FRAME);

    assert!(draws_beside(&mut studio)? > 0, "its frames are drawn as it wakes");

    Ok(())
}
