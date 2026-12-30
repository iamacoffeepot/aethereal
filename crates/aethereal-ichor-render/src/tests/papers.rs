//! The sheet a picture is painted on, and how one mood's becomes another's.

use super::figure;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws, pixel};
use crate::{Chinks, Look, Material, Medium, Mount, SetMood, Stage, StorybookMood};
use aethereal_ichor_sdf::{BoneId, Form, MaterialId, NodeId, Paint, RigidPose, SdfNode, Shape, Solid};
use aethereal_math::Vec3;
use aethereal_substrate::harness::Unheard;
use core::time::Duration;

/// A turn to `mood` that takes a second.
fn turn(studio: &mut Studio, mood: StorybookMood) -> Result<(), Unheard> {
    let stage = studio.harness.root::<Stage>();
    studio.harness.tell(stage, &SetMood { mood, over_nanos: 1_000_000_000 })
}

/// A ball of cloth before the paper.
fn ball_before_paper() -> Result<Studio, Unheard> {
    let mut studio = Studio::open()?;
    let ball = studio.character(&figure::ball(0.3), &figure::still(), &figure::plain(Medium::Cloth))?;
    studio.enter(1, Vec3::Y, ball)?;
    Ok(studio)
}

#[test]
fn a_mood_begins_where_the_last_one_stood_and_ends_where_it_is_told_to() -> Result<(), Unheard> {
    // Catches a turn that changes something at once: the paper's blots, or a light's way. The second turn begins in the
    // middle of the first. The ball's paint runs out into bare paper, which is torn anew on each sheet.
    if !draws() {
        return Ok(());
    }
    let mount = Mount::Portrait { head: Vec3::Y * 1.6, foot_meters: 0.9, canvas_meters: 1.0, chinks: Chinks::Painted };
    let mut studio = ball_before_paper()?;
    studio.mount(mount)?;
    let apart = |one: &Picture, other: &Picture| one.most_apart(other).map_or(0, |(apart, _)| apart);
    for mood in [StorybookMood::GoldenRembrandt, StorybookMood::MoonlitDream, StorybookMood::CandlelitEmber] {
        let before = studio.picture()?;
        turn(&mut studio, mood)?;
        let first = studio.picture()?;
        assert!(apart(&before, &first) <= 1, "{mood:?}: {} of 255 as no time passes", apart(&before, &first));
        studio.pass(Duration::from_millis(1));
        let soon = studio.picture()?;
        assert!(apart(&first, &soon) <= 2, "{mood:?}: {} of 255 in a millisecond", apart(&first, &soon));
        (0..5).for_each(|_| studio.pass(Duration::from_millis(100)));
        let half = studio.picture()?;
        assert!(apart(&first, &half) > 20, "{mood:?} turns");
    }

    // One cycle passes a quarter of a second at the most.
    (0..5).for_each(|_| studio.pass(Duration::from_millis(98)));
    let nearly = studio.picture()?;
    (0..5).for_each(|_| studio.pass(Duration::from_millis(100)));
    let last = studio.picture()?;
    assert!(apart(&nearly, &last) <= 2, "it arrives by a step of {}", apart(&nearly, &last));
    studio.light(StorybookMood::CandlelitEmber)?;
    assert_eq!(apart(&last, &studio.picture()?), 0);

    Ok(())
}

/// How many pixels within the deckled margin are much brighter than what is about them.
fn specks(picture: &Picture) -> usize {
    let pixels = (32..HEIGHT / 2).flat_map(|row| (32..WIDTH - 32).map(move |column| (column, row)));
    let is_speck =
        |&(column, row): &(u32, u32)| f32::from(picture.at(column, row)[1]) > picture.about((column, row)).y + 40.0;
    pixels.filter(is_speck).count()
}

#[test]
fn stars_are_left_white_in_a_night_and_in_no_day() -> Result<(), Unheard> {
    // Catches a night wash with nothing lifted out of it, and masking fluid on every sheet.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let day = specks(&studio.picture()?);
    studio.light(StorybookMood::MoonlitDream)?;
    let night = specks(&studio.picture()?);
    assert!(night > 30 && day == 0, "{night} pixels of stars by night, and {day} by day");

    Ok(())
}

#[test]
fn the_wash_is_paler_behind_a_head_and_nowhere_in_a_scene() -> Result<(), Unheard> {
    // Catches a scene with a bare patch in its middle where no one sits, and a portrait whose head is lost in its wash.
    if !draws() {
        return Ok(());
    }
    // Where an open scene's wash is laid about, on both.
    let look = Look::default();
    let head = Vec3::Y * (0.08 * 2.0_f32).mul_add((look.vertical_radians * 0.5).tan() * 4.65, 1.0);
    let mut studio = Studio::open()?;
    let scene = studio.picture()?;
    studio.mount(Mount::Portrait { head, foot_meters: -10.0, canvas_meters: 1.0, chinks: Chinks::Painted })?;
    let portrait = studio.picture()?;
    let paler =
        |column: u32| (portrait.about((column, HEIGHT * 42 / 100)) - scene.about((column, HEIGHT * 42 / 100))).y;
    let (behind, aside) = (paler(WIDTH / 2), paler(12));
    assert!(behind > 5.0, "{behind} of 255 paler behind a head");
    assert!(aside < behind * 0.5, "and {aside} at the side, for {behind}");

    Ok(())
}

/// How bright a pixel is, as it is seen.
fn brightness(picture: &Picture, column: u32, row: u32) -> f32 {
    let [red, green, blue, _] = picture.at(column, row).map(f32::from);
    (red + green + blue) / 3.0
}

/// A wall of the darkest cloth across the picture, whose paint runs out in the middle of it, in `mood`; and the sheet.
fn dark_wall_run_out(mood: StorybookMood) -> Result<[Picture; 2], Unheard> {
    let mut studio = Studio::open()?;
    studio.light(mood)?;
    studio.mount(Mount::Portrait {
        head: Vec3::Y * 2.0,
        foot_meters: 1.0,
        canvas_meters: 1.0,
        chinks: Chinks::Painted,
    })?;
    let sheet = studio.picture()?;
    let dark = Material { base: Vec3::splat(0.004), ..figure::plain(Medium::Cloth)[0] };
    let wall = studio.character(&figure::slab(Vec3::new(1.5, 1.5, 0.02), 0.0), &figure::still(), &[dark])?;
    studio.enter(1, Vec3::Y, wall)?;
    Ok([studio.picture()?, sheet])
}

#[test]
fn paint_that_runs_out_is_thinned_as_it_is_seen() -> Result<(), Unheard> {
    // Catches thinned paint mixed with the sheet as light: a dark wash is then a pale grey, with nothing between it and
    // the paint it bleeds from but the torn edge itself.
    if !draws() {
        return Ok(());
    }
    let [painted, sheet] = dark_wall_run_out(StorybookMood::MorningAtelierPaper)?;
    let pixels = (0..HEIGHT).flat_map(|row| (32..WIDTH - 32).map(move |column| (column, row)));
    let is_wash = |&(column, row): &(u32, u32)| {
        let share = brightness(&painted, column, row) / brightness(&sheet, column, row);
        (0.45..0.65).contains(&share)
    };
    let washed = pixels.filter(is_wash).count();
    assert!(washed > 3_000, "{washed} pixels of a wash half as bright as the sheet");

    Ok(())
}

#[test]
fn bare_paper_under_a_portrait_gives_off_no_glow() -> Result<(), Unheard> {
    // Catches thinned paint taken for the hand's own white: the sheet that shows through it would then light the sheet
    // below.
    if !draws() {
        return Ok(());
    }
    let [painted, sheet] = dark_wall_run_out(StorybookMood::MorningAtelierPaper)?;
    // Under the last of her paint, 19 centimetres below where it runs out.
    let (_, last) = pixel(&Look::default(), Vec3::Y * 0.80);
    let brighter = |column| brightness(&painted, column, last) - brightness(&sheet, column, last);
    let most = (32..WIDTH - 32).map(brighter).fold(0.0, f32::max);
    assert!(most < 1.5, "{most} of 255 brighter than the bare sheet");

    Ok(())
}

#[test]
fn each_sheet_is_torn_in_a_place_of_its_own() -> Result<(), Unheard> {
    // Catches one torn edge for all four moods.
    if !draws() {
        return Ok(());
    }
    let moods = [StorybookMood::MorningAtelierPaper, StorybookMood::CandlelitEmber];
    let mut studio = Studio::open()?;
    studio.mount(Mount::Portrait {
        head: Vec3::Y * 2.0,
        foot_meters: 1.0,
        canvas_meters: 1.0,
        chinks: Chinks::Painted,
    })?;
    let mut sheets = Vec::new();
    for mood in moods {
        studio.light(mood)?;
        sheets.push(studio.picture()?);
    }
    let dark = Material { base: Vec3::splat(0.004), ..figure::plain(Medium::Cloth)[0] };
    let wall = studio.character(&figure::slab(Vec3::new(1.5, 1.5, 0.02), 0.0), &figure::still(), &[dark])?;
    studio.enter(1, Vec3::Y, wall)?;
    let mut torn = Vec::new();
    for (mood, sheet) in moods.into_iter().zip(sheets) {
        studio.light(mood)?;
        let painted = studio.picture()?;
        let is_full = |column: u32, row: u32| {
            brightness(&painted, column, row) < brightness(&sheet, column, HEIGHT - 40).mul_add(0.3, 12.0)
        };
        let lowest = |column: u32| (0..HEIGHT).rev().find(|row| is_full(column, *row)).unwrap_or(0);
        torn.push((32..WIDTH - 32).map(lowest).collect::<Vec<_>>());
    }
    let apart = torn[0].iter().zip(&torn[1]).filter(|(one, other)| one.abs_diff(**other) > 12).count();
    assert!(apart > 200, "the paint of {apart} columns ends elsewhere");

    Ok(())
}

/// The four sides of a hole: which way each bar is from its middle, and half of what the bar measures.
const SIDES: [(Vec3, Vec3); 4] = [
    (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.06, 0.15, 0.01)),
    (Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.06, 0.15, 0.01)),
    (Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.15, 0.06, 0.01)),
    (Vec3::new(0.0, -1.0, 0.0), Vec3::new(0.15, 0.06, 0.01)),
];

/// How bright the middle of a hole of 28 millimetres is, a metre up and close to, with a bar of cloth along each of
/// `walled`, before a sitter whose head is `head_meters` up.
fn hole_frame(walled: &[(Vec3, Vec3)]) -> Form {
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 };
    let bar = |(side, half_extents_meters): (Vec3, Vec3)| {
        let at = RigidPose { translation: side * 0.074, ..RigidPose::IDENTITY };
        let shape = Shape::RoundBox { at, half_extents_meters, round_meters: 0.004 };
        SdfNode::Shape { shape, paint, bone: BoneId(0) }
    };
    Form {
        nodes: walled.iter().copied().map(bar).collect(),
        solids: (0..).map(NodeId).map(Solid::new).take(walled.len()).collect(),
        ..figure::ball(0.1)
    }
}

fn hole_studio() -> Result<Studio, Unheard> {
    let mut studio = Studio::open()?;
    studio.see_from(Look {
        eye: RigidPose { translation: Vec3::new(0.0, 1.0, 1.0), ..RigidPose::IDENTITY },
        vertical_radians: 0.4,
        ..Look::default()
    })?;
    Ok(studio)
}

fn hole(studio: &mut Studio, chinks: Chinks, head_meters: f32, walled: &[(Vec3, Vec3)]) -> Result<f32, Unheard> {
    studio.mount(Mount::Portrait { head: Vec3::Y * head_meters, foot_meters: 0.0, canvas_meters: 1.0, chinks })?;
    studio.leave(1)?;
    let frame = studio.character(&hole_frame(walled), &figure::still(), &figure::plain(Medium::Cloth))?;
    studio.enter(1, Vec3::Y, frame)?;
    Ok(brightness(&studio.picture()?, WIDTH / 2, HEIGHT / 2))
}

#[test]
fn a_chink_is_painted_over_but_beside_what_leaves_it_white() -> Result<(), Unheard> {
    // Catches white paper left between a scarf and a dress, and shade laid in a nook that her hair or skin closes.
    if !draws() {
        return Ok(());
    }
    let mut studio = hole_studio()?;
    let frame = studio.character(&hole_frame(&SIDES), &figure::still(), &figure::plain(Medium::Cloth))?;
    studio.enter(1, Vec3::Y, frame)?;
    let mut seen = |chinks: Chinks| -> Result<f32, Unheard> {
        studio.mount(Mount::Portrait { head: Vec3::Y * 1.4, foot_meters: 0.0, canvas_meters: 1.0, chinks })?;
        Ok(brightness(&studio.picture()?, WIDTH / 2, HEIGHT / 2))
    };
    let (own, others) = (MaterialId(0), [MaterialId(1), MaterialId(2)]);
    let painted = seen(Chinks::Painted)?;
    let beside_none = seen(Chinks::WhiteBeside(others))?;
    assert!(painted < 140.0 && (beside_none - painted).abs() < 1.0, "{painted} and {beside_none} of 255");
    for walls in [[own, others[0]], [others[0], own]] {
        let left = seen(Chinks::WhiteBeside(walls))?;
        assert!(left > 200.0, "{left} of 255 beside {walls:?}");
    }

    Ok(())
}

#[test]
fn open_paper_is_left_beside_her_head_and_where_nothing_walls_it_in() -> Result<(), Unheard> {
    // Catches chinks painted at every height, and shade laid on paper that is open on a side.
    if !draws() {
        return Ok(());
    }
    let mut studio = hole_studio()?;
    // A head is 1.19 of her canvas's metres up, and chinks are painted from 0.90 down.
    let beside_her_head = hole(&mut studio, Chinks::Painted, 1.1, &SIDES)?;
    assert!(beside_her_head > 200.0, "{beside_her_head} of 255 a tenth of a metre below the middle of her head");

    for open in [&SIDES[1..], &SIDES[..3], &SIDES[..2]] {
        let left = hole(&mut studio, Chinks::Painted, 1.4, open)?;
        assert!(left > 200.0, "{left} of 255 with {} sides walled", open.len());
    }

    Ok(())
}
