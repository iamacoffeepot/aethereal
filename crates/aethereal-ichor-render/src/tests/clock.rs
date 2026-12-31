//! A stage's own time: slowed, paused, and moved on by a step.

use super::closing::counted;
use super::figure;
use super::suspended::draws_beside;
use crate::desk::{Studio, draws};
use crate::performer::Footprint;
use crate::{Entered, EntityId, Left, Look, Output, Resize, SetMood, Stage, StorybookMood};
use aethereal_actor::Answered;
use aethereal_ichor_rig::{Intent, Wind};
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::Vec3;
use aethereal_render::frame::Size;
use aethereal_render::stats::FrameDrawing;
use aethereal_render::texture::TextureFormat;
use aethereal_substrate::harness::Unheard;
use core::time::Duration;

const FRAME_NANOS: u64 = 16_666_667;
const FRAME: Duration = Duration::from_nanos(FRAME_NANOS);

const BREEZE: Wind = Wind { velocity: Vec3::new(3.0, 0.0, 1.0), gusts: 0.5 };

fn walk() -> Intent {
    Intent { velocity: Vec3::X, facing: Vec3::X, ..Intent::REST }
}

/// A stage on which a woman stands in air that a breeze has begun to move. Every one is the same to the bit.
fn peopled() -> Result<Studio, Unheard> {
    let mut studio = Studio::open()?;
    let woman = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    let entered = studio.enter(1, Vec3::ZERO, woman)?;
    assert_eq!(entered, Answered::Yes(Entered::Entered(EntityId(1))));
    studio.blow(BREEZE)?;
    pass(&mut studio, 3);

    Ok(studio)
}

fn pass(studio: &mut Studio, frames: u32) {
    (0..frames).for_each(|_| studio.pass(FRAME));
}

/// Where she and her soles are, as the stage was last told.
fn stood(studio: &mut Studio) -> Result<Vec<Footprint>, Unheard> {
    Ok(studio.stage()?.scene.footprints.clone())
}

#[test]
fn a_paused_stage_stands_still_while_its_mood_and_camera_move() -> Result<(), Unheard> {
    // Catches a performer or the air that still goes by the engine's time, and a mood or a camera that stops with them.
    let mut studio = peopled()?;
    studio.direct(1, walk())?;
    pass(&mut studio, 30);
    studio.pace(0.0)?;
    pass(&mut studio, 1);
    let before = studio.stage()?.scene.clone();

    let stage = studio.harness.root::<Stage>();
    let mood = StorybookMood::MoonlitDream;
    studio.harness.tell(stage, &SetMood { mood, over_nanos: 60 * FRAME_NANOS })?;
    let eye = RigidPose { translation: Vec3::new(0.4, 1.0, 5.0), ..RigidPose::IDENTITY };
    let look = Look { eye, ..Look::default() };
    studio.see_from(look)?;
    pass(&mut studio, 30);
    let after = &studio.stage()?.scene;
    assert_eq!(after.footprints, before.footprints);
    assert_eq!(after.lights, before.lights);
    assert_eq!((after.air, &after.wakes), (before.air, &before.wakes));
    assert_eq!((after.look, after.mood.since_nanos), (look, 30 * FRAME_NANOS));

    Ok(())
}

#[test]
fn a_paused_stage_is_drawn_in_a_new_mood_and_then_as_it_was() -> Result<(), Unheard> {
    // Catches a pause that holds the picture and not only who is in it, and a figure that creeps from frame to frame.
    if !draws() {
        return Ok(());
    }
    let mut studio = peopled()?;
    studio.pace(0.0)?;
    let morning = studio.picture()?;
    studio.light(StorybookMood::MoonlitDream)?;
    pass(&mut studio, 10);
    let night = studio.picture()?;
    assert!(night.most_apart(&morning).is_some_and(|(most, _)| most > 40), "it is night");

    studio.light(StorybookMood::MorningAtelierPaper)?;
    pass(&mut studio, 10);
    assert_eq!(studio.picture()?.most_apart(&morning).map(|(most, _)| most), Some(0));

    Ok(())
}

#[test]
fn steps_of_a_paused_stage_are_the_ticks_of_one_that_runs() -> Result<(), Unheard> {
    // Catches a step that is scaled, run twice, or not told to someone, and an intent told in a pause that is lost.
    let (mut ran, mut stepped) = (peopled()?, peopled()?);
    stepped.pace(0.0)?;
    let before = stood(&mut stepped)?;
    ran.direct(1, walk())?;
    stepped.direct(1, walk())?;
    pass(&mut stepped, 5);
    assert_eq!(stood(&mut stepped)?, before, "she waits for time to pass");

    for frame in 0..40 {
        ran.pass(FRAME);
        stepped.step(FRAME_NANOS)?;
        stepped.pass(FRAME);
        let (one, other) = (ran.stage()?.scene.clone(), &stepped.stage()?.scene);
        assert_eq!(one.footprints, other.footprints, "frame {frame}");
        assert_eq!((one.air, &one.wakes), (other.air, &other.wakes), "frame {frame}");
    }
    assert_ne!(stood(&mut stepped)?, before);

    let still = stood(&mut stepped)?;
    stepped.step(0)?;
    pass(&mut stepped, 5);
    assert_eq!(stood(&mut stepped)?, still, "a step of nothing");

    Ok(())
}

#[test]
fn a_long_step_is_run_whole_and_one_too_long_not_at_all() -> Result<(), Unheard> {
    // Catches a step cut to the eight a rig runs after a stall, and one of centuries that never ends.
    let (mut ran, mut stepped) = (peopled()?, peopled()?);
    stepped.pace(0.0)?;
    for studio in [&mut ran, &mut stepped] {
        studio.direct(1, walk())?;
    }
    let before = stood(&mut stepped)?;
    stepped.step(u64::MAX)?;
    pass(&mut stepped, 1);
    assert_eq!(stood(&mut stepped)?, before);

    pass(&mut ran, 60);
    stepped.step(60 * FRAME_NANOS)?;
    pass(&mut stepped, 1);
    assert_eq!(stood(&mut stepped)?, stood(&mut ran)?);

    Ok(())
}

#[test]
fn a_step_waits_for_the_tick_whose_frame_shows_it() -> Result<(), Unheard> {
    // Catches performers told of a step on a chain that no stage waits for: a frame could then show her new pose lit and
    // shaded by the last.
    let mut studio = peopled()?;
    studio.direct(1, walk())?;
    studio.pace(0.0)?;
    let before = stood(&mut studio)?;
    studio.step(30 * FRAME_NANOS)?;
    studio.harness.settle_blocking();
    assert_eq!(stood(&mut studio)?, before);

    pass(&mut studio, 1);
    assert_ne!(stood(&mut studio)?, before);

    Ok(())
}

#[test]
fn a_quarter_of_the_time_takes_four_times_the_frames() -> Result<(), Unheard> {
    // Catches parts of a nanosecond or of a step lost to each frame, and a rig given steps of another length.
    let (mut ran, mut slowed) = (peopled()?, peopled()?);
    slowed.pace(0.25)?;
    for studio in [&mut ran, &mut slowed] {
        studio.direct(1, walk())?;
    }
    for frame in 0..40 {
        pass(&mut ran, 1);
        pass(&mut slowed, 4);
        assert_eq!(stood(&mut slowed)?, stood(&mut ran)?, "frame {frame}");
    }

    Ok(())
}

#[test]
fn who_enters_a_paused_stage_is_seen_at_once() -> Result<(), Unheard> {
    // Catches a swap that waits for time to pass: an author who paused to dress a scene would see nobody in it.
    let mut studio = Studio::open()?;
    studio.pace(0.0)?;
    let empty = studio.picture()?;
    let woman = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    assert_eq!(studio.enter(1, Vec3::ZERO, woman)?, Answered::Yes(Entered::Entered(EntityId(1))));
    let entered = stood(&mut studio)?;
    assert_eq!(entered.len(), 1);
    pass(&mut studio, 5);
    assert_eq!(stood(&mut studio)?, entered);

    if draws() {
        assert!(studio.picture()?.most_apart(&empty).is_some_and(|(most, _)| most > 40), "she is drawn");
    }

    Ok(())
}

#[test]
fn a_scale_that_is_no_scale_changes_nothing() -> Result<(), Unheard> {
    // Catches a comparison that a number that is none slips past, and a bad scale taken for a pause or for full speed.
    let mut studio = peopled()?;
    studio.pace(0.25)?;
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0] {
        studio.pace(bad)?;
        pass(&mut studio, 1);
        assert_eq!(studio.stage()?.clock.scale, 0.25, "{bad}");
    }

    Ok(())
}

#[test]
fn one_stage_is_paused_and_another_goes_on() -> Result<(), Unheard> {
    // Catches a scale kept for the whole process and not in the stage that was told it.
    let (mut paused, mut running) = (peopled()?, peopled()?);
    paused.pace(0.0)?;
    let before = stood(&mut paused)?;
    for studio in [&mut paused, &mut running] {
        studio.direct(1, walk())?;
        pass(studio, 30);
    }
    assert_eq!(stood(&mut paused)?, before);
    assert_ne!(stood(&mut running)?, before);

    Ok(())
}

#[test]
fn a_paused_offscreen_stage_rests_at_zero_draws_and_wakes_for_each_change() -> Result<(), Unheard> {
    // Catches a paused offscreen stage that still uploads uniforms or runs GPU passes every cycle, one that pauses
    // before an undrawn cycle has rendered its dirty frame, and one that misses a camera, mood, step, leave, resize,
    // or resume wake-up.
    let small = Size { width: 160, height: 120 };
    let wide = Size { width: 240, height: 160 };
    let mut studio = Studio::offscreen(small, TextureFormat::Rgba8Srgb)?;
    let woman = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    assert_eq!(studio.enter(1, Vec3::ZERO, woman)?, Answered::Yes(Entered::Entered(EntityId(1))));
    studio.direct(1, walk())?;
    assert!(draws_beside(&mut studio)? > 10, "a running stage draws its passes");

    studio.pace(0.0)?;
    assert!(draws_beside(&mut studio)? > 10, "the final paused frame is drawn once");
    assert_eq!(counted(&mut studio)?.drawn, FrameDrawing::Undrawn, "a still paused stage gives no cause to draw");
    assert_eq!(draws_beside(&mut studio)?, 0, "the window redraws without running paused stage passes");

    // Camera move across undrawn cycles must still draw once on the next actual render, then rest again.
    let eye = RigidPose { translation: Vec3::new(0.5, 1.0, 4.5), ..RigidPose::IDENTITY };
    studio.see_from(Look { eye, ..Look::default() })?;
    pass(&mut studio, 4);
    assert!(draws_beside(&mut studio)? > 10, "camera change survives undrawn cycles and draws once");
    assert_eq!(draws_beside(&mut studio)?, 0, "returns to zero draws after drawing camera change");

    // Instant mood change draws once and rests.
    studio.light(StorybookMood::MoonlitDream)?;
    pass(&mut studio, 3);
    assert!(draws_beside(&mut studio)? > 10, "instant mood change draws once");
    assert_eq!(draws_beside(&mut studio)?, 0, "returns to zero draws after instant mood change");

    // Timed mood transition stays active while turning, then draws its final settled frame and rests.
    let stage = studio.harness.root::<Stage>();
    studio.harness.tell(stage, &SetMood { mood: StorybookMood::GoldenRembrandt, over_nanos: 2 * FRAME_NANOS })?;
    assert!(draws_beside(&mut studio)? > 10, "mood turning tick 1 draws");
    assert!(draws_beside(&mut studio)? > 10, "mood turning tick 2 draws final settled palette");
    assert_eq!(draws_beside(&mut studio)?, 0, "mood transition settles back to zero draws");

    // StepStage draws once across undrawn cycles and rests.
    studio.step(FRAME_NANOS)?;
    pass(&mut studio, 3);
    assert!(draws_beside(&mut studio)? > 10, "stepped frame draws once");
    assert_eq!(draws_beside(&mut studio)?, 0, "returns to zero draws after step");

    // Resize while paused swaps in and draws once at the new size, then rests.
    let asked = studio.harness.ask(stage, &Resize { size: wide })?;
    let Answered::Yes(Output::Texture(_)) = studio.hear(asked)? else {
        panic!("paused offscreen resize succeeds");
    };
    assert!(draws_beside(&mut studio)? > 10, "resized paused frame draws once");
    assert_eq!(draws_beside(&mut studio)?, 0, "returns to zero draws after resize");

    // Leaving draws once and rests; unpausing resumes continuous drawing.
    assert_eq!(studio.leave(1)?, Answered::Yes(Left::Left(EntityId(1))));
    assert!(draws_beside(&mut studio)? > 0, "leave draws once to clear removed entity");
    assert_eq!(draws_beside(&mut studio)?, 0, "returns to zero draws after leave");

    studio.pace(1.0)?;
    assert!(draws_beside(&mut studio)? > 0, "unpaused stage draws again");
    assert!(draws_beside(&mut studio)? > 0, "unpaused stage keeps drawing");

    Ok(())
}

#[test]
fn a_paused_window_stage_skips_uniform_writes_when_still_and_wakes_on_change() -> Result<(), Unheard> {
    // Catches a window-targeted stage that keeps writing uniforms or performer storage while paused and still,
    // preventing the renderer from idling.
    let mut studio = peopled()?;
    studio.pace(0.0)?;
    studio.cycle(FRAME);
    assert_eq!(counted(&mut studio)?.drawn, FrameDrawing::Undrawn, "nothing dirties the window when still");

    let eye = RigidPose { translation: Vec3::new(0.3, 1.0, 4.8), ..RigidPose::IDENTITY };
    studio.see_from(Look { eye, ..Look::default() })?;
    let drawn = counted(&mut studio)?.drawn;
    assert!(matches!(drawn, FrameDrawing::Drawn(_)), "camera move wakes the window stage: {drawn:?}");
    assert_eq!(counted(&mut studio)?.drawn, FrameDrawing::Undrawn, "idles again once the change is drawn");

    Ok(())
}
