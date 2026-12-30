//! What falls on what: the key light and its shadow, the light from all around, and glows.

use super::figure;
use crate::desk::{Studio, draws, from_above, pixel};
use crate::{Look, Material, Medium, SetMood, Stage, StorybookMood};
use aethereal_ichor_sdf::{BoneId, Form, Glow};
use aethereal_math::Vec3;
use aethereal_substrate::harness::Unheard;
use core::f32::consts::FRAC_PI_2;
use core::time::Duration;

#[test]
fn a_ball_casts_its_shadow_on_the_ground_away_from_the_key() -> Result<(), Unheard> {
    // Catches a shadow never drawn or never read, and one that falls toward the light.
    if !draws() {
        return Ok(());
    }
    let look = from_above(4.0);
    let mut studio = Studio::open()?;
    studio.lay(&figure::slope(0.0), &figure::plain(Medium::Stone))?;
    studio.see_from(look)?;
    let bare = studio.picture()?;
    let ball = studio.character(&figure::ball(0.2), &figure::still(), &figure::plain(Medium::Stone))?;
    let at = Vec3::Y * 0.6;
    studio.enter(1, at, ball)?;
    let shaded = studio.picture()?;

    let toward = StorybookMood::MorningAtelierPaper.palette().key_toward;
    let falls = at - toward * (at.y / toward.y);
    let light = |spot| shaded.about(pixel(&look, spot)).y / bare.about(pixel(&look, spot)).y;
    let (behind, before) = (light(falls), light(falls * -1.0));
    assert!(behind < 0.8, "{behind} of the light is left in its shadow");
    assert!(before > 0.98, "{before} of it is left on the side of the key");

    Ok(())
}

#[test]
fn a_glow_goes_where_its_bone_does_and_leaves_with_its_entity() -> Result<(), Unheard> {
    // Catches a glow left where it was at rest, and one that shines on after whoever carried it is gone.
    if !draws() {
        return Ok(());
    }
    let look = from_above(4.0);
    let mut studio = Studio::open()?;
    studio.light(StorybookMood::MoonlitDream)?;
    studio.lay(&figure::slope(0.0), &figure::plain(Medium::Stone))?;
    studio.see_from(look)?;
    let bare = studio.picture()?;

    let at_rest = Vec3::Z * 0.25;
    let glow = Glow { bone: BoneId(0), at: at_rest, colour: Vec3::new(1.3, 0.72, 0.28), reach_meters: 0.7 };
    let form = Form { glows: vec![glow], ..figure::ball(0.1) };
    let ball = studio.character(&form, &figure::still(), &figure::plain(Medium::Stone))?;
    // A quarter turn takes its `+Z` to `+X`, so its glow is at 0.65 metres along `X`, over the ground.
    studio.enter_turned(1, Vec3::new(0.4, 0.3, 0.0), FRAC_PI_2, ball)?;
    let lit = studio.picture()?;
    let warmer = |spot| (lit.about(pixel(&look, spot)) - bare.about(pixel(&look, spot))).x;
    let (beneath, at_rest) = (warmer(Vec3::new(0.65, 0.0, 0.1)), warmer(at_rest));
    assert!(beneath > 20.0, "{beneath} of 255 warmer beneath it");
    assert!(at_rest.abs() < 1.0, "{at_rest} of 255 warmer where it was at rest");

    studio.leave(1)?;
    assert_eq!(studio.picture()?.most_apart(&bare).map(|(apart, _)| apart), Some(0));

    Ok(())
}

#[test]
fn a_shaded_side_has_the_sky_above_and_the_grounds_bounce_below() -> Result<(), Unheard> {
    // Catches a light from all around that is upside down, or one grey for every way a surface faces.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    // Its key comes from the left, and its bounce is much the warmer.
    studio.light(StorybookMood::GoldenRembrandt)?;
    let stone = Material { rim: 0.0, ..figure::plain(Medium::Stone)[0] };
    let ball = studio.character(&figure::ball(0.3), &figure::still(), &[stone])?;
    studio.enter(1, Vec3::Y, ball)?;
    let shown = studio.picture()?;
    let blueness = |facing: Vec3| {
        let colour = shown.about(pixel(&Look::default(), Vec3::Y + facing.normalize() * 0.3));
        colour.z / colour.x
    };
    let (above, below) = (blueness(Vec3::new(0.75, 0.5, 0.4)), blueness(Vec3::new(0.75, -0.5, 0.4)));
    assert!(above > below * 1.1, "blue is {above} of red above, and {below} below");

    Ok(())
}

#[test]
fn a_mood_turns_over_the_time_it_is_given() -> Result<(), Unheard> {
    // Catches a mood that is there at once, one that never arrives, and one that ends short of itself.
    if !draws() {
        return Ok(());
    }
    let paper = (20, 20);
    let mut studio = Studio::open()?;
    studio.light(StorybookMood::MoonlitDream)?;
    let moonlit = studio.picture()?.about(paper).x;

    studio.light(StorybookMood::default())?;
    let from = studio.picture()?.about(paper).x;
    let stage = studio.harness.root::<Stage>();
    studio.harness.tell(stage, &SetMood { mood: StorybookMood::MoonlitDream, over_nanos: 1_000_000_000 })?;
    // One cycle passes a quarter of a second at the most.
    let half_second = |studio: &mut Studio| (0..5).for_each(|_| studio.pass(Duration::from_millis(100)));
    half_second(&mut studio);
    let half = studio.picture()?.about(paper).x;
    half_second(&mut studio);
    let to = studio.picture()?.about(paper).x;
    assert!(half < from - 20.0 && half > to + 20.0, "{from}, then {half}, then {to}");
    assert_eq!(to, moonlit);

    Ok(())
}
