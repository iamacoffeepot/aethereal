//! The moving air: the shader's field against the rig's, and what it bows (ICDR-0007).

use super::compute::computed;
use super::figure;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws, pixel};
use crate::stage::air_block;
use crate::{Look, Material, Medium, SceneBindings, Share, Shared, Stage};
use aethereal_actor::Answered;
use aethereal_ichor_rig::{Air, Intent, MOST_WAKES, Wake, Wind};
use aethereal_ichor_sdf::{RigidPose, Surface};
use aethereal_math::{Vec2, Vec3};
use aethereal_substrate::harness::Unheard;
use core::f32::consts::FRAC_PI_2;
use core::time::Duration;

/// `shaders/air.wesl` imports nothing, so without its visibility it is WGSL. Only its binding is moved.
const AIR: &str = include_str!("../../shaders/air.wesl");

const EVALUATE: &str = "
struct Case { at: vec3<f32>, along: f32, flow: vec3<f32>, sway: f32 }
struct Answer { blown: vec3<f32>, kept_one: f32, carried: vec3<f32>, kept_two: f32 }

@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> answers: array<Answer>;

@compute @workgroup_size(64)
fn evaluate(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < arrayLength(&cases) {
        let asked = cases[id.x];
        answers[id.x] = Answer(blowing(asked.at), 0.0, swayed(asked.at, asked.flow, asked.along, asked.sway), 0.0);
    }
}
";

/// A place to ask the shader of: where it is, how far along its ribbon, which way that runs there, and how far its tip
/// may go.
#[derive(Debug, Clone, Copy)]
struct Case {
    at: Vec3,
    along: f32,
    flow: Vec3,
    sway_meters: f32,
}

/// How the shader says the air moves at each of `cases`, and how far it carries it.
fn asked(cases: &[Case], air: &Air, wakes: &[Wake]) -> Vec<[Vec3; 2]> {
    let floats = |case: &Case| {
        let Case { at, along, flow, sway_meters } = *case;
        [at.x, at.y, at.z, along, flow.x, flow.y, flow.z, sway_meters]
    };
    let bytes: Vec<u8> = cases.iter().flat_map(floats).flat_map(f32::to_ne_bytes).collect();
    let wgsl = AIR.replace("public ", "").replace("@group(2) @binding(3)", "@group(0) @binding(2)");
    let answers = computed(&format!("{wgsl}{EVALUATE}"), &bytes, &air_block(air, wakes), cases.len());
    assert_eq!(answers.len(), cases.len());
    answers
}

const FRAME: Duration = Duration::from_micros(16_667);

const GALE: Wind = Wind { velocity: Vec3::new(9.0, 0.0, 0.0), gusts: 0.2 };

#[test]
fn a_shader_feels_the_air_the_rig_does() {
    // Catches a wave, a share, a wake, or a byte of the block that the two read otherwise, by which grass and hair
    // would blow each its own way, and a blade that slides at its root.
    if !draws() {
        return;
    }
    let mut air = Air::STILL;
    let mut wakes: Vec<_> = (0_u8..8).map(|each| Wake::new(Vec3::X * (f32::from(each) - 4.0))).collect();
    assert_eq!(wakes.len(), MOST_WAKES);
    for frame in 1_u8..=90 {
        air.pass(16_666_667, Wind { velocity: Vec3::new(2.0, 0.1, -1.2), gusts: 0.8 });
        for (each, wake) in (0_u8..).zip(&mut wakes) {
            let gone = f32::from(frame) * 0.012 * f32::from(each);
            wake.follow(16_666_667, Vec3::new(f32::from(each) - 4.0 + gone * 0.5, 1.0, gone));
        }
    }
    let row = |down: u8| (0_u8..64).map(move |across| (across, down));
    let cases: Vec<_> = (0..64)
        .flat_map(row)
        .map(|(across, down)| {
            let at = Vec3::new(f32::from(across).mul_add(0.2, -6.0), 0.3, f32::from(down).mul_add(0.2, -4.0));
            Case { at, along: f32::from((across + down) % 5) * 0.25, flow: Vec3::Y, sway_meters: 0.2 }
        })
        .collect();
    let answers = asked(&cases, &air, &wakes);

    for (Case { at, along, .. }, [blown, carried]) in cases.into_iter().zip(answers) {
        let off = (blown - air.at(at, &wakes)).length();
        assert!(off < 0.001, "{off} metres a second off at {at:?}");

        let (aside, down) = (Vec3::new(carried.x, 0.0, carried.z).length(), -carried.y);
        assert!(aside <= 0.2 * along * along, "{carried:?} at {along}");
        assert!(down.abs() <= 0.1_f32.mul_add(along, 0.01), "{carried:?} at {along}");
    }
}

/// How many places along a ribbon its length is summed over.
const PLACES: u8 = 17;

/// A ribbon a metre long whose root leans `pitch` from upright toward `heading`, and which bends on that way by `bend`
/// radians to its tip.
fn arc(pitch: f32, heading: f32, bend: f32) -> Vec<Case> {
    let toward = Vec3::new(heading.cos(), 0.0, heading.sin());
    let mut at = Vec3::ZERO;
    let step = 1.0 / f32::from(PLACES - 1);
    let place = |place: u8| {
        let along = f32::from(place) * step;
        let runs = |along: f32| {
            let lean = bend.mul_add(along, pitch);
            Vec3::Y * lean.cos() + toward * lean.sin()
        };
        let case = Case { at, along, flow: runs(along), sway_meters: 0.6 };
        at += runs(step.mul_add(0.5, along)) * step;
        case
    };
    (0..PLACES).map(place).collect()
}

#[test]
fn a_ribbon_keeps_its_length_whichever_way_it_lies_in_whatever_wind() {
    // Catches a bend that only adds a push to a place: it draws out what leans with the wind or lies along it, as most
    // of a crown's leaves do and half the blades of a tuft. The sway is as far as `Material` says it may be beside the
    // length, and the blades of a meadow bend by half a radian.
    if !draws() {
        return;
    }
    let ribbons: Vec<_> = [0.0, 0.2, 0.8, 1.6, 2.4, 3.1]
        .into_iter()
        .flat_map(|pitch| (0_u8..8).map(move |heading| (pitch, f32::from(heading) * 0.785)))
        .flat_map(|(pitch, heading)| [0.0, 0.5].map(|bend| arc(pitch, heading, bend)))
        .collect();
    let cases = ribbons.concat();
    let length = |places: &[Vec3]| places.windows(2).map(|pair| (pair[1] - pair[0]).length()).sum::<f32>();
    for speed in [1.0, 3.5, 7.0, 40.0] {
        let mut air = Air::STILL;
        for _ in 0..120 {
            air.pass(250_000_000, Wind { velocity: Vec3::X * speed, gusts: 0.0 });
        }
        let answers = asked(&cases, &air, &[]);
        for (rest, carried) in ribbons.iter().zip(answers.chunks_exact(usize::from(PLACES))) {
            let still: Vec<_> = rest.iter().map(|case| case.at).collect();
            let bowed: Vec<_> = still.iter().zip(carried).map(|(at, [_, by])| *at + *by).collect();
            let drawn = length(&bowed) / length(&still);

            assert!(
                (0.875..=1.125).contains(&drawn),
                "{drawn} of its length at {speed} metres a second: {:?}",
                rest[0]
            );
        }
    }
}

/// The middle of what is dark in a row of the picture, or `None` where nothing is.
#[expect(clippy::cast_precision_loss, reason = "a picture's sides are small")]
fn middle(picture: &Picture, row: u32) -> Option<f32> {
    let dark: Vec<_> = (0..WIDTH).filter(|column| picture.at(*column, row)[1] < 120).collect();
    let count = dark.len();
    (count > 0).then(|| dark.into_iter().map(|column| column as f32).sum::<f32>() / count as f32)
}

/// A strip a metre tall and 12 centimetres wide, rooted at its foot `aside` along `x`, whose tip goes `sway_meters`.
fn strip(studio: &mut Studio, aside: f32, sway_meters: f32) -> Result<(), Unheard> {
    let profile = vec![Vec2::new(-0.06, 0.0), Vec2::ZERO, Vec2::new(0.06, 0.0)];
    let form = figure::sheet(profile, Surface::Opaque);
    let strip = studio.character(&form, &figure::still(), &[dark(sway_meters)])?;
    studio.enter(1, Vec3::new(aside, 0.5, 0.0), strip)?;

    studio.see_from(before(aside))
}

fn dark(sway_meters: f32) -> Material {
    Material { sway_meters, base: Vec3::splat(0.05), ..figure::plain(Medium::Cloth)[0] }
}

/// Half a minute, in the longest ticks the engine gives, by which the air has taken up its wind to the last bit that
/// shows.
fn settle(studio: &mut Studio) {
    for _ in 0..120 {
        studio.pass(Duration::from_millis(250));
    }
}

/// Seen from before a strip that stands `aside` along `x`. Its ends lie a quarter of a metre behind its middle, so they
/// are seen a little inward.
fn before(aside: f32) -> Look {
    let look = Look::default();
    Look { eye: RigidPose { translation: Vec3::new(aside, 0.6, 4.0), ..look.eye }, ..look }
}

#[test]
fn a_strip_bows_from_its_root_and_stands_up_again_as_the_wind_drops() -> Result<(), Unheard> {
    // Catches a wind that never reaches the shader, a strip that slides at its root or bends against the wind, one that
    // is told to stay and goes, one that never comes back, and a wind out of its range that the stage takes up.
    if !draws() {
        return Ok(());
    }
    let row = |height: f32| pixel(&before(0.0), Vec3::Y * height).1;
    let mut studio = Studio::open()?;
    strip(&mut studio, 0.0, 0.4)?;
    let still = studio.picture()?;
    studio.blow(Wind { velocity: Vec3::X * 3.0e38, gusts: 0.2 })?;
    settle(&mut studio);
    assert_eq!(studio.picture()?.most_apart(&still).map(|(apart, _)| apart), Some(0), "no such wind");
    studio.blow(GALE)?;
    settle(&mut studio);
    let bowed = studio.picture()?;
    let moved = |height: f32| Some(middle(&bowed, row(height))? - middle(&still, row(height))?);
    let (root, half, high) = (moved(0.07), moved(0.5), moved(0.8));
    assert!(root.is_some_and(|by| by.abs() < 1.0), "its root went {root:?} pixels");
    assert!(half.is_some_and(|by| by > 5.0) && high > half.map(|by| by * 1.8), "{half:?} half way up, {high:?} above");
    let tip = |picture| middle(picture, row(0.95));
    assert!(tip(&still).is_some() && tip(&bowed).is_none(), "its tip has come down");

    studio.blow(Wind::STILL)?;
    settle(&mut studio);
    let after = studio.picture()?;
    assert_eq!(after.most_apart(&still).map(|(apart, _)| apart), Some(0));

    // What is told not to sway stands in the same gale.
    let mut studio = Studio::open()?;
    strip(&mut studio, 0.0, 0.0)?;
    studio.blow(GALE)?;
    settle(&mut studio);
    assert_eq!(studio.picture()?.most_apart(&still).map(|(apart, _)| apart), Some(0));

    Ok(())
}

#[test]
fn a_strip_that_is_turned_to_lie_along_the_wind_stays_as_it_is() -> Result<(), Unheard> {
    // Catches a bend across the way a ribbon ran before its bones turned it. This one lies along `z` at rest, and is
    // entered a quarter turned, along the wind.
    if !draws() {
        return Ok(());
    }
    let profile = vec![Vec2::new(-0.06, 0.0), Vec2::ZERO, Vec2::new(0.06, 0.0)];
    let mut form = figure::sheet(profile, Surface::Opaque);
    for station in &mut form.ribbons[0].spine {
        (station.at, station.outward) = (Vec3::Z * station.at.y, Vec3::X);
    }
    let mut studio = Studio::open()?;
    let lying = studio.character(&form, &figure::still(), &[dark(0.4)])?;
    studio.enter_turned(1, Vec3::Y * 0.6, FRAC_PI_2, lying)?;
    studio.see_from(before(0.0))?;
    let still = studio.picture()?;
    let is_dark = |x: f32| {
        let (column, row) = pixel(&before(0.0), Vec3::new(x, 0.6, 0.0));
        still.at(column, row)[1] < 120
    };
    assert!(is_dark(-0.4) && is_dark(0.4), "it lies along `x`");
    studio.blow(GALE)?;
    settle(&mut studio);
    let blown = studio.picture()?;
    let apart = |(one, other): &(&[u8; 4], &[u8; 4])| one[1].abs_diff(other[1]) > 24;
    let count = still.0.iter().zip(&blown.0).filter(apart).count();
    assert!(count < 100, "{count} pixels are not as they were");

    Ok(())
}

#[test]
fn a_strip_bows_as_she_runs_by_and_the_air_is_shared() -> Result<(), Unheard> {
    // Catches wakes that no footprint feeds or that go on once she has stopped, a strip that feels the air of its place
    // at rest and not of where it stands, and a program of the world's own that is not told of the air. Nothing blows
    // but what she stirs, and she comes nowhere near the origin.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    strip(&mut studio, 6.0, 0.4)?;
    let woman = studio.character(&figure::bones_alone(), &figure::walker(), &figure::materials())?;
    studio.enter(2, Vec3::new(3.0, 0.0, -0.5), woman)?;
    let still = middle(&studio.picture()?, HEIGHT / 3);
    let run = Vec3::X * 4.0;
    studio.direct(2, Intent { velocity: run, facing: run, ..Intent::REST })?;
    let mut farthest = 0.0_f32;
    for _ in 0..20 {
        for _ in 0..6 {
            studio.cycle(FRAME);
        }
        let now = middle(&studio.picture()?, HEIGHT / 3);
        farthest = farthest.max(now.zip(still).map_or(0.0, |(now, still)| now - still));
    }
    assert!(farthest > 4.0, "{farthest} pixels as she went by");
    studio.direct(2, Intent::REST)?;
    for _ in 0..240 {
        studio.cycle(FRAME);
    }
    let after = middle(&studio.picture()?, HEIGHT / 3);
    assert!(after.zip(still).is_some_and(|(after, still)| (after - still).abs() < 0.2), "{after:?} from {still:?}");

    let stage = studio.harness.root::<Stage>();
    let asked = studio.harness.ask(stage, &Share)?;
    let shared = studio.hear(asked)?;

    assert!(matches!(shared, Answered::Yes(Shared::Shared(SceneBindings { scene, air, .. })) if scene != air));

    Ok(())
}
