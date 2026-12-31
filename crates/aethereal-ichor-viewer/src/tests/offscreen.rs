//! The stage's picture within the screen's, drawn on a real GPU and read back.

use super::booth::{FRAME, Showing};
use crate::camera::CameraPreset;
use crate::playback::{LocomotionMode, SpeedPreset};
use crate::state::{AssetStatus, StagePicture};
use aethereal_data::text;
use aethereal_ichor_render::desk::draws;
use aethereal_ichor_render::{Opens, Stage, StorybookMood};
use aethereal_substrate::harness::Unheard;
use aethereal_ui::assert_screen_clean;
use std::collections::BTreeSet;
use std::vec::Vec;

/// How many of `one`'s pixels are plainly not `other`'s.
fn changed(one: &[[u8; 4]], other: &[[u8; 4]]) -> usize {
    let is_apart = |(one, other): &(&[u8; 4], &[u8; 4])| one.iter().zip(*other).any(|(a, b)| a.abs_diff(*b) > 24);
    one.iter().zip(other).filter(is_apart).count()
}

/// How many colours there are in `pixels`.
fn colours(pixels: &[[u8; 4]]) -> usize {
    pixels.iter().collect::<BTreeSet<_>>().len()
}

/// The canvas as it now shows.
fn shown(showing: &mut Showing) -> Result<Vec<[u8; 4]>, Unheard> {
    let picture = showing.picture()?;
    showing.on_canvas(&picture)
}

#[test]
fn the_stages_picture_is_drawn_in_the_canvas() -> Result<(), Unheard> {
    // Catches a canvas that draws its placeholder over a live picture, a texture sampled before it is drawn or outside its
    // bounds, and a camera that does not see the character it framed.
    if !draws() {
        return Ok(());
    }
    let mut empty = Showing::open()?;
    let without = shown(&mut empty)?;
    let mut showing = Showing::with_figure()?;
    let with = shown(&mut showing)?;
    assert!(colours(&with) > 500, "{} colours", colours(&with));

    // The figure stands upright in a picture wider than it is high, so it covers a part of it and not most.
    let covered = changed(&with, &without);
    assert!((with.len() / 50..with.len() / 2).contains(&covered), "{covered} of {}", with.len());

    Ok(())
}

#[test]
fn a_stage_that_draws_on_a_window_leaves_a_placeholder() -> Result<(), Unheard> {
    // Catches a canvas that draws a texture there is none of, which the renderer refuses the whole list for.
    if !draws() {
        return Ok(());
    }
    let mut showing = Showing::over(Opens::FirstWindow)?;
    assert_eq!(showing.state()?.picture(), StagePicture::Refused);

    let pixels = shown(&mut showing)?;
    let corner = pixels[0];
    let inside = pixels[pixels.len() / 4 + 10];
    assert_ne!(corner, inside, "a line goes round nothing");

    Ok(())
}

#[test]
fn each_preset_shows_another_side() -> Result<(), Unheard> {
    // Catches a button whose look never reaches the stage, and two presets that see the figure from one side.
    if !draws() {
        return Ok(());
    }
    let mut showing = Showing::with_figure()?;
    let mut sides = Vec::new();
    for preset in [CameraPreset::FrontThreeQuarter, CameraPreset::Side, CameraPreset::Behind] {
        showing.press(preset.label())?;
        assert_eq!(showing.state()?.camera_preset(), Some(preset));
        sides.push(shown(&mut showing)?);
    }

    for (one, other) in [(0, 1), (0, 2), (1, 2)] {
        let apart = changed(&sides[one], &sides[other]);
        assert!(apart > sides[one].len() / 50, "{one} and {other}: {apart} of {}", sides[one].len());
    }

    Ok(())
}

#[test]
fn the_ground_is_taken_away_and_laid_again() -> Result<(), Unheard> {
    // Catches ground taken away by a terrain that the stage refuses, which leaves it there with its button out, and
    // ground that is not laid again.
    if !draws() {
        return Ok(());
    }
    let mut showing = Showing::with_figure()?;
    let laid = shown(&mut showing)?;
    showing.press("Ground")?;
    assert!(!showing.state()?.show_ground());
    let without = shown(&mut showing)?;
    assert!(changed(&laid, &without) > laid.len() / 4);

    showing.press("Ground")?;
    assert!(showing.state()?.show_ground());
    assert!(changed(&laid, &shown(&mut showing)?) < laid.len() / 50);

    Ok(())
}

#[test]
fn a_canvas_of_another_size_shows_a_picture_of_that_size() -> Result<(), Unheard> {
    // Catches a canvas that goes on showing the texture that was let go of, or a stage still drawing at the old size, whose
    // figure is then stretched.
    if !draws() {
        return Ok(());
    }
    let mut showing = Showing::with_figure()?;
    let opened = showing.state()?.texture();
    for (width, height) in [(900, 500), (760, 640), (1100, 720)] {
        showing.resize(width, height)?;
        let size = showing.picture_size()?;
        assert_eq!(size, showing.state()?.canvas_size());
        let stage = showing.studio.stage()?;
        assert_eq!((stage.scene.width, stage.scene.height), (size.width, size.height));
        assert!(colours(&shown(&mut showing)?) > 500);
    }
    assert_ne!(showing.state()?.texture(), opened, "the first texture was let go of");

    Ok(())
}

#[test]
fn a_paused_figure_moves_by_steps_alone() -> Result<(), Unheard> {
    // Catches a pause that the stage never hears, a step that does nothing or sets time going again, and a step button
    // that acts on a stage that runs.
    if !draws() {
        return Ok(());
    }
    let mut showing = Showing::with_figure()?;
    showing.press(LocomotionMode::Walk.label())?;
    for _ in 0..30 {
        showing.studio.pass(FRAME);
    }
    let before = showing.studio.soles()?;
    showing.studio.pass(FRAME);
    assert_ne!(showing.studio.soles()?, before, "it walks");

    showing.press("Pause")?;
    let stage = showing.studio.harness.root::<Stage>();
    assert_eq!(showing.studio.harness.state(stage)?.clock.scale, 0.0);
    let (held, picture) = (showing.studio.soles()?, shown(&mut showing)?);
    showing.settle();
    assert_eq!(showing.studio.soles()?, held);
    assert_eq!(changed(&shown(&mut showing)?, &picture), 0);

    for _ in 0..8 {
        showing.press("Step")?;
    }
    let stepped = showing.studio.soles()?;
    assert_ne!(stepped, held);
    showing.settle();
    assert_eq!(showing.studio.soles()?, stepped, "a step is over once it is taken");

    showing.press(SpeedPreset::Quarter.label())?;
    showing.press("Play")?;
    assert_eq!(showing.studio.harness.state(stage)?.clock.scale, 0.25);

    Ok(())
}

#[test]
fn the_camera_keeps_up_with_a_figure_that_goes() -> Result<(), Unheard> {
    // Catches a camera that is left behind or runs ahead as a character comes up to its speed, a little more each time.
    if !draws() {
        return Ok(());
    }
    let mut showing = Showing::with_figure()?;
    for mode in [LocomotionMode::Run, LocomotionMode::Walk, LocomotionMode::Run, LocomotionMode::Idle] {
        showing.press(mode.label())?;
        for _ in 0..120 {
            showing.studio.pass(FRAME);
        }
        let soles = showing.studio.soles()?;
        let middle = soles.iter().map(|sole| (sole.heel.z + sole.toe.z) * 0.5).sum::<f32>() / 2.0;
        let seen = showing.state()?.camera().target().z;
        assert!((seen - middle).abs() < 0.6, "{mode:?}: the figure is at {middle}, and the camera at {seen}");
    }
    assert!(showing.state()?.camera().target().z > 10.0);

    Ok(())
}

#[test]
fn every_control_is_laid_out_cleanly() -> Result<(), Unheard> {
    // Catches controls that overlap, are cut off, or are too faint to read, and a bar that moves as it is used.
    let mut showing = Showing::with_figure()?;
    let mut widths = Vec::new();
    let outdated = AssetStatus::OutdatedLayout { detail: text!("form.bin: rebuild the file from its source") };
    for status in [AssetStatus::Loaded, outdated] {
        showing.show_status(status)?;
        assert_screen_clean(showing.screen()?);
        widths.push(showing.canvas()?.content);
    }
    showing.press("Pause")?;
    assert_screen_clean(showing.screen()?);
    widths.push(showing.canvas()?.content);
    assert!(widths.iter().all(|content| *content == widths[0]), "{widths:?}");

    showing.press("Assets")?;
    assert_screen_clean(showing.screen()?);
    assert!(showing.canvas()?.content.width() > widths[0].width(), "the drawer is shut");
    showing.press("Assets")?;

    showing.press_text("Morning ↓")?;
    assert_screen_clean(showing.screen()?);
    showing.press("Moonlit")?;
    assert_eq!(showing.state()?.mood_preset(), StorybookMood::MoonlitDream);

    showing.press_text("Sample figure")?;
    assert_eq!(showing.opened()?, ["cast/figure"]);

    Ok(())
}

#[test]
fn viewport_notice_shows_baking_and_errors_cleanly_and_hides_when_loaded() -> Result<(), Unheard> {
    // Catches a viewport notice that is missing while baking or on load error, fails layout/contrast audits, shifts
    // the canvas box, or stays visible once the asset finishes loading.
    let mut showing = Showing::open()?;
    let canvas_before = showing.canvas()?.content;
    let has_text = |showing: &mut Showing, wanted: &str| -> Result<bool, Unheard> {
        let inspected = assert_screen_clean(showing.screen()?);
        Ok(inspected.nodes.iter().any(|node| node.text.as_str() == wanted))
    };

    showing.show_status(AssetStatus::Loading)?;
    assert!(has_text(&mut showing, "Baking…")?, "baking notice is visible over live canvas");
    assert_eq!(showing.canvas()?.content, canvas_before);

    let detail = text!("form.bin: corrupt header");
    showing.show_status(AssetStatus::Error { detail: detail.clone() })?;
    assert!(has_text(&mut showing, "Not loaded")?, "error title is visible");
    assert!(has_text(&mut showing, detail.as_str())?, "error detail is visible");
    assert_eq!(showing.canvas()?.content, canvas_before);

    showing.show_status(AssetStatus::Loaded)?;
    assert!(!has_text(&mut showing, "Baking…")?, "baking notice hides once loaded");
    assert!(!has_text(&mut showing, "Not loaded")?, "error notice hides once loaded");
    assert_eq!(showing.canvas()?.content, canvas_before);

    Ok(())
}
