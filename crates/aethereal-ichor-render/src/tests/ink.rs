//! Whose edge a line is: the nearest surface's, by its own ink and its own shade (ICDR-0001).

use super::figure;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws, pixel};
use crate::{Look, Medium, StorybookMood};
use aethereal_ichor_sdf::{NodeId, RigidPose, SdfNode, Shape, Solid};
use aethereal_math::{Quat, Vec3};
use aethereal_substrate::harness::Unheard;
use core::f32::consts::PI;
use core::ops::Range;

/// A slab that stands before the eye: how far from it, how wide, which way it is turned, and its ink.
#[derive(Clone, Copy)]
struct Slab {
    depth_meters: f32,
    half_width_meters: f32,
    yaw: f32,
    ink: f32,
}

/// Turned so, a slab before the eye has the key light behind it.
const SHADED: f32 = 0.9;
/// And so the light falls on it.
const SUNLIT: f32 = -0.71;

fn drawn(studio: &mut Studio, slabs: [Slab; 2]) -> Result<Picture, Unheard> {
    // Its light is the lowest, so that it falls square on an upright face.
    studio.light(StorybookMood::CandlelitEmber)?;
    for (entity, slab) in (1..).zip(slabs) {
        studio.leave(entity)?;
        let form = figure::slab(Vec3::new(slab.half_width_meters, 0.4, 0.004), slab.ink);
        let stone = studio.character(&form, &figure::still(), &figure::plain(Medium::Stone))?;
        studio.enter_turned(entity, Vec3::new(0.0, 1.0, slab.depth_meters), slab.yaw, stone)?;
    }
    studio.picture()
}

/// So many pixels to each side of the middle show the slab before with its edge, and the one behind without its own.
const INSIDE: u32 = 60;

/// A slab turned from the light has its shaded face to its right edge, and one turned to it its lit face to its left:
/// at the other edge each shows its thin side, which is turned the other way.
const LEFT: Range<u32> = WIDTH / 2 - INSIDE..WIDTH / 2;
const RIGHT: Range<u32> = WIDTH / 2..WIDTH / 2 + INSIDE;

/// The most a channel differs by among `columns`, along the slabs' middle.
fn apart(one: &Picture, other: &Picture, columns: Range<u32>) -> u8 {
    let differ = |column| {
        let (one, other) = (one.at(column, HEIGHT / 2), other.at(column, HEIGHT / 2));
        one.iter().zip(other).map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
    };
    columns.map(differ).max().unwrap_or(0)
}

const BEHIND: Slab = Slab { depth_meters: -1.0, half_width_meters: 1.2, yaw: SHADED, ink: 1.0 };
const BEFORE: Slab = Slab { depth_meters: 0.0, half_width_meters: 0.1, yaw: SHADED, ink: 0.0 };

#[test]
fn a_lineless_blade_before_a_shaded_boot_draws_no_line() -> Result<(), Unheard> {
    // Catches an edge inked by whichever side has the more ink, which outlines every blade of grass before a boot.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let inked = drawn(&mut studio, [BEHIND, BEFORE])?;
    let bare = drawn(&mut studio, [Slab { ink: 0.0, ..BEHIND }, BEFORE])?;
    assert_eq!(apart(&inked, &bare, LEFT.start..RIGHT.end), 0);

    Ok(())
}

#[test]
fn a_sunlit_edge_before_a_shaded_landmark_draws_no_line() -> Result<(), Unheard> {
    // Catches an edge whose ink is its own and whose shade is what lies behind it.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let sunlit = Slab { yaw: SUNLIT, ..BEFORE };
    let shaded = drawn(&mut studio, [BEHIND, Slab { ink: 1.0, ..BEFORE }])?;
    let inked = drawn(&mut studio, [BEHIND, Slab { ink: 1.0, ..sunlit }])?;
    let bare = drawn(&mut studio, [BEHIND, sunlit])?;
    let full = apart(&shaded, &drawn(&mut studio, [BEHIND, BEFORE])?, RIGHT);
    let left = apart(&inked, &bare, LEFT);
    assert!(left * 4 < full, "a sunlit edge draws {left} of the {full} a shaded one does");

    Ok(())
}

/// A channel of the picture as light.
fn linear(value: u8) -> f32 {
    let encoded = f32::from(value) / 255.0;
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// How much of the heaviest line is laid on the slab before, at the most, told by its pixels with ink and with none.
fn laid(inked: &Picture, bare: &Picture) -> f32 {
    let mood = StorybookMood::CandlelitEmber.palette();
    // Ink is laid over the least light of what is painted, and is darker than it.
    let darkest = mood.ink.x;
    let share = |column| {
        let [with, without] = [inked, bare].map(|picture| linear(picture.at(column, HEIGHT / 2)[0]));
        (without - with) / (without - darkest)
    };
    RIGHT.map(share).fold(0.0, f32::max) / mood.ink_strength
}

#[test]
fn a_shaded_edge_before_a_sunlit_wall_keeps_its_full_ink() -> Result<(), Unheard> {
    // Catches a line weakened by the light on what is behind it.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    for yaw in [SHADED, SUNLIT] {
        let wall = Slab { yaw, ink: 0.0, ..BEHIND };
        let inked = drawn(&mut studio, [wall, Slab { ink: 1.0, ..BEFORE }])?;
        let bare = drawn(&mut studio, [wall, BEFORE])?;
        let laid = laid(&inked, &bare);

        assert!((0.95..1.05).contains(&laid), "{laid} of its ink before a wall turned {yaw}");
    }

    Ok(())
}

#[test]
fn a_shaded_ground_of_the_first_material_draws_its_line_against_the_paper() -> Result<(), Unheard> {
    // Catches a census that gives the ground's first material the number of a pixel where nothing is.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    // Seen from behind the light, a steep hill's near side is in shade to its brow.
    let eye = RigidPose { rotation: Quat::from_axis_angle(Vec3::Y, PI), translation: Vec3::new(0.0, 2.5, -5.0) };
    studio.see_from(Look { eye, ..Look::default() })?;
    let mut pictures = Vec::new();
    for ink in [1.0, 0.0] {
        let mut hill = figure::hill();
        for paint in &mut hill.paints {
            paint.ink = ink;
        }
        studio.lay(&hill, &figure::plain(Medium::Stone))?;
        pictures.push(studio.picture()?);
    }
    let lined = pictures[0].0.iter().zip(&pictures[1].0).filter(|(one, other)| one[0].abs_diff(other[0]) > 20).count();
    assert!(lined > 200, "{lined} pixels of a line across the picture");

    Ok(())
}

#[test]
fn a_sleeve_before_its_own_waist_has_a_line() -> Result<(), Unheard> {
    // Catches a figure that is inked only where it ends, and ink spread over the flat of a thing seen aslant.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let mut figure = |ink: f32| -> Result<Picture, Unheard> {
        // One entity: a narrow slab a hand's breadth before a wide one.
        let mut form = figure::slab(Vec3::new(0.1, 0.4, 0.004), ink);
        let behind = figure::slab(Vec3::new(0.6, 0.6, 0.004), ink);
        form.nodes.extend(behind.nodes.into_iter().map(|node| match node {
            SdfNode::Shape { shape: Shape::RoundBox { at, half_extents_meters, round_meters }, paint, bone } => {
                let at = RigidPose { translation: Vec3::Z * -0.1, ..at };
                SdfNode::Shape { shape: Shape::RoundBox { at, half_extents_meters, round_meters }, paint, bone }
            }
            other => other,
        }));
        form.solids.push(Solid::new(NodeId(1)));
        studio.leave(1)?;
        let slabs = studio.character(&form, &figure::still(), &figure::plain(Medium::Stone))?;
        studio.enter_turned(1, Vec3::Y, -0.3, slabs)?;
        studio.picture()
    };
    let (inked, bare) = (figure(1.0)?, figure(0.0)?);
    let (line, flat) = (apart(&inked, &bare, RIGHT), apart(&inked, &bare, WIDTH / 2 - 10..WIDTH / 2 + 10));
    assert!(line > 25, "its edge before the other is {line} of 255 darker");
    assert!(flat < 4, "the middle of it is inked by {flat} of 255");

    Ok(())
}

#[test]
fn what_the_hand_paints_loses_its_line_where_the_sun_is_on_it() -> Result<(), Unheard> {
    // Catches a figure ringed with ink all round, as a cut-out is: ink is laid along the shaded side alone.
    // Brass and enamel are drawn all round, or a trinket would lose its shape against sunlit cloth.
    if !draws() {
        return Ok(());
    }
    let look = Look::default();
    // Its brightest edge is above and to the left.
    let toward = Vec3::new(-0.52, 0.85, 0.0).normalize();
    let mut studio = Studio::open()?;
    for medium in [Medium::Cloth, Medium::Hair, Medium::Skin, Medium::Brass, Medium::Enamel] {
        let mut ball = |ink: f32| -> Result<Picture, Unheard> {
            let mut form = figure::ball(0.3);
            for node in &mut form.nodes {
                if let SdfNode::Shape { paint, .. } = node {
                    paint.ink = ink;
                }
            }
            studio.leave(1)?;
            let ball = studio.character(&form, &figure::still(), &figure::plain(medium))?;
            studio.enter(1, Vec3::Y, ball)?;
            studio.picture()
        };
        let (inked, bare) = (ball(0.8)?, ball(0.0)?);
        let line = |toward: Vec3| {
            let edge = (0_u8..12).map(|step| {
                let (column, row) = pixel(&look, Vec3::Y + toward * f32::from(step).mul_add(-0.0025, 0.305));
                bare.at(column, row)[1].saturating_sub(inked.at(column, row)[1])
            });
            f32::from(edge.max().unwrap_or(0))
        };
        let (lit, shaded) = (line(toward), line(toward * -1.0));
        assert!(shaded > 20.0, "{medium:?}: its shaded edge is {shaded} of 255 darker");
        let is_hard = matches!(medium, Medium::Brass | Medium::Enamel);
        assert_eq!(
            lit < shaded * 0.6,
            !is_hard,
            "{medium:?}: its sunlit edge is {lit} of 255 darker, and its shaded one {shaded}"
        );
    }

    Ok(())
}
