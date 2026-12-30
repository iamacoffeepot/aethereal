//! What the pictures show.

use super::figure;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws};
use crate::{Entered, EntityId, Grounded, Look, Material, Medium, StorybookMood};
use aethereal_actor::Answered;
use aethereal_ichor_sdf::{Form, RigidPose};
use aethereal_math::Vec3;
use aethereal_render::timing::Timed;
use aethereal_substrate::harness::Unheard;
use core::time::Duration;
use std::env;
use std::fs::File;
use std::path::PathBuf;

const MOODS: [StorybookMood; 4] = [
    StorybookMood::MorningAtelierPaper,
    StorybookMood::GoldenRembrandt,
    StorybookMood::MoonlitDream,
    StorybookMood::CandlelitEmber,
];

/// Where a run that asks for them keeps its pictures: no test reads one back.
#[expect(clippy::disallowed_methods, reason = "a test outside every turn writes a picture for a person to see")]
pub fn keep(name: &str, pictures: &[Picture]) {
    let Some(place) = env::var_os("ICHOR_GALLERY") else {
        return;
    };
    let file = File::create(PathBuf::from(place).join(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
    let across = u32::try_from(pictures.len()).unwrap_or(1);
    let mut encoder = png::Encoder::new(file, WIDTH * across, HEIGHT);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let rows = (0..HEIGHT).flat_map(|row| pictures.iter().map(move |picture| (picture, row)));
    let pixels: Vec<u8> = rows.flat_map(|(picture, row)| (0..WIDTH).flat_map(move |at| picture.at(at, row))).collect();
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&pixels))
        .unwrap_or_else(|error| panic!("{name}: {error}"));
}

/// The woman on level ground.
fn portrait() -> Result<Studio, Unheard> {
    let mut studio = Studio::open()?;
    let laid = studio.lay(&figure::slope(0.0), &figure::plain(Medium::Stone))?;
    assert_eq!(laid, Answered::Yes(Grounded::Set));
    let woman = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    let entered = studio.enter(1, Vec3::ZERO, woman)?;
    assert_eq!(entered, Answered::Yes(Entered::Entered(EntityId(1))));

    Ok(studio)
}

/// How many pixels are under the floor of 16 of 255.
fn crushed(picture: &Picture) -> usize {
    picture.0.iter().filter(|[red, green, blue, _]| *red.max(green).max(blue) < 16).count()
}

#[test]
fn no_mood_crushes_a_pixel_to_black() -> Result<(), Unheard> {
    // Catches a shadow, an outline, or a rim that takes a channel under the mood's floor, on a figure that has every
    // medium of a character, a veil, and a light.
    if !draws() {
        return Ok(());
    }
    let mut studio = portrait()?;
    let mut pictures = Vec::new();
    for mood in MOODS {
        studio.light(mood)?;
        let picture = studio.picture()?;
        let crushed = crushed(&picture);
        // Her dress is in the middle of the picture, and the paper beside it at the same height is another colour.
        assert_ne!(picture.at(WIDTH / 2, HEIGHT / 2), picture.at(8, HEIGHT / 2), "{mood:?}: she is drawn");
        pictures.push(picture);
        assert_eq!(crushed, 0, "{mood:?}");
    }
    keep("moods.png", &pictures);

    Ok(())
}

#[test]
fn no_medium_is_crushed_to_black_in_any_mood() -> Result<(), Unheard> {
    // Catches a medium that no part of the woman is of, brass, enamel, or what is seen through a lens, whose darks are
    // not lifted: all here is all but black before any light.
    if !draws() {
        return Ok(());
    }
    let mut studio = balls(0.0, Vec3::splat(0.002))?;
    for mood in MOODS {
        studio.light(mood)?;
        let crushed = crushed(&studio.picture()?);
        assert_eq!(crushed, 0, "{mood:?}");
    }

    Ok(())
}

/// A ball in each medium that has brushwork, and one behind a lens, `aside` metres along `X`, seen from as far aside.
/// All but the glass is of the colour `base`.
fn place_balls(studio: &mut Studio, aside: f32, base: Vec3) -> Result<(), Unheard> {
    let look = Look::default();
    let at = look.eye.translation + Vec3::X * aside;
    studio.see_from(Look { eye: RigidPose { translation: at, ..look.eye }, ..look })?;
    let media = [
        Medium::Cloth,
        Medium::Stone,
        Medium::Bark,
        Medium::Hair,
        Medium::Foliage,
        Medium::Skin,
        Medium::Brass,
        Medium::Enamel,
    ];
    let places = [-0.55, 0.0, 0.55].into_iter().flat_map(|x| [0.35, 1.0, 1.65].map(|y| Vec3::new(x + aside, y, 0.0)));
    let painted = |medium| Material { base, ..figure::plain(medium)[0] };
    let balls = media.map(|medium| (figure::ball(0.2), vec![painted(medium)]));
    let lens = (figure::lens_before_a_ball(), vec![painted(Medium::Skin), figure::plain(Medium::Glass)[0]]);
    for ((entity, (form, materials)), place) in (1..).zip(balls.into_iter().chain([lens])).zip(places) {
        studio.leave(entity)?;
        let ball = studio.character(&form, &figure::still(), &materials)?;
        studio.enter(entity, place, ball)?;
    }
    Ok(())
}

fn balls(aside: f32, base: Vec3) -> Result<Studio, Unheard> {
    let mut studio = Studio::open()?;
    place_balls(&mut studio, aside, base)?;
    Ok(studio)
}

#[test]
fn a_thing_moved_a_metre_keeps_its_brushwork() -> Result<(), Unheard> {
    // Catches brushwork, granulation, or weave laid by where a point is in the world instead of at rest, which swims
    // as a figure walks. Along the edge of its own shade a ball that the hand paints
    // falls on another of its shadow's texels, which is a hundredth of what they cover.
    if !draws() {
        return Ok(());
    }
    let base = figure::plain(Medium::Cloth)[0].base;
    let mut studio = balls(0.0, base)?;
    let here = studio.picture()?;
    place_balls(&mut studio, 1.0, base)?;
    let there = studio.picture()?;
    let is_apart = |(one, other): &(&[u8; 4], &[u8; 4])| one.iter().zip(*other).any(|(a, b)| a.abs_diff(*b) > 1);
    let apart = here.0.iter().zip(&there.0).filter(is_apart).count();
    assert!(apart < 1000, "{apart} pixels by more than rounding");

    Ok(())
}

#[test]
fn veils_are_drawn_alike_in_either_order() -> Result<(), Unheard> {
    // Catches veils blended over one another in the order they are drawn, which pops as one steps in front.
    if !draws() {
        return Ok(());
    }
    let veiled = |colour: Vec3| {
        let mut materials = figure::materials();
        materials[6].base = colour;
        materials
    };
    let places = [Vec3::new(-0.05, 0.0, 0.0), Vec3::new(0.05, 0.0, 0.3)];
    let colours = [Vec3::new(0.7, 0.1, 0.1), Vec3::new(0.1, 0.2, 0.7)];
    let mut pictures = Vec::new();
    for order in [[0, 1], [1, 0]] {
        let mut studio = Studio::open()?;
        for place in order {
            let form = Form { solids: Vec::new(), glows: Vec::new(), ..figure::woman() };
            let woman = studio.character(&form, &figure::walker(), &veiled(colours[place]))?;
            let entity = if place == 0 {
                1
            } else {
                2
            };
            studio.enter(entity, places[place], woman)?;
        }
        pictures.push(studio.picture()?);
    }
    let apart = pictures[0].most_apart(&pictures[1]).map(|(apart, _)| apart);
    assert!(apart <= Some(1), "rounding alone tells them apart: {apart:?}");

    Ok(())
}

#[test]
fn a_lantern_lights_what_is_near_it() -> Result<(), Unheard> {
    // Catches a glow that shows on the lantern and falls on nothing: a form's light told to no one.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    studio.light(StorybookMood::MoonlitDream)?;
    let mut lit = Vec::new();
    for glows in [figure::woman().glows, Vec::new()] {
        studio.leave(1)?;
        let form = Form { glows, ..figure::woman() };
        let woman = studio.character(&form, &figure::walker(), &figure::materials())?;
        studio.enter(1, Vec3::ZERO, woman)?;
        lit.push(studio.picture()?);
    }
    // Her forearm, a hand's breadth over the lantern.
    let warm = |picture: &Picture| {
        let pixels = (280..340).flat_map(|column| (270..300).map(move |row| (column, row)));
        pixels.map(|(column, row)| u32::from(picture.at(column, row)[0])).sum::<u32>()
    };
    assert!(warm(&lit[0]) > warm(&lit[1]) * 21 / 20, "{} over {}", warm(&lit[0]), warm(&lit[1]));

    Ok(())
}

#[test]
#[ignore = "a measurement: run with --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "what it measures is what it prints")]
fn what_the_gpu_takes() -> Result<(), Unheard> {
    let mut studio = portrait()?;
    let mut took = Vec::new();
    for _ in 0..15 {
        // An idle GPU runs its clock down, and a frame then reads several times too long.
        for _ in 0..30 {
            studio.cycle(Duration::from_micros(8_333));
        }
        if let Answered::Yes(Timed::Took { passes }) = studio.timed()? {
            took.push((passes.iter().sum::<u64>(), passes));
        }
    }
    took.sort();
    if let Some((nanos, passes)) = took.get(took.len() / 2) {
        println!("nanos={nanos} passes={passes:?}");
    }

    Ok(())
}
