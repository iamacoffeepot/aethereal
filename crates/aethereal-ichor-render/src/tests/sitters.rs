//! What the hand paints a sitter by: where on her a place is, how her bones have turned her, and what lies over it.

use super::figure;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws, pixel};
use crate::{Canvas, Chinks, Complexion, Likeness, Look, Mane, Material, Medium, Mount, StorybookMood};
use aethereal_ichor_sdf::{Form, NodeId, RigidPose, SdfNode, Shape, Solid};
use aethereal_math::{Vec2, Vec3};
use aethereal_substrate::harness::Unheard;
use core::f32::consts::PI;

/// The middle of a head on the canvas.
const HEAD: f32 = 1.22;

/// Nobody's likeness, on a canvas whose place `up` is where a form's own origin is.
fn plain(up: f32) -> Likeness {
    Likeness { canvas: Canvas { foot: Vec3::new(0.0, -up, 0.0), meters: 1.0 }, ..Likeness::PLAIN }
}

/// `form` in one medium, painted by `likeness`, a metre up and turned by `yaw`, on an open `studio`.
fn sat_on(
    studio: &mut Studio,
    form: &Form,
    medium: Medium,
    likeness: &Likeness,
    yaw: f32,
    light: StorybookMood,
) -> Result<(), Unheard> {
    studio.light(light)?;
    studio.leave(1)?;
    let mut sitter = studio.character(form, &figure::still(), &figure::plain(medium))?;
    sitter.likeness = *likeness;
    studio.enter_turned(1, Vec3::Y, yaw, sitter)?;
    Ok(())
}

/// `form` in one medium, painted by `likeness`, a metre up and turned by `yaw`.
fn sat(form: &Form, medium: Medium, likeness: &Likeness, yaw: f32, light: StorybookMood) -> Result<Studio, Unheard> {
    let mut studio = Studio::open()?;
    sat_on(&mut studio, form, medium, likeness, yaw, light)?;
    Ok(studio)
}

fn brightness(colour: Vec3) -> f32 {
    (colour.x + colour.y + colour.z) / 3.0
}

/// How bright a ball is where it faces so.
fn facing(picture: &Picture, facing: Vec3) -> f32 {
    brightness(picture.about(pixel(&Look::default(), Vec3::Y + facing.normalize() * 0.3)))
}

#[test]
fn a_likeness_lays_its_three_moles_and_no_more() -> Result<(), Unheard> {
    // Catches moles that are never laid, laid on the other cheek, or not moved with the face that wears them.
    if !draws() {
        return Ok(());
    }
    let near = Look {
        eye: RigidPose { translation: Vec3::new(0.0, 1.0, 1.0), ..RigidPose::IDENTITY },
        vertical_radians: 0.4,
        ..Look::default()
    };
    let moved = Likeness::PLAIN.skin.moles_moved + Vec2::new(0.004, -0.010);
    let mut studio = Studio::open()?;
    studio.see_from(near)?;
    let mut pictures = Vec::new();
    for moles in [0.0, 1.0] {
        let skin = Complexion { moles, moles_moved: moved, ..Likeness::PLAIN.skin };
        let likeness = Likeness { skin, ..plain(1.14) };
        sat_on(&mut studio, &figure::ball(0.3), Medium::Skin, &likeness, 0.0, StorybookMood::MorningAtelierPaper)?;
        pictures.push(studio.picture()?);
    }
    let [bare, marked] = &pictures[..] else {
        panic!("two pictures");
    };

    // Her left cheek is at the canvas's `+X`, which is ours turned half about.
    let places = [(0.072, 1.126), (0.065, 1.142), (0.090, 1.140)].map(|(x, y)| {
        let (x, y) = (-(x + moved.x), y + moved.y - 1.14);
        let front = (0.09 - Vec2::new(x, y).length_squared()).max(0.0).sqrt();
        pixel(&near, Vec3::new(x, 1.0 + y, front))
    });
    for (column, row) in places {
        let darker = brightness(bare.about((column, row))) - brightness(marked.about((column, row)));
        assert!(darker > 20.0, "{darker} of 255 darker at a mole");
    }
    let is_near =
        |(column, row): (u32, u32)| places.iter().any(|place| place.0.abs_diff(column).max(place.1.abs_diff(row)) <= 7);
    let pixels = (0..HEIGHT).flat_map(|row| (0..WIDTH).map(move |column| (column, row)));
    let astray = pixels.filter(|at| bare.at(at.0, at.1) != marked.at(at.0, at.1) && !is_near(*at)).count();
    assert_eq!(astray, 0, "pixels off the moles that they change");

    Ok(())
}

#[test]
fn a_head_that_turns_keeps_its_shade_on_the_side_away_from_the_light() -> Result<(), Unheard> {
    // Catches the ball that hair is shaded by left as it was at rest: a head turned half about is then dark toward the
    // key and light away from it. Her nape is painted darker than her brow, so the two are not alike.
    if !draws() {
        return Ok(());
    }
    let hair = Mane { own_hue: 1.0, snow: 1.0, ..Likeness::PLAIN.hair };
    let mut studio = Studio::open()?;
    let mut across = Vec::new();
    for yaw in [0.0, PI] {
        let likeness = Likeness { hair, ..plain(HEAD) };
        sat_on(&mut studio, &figure::ball(0.3), Medium::Hair, &likeness, yaw, StorybookMood::MorningAtelierPaper)?;
        let picture = studio.picture()?;
        across.push(facing(&picture, Vec3::new(-0.6, 0.3, 0.7)) - facing(&picture, Vec3::new(0.7, -0.2, 0.7)));
    }
    let [still, turned] = across[..] else {
        panic!("two heads");
    };
    assert!(still > 15.0, "toward the key it is {still} of 255 lighter");
    assert!(turned > still * 0.3, "and {turned} once it is turned, for {still}");

    Ok(())
}

#[test]
fn white_hair_lays_a_halo_on_the_night_beside_it() -> Result<(), Unheard> {
    // Catches a glow that ends where its paint does, and one that dark paint or the world's own stone gives off as well.
    if !draws() {
        return Ok(());
    }
    // Three centimetres out from the crown, on the side of the moon, where nothing but paper is.
    let beside = pixel(&Look::default(), Vec3::Y + Vec3::new(0.6, 0.8, 0.0) * 0.33);
    let mut studio = Studio::open()?;
    studio.light(StorybookMood::MoonlitDream)?;
    let night = brightness(studio.picture()?.about(beside));
    let mut brighter = |medium, snow| {
        let hair = Mane { own_hue: 1.0, snow, ..Likeness::PLAIN.hair };
        sat_on(
            &mut studio,
            &figure::ball(0.3),
            medium,
            &Likeness { hair, ..plain(HEAD) },
            0.0,
            StorybookMood::MoonlitDream,
        )?;
        studio.picture().map(|picture| brightness(picture.about(beside)) - night)
    };
    let (white, dark, stone) =
        (brighter(Medium::Hair, 1.0)?, brighter(Medium::Hair, 0.0)?, brighter(Medium::Stone, 0.0)?);
    assert!(white > 2.0, "{white} of 255 brighter beside white hair");
    // The moon's rim on dark hair is bright too, but there is little of it.
    assert!(dark < white * 0.4 && stone < 0.5, "{dark} beside dark hair, and {stone} beside stone");

    Ok(())
}

#[test]
fn a_halo_spreads_alike_on_every_side_of_what_glows() -> Result<(), Unheard> {
    // Catches a blur that never runs down, one as narrow as another, one left out, a glow that all paint gives off, one of
    // twice the strength, and one added to the sheet and not screened over it, which burns pale paper white.
    if !draws() {
        return Ok(());
    }
    let light = StorybookMood::MorningAtelierPaper;
    let mut studio = Studio::open()?;
    studio.light(light)?;
    let bare = studio.picture()?;
    // A square of cloth that shines by itself, so that it is as bright all over, and stays under what glares.
    let bright = Material { base: Vec3::ZERO, emission: Vec3::splat(0.9), ..figure::plain(Medium::Cloth)[0] };
    let square = figure::slab(Vec3::new(0.2, 0.2, 0.004), 0.0);
    let square = studio.character(&square, &figure::still(), &[bright])?;
    studio.enter(1, Vec3::Y, square)?;
    let lit = studio.picture()?;

    let (left, top) = pixel(&Look::default(), Vec3::new(-0.2, 1.2, 0.004));
    let (right, foot) = pixel(&Look::default(), Vec3::new(0.2, 0.8, 0.004));
    // How much of the way from the sheet to white is gone, along the middle half of a side, which evens the tooth out.
    let whitened = |at: &dyn Fn(u32) -> (u32, u32)| {
        let half = (right - left) / 4..(right - left) * 3 / 4;
        let (gained, most) = half.map(at).fold((0.0, 0.0), |(gained, most), at| {
            let bare = brightness(bare.about(at));
            (gained + brightness(lit.about(at)) - bare, most + 255.0 - bare)
        });
        gained / most
    };
    for (out, expected) in [(6, 0.45..0.62), (45, 0.10..0.155)] {
        let sides = [
            whitened(&|along| (left - out, top + along)),
            whitened(&|along| (right + out, top + along)),
            whitened(&|along| (left + along, top - out)),
            whitened(&|along| (left + along, foot + out)),
        ];
        assert!(sides.iter().all(|side| expected.contains(side)), "{out} pixels out {sides:?} of the way to white");
    }

    Ok(())
}

/// How many pixels of two pictures are more than `most` of 255 apart.
fn apart(one: &Picture, other: &Picture, most: u8) -> usize {
    let is_apart = |(one, other): (&[u8; 4], &[u8; 4])| one.iter().zip(other).any(|(a, b)| a.abs_diff(*b) > most);
    one.0.iter().zip(&other.0).filter(|(one, other)| is_apart((one, other))).count()
}

/// The one node of a ball, but of these radii and at `at`.
fn egg(at: RigidPose, radii_meters: Vec3) -> Vec<SdfNode> {
    let nodes = figure::ball(0.3).nodes.into_iter().map(|node| match node {
        SdfNode::Shape { paint, bone, .. } => {
            SdfNode::Shape { shape: Shape::Ellipsoid { at, radii_meters }, paint, bone }
        }
        other => other,
    });
    nodes.collect()
}

/// A flat egg of hair by moonlight, `up` metres higher at rest than its form's origin, canvas and all, and stood as much
/// lower.
fn raised(studio: &mut Studio, up: f32) -> Result<Picture, Unheard> {
    let at = RigidPose { translation: Vec3::Y * up, ..RigidPose::IDENTITY };
    let egg = Form { nodes: egg(at, Vec3::new(0.3, 0.3, 0.04)), ..figure::ball(0.3) };
    studio.light(StorybookMood::MoonlitDream)?;
    studio.leave(1)?;
    let mut sitter = studio.character(&egg, &figure::still(), &figure::plain(Medium::Hair))?;
    sitter.likeness = plain(HEAD - up);
    studio.enter(1, Vec3::Y * (1.0 - up), sitter)?;
    studio.picture()
}

#[test]
fn a_sitter_is_painted_alike_wherever_her_canvas_stands_at_rest() -> Result<(), Unheard> {
    // Catches what is laid by the place at rest and not by the canvas's: the rim light is then wide where her picture has it
    // narrow.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let apart = apart(&raised(&mut studio, 0.0)?, &raised(&mut studio, 0.5)?, 24);
    assert!(apart < 20, "{apart} pixels are painted otherwise");

    Ok(())
}

/// A ball of skin with a small one before it, whose shadow falls on it, as a portrait by moonlight on a canvas each of
/// whose metres is `meters`, seen from as many times as far.
fn portrait(studio: &mut Studio, meters: f32) -> Result<Picture, Unheard> {
    let toward = StorybookMood::MoonlitDream.palette().hand.casts_from();
    let ball = |at: Vec3, radius: f32| {
        let at = RigidPose { translation: at * meters, ..RigidPose::IDENTITY };
        egg(at, Vec3::splat(radius * meters))
    };
    let nodes = [ball(Vec3::ZERO, 0.3), ball(toward * 0.45, 0.06)].concat();
    let form = Form { nodes, ..figure::eggs(&[Vec3::ZERO; 2]) };
    studio.light(StorybookMood::MoonlitDream)?;
    let eye = RigidPose { translation: Look::default().eye.translation * meters, ..RigidPose::IDENTITY };
    studio.see_from(Look { eye, ..Look::default() })?;
    let foot_meters = 0.2 * meters;
    studio.mount(Mount::Portrait {
        head: Vec3::Y * meters,
        foot_meters,
        canvas_meters: meters,
        chinks: Chinks::Painted,
    })?;
    studio.leave(1)?;
    let mut sitter = studio.character(&form, &figure::still(), &figure::plain(Medium::Skin))?;
    sitter.likeness = Likeness { canvas: Canvas { foot: Vec3::Y * -HEAD * meters, meters }, ..Likeness::PLAIN };
    sitter.detail.cell_meters *= meters;
    studio.enter(1, Vec3::Y * meters, sitter)?;
    studio.picture()
}

#[test]
fn a_sitter_is_shadowed_alike_whatever_her_size() -> Result<(), Unheard> {
    // Catches a shadow whose edge, step toward the key, or lift off what it falls on is of the world's metres and not of her
    // canvas's.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let apart = apart(&portrait(&mut studio, 1.0)?, &portrait(&mut studio, 0.4)?, 8);
    assert!(apart < 120, "{apart} pixels are painted otherwise");

    Ok(())
}

#[test]
fn a_candle_gives_less_light_to_what_is_farther_above_it() -> Result<(), Unheard> {
    // Catches a flame that lights a crown as it does a collar, and a day that falls off as a flame does.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let mut lit = |light: StorybookMood| -> Result<[f32; 2], Unheard> {
        let toward = Vec3::from_array(light.palette().hand.key[..3].try_into().unwrap_or_default());
        let mut at = |up: f32| -> Result<f32, Unheard> {
            sat_on(&mut studio, &figure::ball(0.3), Medium::Cloth, &plain(up), 0.0, light)?;
            let picture = studio.picture()?;
            Ok(facing(&picture, toward))
        };
        Ok([at(1.0)?, at(1.6)?])
    };
    let [low, high] = lit(StorybookMood::CandlelitEmber)?;
    assert!(high < low - 10.0, "{high} of 255 above a candle, and {low} beside it");
    let [low, high] = lit(StorybookMood::MorningAtelierPaper)?;

    assert!((high - low).abs() < 0.5, "{high} of 255 by day, and {low} below");

    Ok(())
}

/// Two slabs of hair 0.16 metres wide, their middles `aside` of the origin and `out` before it.
fn pair(aside: f32, out: f32) -> Vec<SdfNode> {
    let lock = |aside: f32| {
        let at = RigidPose { translation: Vec3::new(aside, 0.0, out), ..RigidPose::IDENTITY };
        figure::slab(Vec3::new(0.08, 0.4, 0.004), 0.0).nodes.into_iter().map(move |node| match node {
            SdfNode::Shape { shape: Shape::RoundBox { half_extents_meters, round_meters, .. }, paint, bone } => {
                SdfNode::Shape { shape: Shape::RoundBox { at, half_extents_meters, round_meters }, paint, bone }
            }
            other => other,
        })
    };
    lock(-aside).chain(lock(aside)).collect()
}

#[test]
fn hair_seen_between_two_locks_over_it_is_shaded() -> Result<(), Unheard> {
    // Catches locks that lie on one another with nothing between them to tell them apart.
    if !draws() {
        return Ok(());
    }
    let wall = figure::slab(Vec3::new(0.6, 0.6, 0.004), 0.0);
    let mut under = wall.clone();
    under.nodes.extend(pair(0.088, 0.25));
    under.solids.extend([Solid::new(NodeId(1)), Solid::new(NodeId(2))]);
    let mut studio = Studio::open()?;
    let mut pictures = Vec::new();
    for form in [&wall, &under] {
        let mood = StorybookMood::MorningAtelierPaper;
        sat_on(&mut studio, form, Medium::Hair, &plain(HEAD), 0.0, mood)?;
        pictures.push(studio.picture()?);
    }
    // The slit is four pixels wide, and the shadows of the locks fall to the right of it and below.
    let darker = |column: u32| {
        let [bare, under] = [0, 1].map(|which: usize| f32::from(pictures[which].at(column, HEIGHT / 2)[0]));
        bare - under
    };
    let (between, away) = (darker(WIDTH / 2), darker(WIDTH / 2 - 60));
    assert!(between > 6.0, "{between} of 255 darker between the locks");
    assert!(away.abs() < 1.5, "{away} of 255 darker aside of them");

    Ok(())
}

#[test]
fn hair_that_few_samples_show_is_laid_in_shade() -> Result<(), Unheard> {
    // Catches what lies behind a chink finer than a pixel laid in the material's plain colour, as pale stitches all
    // through dark locks. The chink is between two columns of pixels, so that `Census` sees nothing in it.
    if !draws() {
        return Ok(());
    }
    let mut locks = figure::slab(Vec3::new(0.6, 0.6, 0.004), 0.0);
    locks.nodes.extend(pair(0.0812, 0.25));
    locks.solids.extend([Solid::new(NodeId(1)), Solid::new(NodeId(2))]);
    let picture = sat(&locks, Medium::Hair, &plain(HEAD), 0.0, StorybookMood::MorningAtelierPaper)?.picture()?;
    let column = |column: u32| {
        let rows = HEIGHT / 2 - 40..HEIGHT / 2 + 40;
        rows.map(|row| f32::from(picture.at(column, row)[1])).sum::<f32>() / 80.0
    };
    let (chink, beside) = (column(WIDTH / 2), column(WIDTH / 2 + 3));
    assert!(chink < beside - 13.0, "{chink} of 255 in a chink, and {beside} beside it");

    Ok(())
}
