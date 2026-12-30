//! What tells one medium from another.

use super::figure;
use super::pictures::keep;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws, pixel};
use crate::{Look, Material, Medium, StorybookMood};
use aethereal_ichor_sdf::{Form, RigidPose, Surface};
use aethereal_math::{Vec2, Vec3};
use aethereal_substrate::harness::Unheard;
use core::f32::consts::PI;

/// One thing of one material, a metre up, in `mood`.
pub fn shown(form: &Form, material: Material, mood: StorybookMood) -> Result<Picture, Unheard> {
    let mut studio = Studio::open()?;
    shown_on(&mut studio, form, material, mood)
}

/// One thing of one material, a metre up, in `mood`, drawn on an open `studio`.
pub fn shown_on(studio: &mut Studio, form: &Form, material: Material, mood: StorybookMood) -> Result<Picture, Unheard> {
    studio.light(mood)?;
    studio.leave(1)?;
    let thing = studio.character(form, &figure::still(), &[material])?;
    studio.enter(1, Vec3::Y, thing)?;
    studio.picture()
}

pub fn plain(medium: Medium) -> Material {
    Material { granulation: 0.0, rim: 0.0, ..figure::plain(medium)[0] }
}

#[test]
fn skin_turns_from_the_light_by_blushing() -> Result<(), Unheard> {
    // Catches skin whose shadow is its own colour darkened, which reads as muddy.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let ball = figure::ball(0.3);
    let skin = shown_on(&mut studio, &ball, plain(Medium::Skin), StorybookMood::MorningAtelierPaper)?;
    let stone = shown_on(&mut studio, &ball, plain(Medium::Stone), StorybookMood::MorningAtelierPaper)?;
    let redness = |picture: &Picture, facing: Vec3| {
        let colour = picture.about(pixel(&Look::default(), Vec3::Y + facing.normalize() * 0.3));
        colour.x / colour.y
    };
    let blush = |facing| redness(&skin, facing) / redness(&stone, facing);
    let (lit, shaded) = (blush(Vec3::new(-0.5, 0.6, 0.6)), blush(Vec3::new(0.6, -0.5, 0.6)));
    assert!((lit - 1.0).abs() < 0.05, "in the light its colour is its own: {lit}");
    assert!(shaded > lit * 1.04, "in shade it is redder by {shaded}, and in the light by {lit}");

    Ok(())
}

/// The channels of the least dark pixel about the middle, summed: paper is as bright as a highlight is.
fn brightest(picture: &Picture) -> u32 {
    let sum = |[red, green, blue, _]: &[u8; 4]| u32::from(*red) + u32::from(*green) + u32::from(*blue);
    let (middle, row) = pixel(&Look::default(), Vec3::Y);
    let pixels = (row - 60..row + 60).flat_map(|row| (middle - 80..middle + 80).map(move |column| (column, row)));
    pixels.map(|(column, row)| sum(&picture.at(column, row))).max().unwrap_or(0)
}

#[test]
fn clear_glass_has_the_highlight_of_opaque_glass() -> Result<(), Unheard> {
    // Catches a lens gone matte: no highlight, or one as thin as the glass's own colour is.
    if !draws() {
        return Ok(());
    }
    let bowed = |step: u8| {
        let across = f32::from(step).mul_add(0.7 / 16.0, -0.35);
        Vec2::new(across, across * -across)
    };
    let profile: Vec<Vec2> = (0..=16).map(bowed).collect();
    let rose = |medium, cover| Material { roughness: 0.3, cover, base: Vec3::new(0.5, 0.1, 0.15), ..plain(medium) };
    let mut studio = Studio::open()?;
    let mut lens = |surface, material| {
        shown_on(&mut studio, &figure::sheet(profile.clone(), surface), material, StorybookMood::MoonlitDream)
    };
    let opaque = lens(Surface::Opaque, rose(Medium::Gloss, 0.0))?;
    let matte = lens(Surface::Opaque, rose(Medium::Cloth, 0.0))?;
    let mut pictures = vec![matte, opaque];
    // The last is of no colour at all, and shows by its shine alone.
    for cover in [0.6, 0.3, 0.0] {
        pictures.push(lens(Surface::Veil, rose(Medium::Gloss, cover))?);
    }
    keep("lens.png", &pictures);
    let [matte, opaque, clear @ ..] = &pictures.iter().map(brightest).collect::<Vec<_>>()[..] else {
        panic!("five pictures");
    };
    assert!(*opaque > matte * 7 / 5, "gloss at {opaque}, and cloth at {matte}");
    for clear in clear {
        assert!(clear * 20 > opaque * 17, "clear glass at {clear}, and opaque at {opaque}");
    }

    Ok(())
}

#[test]
fn what_glows_blooms_past_its_edge() -> Result<(), Unheard> {
    // Catches a glare that is never blurred, or never laid over the picture.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let ball = figure::ball(0.15);
    let glowing = Material { emission: Vec3::splat(6.0), ..plain(Medium::Stone) };
    let lit = shown_on(&mut studio, &ball, glowing, StorybookMood::MoonlitDream)?;
    let unlit = shown_on(&mut studio, &ball, plain(Medium::Stone), StorybookMood::MoonlitDream)?;
    // Three centimetres out from it, where nothing but paper is.
    let beside = pixel(&Look::default(), Vec3::new(0.18, 1.0, 0.0));
    let brighter = (lit.about(beside) - unlit.about(beside)).x;
    assert!(brighter > 8.0, "{brighter} of 255 brighter");

    Ok(())
}

#[test]
fn the_worlds_own_stone_lays_no_halo() -> Result<(), Unheard> {
    // Catches a glow taken from whatever is bright: it is of the sitters alone, and a sunlit wall would fog all
    // that stands before it.
    if !draws() {
        return Ok(());
    }
    // Three centimetres out, on the side of the sun, where nothing but paper is.
    let beside = pixel(&Look::default(), Vec3::Y + Vec3::new(-0.8, 0.6, 0.0) * 0.33);
    let mut studio = Studio::open()?;
    studio.light(StorybookMood::GoldenRembrandt)?;
    let sheet = studio.picture()?.about(beside);
    let white = Material { base: Vec3::splat(0.9), ..plain(Medium::Stone) };
    let stone = shown_on(&mut studio, &figure::ball(0.3), white, StorybookMood::GoldenRembrandt)?.about(beside);
    let apart = (stone - sheet).length();
    assert!(apart < 0.5, "{apart} of 255 from the bare sheet");

    Ok(())
}

/// How much a row across the middle of a sheet's folds varies, of its mean.
fn contrast(picture: &Picture) -> f32 {
    let (middle, row) = pixel(&Look::default(), Vec3::Y);
    let row: Vec<f32> = (middle - 60..middle + 60).map(|column| f32::from(picture.at(column, row)[1])).collect();
    let count = f32::from(u8::try_from(row.len()).unwrap_or(u8::MAX));
    let mean = row.iter().sum::<f32>() / count;
    row.iter().map(|value| (value - mean).abs()).sum::<f32>() / (count * mean)
}

#[test]
fn cloth_is_shaded_by_its_broad_form_and_not_by_each_fold() -> Result<(), Unheard> {
    // Catches cloth shaded by its own normals, whose every crease is a hard line where a wash is meant.
    if !draws() {
        return Ok(());
    }
    // Folds of 25 millimetres, 4 millimetres to each side, four points to a fold.
    let deep = [0.0, 0.004, 0.0, -0.004].into_iter().cycle();
    let across = (0_u8..=112).map(|step| f32::from(step).mul_add(0.00625, -0.35));
    let folds = across.zip(deep).map(|(across, deep)| Vec2::new(across, deep));
    let sheet = figure::sheet(folds.collect(), Surface::Opaque);
    let mut studio = Studio::open()?;
    let cloth = contrast(&shown_on(&mut studio, &sheet, plain(Medium::Cloth), StorybookMood::GoldenRembrandt)?);
    let gloss = contrast(&shown_on(&mut studio, &sheet, plain(Medium::Gloss), StorybookMood::GoldenRembrandt)?);
    assert!(cloth < gloss * 0.5, "cloth varies by {cloth}, and what is shaded by its own normals by {gloss}");

    Ok(())
}

#[test]
fn moonlight_rims_what_takes_it_and_keeps_to_the_edge() -> Result<(), Unheard> {
    // Catches the mood's grazing light left out, and one laid over the whole of a thing.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let ball = figure::ball(0.3);
    let bare = shown_on(&mut studio, &ball, plain(Medium::Stone), StorybookMood::MoonlitDream)?;
    let rimmed =
        shown_on(&mut studio, &ball, Material { rim: 1.0, ..plain(Medium::Stone) }, StorybookMood::MoonlitDream)?;
    let gained = |facing: Vec3| {
        let spot = pixel(&Look::default(), Vec3::Y + facing.normalize() * 0.3);
        (rimmed.about(spot) - bare.about(spot)).z
    };
    let (edge, middle) = (gained(Vec3::new(0.0, 0.93, 0.37)), gained(Vec3::Z));
    assert!(edge > 10.0, "{edge} of 255 brighter at its edge");
    assert!(middle < edge * 0.25, "{middle} brighter in its middle, {edge} at its edge");

    Ok(())
}

#[test]
fn a_sheet_is_lit_alike_from_either_side() -> Result<(), Unheard> {
    // Catches the far side of a sheet lit by the way its near side faces: the inside of a cloak dark before the key.
    if !draws() {
        return Ok(());
    }
    let flat = vec![Vec2::new(-0.35, 0.0), Vec2::ZERO, Vec2::new(0.35, 0.0)];
    let sheet = figure::sheet(flat, Surface::Opaque);
    let mut studio = Studio::open()?;
    let mut lit = Vec::new();
    for yaw in [0.0, PI] {
        studio.leave(1)?;
        let sheet = studio.character(&sheet, &figure::still(), &[plain(Medium::Stone)])?;
        studio.enter_turned(1, Vec3::Y, yaw, sheet)?;
        lit.push(studio.picture()?.about(pixel(&Look::default(), Vec3::Y)));
    }
    let apart = (lit[0] - lit[1]).length();
    assert!(apart < 12.0, "{apart} of 255 between its two sides: {lit:?}");

    Ok(())
}

fn flat(surface: Surface) -> Form {
    figure::sheet(vec![Vec2::new(-0.35, 0.0), Vec2::ZERO, Vec2::new(0.35, 0.0)], surface)
}

#[test]
fn a_veil_hides_what_is_behind_it_by_its_cover() -> Result<(), Unheard> {
    // Catches a veil as thick whatever its cover says: glasses as dense as a wall, or silk that is not there.
    if !draws() {
        return Ok(());
    }
    let mood = StorybookMood::MorningAtelierPaper;
    let middle = pixel(&Look::default(), Vec3::Y);
    let dark = Material { base: Vec3::splat(0.02), ..plain(Medium::Cloth) };
    let mut studio = Studio::open()?;
    let paper = shown_on(&mut studio, &flat(Surface::Veil), Material { cover: 0.0, ..dark }, mood)?.about(middle).y;
    let mut hidden = |cover: f32| -> Result<f32, Unheard> {
        Ok(paper - shown_on(&mut studio, &flat(Surface::Veil), Material { cover, ..dark }, mood)?.about(middle).y)
    };
    let (thin, half, thick) = (hidden(0.1)?, hidden(0.5)?, hidden(0.9)?);
    assert!(thin > 2.0 && half > thin * 2.0 && thick > half * 1.3, "hides {thin}, {half}, and {thick} of 255");

    Ok(())
}

#[test]
fn a_leaf_with_the_sun_behind_it_glows() -> Result<(), Unheard> {
    // Catches leaves as dark from beneath as stone is.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    // The lowest key there is, so that it stands behind an upright leaf.
    studio.light(StorybookMood::CandlelitEmber)?;
    let mut seen = Vec::new();
    for medium in [Medium::Foliage, Medium::Stone] {
        studio.leave(1)?;
        let leaf = studio.character(&flat(Surface::Opaque), &figure::still(), &[plain(medium)])?;
        studio.enter_turned(1, Vec3::Y, 0.9, leaf)?;
        seen.push(studio.picture()?.about(pixel(&Look::default(), Vec3::Y)));
    }
    let yellow = |colour: Vec3| colour.y / colour.z;
    let (leaf, stone) = (seen[0], seen[1]);
    assert!(leaf.y > stone.y * 1.04, "a leaf is {leaf:?} and a stone {stone:?} of 255");
    assert!(yellow(leaf) > yellow(stone) * 1.05, "light comes through a leaf {leaf:?} no yellower than off {stone:?}");

    Ok(())
}

#[test]
fn strokes_on_a_lock_run_from_its_root_to_its_tip() -> Result<(), Unheard> {
    // Catches hair with rings about it as sawn wood has, and hair with no strokes at all.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let across = vec![Vec2::new(-0.045, 0.0), Vec2::ZERO, Vec2::new(0.045, 0.0)];
    let lock = figure::sheet(across, Surface::Opaque);
    let lock = studio.character(&lock, &figure::still(), &[plain(Medium::Hair)])?;
    studio.enter(1, Vec3::Y, lock)?;
    let eye = RigidPose { translation: Vec3::new(0.0, 1.0, 0.9), ..RigidPose::IDENTITY };
    studio.see_from(Look { eye, ..Look::default() })?;
    let picture = studio.picture()?;
    let (middle, row) = (WIDTH / 2, HEIGHT / 2);
    let value = |column: u32, row: u32| f32::from(picture.at(column, row)[1]);
    // How much one place differs from the one three pixels on, which a slow change of light hardly does.
    let steps = |place: &dyn Fn(u32, u32) -> f32| {
        let lines = (0..100_u32).flat_map(|line| (0..100_u32).map(move |step| (line, step)));
        lines.map(|(line, step)| (place(line, step + 3) - place(line, step)).abs()).sum::<f32>() / 10_000.0
    };
    let across = steps(&|line, step| value(middle - 50 + step, row - 50 + line));
    let along = steps(&|line, step| value(middle - 50 + line, row - 50 + step));
    assert!(across > 1.5 && across > along * 2.0, "{across} of 255 across the lock, and {along} along it");

    Ok(())
}
