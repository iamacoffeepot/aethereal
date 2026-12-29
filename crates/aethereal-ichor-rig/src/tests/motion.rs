//! What moves with no step in its speed, and what a character does unasked.

use super::figure::{
    BLINK, BLINK_MEAN_NANOS, BREATH, BREATH_NANOS, CHEST, EYES, HEAD, HIPS, LEGS, SMILE, form, going, joint, joints,
    looking, posed, rig_at, slope, smiling, spec,
};
use crate::ground::Plane;
use crate::{Footing, Gaze, Ground, Intent, Posed, Rig, RigSpec, STEP_NANOS, STEP_SECONDS};
use aethereal_data::{Digest, to_bytes};
use aethereal_ichor_sdf::{
    BoneId, ExpressionId, Field, Form, FormField, FormScratch, MaterialId, NodeChange, NodeId, Paint, Ribbon,
    RigidPose, SdfNode, Section, Station, Surface,
};
use aethereal_math::{Quat, Vec3, Vec4};
use core::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::vec;
use std::vec::Vec;

const SPRINT: f32 = 5.0;

/// Ichor's transitions, each with how many steps it is wanted for: stand, sprint, turn back at a sprint, stop.
fn transitions() -> [(Intent, usize); 4] {
    [
        (Intent::REST, 60),
        (going(Vec3::Z * SPRINT), 240),
        (going(-Vec3::Z * SPRINT), 240),
        (Intent { facing: -Vec3::Z, ..Intent::REST }, 240),
    ]
}

/// How far apart in turn two poses have a bone, in radians.
fn turned(from: &Posed, to: &Posed, bone: usize) -> f32 {
    2.0 * libm::acosf(from.palette[bone].real.dot(to.palette[bone].real).abs().min(1.0))
}

/// What a character went through.
struct Felt {
    /// The most that any joint of the trunk, and any of the legs, feels, in metres a second squared.
    trunk: f32,
    legs: f32,
    /// How far under where they stood, over the ground, its hips came.
    lowest_meters: f32,
}

/// What a character feels on `ground` through `wants`, each an intent and how many steps it is wanted for.
fn felt(ground: &Plane, wants: &[(Intent, usize)]) -> Felt {
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(ground);
    let mut last = [joints(&posed(&rig, 1.0)), joints(&posed(&rig, 1.0))];
    let over = |hips: Vec3| match ground.under(hips) {
        Footing::On { height_meters, .. } => hips.y - height_meters,
        Footing::Air => f32::NAN,
    };
    let stood = over(last[1][usize::from(HIPS.0)]);
    let mut felt = Felt { trunk: 0.0, legs: 0.0, lowest_meters: 0.0 };
    for (intent, steps) in wants {
        for _ in 0..*steps {
            rig.step(intent, ground);
            let now = joints(&posed(&rig, 1.0));
            let feels = |bone: &BoneId| {
                let bone = usize::from(bone.0);
                let change = (now[bone] - last[1][bone]) - (last[1][bone] - last[0][bone]);
                change.length() / (STEP_SECONDS * STEP_SECONDS)
            };
            felt.trunk = [HIPS, CHEST, HEAD, EYES].iter().map(feels).fold(felt.trunk, f32::max);
            felt.legs = LEGS.as_flattened().iter().map(feels).fold(felt.legs, f32::max);
            felt.lowest_meters = felt.lowest_meters.max(stood - over(now[usize::from(HIPS.0)]));
            let [_, was] = last;
            last = [was, now];
        }
    }
    felt
}

/// Which way `turn` radians round from `+Z` is.
fn toward(turn: f32) -> Vec3 {
    Vec3::new(libm::sinf(turn), 0.0, libm::cosf(turn))
}

/// No joint is snapped on `ground` through `wants`: its velocity changes from one step to the next by no more than an
/// acceleration it could feel, wherever the intent changes as anywhere else. Nor does the body fall past the lowest it goes,
/// a quarter of its legs' length under where they stand straight.
fn assert_no_jump(ground: &Plane, wants: &[(Intent, usize)], context: &str) {
    let Felt { trunk, legs, lowest_meters } = felt(ground, wants);
    assert!(trunk < 100.0 && legs < 500.0, "{context}: the trunk feels {trunk} m/s² and the legs {legs}");
    assert!(lowest_meters < 0.215, "{context}: the hips came down {lowest_meters}");
}

/// Standing, going at `speed`, turning by `turn` radians, and stopping, the turn and the stop each `late` parts of a stride
/// in.
pub fn turning(turn: f32, speed: f32, late: usize) -> [(Intent, usize); 4] {
    [
        (Intent::REST, 12),
        (going(Vec3::Z * speed), 200 + late),
        (going(toward(turn) * speed), 200 + late * 2),
        (Intent { facing: toward(turn), ..Intent::REST }, 120),
    ]
}

/// Ichor's continuity: stand, sprint, turn about or aside at a sprint, and stop dead, on ground of `degrees` that rises
/// ahead, across, and behind. The turn and the stop are at ten parts of a stride, each time others.
fn assert_no_jump_on_a_slope(degrees: f32) {
    for (first, rises) in [(0, 0.0), (3, 0.8), (5, FRAC_PI_2), (1, PI)] {
        for turn in [PI, 1.6] {
            for late in (first..60).step_by(6) {
                let context = std::format!("{degrees} degrees toward {rises}, turning {turn}, {late} steps late");
                assert_no_jump(&slope(degrees, rises), &turning(turn, SPRINT, late), &context);
            }
        }
    }
}

#[test]
fn a_change_of_mind_is_no_jump() {
    // Ichor's continuity on the level, at 60 parts of a stride. Catches a body thrown down for a leg that is stretched,
    // and a knee that snaps straight.
    for late in 0..60 {
        assert_no_jump(&Plane::level(0.0), &turning(PI, SPRINT, late), &std::format!("{late} steps late"));
    }
}

#[test]
fn a_change_of_mind_on_ten_degrees_is_no_jump() {
    // On a slope a foot stands lower than the body's, and runs out of leg sooner. Catches a body that rises faster than it
    // can stop before the next foot needs it, one that falls past the lowest it goes, and a heel lifted too late.
    assert_no_jump_on_a_slope(10.0);
}

#[test]
fn a_change_of_mind_on_fifteen_degrees_is_no_jump() {
    assert_no_jump_on_a_slope(15.0);
}

#[test]
fn a_change_of_mind_on_twenty_degrees_is_no_jump() {
    assert_no_jump_on_a_slope(20.0);
}

#[test]
fn a_turn_of_any_angle_is_no_jump() {
    // Catches the same where the feet are left aside and not behind, and at a walk, where a leg stands longer.
    let sprints = [0.8, 1.6, 2.4, -2.8].map(|turn| (turn, SPRINT));
    for (turn, speed) in sprints.into_iter().chain([(1.6, 1.4), (PI, 1.4)]) {
        for late in (0..60).step_by(7) {
            let context = std::format!("turning {turn} at {speed}, {late} steps late");
            assert_no_jump(&Plane::level(0.0), &turning(turn, speed, late), &context);
        }
    }
}

#[test]
fn setting_off_is_no_jump() {
    // Catches a foot put down farther ahead than a leg goes, and a knee straightened at once as its foot is left behind:
    // both come of setting off, from standing or from a slow walk, nearly the way it came.
    for way in 0..10_u8 {
        let turn = PI + (f32::from(way) - 4.5) * 0.25;
        for speed in [2.2, 3.3, 4.6] {
            for (slowly, steps) in [(0.0, 12), (0.9, 100), (0.9, 131)] {
                let context = std::format!("toward {turn} at {speed}, from {slowly} after {steps}");
                let wants = [(going(Vec3::Z * slowly), steps), (going(toward(turn) * speed), 150)];
                assert_no_jump(&Plane::level(0.0), &wants, &context);
            }
        }
    }
}

/// `changes` intents, each a direction, a speed of up to a sprint, and `steps` or up to twice as many, that no two runs share.
/// Every fifth is to stand.
pub fn restless(run: u16, changes: u16, steps: usize) -> Vec<(Intent, usize)> {
    (0..changes)
        .map(|change| {
            let seed = f32::from(run) * 7.0 + f32::from(change);
            let [way, pace, hold] = [0.618_034, 0.414_214, 0.732_051].map(|rate| (seed * rate).fract());
            let intent = if change % 5 == 4 {
                Intent::REST
            } else {
                going(toward(way * 2.0 * PI) * (0.3 + pace * 4.7))
            };
            let longer = usize::from(hold > 0.33) + usize::from(hold > 0.67);
            (intent, steps + longer * steps / 2)
        })
        .collect()
}

#[test]
fn a_mind_that_never_rests_is_no_jump() {
    // Catches what no single turn shows, among it a leg that is drawn shorter in the air than it is to stand, and so snaps
    // straight as its foot lands at rest, and a foot put down farther ahead than a body that may yet turn will come.
    for (degrees, rises) in [(0.0, 0.0), (15.0, 0.0), (20.0, 0.7), (20.0, 2.4)] {
        for run in (3..60).step_by(6) {
            for (changes, steps) in [(40, 8), (8, 60)] {
                let context = std::format!("{degrees} degrees, run {run}, {steps} steps apart");
                assert_no_jump(&slope(degrees, rises), &restless(run, changes, steps), &context);
            }
        }
    }
}

#[test]
fn a_foot_is_not_whipped_back() {
    // Catches a foot whose way runs on past its leg's reach while the leg is at its longest: when the mind changes, it would
    // come back through that reach at speed.
    for way in [3.2, 4.0] {
        for steps in (20..46).step_by(2) {
            let sprint = toward(way) * 4.7;
            let wants = [(going(Vec3::Z * 2.0), 90), (going(sprint), steps), (going(-sprint), 60)];
            assert_no_jump(&slope(20.0, 0.7), &wants, &std::format!("toward {way}, back after {steps}"));
        }
    }
}

#[test]
fn a_hard_shove_does_not_throw_its_legs_about() {
    // Catches a foot that lands where its leg does not reach, and is thrown from there; a knee that spins as its leg trails
    // level behind; and feet that never find the ground again. The shove itself is felt as what it is, so only what comes
    // after its first step is held to anything. A foot lands within two thirds of its leg's length of its hip, seen from
    // above.
    for (shove, pace) in
        [(Vec3::X * 300.0, 1.5), (Vec3::X * 600.0, 1.5), (Vec3::Z * 900.0, 1.5), (Vec3::Z * 900.0, 3.0)]
    {
        let intent = going(Vec3::Z * pace);
        for late in 0..24 {
            let mut rig = rig_at(Vec3::ZERO, 0.0);
            for _ in 0..100 + late * 3 {
                rig.step(&intent, &Plane::level(0.0));
            }
            rig.push(shove);
            rig.step(&intent, &Plane::level(0.0));
            let mut last = posed(&rig, 1.0);
            let mut flying = 0;
            for step in 0..180 {
                rig.step(&intent, &Plane::level(0.0));
                let now = posed(&rig, 1.0);
                let turns = LEGS.as_flattened().iter().map(|bone| turned(&last, &now, usize::from(bone.0)));
                let most = turns.fold(0.0, f32::max).to_degrees();
                assert!(most < 40.0, "{shove:?} at {pace}, {late}, step {step}: a leg's bone turned {most} degrees");
                if now.contacts.iter().all(|contact| contact.load == 0.0) {
                    flying += 1;
                } else {
                    flying = 0;
                }
                assert!(flying < 60, "{shove:?} at {pace}, {late}, step {step}: it does not come down");
                let places = joints(&now);
                for (leg, [hip, _, _, ball]) in LEGS.into_iter().enumerate() {
                    let lands = last.contacts[leg].load == 0.0 && now.contacts[leg].load > 0.0;
                    let off = places[usize::from(ball.0)] - places[usize::from(hip.0)];
                    let away = Vec3::new(off.x, 0.0, off.z).length();
                    assert!(
                        !lands || away < 0.55,
                        "{shove:?} at {pace}, {late}, step {step}: lands {away} from its hip"
                    );
                }
                last = now;
            }
        }
    }
}

#[test]
fn a_push_moves_it_by_its_mass() {
    // Catches a push that is dropped, that goes another way, or that throws a heavy body as far as a light one.
    for mass_kilograms in [60.0, 120.0] {
        let spec = RigSpec { mass_kilograms, ..spec() };
        let mut rig = Rig::new(&form(), &spec, RigidPose::IDENTITY)
            .unwrap_or_else(|refused| panic!("a sound character: {refused:?}"));
        let start = joints(&posed(&rig, 1.0))[0];
        rig.push(Vec3::new(90.0, 0.0, -45.0));
        for _ in 0..240 {
            rig.step(&Intent::REST, &Plane::level(0.0));
        }

        // A spring of 6 radians a second carries it on for a third of a second at the speed it was given.
        let moved = joints(&posed(&rig, 1.0))[0] - start;
        let wanted = Vec3::new(90.0, 0.0, -45.0) / (mass_kilograms * 3.0);
        assert!((moved - wanted).length() < 0.01, "{mass_kilograms} kg went {moved:?} and not {wanted:?}");
    }
}

#[test]
fn a_push_up_does_not_make_it_hop() {
    // Catches a body thrown off its planted feet by a shove that its legs would hold.
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let stood = joints(&posed(&rig, 1.0))[0].y;
    rig.push(Vec3::Y * 90.0);
    for step in 0..120 {
        rig.step(&Intent::REST, &Plane::level(0.0));
        let posed = posed(&rig, 1.0);
        let risen = joints(&posed)[0].y - stood;
        assert!(posed.contacts.iter().all(|contact| contact.load == 1.0), "step {step}: a foot left the ground");
        assert!(risen < 0.008, "step {step}: it rose by {risen}");
    }
}

#[test]
fn it_comes_to_rest_when_it_stops() {
    // Catches a body that drifts, sways, or steps on after the last of its intent.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    for (intent, steps) in transitions() {
        for _ in 0..steps {
            rig.step(&intent, &ground);
        }
    }
    let stopped = joints(&posed(&rig, 0.0)).into_iter().zip(joints(&posed(&rig, 1.0)));
    assert!(stopped.into_iter().all(|(before, now)| (now - before).length() < 1e-4), "it has not come to rest");
}

#[test]
fn a_look_behind_keeps_to_its_side() {
    // Catches a look at what is straight behind that swings from one shoulder to the other as rounding has it, and one that
    // never changes sides, which would look away from what has come round to the other.
    let ground = Plane::level(0.0);
    let aside = |rig: &Rig| {
        let [eyes, hips] = [EYES, HIPS].map(|bone| posed(rig, 1.0).palette[usize::from(bone.0)].real);
        let sight = |real: Vec4| Quat::new(real.x, real.y, real.z, real.w) * Vec3::Z;
        sight(hips).cross(sight(eyes)).y
    };
    for turn in [0.3, 1.0, 2.4, 3.1, -1.2] {
        let start = Vec3::new(1.3, 0.0, -0.7);
        let mut rig = rig_at(start, turn);
        let gaze = Gaze::At(start + Vec3::Y * 1.5 - toward(turn) * 2.0);
        let intent = Intent { gaze, ..going(toward(turn) * 1.2) };
        for _ in 0..240 {
            rig.step(&intent, &ground);
        }
        let side = aside(&rig);
        assert!(side.abs() > 0.9, "heading {turn}: it looks only {side} aside");
        for step in 0..960 {
            rig.step(&intent, &ground);
            assert!(aside(&rig) * side > 0.0, "heading {turn}, step {step}: the look crossed over");
        }
    }

    let mut rig = rig_at(Vec3::ZERO, 0.0);
    for (turn, side) in [(2.0, 1.0), (PI + 0.3, 1.0), (PI + 0.8, -1.0), (PI - 0.3, -1.0), (PI - 0.8, 1.0)] {
        for _ in 0..240 {
            rig.step(&looking(toward(turn) * 5.0 + Vec3::Y * 1.6), &ground);
        }
        assert!(aside(&rig) * side > 0.9, "a look {turn} round goes {}", aside(&rig));
    }
}

#[test]
fn no_finite_number_spoils_it_for_good() {
    // Catches a velocity, a push, a facing, or a look so large that its square is no number, after which no pose would be
    // one, and a facing whose direction is lost with its length.
    let ground = Plane::level(0.0);
    for large in [1e6, 1e19, 1e20, 1e30, f32::MAX] {
        let light = RigSpec { mass_kilograms: 1e-6, ..spec() };
        let mut rig = Rig::new(&form(), &light, RigidPose::IDENTITY)
            .unwrap_or_else(|refused| panic!("a sound character: {refused:?}"));
        let wild = Intent {
            velocity: Vec3::new(large, large, -large),
            facing: Vec3::new(large, 0.0, large),
            gaze: Gaze::At(Vec3::new(0.0, large * 0.3, large)),
            expressions: vec![],
        };
        for step in 0..180 {
            if step == 60 {
                rig.push(Vec3::new(-large, large, large));
            }
            rig.step(&wild, &ground);
            let numbers = posed(&rig, 0.5).palette;
            let mut numbers = numbers.iter().flat_map(|bone| [bone.real.to_array(), bone.dual.to_array()]).flatten();
            assert!(numbers.all(f32::is_finite), "{large}, step {step}");
        }
        for _ in 0..600 {
            rig.step(&Intent { velocity: Vec3::ZERO, ..wild.clone() }, &ground);
        }
        let before = joints(&posed(&rig, 0.0));
        let after = joints(&posed(&rig, 1.0));
        assert!(before.iter().zip(&after).all(|(before, after)| (*after - *before).length() < 1e-3), "{large}");
        let [hips, eyes] = [HIPS, EYES].map(|bone| posed(&rig, 1.0).palette[usize::from(bone.0)].real);
        let faces = Quat::new(hips.x, hips.y, hips.z, hips.w) * Vec3::Z;
        let sight = Quat::new(eyes.x, eyes.y, eyes.z, eyes.w) * Vec3::Z;
        assert!(sight.dot(Vec3::new(0.0, 0.3, 1.0).normalize()) > 0.99, "{large}: it looks {sight:?}");
        assert!(faces.dot(toward(FRAC_PI_4)) > 0.999, "{large}: it faces {faces:?}");
    }
}

#[test]
fn a_body_leans_into_its_acceleration() {
    // Ichor's lean: catches one that leans back, that leans as it speeds along evenly, or that swings past upright.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let mut leans = vec![];
    for (intent, steps) in transitions() {
        for _ in 0..steps {
            rig.step(&intent, &ground);
            let posed = posed(&rig, 1.0);
            let hips = posed.palette[usize::from(HIPS.0)].real;
            leans.push((Quat::new(hips.x, hips.y, hips.z, hips.w) * Vec3::Y).z);
        }
    }
    let most = |from: usize, to: usize| leans[from..to].iter().copied().fold(f32::MIN, f32::max);
    let least = |from: usize, to: usize| leans[from..to].iter().copied().fold(f32::MAX, f32::min);

    assert!(most(60, 150) > 0.2 && least(60, 300) > -0.02, "starting: {} and {}", most(60, 150), least(60, 300));
    assert!(leans[299].abs() < 0.005, "at an even sprint: {}", leans[299]);
    assert!(least(300, 400) < -0.2 && most(300, 540) < 0.02, "turning about: {}", least(300, 400));
    assert!(most(540, 640) > 0.2 && leans[779].abs() < 0.001, "stopping: {}", most(540, 640));
}

#[test]
fn a_runner_goes_low() {
    // Catches a crouch that is dropped: between two strides, when no leg asks for it, a runner would bob up, to 70 mm.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let height = |rig: &Rig| joints(&posed(rig, 1.0))[usize::from(HIPS.0)].y;
    let stood = height(&rig);
    for step in 0..480 {
        rig.step(&going(Vec3::Z * SPRINT), &ground);
        let low = stood - height(&rig);
        assert!(low > 0.073 || step < 240, "step {step}: its hips are {low} under standing");
    }
}

#[test]
fn the_eyes_go_first_then_the_head_then_the_shoulders() {
    // Ichor's look: catches joints that turn together or out of order, the wrong way, or short of what they look at.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let rest = posed(&rig, 1.0);
    let target = Vec3::new(2.0, 1.6, 2.0);
    let parents = [HEAD, CHEST, HIPS];
    let own = |posed: &Posed, bone: BoneId, parent: BoneId| {
        let [bone, parent] = [bone, parent].map(|bone| posed.palette[usize::from(bone.0)].real);
        2.0 * libm::acosf(bone.dot(parent).abs().min(1.0))
    };
    let mut halfway = [0_usize; 3];
    let whole = [0.3, 0.5, 0.2].map(|share: f32| share * FRAC_PI_4);
    for step in 1..=360_usize {
        rig.step(&looking(target), &ground);
        let posed = posed(&rig, 1.0);
        for (joint, bone) in [EYES, HEAD, CHEST].into_iter().enumerate() {
            let half = own(&posed, bone, parents[joint]) >= 0.5 * whole[joint];
            let first = halfway[joint] == 0;
            if half && first {
                halfway[joint] = step;
            }
        }
    }

    // The lags are 30, 150, and 400 milliseconds: 3.6, 18, and 48 steps.
    assert!(
        (3..=5).contains(&halfway[0]) && (17..=20).contains(&halfway[1]) && (46..=51).contains(&halfway[2]),
        "{halfway:?}"
    );
    let eyes = posed(&rig, 1.0).palette[usize::from(EYES.0)].real;
    let sight = Quat::new(eyes.x, eyes.y, eyes.z, eyes.w) * Vec3::Z;
    let wanted = (target - Vec3::new(0.0, 1.6, 0.08)).normalize();
    assert!(sight.dot(wanted) > 0.999, "it looks {sight:?} and not {wanted:?}");
    assert!(turned(&rest, &posed(&rig, 1.0), usize::from(EYES.0)) > 0.7);
}

#[test]
fn it_breathes_and_blinks_unasked() {
    // Ichor's living idle: catches habits that wait for an intent, blinks that keep time or drift from their mean, a
    // blink that does not shut, and a habit that hides what is wanted of the same expression.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    let weight = |rig: &Rig, expression: ExpressionId| {
        posed(rig, 1.0)
            .expressions
            .iter()
            .find(|shown| shown.expression == expression)
            .map_or(0.0, |shown| shown.weight)
    };
    let (mut shuts, mut breaths) = (vec![], vec![]);
    let mut last = 0.0;
    for step in 0..24_000_u64 {
        rig.step(&Intent::REST, &ground);
        let blink = weight(&rig, BLINK);
        let shut = blink == 1.0;
        let was_open = last < 1.0;
        if shut && was_open {
            shuts.push(step);
        }
        last = blink;
        breaths.push(weight(&rig, BREATH));
    }

    let gaps: Vec<u64> = shuts.windows(2).map(|pair| (pair[1] - pair[0]) * STEP_NANOS).collect();
    let mean = gaps.iter().sum::<u64>() / u64::try_from(gaps.len()).unwrap_or(1);
    let (shortest, longest) = (gaps.iter().min().copied(), gaps.iter().max().copied());
    assert!(gaps.len() > 55 && mean.abs_diff(BLINK_MEAN_NANOS) < BLINK_MEAN_NANOS / 10, "{} of {mean}", gaps.len());
    assert!(
        shortest < Some(BLINK_MEAN_NANOS * 2 / 3) && longest > Some(BLINK_MEAN_NANOS * 4 / 3),
        "{shortest:?} to {longest:?}"
    );

    let cycle = usize::try_from(BREATH_NANOS / STEP_NANOS).unwrap_or(0);
    assert!(breaths[..cycle].iter().any(|breath| *breath > 0.79) && breaths[cycle] < 0.01);

    for _ in 0..60 {
        rig.step(&smiling(3.0), &ground);
    }
    assert!((weight(&rig, SMILE) - 1.0).abs() < 1e-3, "a smile of {}", weight(&rig, SMILE));
}

/// The bytes of a rig and of all it showed at each step: every transition, a push, a look, and a change of ground, on a
/// slope.
fn replayed() -> Vec<u8> {
    let mut rig = rig_at(Vec3::new(0.5, 0.0, 0.25), 0.4);
    let mut bytes = vec![];
    let mut show = |rig: &Rig| {
        let posed = posed(rig, 0.6);
        let numbers = posed.palette.iter().flat_map(|bone| [bone.real.to_array(), bone.dual.to_array()]);
        let loads = posed.contacts.iter().map(|contact| contact.load);
        bytes.extend(numbers.flatten().chain(loads).flat_map(f32::to_le_bytes));
    };
    rig.replant(&slope(12.0, 0.5));
    for (intent, steps) in transitions() {
        for _ in 0..steps {
            rig.step(&intent, &slope(12.0, 0.5));
            show(&rig);
        }
        rig.push(Vec3::new(90.0, 20.0, -60.0));
    }
    rig.replant(&slope(18.0, -1.0));
    for _ in 0..240 {
        rig.step(&looking(Vec3::new(3.0, 1.0, 1.0)), &slope(18.0, -1.0));
        show(&rig);
    }
    bytes.extend(to_bytes(&rig).unwrap_or_else(|refused| panic!("a rig is plain: {refused:?}")));
    bytes
}

#[test]
fn a_replay_is_the_same_to_the_last_bit() {
    // Catches anything a step reads that is not in the rig, and a host that rounds another way.
    let first = replayed();
    assert!(first == replayed(), "two runs differ");

    // Tripwire: the bits of a whole run, step by step, are the same on every host (ICDR-0001). A change of the motion
    // changes this.
    assert_eq!(
        std::format!("{}", Digest::of(&first)),
        "f70588a6e8702c4a01e2c9a89f4ca8326f8fd5f2d13ae4d4dbb4cc812e9dabb6"
    );
}

#[test]
fn the_box_holds_what_the_bones_pull() {
    // Catches a box left at the rest pose, or one that leaves out a limb as it swings.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    for _ in 0..200 {
        rig.step(&going(Vec3::new(3.0, 0.0, 3.0)), &ground);
        let posed = posed(&rig, 0.5);
        let limbs = [HIPS, CHEST, HEAD]
            .into_iter()
            .chain(LEGS.into_iter().flat_map(|[hip, knee, ankle, _]| [hip, knee, ankle]));
        let places = joints(&posed);
        for bone in limbs {
            let at = places[usize::from(bone.0)];
            let held = [Vec3::X, Vec3::Y, Vec3::Z].into_iter().flat_map(|way| [at + way * 0.05, at - way * 0.05]);
            assert!(held.into_iter().all(|at| posed.bounds.contains_point(at)), "{bone:?} at {at:?} is out");
        }
        assert!(posed.bounds.size().length() < 4.0, "the box is {:?}", posed.bounds.size());
    }
}

#[test]
fn the_box_holds_what_an_expression_and_a_ribbon_reach() {
    // Catches a box that reads only the joins at rest, past which an expression's wider one swells the body, and one that
    // leaves out the ribbons a bone carries.
    let mut form = form();
    let last = form.solids[0].node;
    let wide = SdfNode::Join { left: NodeId(0), right: NodeId(1), blend_meters: 0.6 };
    form.expressions[usize::from(SMILE.0)].changes = vec![NodeChange { node: NodeId(2), to: wide }];
    let field = FormField::expressing(&form, last, SMILE).unwrap_or_else(|refused| panic!("a sound form: {refused:?}"));
    let mut scratch = FormScratch::default();
    let bounds = |form: &Form| {
        let rig = Rig::new(form, &spec(), RigidPose::IDENTITY);
        posed(&rig.unwrap_or_else(|refused| panic!("a sound character: {refused:?}")), 1.0).bounds
    };
    let held = bounds(&form);
    let mut furthest = 0.0_f32;
    for turn in 0..16_u8 {
        let way = toward(f32::from(turn) * FRAC_PI_4 * 0.5);
        for out in 0..600_u16 {
            let at = joint(CHEST) + way * (f32::from(out) * 0.001);
            if field.distance(at, &mut scratch) <= 0.0 {
                assert!(held.contains_point(at), "{at:?} is out of {held:?}");
                furthest = furthest.max((at - joint(CHEST)).length());
            }
        }
    }
    assert!(furthest > 0.17, "the smile swells it by only {furthest}");

    let station =
        |height: f32, scale: f32| Station { at: Vec3::new(0.0, height, -0.15), outward: -Vec3::Z, scale, bone: HEAD };
    form.expressions.clear();
    form.ribbons.push(Ribbon {
        spine: vec![station(1.7, 1.0), station(2.3, 1.0), station(2.9, 0.5)],
        section: Section::Lock { half_width_meters: 0.04, half_thickness_meters: 0.01, ridges: 0, ridge_depth: 0.0 },
        paint: Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 },
        surface: Surface::Opaque,
    });
    let rig = Rig::new(&form, &RigSpec { habits: vec![], ..spec() }, RigidPose::IDENTITY);
    let held = posed(&rig.unwrap_or_else(|refused| panic!("a sound character: {refused:?}")), 1.0).bounds;
    assert!(held.contains_point(Vec3::new(0.04, 2.3, -0.15)) && held.contains_point(Vec3::new(0.0, 2.89, -0.15)));
}

#[test]
fn a_push_down_sinks_only_what_has_legs() {
    // Catches a push whose downward part is dropped, and a lantern or a wisp knocked off the height it was given, stood
    // upright, or moved by new ground.
    let ground = slope(15.0, 0.7);
    let down = -Vec3::Y * 120.0;
    let mut walker = rig_at(Vec3::ZERO, 0.0);
    let standing = joints(&posed(&walker, 1.0))[0].y;
    walker.push(down);
    walker.step(&Intent::REST, &Plane::level(0.0));
    let sunk = standing - joints(&posed(&walker, 1.0))[0].y;
    assert!(sunk > 0.01, "its legs held back a push down: it sank {sunk}");
    for _ in 0..7 {
        walker.step(&Intent::REST, &Plane::level(0.0));
    }
    assert!(joints(&posed(&walker, 1.0))[0].y < standing - 0.03, "the push did not sink it");

    let legless = RigSpec { legs: vec![], habits: vec![], ..spec() };
    let at = RigidPose { rotation: Quat::from_euler(0.8, 0.3, -0.2), translation: Vec3::new(1.0, 2.0, -3.0) };
    let mut lantern = Rig::new(&form(), &legless, at).unwrap_or_else(|refused| panic!("a sound lantern: {refused:?}"));
    lantern.replant(&ground);
    for step in 0..60 {
        lantern.push(down);
        lantern.step(&Intent::REST, &ground);
        let hips = posed(&lantern, 1.0).palette[usize::from(HIPS.0)];
        let off = (hips.point(Vec3::ONE) - at.apply(Vec3::ONE)).length();
        assert!(off < 1e-5, "step {step}: it moved by {off}");
    }
}
