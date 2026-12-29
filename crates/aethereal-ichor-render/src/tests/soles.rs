//! What a sole darkens: the ground about it, and nothing over it.

use super::figure;
use crate::desk::{Picture, Studio, draws, from_above, pixel};
use crate::{Look, Medium};
use aethereal_ichor_rig::{Contact, Intent};
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::Vec3;
use aethereal_substrate::harness::Unheard;
use core::time::Duration;

/// Bones that stand on the ground, seen from below the hips so that nothing but their soles' dark is in the picture.
fn standing() -> Result<Studio, Unheard> {
    let mut studio = Studio::open()?;
    studio.lay(&figure::slope(0.0), &figure::plain(Medium::Stone))?;
    let bones = studio.character(&figure::bones_alone(), &figure::walker(), &figure::materials())?;
    studio.enter(1, Vec3::ZERO, bones)?;
    Ok(studio)
}

fn left_sole(studio: &mut Studio) -> Result<Contact, Unheard> {
    Ok(studio.stage()?.scene.footprints[0].soles[0])
}

/// Seen from over `at`, a third of a metre of it to each side.
fn over(at: Vec3) -> Look {
    let look = Look { vertical_radians: 1.0, ..from_above(0.8) };
    let translation = Vec3::new(at.x, 0.8, at.z);
    Look { eye: RigidPose { translation, ..look.eye }, ..look }
}

/// How dark the ground is beside `sole`'s toe, of 255, and how far out to its side, in metres, it is half as dark.
fn rim(studio: &mut Studio, bare: &mut Studio, sole: Contact) -> Result<(f32, f32), Unheard> {
    let look = over(sole.toe);
    let seen = |studio: &mut Studio| -> Result<Picture, Unheard> {
        studio.see_from(look)?;
        studio.picture()
    };
    let (shown, bare) = (seen(studio)?, seen(bare)?);
    let dark = |step: u8| {
        let spot = pixel(&look, sole.toe + Vec3::X * f32::from(step) * 0.002);
        (bare.about(spot) - shown.about(spot)).y
    };
    let most = dark(0);
    let half = (0..150).find(|step| dark(*step) < most * 0.5).unwrap_or(150);
    Ok((most, f32::from(half) * 0.002))
}

#[test]
fn a_planted_sole_draws_a_tight_dark_rim_and_a_lifted_heel_a_wide_faint_one() -> Result<(), Unheard> {
    // Catches a figure that floats: no dark about its soles, or one that says nothing of whether it stands on them.
    if !draws() {
        return Ok(());
    }
    let mut studio = standing()?;
    let mut bare = Studio::open()?;
    bare.lay(&figure::slope(0.0), &figure::plain(Medium::Stone))?;

    let planted = left_sole(&mut studio)?;
    assert!(planted.load > 0.99, "she stands: {planted:?}");
    let (dark, tight) = rim(&mut studio, &mut bare, planted)?;

    studio.direct(1, Intent { velocity: Vec3::Z * 1.2, ..Intent::REST })?;
    let is_leaving = |sole: Contact| sole.load < 0.3 && sole.toe.y < 0.005 && sole.heel.y > 0.05;
    let mut lifted = planted;
    for _ in 0..240 {
        studio.pass(Duration::from_micros(8_333));
        lifted = left_sole(&mut studio)?;
        if is_leaving(lifted) {
            break;
        }
    }
    assert!(is_leaving(lifted), "her heel lifts as she walks: {lifted:?}");
    let (faint, wide) = rim(&mut studio, &mut bare, lifted)?;
    assert!(dark > 50.0 && faint > 10.0, "both are seen: {dark} and {faint} of 255");
    assert!(dark > faint * 1.5, "{dark} planted and {faint} lifted");
    assert!(tight < wide * 0.6, "half gone {tight} metres out planted, and {wide} lifted");

    Ok(())
}

#[test]
fn what_is_over_a_sole_is_not_darkened_by_it() -> Result<(), Unheard> {
    // Catches a figure's shoulders and crown darkened with each step by the foot beneath them.
    if !draws() {
        return Ok(());
    }
    let mut bare = Studio::open()?;
    let mut stood = standing()?;
    let sole = left_sole(&mut stood)?;
    assert!(sole.load > 0.99, "she stands: {sole:?}");
    let mut pictures = Vec::new();
    for studio in [&mut bare, &mut stood] {
        let shelf = figure::slab(Vec3::new(1.0, 0.01, 1.0), 0.0);
        let shelf = studio.character(&shelf, &figure::still(), &figure::plain(Medium::Stone))?;
        // As high as a shin, so that what is higher is clear of it too.
        studio.enter(2, Vec3::Y * 0.3, shelf)?;

        studio.see_from(over(sole.toe))?;
        pictures.push(studio.picture()?);
    }
    let apart = pictures[0].most_apart(&pictures[1]).map(|(apart, _)| apart);
    assert!(apart <= Some(1), "more than rounding: {apart:?}");

    Ok(())
}
