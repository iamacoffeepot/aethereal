//! What a sitter wears that is glass, brass, or enamel, and the light that glasses throw on their wearer (ICDR-0004).

use super::figure;
use super::media::{plain, shown, shown_on};
use super::pictures::keep;
use crate::desk::{Picture, Studio, draws, pixel};
use crate::{Look, Material, Medium, StorybookMood};
use aethereal_ichor_rig::{Gaze, GazeJoint, Intent, RigSpec};
use aethereal_ichor_sdf::{Form, RigidPose};
use aethereal_math::{Quat, Vec3};
use aethereal_substrate::harness::Unheard;
use std::time::Duration;

/// What a pane shows of a ball of `medium` and the paper about it in `mood`, and what is there without the pane.
fn through(studio: &mut Studio, glass: Vec3, medium: Medium, mood: StorybookMood) -> Result<[Picture; 2], Unheard> {
    let with = figure::pane_before_a_ball();
    let without = Form { ribbons: Vec::new(), ..with.clone() };
    let materials = [plain(medium), Material { base: glass, ..plain(Medium::Glass) }];
    let mut picture = |form: &Form| {
        studio.light(mood)?;
        studio.leave(1)?;
        let thing = studio.character(form, &figure::still(), &materials)?;
        studio.enter(1, Vec3::Y, thing)?;
        studio.picture()
    };
    Ok([picture(&with)?, picture(&without)?])
}

const ROSE: Vec3 = Vec3::new(0.93, 0.61, 0.72);

/// Where a place on that pane is seen, in shares of its half from its middle, toward the right of the picture and up.
fn on_pane(across: f32, up: f32) -> (u32, u32) {
    pixel(&Look::default(), Vec3::new(across * 0.3, up.mul_add(0.3, 1.0), 0.4))
}

#[test]
fn a_lens_takes_its_own_colour_from_what_is_behind_and_more_above() -> Result<(), Unheard> {
    // Catches glass laid over a face as grey haze, a rose built into the shader, and a lens as deep below as above.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    for (glass, takes_green) in [(ROSE, true), (Vec3::new(0.72, 0.93, 0.61), false)] {
        let [with, without] = through(&mut studio, glass, Medium::Cloth, StorybookMood::MorningAtelierPaper)?;
        let kept = |up: f32| {
            let [seen, behind] = [&with, &without].map(|picture| picture.about(on_pane(0.0, up)));
            [seen.x / behind.x, seen.y / behind.y]
        };
        let (above, below) = (kept(0.6), kept(-0.6));
        assert_eq!(above[1] < above[0] - 0.05, takes_green, "red and green, through {glass:?} paper keeps {above:?}");

        let least = |[red, green]: [f32; 2]| red.min(green);
        assert!(least(above) < least(below) - 0.02, "it keeps {above:?} above, and {below:?} below");
    }

    Ok(())
}

#[test]
fn a_lens_shines_on_the_side_of_the_key() -> Result<(), Unheard> {
    // Catches a lens gone matte, one that shines on the side away from the light, and an echo as bright as the shine.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    // The morning's key is up to the left, and the moon up to the right.
    for (mood, side) in [(StorybookMood::MorningAtelierPaper, -1.0), (StorybookMood::MoonlitDream, 1.0)] {
        let [with, _] = through(&mut studio, ROSE, Medium::Cloth, mood)?;
        let light = |across: f32, up: f32| {
            let seen = with.about(on_pane(across * 0.80, up * 0.80));
            (seen.x + seen.y + seen.z) / 3.0
        };
        // At 54 degrees up, as both stand.
        let (toward, aside) = (light(side * 0.55, 0.835), light(side * -0.55, 0.835));
        assert!(toward > aside + 25.0, "{mood:?}: {toward} of 255 toward the key, and {aside} on the other side");
        let across = light(side * -0.55, -0.835);
        assert!(toward > across, "{mood:?}: {toward} of 255 toward the key, and {across} across from it");
    }

    Ok(())
}

#[test]
fn an_eye_stays_itself_behind_a_lens() -> Result<(), Unheard> {
    // Catches eyes turned the colour of the glasses before them: they are what a face is read by.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let mut kept = |medium| -> Result<f32, Unheard> {
        let [with, without] = through(&mut studio, ROSE, medium, StorybookMood::MorningAtelierPaper)?;
        let [seen, behind] = [with, without].map(|picture| picture.about(on_pane(0.0, 0.0)));
        Ok((seen.y / seen.x) / (behind.y / behind.x))
    };
    let (eye, cloth) = (kept(Medium::Iris)?, kept(Medium::Cloth)?);
    assert!(eye > cloth + 0.08, "an eye keeps {eye} of its green, and cloth {cloth}");

    Ok(())
}

#[test]
fn brass_is_gold_in_the_light_and_brown_in_shade_with_a_dark_horizon() -> Result<(), Unheard> {
    // Catches brass painted as a grey mirror of the paper, and one smooth as clay with no horizon in it.
    if !draws() {
        return Ok(());
    }
    let brass = Material { base: Vec3::new(0.62, 0.40, 0.14), ..plain(Medium::Brass) };
    let picture = shown(&figure::ball(0.3), brass, StorybookMood::MorningAtelierPaper)?;
    let at = |facing: Vec3| picture.about(pixel(&Look::default(), Vec3::Y + facing.normalize() * 0.3));
    let (lit, shaded) = (at(Vec3::new(-0.5, 0.6, 0.6)), at(Vec3::new(0.6, -0.5, 0.6)));
    assert!(lit.x > shaded.x + 60.0, "{lit:?} of 255 in the light, and {shaded:?} in shade");
    for seen in [lit, shaded] {
        assert!(seen.x > seen.y * 1.05 && seen.y > seen.z * 1.2, "it is gold or brown: {seen:?}");
    }
    // Looked at level, what faces the eye mirrors the horizon, and what faces a little lower the ground.
    let [horizon, ground] = [-0.04_f32, -0.24].map(|up| at(Vec3::new(0.0, up, 1.0)).x);
    assert!(horizon < ground - 6.0, "{horizon} of 255 where it mirrors the horizon, and {ground} below that");

    Ok(())
}

#[test]
fn enamel_that_has_colour_is_glossy_and_leatherette_is_not() -> Result<(), Unheard> {
    // Catches a camera whose lens is as dull as its covering, or whose covering shines like its lens.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let mut glint = |base: Vec3| -> Result<f32, Unheard> {
        let enamel = Material { base, ..plain(Medium::Enamel) };
        let picture = shown_on(&mut studio, &figure::ball(0.3), enamel, StorybookMood::MorningAtelierPaper)?;
        let at = |facing: Vec3| picture.about(pixel(&Look::default(), Vec3::Y + facing.normalize() * 0.3)).x;
        // Half of the way from the eye to the key, and as far to the key's other side.
        Ok(at(Vec3::new(-0.26, 0.43, 0.87)) - at(Vec3::new(-0.62, 0.70, 0.36)))
    };
    let (blue, black) = (glint(Vec3::new(0.03, 0.06, 0.30))?, glint(Vec3::splat(0.012))?);
    assert!(blue > black + 30.0, "coloured enamel is {blue} of 255 brighter at its glint, and leatherette {black}");

    Ok(())
}

/// Toward the key by which the hand paints in `mood`.
fn toward_key(mood: StorybookMood) -> Vec3 {
    Vec3::from_array(mood.palette().hand.key[..3].try_into().unwrap_or_default())
}

#[test]
fn a_lens_shines_in_the_colour_of_the_key() -> Result<(), Unheard> {
    // Catches a shine that is white whatever lights it: a cold window on the glasses by the light of a candle.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let mut blue = |mood: StorybookMood| -> Result<f32, Unheard> {
        let [with, _] = through(&mut studio, ROSE, Medium::Cloth, mood)?;
        let key = toward_key(mood);
        let aside = Vec3::new(key.x, key.y, 0.0).normalize() * 0.80;
        let seen = with.about(on_pane(aside.x, aside.y));
        Ok(seen.z / seen.x)
    };
    let (candle, moon) = (blue(StorybookMood::CandlelitEmber)?, blue(StorybookMood::MoonlitDream)?);
    assert!(candle < moon - 0.15, "blue is {candle} of red in a candle's shine, and {moon} in the moon's");

    Ok(())
}

#[test]
fn a_lens_has_an_echo_across_from_its_shine() -> Result<(), Unheard> {
    // Catches glass with one shine alone, as if nothing in the room threw the light back.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    for mood in [StorybookMood::MorningAtelierPaper, StorybookMood::MoonlitDream] {
        let [with, _] = through(&mut studio, ROSE, Medium::Cloth, mood)?;
        let key = toward_key(mood);
        let across = Vec3::new(-key.x, -key.y, 0.0).normalize() * 0.84;
        let light = |turned: f32| {
            let at = Quat::from_axis_angle(Vec3::Z, turned) * across;
            let seen = with.about(on_pane(at.x, at.y));
            (seen.x + seen.y + seen.z) / 3.0
        };
        // The wash is deeper above, which the mean of a place to each side has too.
        let (echo, beside) = (light(0.0), light(0.6).midpoint(light(-0.6)));
        assert!(echo > beside + 6.0, "{mood:?}: {echo} of 255 across from the shine, and {beside} beside that");
    }

    Ok(())
}

const BRASS: Vec3 = Vec3::new(0.62, 0.40, 0.14);

/// How light brass is laid where a ball of it faces `facing`, from 0 to 1, before its planes: a second, plain copy of
/// the shader's. Nothing is in the way of its light. `None` where the horizon, the glint, or the turning edge
/// shows too.
fn laid_value(facing: Vec3, mood: StorybookMood) -> Option<f32> {
    let smooth = |from: f32, to: f32, at: f32| {
        let part = ((at - from) / (to - from)).clamp(0.0, 1.0);
        part * part * 2.0_f32.mul_add(-part, 3.0)
    };
    let (key, spot) = (toward_key(mood), Vec3::Y + facing * 0.3);
    let toward_eye = (Look::default().eye.translation - spot).normalize();
    let (faces_eye, faces_key) = (facing.dot(toward_eye), facing.dot(key));
    let mirrored = (facing * (2.0 * faces_eye) - toward_eye).y;
    let glint = facing.dot((toward_eye + key).normalize());
    let is_plain = faces_eye > 0.5 && mirrored < -0.30 && glint < 0.96 && faces_key > 0.05;
    is_plain.then_some(0.62 * smooth(-0.25, 0.85, faces_key))
}

#[test]
fn brass_is_laid_in_planes_and_not_as_one_smooth_turn() -> Result<(), Unheard> {
    // Catches brass smooth as an egg, where a painter lays three tones: from its dark to its middle tone it turns
    // quickly, and across the middle tone hardly at all.
    if !draws() {
        return Ok(());
    }
    let mood = StorybookMood::MorningAtelierPaper;
    let picture = shown(&figure::ball(0.3), Material { base: BRASS, ..plain(Medium::Brass) }, mood)?;
    // The mean over all that is laid so light.
    let shown_at = |value: f32| {
        let steps = (-50_i8..=50).flat_map(|x| (-50_i8..=50).map(move |y| (f32::from(x) / 50.0, f32::from(y) / 50.0)));
        let out = steps.map(|(x, y)| Vec3::new(x, y, 0.0)).filter(|across| across.length_squared() < 0.9);
        let facings = out.map(|across| across + Vec3::Z * (1.0 - across.length_squared()).sqrt());
        let alike = facings.filter(|facing| laid_value(*facing, mood).is_some_and(|laid| (laid - value).abs() < 0.01));
        let light = alike.map(|facing| picture.about(pixel(&Look::default(), Vec3::Y + facing * 0.3)).x);
        let (sum, count) = light.fold((0.0, 0.0), |(sum, count), light| (sum + light, count + 1.0));
        sum / count
    };
    let [dark, middle, middle_still, end] = [0.18, 0.30, 0.34, 0.46].map(shown_at);
    let (turn, plane) = (middle - dark, end - middle_still);
    assert!(
        turn > plane.abs() * 4.0,
        "it brightens by {turn} of 255 from its dark, and by {plane} over its middle tone"
    );

    Ok(())
}

#[test]
fn brass_has_a_small_cream_glint_halfway_to_the_key() -> Result<(), Unheard> {
    // Catches brass with no light on it, dull as leather.
    if !draws() {
        return Ok(());
    }
    let mood = StorybookMood::MorningAtelierPaper;
    let picture = shown(&figure::ball(0.3), Material { base: BRASS, ..plain(Medium::Brass) }, mood)?;
    let halfway = (Vec3::Z + toward_key(mood)).normalize();
    let blue = |turned: f32| {
        let facing = Quat::from_axis_angle(halfway.cross(Vec3::Y).normalize(), turned) * halfway;
        let seen = picture.about(pixel(&Look::default(), Vec3::Y + facing * 0.3));
        seen.z / seen.x
    };
    let (glint, beside) = (blue(0.0), blue(0.45).midpoint(blue(-0.45)));
    assert!(glint > beside + 0.12, "blue is {glint} of red in its glint, and {beside} beside it");

    Ok(())
}

/// How bright a ball of `medium` is where it faces the key, with a slab before the light, of what it is without.
fn left_in_shadow(studio: &mut Studio, medium: Medium, base: Vec3) -> Result<f32, Unheard> {
    let mood = StorybookMood::GoldenRembrandt;
    let key = toward_key(mood);
    let facing = (Vec3::Z + key * 0.6).normalize();
    studio.light(mood)?;
    studio.leave(1)?;
    studio.leave(2)?;
    let ball = studio.character(&figure::ball(0.3), &figure::still(), &[Material { base, ..plain(medium) }])?;
    studio.enter(1, Vec3::Y, ball)?;
    let lit = studio.picture()?.about(pixel(&Look::default(), Vec3::Y + facing * 0.3)).x;
    let slab = figure::ball(0.12);
    let slab = studio.character(&slab, &figure::still(), &[plain(Medium::Stone)])?;
    studio.enter(2, Vec3::Y + facing * 0.3 + mood.palette().key_toward.normalize() * 0.55, slab)?;
    let shaded = studio.picture()?.about(pixel(&Look::default(), Vec3::Y + facing * 0.3)).x;
    Ok(shaded / lit)
}

#[test]
fn a_shadow_falls_on_brass_and_enamel() -> Result<(), Unheard> {
    // Catches a camera that shines in the shade of its wearer's chin.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let brass = left_in_shadow(&mut studio, Medium::Brass, BRASS)?;
    let enamel = left_in_shadow(&mut studio, Medium::Enamel, Vec3::new(0.03, 0.06, 0.30))?;
    assert!(brass < 0.97 && enamel < 0.93, "a shadow leaves {brass} of brass, and {enamel} of enamel");

    Ok(())
}

#[test]
fn brass_is_dark_in_its_grooves() -> Result<(), Unheard> {
    // Catches brass as clean and bright where two parts of it meet as it is outside: patina stands there.
    if !draws() {
        return Ok(());
    }
    let mood = StorybookMood::MorningAtelierPaper;
    // Beads that lie in one another by an eighth of their radius.
    let half_meters = 0.0525;
    let string = figure::beads(&[-2.0, -1.0, 0.0, 1.0, 2.0].map(|bead: f32| Vec3::X * (bead * 2.0 * half_meters)));
    let mut studio = Studio::open()?;
    let mut left = |medium: Medium| -> Result<f32, Unheard> {
        let beads = shown_on(&mut studio, &string, Material { base: BRASS, ..plain(medium) }, mood)?;
        let at = |along: f32, out: f32| beads.about(pixel(&Look::default(), Vec3::new(along, 1.0, out))).x;
        Ok(at(half_meters, 0.029) / at(0.0, 0.06))
    };
    // Cloth is as closed there as brass is, and as much in shadow.
    let (brass, cloth) = (left(Medium::Brass)?, left(Medium::Cloth)?);
    assert!(brass < cloth - 0.015, "between two beads {brass} is left of brass, and {cloth} of cloth");

    Ok(())
}

/// Where the key's light falls that goes through the plane of the lens of `figure::lens_before_a_ball`, `aside` of its
/// middle in radii, on the ball a metre up and turned by `yaw`.
fn falls_at(aside: Vec3, yaw: f32, key: Vec3) -> Vec3 {
    let turned = Quat::from_axis_angle(Vec3::Y, yaw);
    let from = turned * (figure::LENS_AT + aside * figure::LENS_RADIUS);
    let along = from.dot(key);
    let over = along.mul_add(along, 0.09 - from.length_squared());
    assert!(over > 0.0, "the light past {aside:?} misses the ball");
    Vec3::Y + from - key * (along - over.sqrt())
}

/// Seen from straight before the lens of `figure::lens_before_a_ball`, turned by `yaw` a metre up.
fn before_the_lens(yaw: f32) -> Look {
    let translation = Vec3::new(figure::LENS_AT.z * yaw.sin(), 1.0, 1.5);
    Look { eye: RigidPose { translation, ..RigidPose::IDENTITY }, vertical_radians: 0.35, ..Look::default() }
}

/// How much is left at `at` of the light in `bare`, a channel each, in `lit`, both seen from `near`.
fn left_of_light([lit, bare]: [&Picture; 2], near: &Look, at: Vec3) -> Vec3 {
    let [lit, bare] = [lit, bare].map(|picture| picture.about(pixel(near, at)));
    Vec3::new(lit.x / bare.x, lit.y / bare.y, lit.z / bare.z)
}

#[test]
fn a_lens_throws_its_colour_and_its_wires_shade_along_the_key() -> Result<(), Unheard> {
    // Catches glasses that leave no light on a face, light left where the lens is and not where the key carries it or
    // left behind as their wearer turns about, one lens of two that throws none, a rose built into the shader, a wire with no
    // shade, and a wash or a wire so strong that it is paint on a cheek.
    if !draws() {
        return Ok(());
    }
    let mood = StorybookMood::MorningAtelierPaper;
    let key = toward_key(mood);
    let without = Form { ribbons: Vec::new(), ..figure::lens_before_a_ball() };
    let mut studio = Studio::open()?;
    studio.light(mood)?;
    let mut pictures = Vec::new();
    for (glass, yaw, is_second) in
        [(ROSE, 0.0_f32, false), (ROSE, -0.6, true), (Vec3::new(0.61, 0.93, 0.72), 0.0, false)]
    {
        let near = before_the_lens(yaw);
        let mut with = figure::lens_before_a_ball();
        if is_second {
            with.ribbons.reverse();
        }
        let materials = [plain(Medium::Skin), Material { base: glass, ..plain(Medium::Glass) }];
        let mut picture = |form: &Form| {
            studio.leave(1)?;
            let thing = studio.character(form, &figure::still(), &materials)?;
            studio.enter_turned(1, Vec3::Y, yaw, thing)?;
            studio.see_from(near)?;
            studio.picture()
        };
        let [lit, bare] = [picture(&with)?, picture(&without)?];
        let aside = Vec3::new(key.y, -key.x, 0.0).normalize();
        let [middle, wire, beyond] =
            [0.0, 1.0, 2.0].map(|out| left_of_light([&lit, &bare], &near, falls_at(aside * out, yaw, key)));
        // The channel that the glass lets most of through, and the one it takes most of.
        let ways = |kept: Vec3| {
            if glass.x > glass.y {
                [kept.x, kept.y]
            } else {
                [kept.y, kept.x]
            }
        };
        let ([own, taken], [own_at_wire, _]) = (ways(middle), ways(wire));
        assert!(own > 0.99 && taken < 0.98, "{glass:?} turned by {yaw} leaves {middle:?} of the light behind it");
        assert!(own_at_wire < own - 0.006, "its wire leaves {wire:?}, and its middle {middle:?}");
        assert!((beyond - Vec3::ONE).length() < 0.004, "past its wire {beyond:?} is left");
        let least = middle.min(wire).to_array().into_iter().fold(1.0, f32::min);
        assert!(
            least > 0.935,
            "it takes as much as {least} of a channel: {middle:?} in its middle, {wire:?} at its wire"
        );
        pictures.extend([lit, bare]);
    }
    keep("lens_light.png", &pictures);

    Ok(())
}

#[test]
fn the_light_of_a_lens_goes_with_the_head_that_wears_it() -> Result<(), Unheard> {
    // Catches light carried by another bone than the lens: as the head looks aside, the rose is left by its temple.
    if !draws() {
        return Ok(());
    }
    let mood = StorybookMood::MorningAtelierPaper;
    let (yaw, key) = (-0.4_f32, toward_key(mood));
    let near = before_the_lens(yaw);
    let with = figure::lens_on_a_head();
    let without = Form { ribbons: Vec::new(), ..with.clone() };
    let rig = RigSpec {
        gaze: vec![GazeJoint { bone: figure::LENS_HEAD, share: 1.0, lag_nanos: 30_000_000 }],
        ..figure::still()
    };
    let materials = [plain(Medium::Skin), Material { base: ROSE, ..plain(Medium::Glass) }];
    let mut studio = Studio::open()?;
    studio.light(mood)?;
    studio.see_from(near)?;
    let mut picture = |form: &Form| {
        studio.leave(1)?;
        let thing = studio.character(form, &rig, &materials)?;
        studio.enter(1, Vec3::Y, thing)?;
        let gaze = Gaze::At(Vec3::Y + Quat::from_axis_angle(Vec3::Y, yaw) * Vec3::Z * 5.0);
        studio.direct(1, Intent { gaze, ..Intent::REST })?;
        // A second, in which a look that comes half of the way in 30 milliseconds is there.
        (0..60).for_each(|_| studio.pass(Duration::from_micros(16_667)));
        studio.picture()
    };
    let seen = [picture(&with)?, picture(&without)?];
    keep("lens_light_head_turned.png", &seen);

    let [lit, bare] = &seen;
    let [carried, left_behind] =
        [yaw, 0.0].map(|turned| left_of_light([lit, bare], &near, falls_at(Vec3::ZERO, turned, key)));
    assert!(carried.x > 0.99 && carried.y < 0.98, "where her head has taken the lens it leaves {carried:?}");

    assert!((left_behind - Vec3::ONE).length() < 0.004, "where the lens was at rest {left_behind:?} is left");

    Ok(())
}
