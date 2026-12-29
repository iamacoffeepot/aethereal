//! Planted soles on the ground, and what the foot does as it leaves.

use super::figure::{HIPS, LEGS, form, four_legged, going, joint, joints, posed, rig_at, slope, spec};
use super::motion::{restless, turning};
use crate::ground::Plane;
use crate::{DualQuat, Footing, Ground, Intent, Posed, Rig, STEP_SECONDS};
use aethereal_ichor_sdf::{Heights, MaterialId, Paint, RigidPose, Terrain};
use aethereal_math::{Quat, Vec3};
use core::f32::consts::{FRAC_PI_2, PI};
use std::vec;
use std::vec::Vec;

/// What Ichor allows a planted sole to be off the ground.
const LOCK_METERS: f32 = 0.0005;

/// How far three points of a sole are above or below the ground: its heel, moved by the ankle's bone, and its ball and
/// toe, moved by the ball's.
fn gaps<G: Ground>(posed: &Posed, leg: usize, ground: &G) -> [f32; 3] {
    let [_, _, ankle, ball] = LEGS[leg].map(|bone| posed.palette[usize::from(bone.0)]);
    let shape = spec().legs[leg];
    let middle = Vec3::new(shape.heel.x, 0.0, joint(shape.ball).z);
    [ankle.point(shape.heel), ball.point(middle), ball.point(shape.toe)].map(|at| match ground.under(at) {
        Footing::On { height_meters, .. } => (at.y - height_meters).abs(),
        Footing::Air => f32::INFINITY,
    })
}

/// How far an ankle's bone is from the end of the shin that carries it.
fn parted(posed: &Posed, leg: usize) -> f32 {
    let [_, knee, ankle, _] = LEGS[leg];
    let at = joint(ankle);
    let ends = [knee, ankle].map(|bone| posed.palette[usize::from(bone.0)].point(at));
    (ends[0] - ends[1]).length()
}

/// The angle at the ball, in degrees.
fn flex(posed: &Posed, leg: usize) -> f32 {
    let [_, _, ankle, ball] = LEGS[leg].map(|bone| posed.palette[usize::from(bone.0)].real);
    2.0 * libm::acosf(ankle.dot(ball).abs().min(1.0)).to_degrees()
}

fn assert_locked<G: Ground>(rig: &Rig, ground: &G, context: &str) {
    for between in [0.0, 0.37, 1.0] {
        let posed = posed(rig, between);
        for (leg, contact) in posed.contacts.iter().enumerate() {
            assert!(contact.load == 1.0, "{context}: leg {leg} is not planted");
            let gaps = gaps(&posed, leg, ground);
            assert!(gaps.iter().all(|gap| *gap < LOCK_METERS), "{context}: leg {leg} is {gaps:?} off");
            assert!(parted(&posed, leg) < LOCK_METERS, "{context}: leg {leg} is off its foot");
        }
    }
}

const SLOPES: [(f32, f32); 9] = [
    (0.0, 0.0),
    (15.0, 0.0),
    (15.0, 1.57),
    (15.0, PI),
    (20.0, 0.0),
    (20.0, 0.8),
    (20.0, 1.57),
    (20.0, PI),
    (20.0, -2.3),
];

#[test]
fn a_planted_sole_stays_on_the_ground_and_where_it_was_set() {
    // Ichor's foot lock: walking and running up, down, and across slopes. Catches a foot that skates, floats, or
    // sinks, a leg that comes off it, and a heel that lifts with the forefoot or not far enough.
    for (degrees, toward) in SLOPES {
        for speed in [0.6, 1.4, 3.0, 5.0] {
            let ground = slope(degrees, toward);
            let mut rig = rig_at(Vec3::ZERO, 0.0);
            rig.replant(&ground);
            let mut last = posed(&rig, 1.0);
            let mut offs = 0;
            for step in 0..480 {
                rig.step(&going(Vec3::Z * speed), &ground);
                let halfway = posed(&rig, 0.5);
                let now = posed(&rig, 1.0);
                for leg in 0..2 {
                    let context = std::format!("{degrees} degrees toward {toward} at {speed}, step {step}, leg {leg}");
                    let (was, is) = (last.contacts[leg], now.contacts[leg]);
                    let gaps = gaps(&now, leg, &ground);
                    let is_down = is.load == 1.0;
                    let was_down = was.load == 1.0;
                    let is_rolling = !is_down && is.load > 0.0 && is.load < was.load;
                    let is_landing = !is_down && is.load > was.load;
                    if is_down {
                        assert!(gaps.iter().all(|gap| *gap < LOCK_METERS), "{context}: {gaps:?}");
                    }
                    if is.load > 0.0 {
                        assert!(parted(&now, leg) < LOCK_METERS, "{context}: off its shin by {}", parted(&now, leg));
                    }
                    if is_rolling {
                        assert!(gaps[1].max(gaps[2]) < LOCK_METERS, "{context}: {gaps:?} as it rolls");
                        assert!((is.toe - was.toe).length() < 1e-5, "{context}: the toe slid as it rolls");
                    }
                    if is_landing {
                        assert!(gaps[0] < LOCK_METERS, "{context}: {gaps:?} as it lands");
                    }
                    if is_down && was_down {
                        let slid = (is.toe - was.toe).length().max((is.heel - was.heel).length());
                        assert!(slid < 1e-5, "{context}: slid {slid}");
                        let between = halfway.contacts[leg];
                        assert!((between.toe - is.toe).length() < 1e-5, "{context}: parts between steps");
                    }
                    let leaves = is.load == 0.0 && was.load > 0.0;
                    if leaves {
                        let flexed = flex(&last, leg);
                        let forefoot = self::gaps(&last, leg, &ground);
                        assert!((25.0..=35.0).contains(&flexed), "{context}: {flexed} degrees at toe-off");
                        assert!(forefoot[1].max(forefoot[2]) < LOCK_METERS, "{context}: {forefoot:?} at toe-off");
                        offs += 1;
                    }
                }
                last = now;
            }
            assert!(offs >= 6, "{degrees} degrees at {speed}: only {offs} toe-offs");
        }
    }
}

#[test]
fn a_new_rig_and_a_replanted_one_stand_at_once() {
    // Catches soles drawn off the ground in the first frame, and one of the two steps left on the old ground: from every
    // slope to every other, before any step and drawn between the two.
    for yaw in [0.0, 1.0, -2.5] {
        let start = Vec3::new(0.3, 0.0, -0.2);
        let rig = rig_at(start, yaw);
        assert_locked(&rig, &Plane::level(0.0), "a new rig");
        for from in SLOPES {
            let mut rig = rig.clone();
            let ground = slope(from.0, from.1);
            rig.replant(&ground);
            assert_locked(&rig, &ground, "planted on a slope");
            for _ in 0..30 {
                rig.step(&Intent::REST, &ground);
            }
            for to in SLOPES {
                let mut rig = rig.clone();
                let ground = slope(to.0, to.1);
                rig.replant(&ground);
                assert_locked(&rig, &ground, "replanted from one slope to another");
            }
        }
    }
}

#[test]
fn a_replant_on_the_same_ground_changes_nothing() {
    // Catches a replant that resets, eases, or nudges what already stands: in the middle of a run as at rest.
    let ground = slope(17.0, 0.6);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(&ground);
    for step in 0..240 {
        rig.step(&going(Vec3::new(1.0, 0.0, 2.0)), &ground);
        let mut again = rig.clone();
        again.replant(&ground);
        assert_eq!(posed(&again, 0.3), posed(&rig, 0.3), "at step {step}");
    }
}

#[test]
fn a_replant_is_not_a_motion() {
    // Catches the ground's change felt as speed: a character moved a metre up at rest leans, swings, and steps no more
    // than one that was made there.
    let mut moved = rig_at(Vec3::ZERO, 0.0);
    moved.replant(&Plane::level(1.0));
    let mut made = rig_at(Vec3::Y, 0.0);
    for _ in 0..60 {
        moved.step(&Intent::REST, &Plane::level(1.0));
        made.step(&Intent::REST, &Plane::level(1.0));
    }

    for (moved, made) in posed(&moved, 1.0).palette.iter().zip(posed(&made, 1.0).palette) {
        assert!((moved.point(Vec3::ONE) - made.point(Vec3::ONE)).length() < 2e-4);
    }
}

#[test]
fn a_foot_with_no_ground_lets_go_and_finds_it_again() {
    // Catches a foot held in the air by a lock on ground that is gone, and one that never lands once it is back.
    struct Nothing;
    impl Ground for Nothing {
        fn under(&self, _: Vec3) -> Footing {
            Footing::Air
        }
    }
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(&Nothing);
    assert!(posed(&rig, 1.0).contacts.iter().all(|contact| contact.load == 0.0));
    for _ in 0..240 {
        rig.step(&Intent::REST, &Nothing);
    }
    assert!(posed(&rig, 0.0).contacts.iter().all(|contact| contact.load == 0.0));

    for _ in 0..240 {
        rig.step(&Intent::REST, &Plane::level(0.0));
    }
    assert_locked(&rig, &Plane::level(0.0), "ground again");
}

#[test]
fn a_foot_stands_across_the_ground_of_a_terrain() {
    // Catches a triangle's height read off its plane wrongly, and a sole that does not hinge over a crease: walking over
    // rolling ground of quarter-metre cells, no planted sole's three points are off it.
    let columns = 64_u16;
    let height = |cell: u16| {
        let (x, z) = (f32::from(cell % columns) * 0.25, f32::from(cell / columns) * 0.25);
        0.25 * libm::sinf(x * 0.9) + 0.2 * libm::sinf(z * 1.1 + x * 0.3)
    };
    let terrain = Terrain {
        corner: Vec3::new(-8.0, 0.0, -8.0),
        cell_meters: 0.25,
        columns: u32::from(columns),
        heights_meters: (0..columns * columns).map(height).collect(),
        materials: 1,
        paints: vec![
            Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 };
            usize::from(columns - 1) * usize::from(columns - 1)
        ],
    };
    let heights = Heights::new(&terrain).unwrap_or_else(|refused| panic!("sound ground: {refused:?}"));
    let mut rig = rig_at(Vec3::new(0.0, 0.0, -6.0), 0.0);
    rig.replant(&heights);
    assert_locked(&rig, &heights, "on a terrain");

    let mut worst: Vec<f32> = vec![];
    for _ in 0..960 {
        rig.step(&going(Vec3::new(0.3, 0.0, 1.4)), &heights);
        let posed = posed(&rig, 1.0);
        let planted = (0..2).filter(|leg| posed.contacts[*leg].load == 1.0);
        worst.extend(planted.flat_map(|leg| gaps(&posed, leg, &heights)));
    }
    let worst_gap = worst.iter().copied().fold(0.0, f32::max);
    assert!(worst.len() > 1000 && worst_gap < LOCK_METERS, "{worst_gap} off over {} points", worst.len());
}

/// How far a foot points from where the body faces, in degrees.
fn twist(posed: &Posed, leg: usize) -> f32 {
    let faces = |bone: DualQuat| {
        let at = Quat::new(bone.real.x, bone.real.y, bone.real.z, bone.real.w) * Vec3::Z;
        Vec3::new(at.x, 0.0, at.z).normalize()
    };
    let [foot, body] = [LEGS[leg][2], HIPS].map(|bone| faces(posed.palette[usize::from(bone.0)]));
    libm::acosf(foot.dot(body).clamp(-1.0, 1.0)).to_degrees()
}

#[test]
fn no_standing_foot_is_twisted_from_the_body() {
    // Catches a body that turns on without its feet, which wrings the ankle: a turn about takes several steps. A foot
    // stands no more than 60 degrees from the body in place and at a walk, and 85 at a sprint.
    let ground = Plane::level(0.0);
    for (speed, most) in [(0.0, 60.0), (1.4, 60.0), (5.0, 85.0)] {
        for turn in [FRAC_PI_2, 2.4, 3.1, -3.1] {
            for late in 0..10 {
                let mut rig = rig_at(Vec3::ZERO, 0.0);
                for _ in 0..120 + late * 9 {
                    rig.step(&Intent { facing: Vec3::Z, ..going(Vec3::Z * speed) }, &ground);
                }
                let toward = Vec3::new(libm::sinf(turn), 0.0, libm::cosf(turn));
                for step in 0..240 {
                    rig.step(&Intent { facing: toward, ..going(toward * speed) }, &ground);
                    let posed = posed(&rig, 1.0);
                    for leg in (0..2).filter(|leg| posed.contacts[*leg].load > 0.0) {
                        let twist = twist(&posed, leg);
                        assert!(twist < most, "{turn} at {speed}, {late}, step {step}: leg {leg} is {twist} off");
                    }
                }
                let faces = twist(&posed(&rig, 1.0), 0);
                assert!(faces < 20.0 || speed > 0.0, "{turn}: it never came round, {faces} off");
            }
        }
    }
}

#[test]
fn a_second_change_of_mind_twists_no_foot() {
    // Catches a body that turns away from a foot already on its way down: it lands behind the body it is to carry.
    let ground = Plane::level(0.0);
    let faces = |turn: f32| Vec3::new(libm::sinf(turn), 0.0, libm::cosf(turn));
    for (speed, most) in [(0.0, 65.0), (1.4, 65.0), (5.0, 75.0)] {
        for turns in [[PI, 0.0], [2.4, -1.2], [FRAC_PI_2, -FRAC_PI_2], [-2.6, 1.0]] {
            for apart in (5..=40).step_by(3) {
                let mut rig = rig_at(Vec3::ZERO, 0.0);
                for _ in 0..100 {
                    rig.step(&Intent { facing: Vec3::Z, ..going(Vec3::Z * speed) }, &ground);
                }
                for (turn, steps) in [(turns[0], apart), (turns[1], apart), (turns[0], 120)] {
                    for step in 0..steps {
                        rig.step(&Intent { facing: faces(turn), ..going(faces(turn) * speed) }, &ground);
                        let posed = posed(&rig, 1.0);
                        for leg in (0..2).filter(|leg| posed.contacts[*leg].load > 0.0) {
                            let twist = twist(&posed, leg);
                            assert!(
                                twist < most,
                                "{turns:?} at {speed}, {apart} apart, {step}: leg {leg} is {twist} off"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_foot_that_points_outward_is_turned_from_no_farther() {
    // Catches a body held to where a foot points and not to where that foot would have it face: with feet turned out by half
    // a radian, one ankle would be wrung by as much more.
    let outward = 0.5;
    let (mut form, mut spec) = (form(), spec());
    for (leg, side) in spec.legs.iter_mut().zip([1.0, -1.0]) {
        let ankle = joint(leg.ankle);
        let turned = |at: Vec3| ankle + Quat::from_axis_angle(Vec3::Y, side * outward) * (at - ankle);
        let ball = &mut form.skeleton.bones[usize::from(leg.ball.0)].rest.translation;
        *ball = turned(*ball);
        (leg.heel, leg.toe) = (turned(leg.heel), turned(leg.toe));
    }
    for around in [1.0, -1.0] {
        let mut rig = Rig::new(&form, &spec, RigidPose::IDENTITY)
            .unwrap_or_else(|refused| panic!("a sound character: {refused:?}"));
        for step in 0..600_u16 {
            let (sine, cosine) = libm::sincosf(around * f32::from(step) * 0.025);
            rig.step(&Intent { facing: Vec3::new(sine, 0.0, cosine), ..Intent::REST }, &Plane::level(0.0));
            // A foot's bones turn from their rest, so what is read is how far it is from where it points at rest.
            let posed = posed(&rig, 1.0);
            for leg in (0..2).filter(|leg| posed.contacts[*leg].load > 0.0) {
                let twist = twist(&posed, leg);
                assert!(twist < 60.0, "around {around}, step {step}: leg {leg} is {twist} off");
            }
        }
    }
}

#[test]
fn a_body_follows_a_turn_that_goes_on() {
    // Catches feet that wait for their beat while the body waits for them, and one that is half a turn behind and so turns
    // back: asked for 3 radians a second, standing or going, it turns with it, and asked for 4 it goes on the way it turns for
    // most of the time.
    let ground = Plane::level(0.0);
    for (speed, asked, follows) in [(0.0, 3.0, 21.0), (1.4, 3.0, 21.0), (3.0, 3.0, 21.0), (0.0, 4.0, 14.0)] {
        for around in [1.0, -1.0] {
            let mut rig = rig_at(Vec3::ZERO, 0.0);
            let mut turned = 0.0;
            for step in 0..960_u16 {
                let (sine, cosine) = libm::sincosf(around * f32::from(step) * asked * STEP_SECONDS);
                let facing = Vec3::new(sine, 0.0, cosine);
                let hips = |rig: &Rig| {
                    let real = posed(rig, 1.0).palette[usize::from(HIPS.0)].real;
                    let ahead = Quat::new(real.x, real.y, real.z, real.w) * Vec3::Z;
                    Vec3::new(ahead.x, 0.0, ahead.z).normalize()
                };
                let was = hips(&rig);
                rig.step(&Intent { facing, ..going(facing * speed) }, &ground);
                let by = was.cross(hips(&rig)).y * around;
                assert!(by > -1e-4 || asked > 3.0, "at {speed}, step {step}: it turned back by {by}");
                turned += by;
            }
            assert!(turned > follows, "at {speed}, asked for {asked} a second: it turned by {turned} radians in 8 s");
        }
    }
}

/// No foot leaves `ground` with its heel lifted less than 25 degrees, through `wants`. Tells how many left.
fn assert_rolls<G: Ground>(ground: &G, wants: &[(Intent, usize)], context: &str) -> usize {
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(ground);
    let mut last = posed(&rig, 1.0);
    let mut offs = 0;
    for (change, (intent, steps)) in wants.iter().enumerate() {
        for step in 0..*steps {
            rig.step(intent, ground);
            let now = posed(&rig, 1.0);
            for leg in 0..2 {
                let leaves = now.contacts[leg].load == 0.0 && last.contacts[leg].load > 0.0;
                if leaves {
                    let flexed = flex(&last, leg);
                    assert!(flexed >= 25.0, "{context}, change {change}, step {step}: off at {flexed} degrees");
                    offs += 1;
                }
            }
            last = now;
        }
    }
    offs
}

/// No foot leaves ground of `degrees` that rises toward `rises` before it has rolled: through four changes of mind, and
/// through a sprint, a turn about, and a stop.
fn assert_rolls_on(degrees: f32, rises: f32) {
    let ground = slope(degrees, rises);
    let mut offs = 0;
    for run in (0..30_u16).step_by(3) {
        let [speed, turn] = [0.37, 0.61].map(|rate| (f32::from(run) * rate).fract());
        let turns = [0, 1, 2, 3_u16].map(|change| {
            let toward = (turn + f32::from(change) * 0.43) * 2.0 * PI;
            let pace = 0.5 + 4.5 * (speed + f32::from(change) * 0.29).fract();
            let intent = going(Vec3::new(libm::sinf(toward), 0.0, libm::cosf(toward)) * pace);
            (intent, 60 + usize::from(run % 7) * 13)
        });
        let about = [
            (going(Vec3::Z * 5.0), 200 + usize::from(run) * 2),
            (going(-Vec3::Z * 5.0), 200 + usize::from(run) * 4),
            (Intent { facing: -Vec3::Z, ..Intent::REST }, 90),
        ];
        let context = std::format!("{degrees} degrees toward {rises}, run {run}");
        offs += assert_rolls(&ground, &turns, &context) + assert_rolls(&ground, &about, &context);
    }
    assert!(offs > 200, "only {offs} feet left the ground");
}

#[test]
fn a_foot_rolls_before_it_leaves_whatever_changes() {
    // Catches a leg left behind by a turn that lets go of a foot still flat, where its heel should have begun to lift.
    for (degrees, rises) in [(0.0, 0.0), (10.0, 0.0), (15.0, 1.57)] {
        assert_rolls_on(degrees, rises);
    }
}

#[test]
fn a_foot_rolls_before_it_leaves_a_steep_slope() {
    // Catches the same where the foot that is lower runs out of leg first, though it is no farther off on the level.
    for rises in [0.0, 0.8, 2.355, PI] {
        assert_rolls_on(20.0, rises);
    }
}

#[test]
fn a_foot_rolls_before_it_leaves_however_quickly_the_mind_changes() {
    // Catches a foot set down as the body turns back, whose leg runs out before its sole is down and its heel can lift.
    let mut offs = 0;
    for (degrees, rises) in [(10.0, 0.0), (15.0, 2.0), (20.0, 0.7), (20.0, 2.4)] {
        for run in (1..480).step_by(12) {
            let context = std::format!("{degrees} degrees toward {rises}, run {run}");
            offs += assert_rolls(&slope(degrees, rises), &restless(run, 40, 8), &context);
        }
    }
    assert!(offs > 1000, "only {offs} feet left the ground");
}

/// The end of one step and the beginning of the next are the same moment, and are drawn the same, on `ground` through `wants`;
/// and a foot that stands is on the ground from there on, also where the next step lets go of it.
fn assert_seamless(ground: &Plane, wants: &[(Intent, usize)], context: &str) {
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(ground);
    let mut last = joints(&posed(&rig, 1.0));
    for (change, (intent, steps)) in wants.iter().enumerate() {
        for step in 0..*steps {
            rig.step(intent, ground);
            let context = std::format!("{context}, change {change}, step {step}");
            let jumps = joints(&posed(&rig, 0.0)).into_iter().zip(&last).map(|(now, was)| (now - *was).length());
            let most = jumps.fold(0.0, f32::max);
            assert!(most < 0.00005, "{context}: a joint jumps {most} between two steps");
            for between in [0.0, 0.35, 0.7] {
                let posed = posed(&rig, between);
                for leg in (0..2).filter(|leg| posed.contacts[*leg].load == 1.0) {
                    let gaps = gaps(&posed, leg, ground);
                    assert!(
                        gaps.iter().all(|gap| *gap < LOCK_METERS),
                        "{context}, {between}: leg {leg} is {gaps:?} off"
                    );
                }
            }
            last = joints(&posed(&rig, 1.0));
        }
    }
}

#[test]
fn one_step_is_drawn_on_from_where_the_last_ended() {
    // Catches a foot drawn as in the air as soon as the step that lifts it begins, or until the one that sets it down ends,
    // and whatever else a frame between two steps takes from one of them alone.
    for (degrees, rises) in [(0.0, 0.0), (20.0, 0.7), (20.0, 2.4)] {
        let ground = slope(degrees, rises);
        let context = std::format!("{degrees} degrees toward {rises}");
        for speed in [1.4, 5.0] {
            assert_seamless(&ground, &[(going(Vec3::Z * speed), 480)], &std::format!("{context}, evenly at {speed}"));
            for late in (0..60).step_by(12) {
                let about = turning(PI, speed, late);
                assert_seamless(&ground, &about, &std::format!("{context}, about at {speed}, {late} late"));
            }
        }
        for run in 0..8 {
            for (changes, steps) in [(40, 8), (8, 60)] {
                let wants = restless(run, changes, steps);
                assert_seamless(&ground, &wants, &std::format!("{context}, run {run}, {steps} apart"));
            }
        }
    }
}

#[test]
fn a_replant_lets_go_of_a_foot_that_is_out_of_reach() {
    // Catches a foot stood on ground its leg does not reach, its shin left above it in either step: one half of the ground
    // drops by 0.4 m.
    struct Ledge;
    impl Ground for Ledge {
        fn under(&self, foot: Vec3) -> Footing {
            let height_meters = if foot.x < -0.03 {
                -0.4
            } else {
                0.0
            };
            Footing::On { height_meters, normal: Vec3::Y }
        }
    }
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(&Ledge);
    for between in [0.0, 0.5, 1.0] {
        let posed = posed(&rig, between);
        assert!(posed.contacts[0].load == 1.0 && posed.contacts[1].load == 0.0, "{between}: {:?}", posed.contacts);
        assert!(parted(&posed, 0).max(parted(&posed, 1)) < LOCK_METERS, "{between}: a foot is off its shin");
    }
}

#[test]
fn a_replant_is_not_followed_by_a_twitch() {
    // Catches a body let down by one rule as it is replanted and by another as it steps, whose knees jump in the next step.
    for (degrees, toward) in SLOPES {
        let ground = slope(degrees, toward);
        let mut rig = rig_at(Vec3::ZERO, 0.0);
        for _ in 0..30 {
            rig.step(&Intent::REST, &Plane::level(0.0));
        }
        rig.replant(&ground);
        let was = joints(&posed(&rig, 1.0));
        for step in 0..60 {
            rig.step(&Intent::REST, &ground);
            let now = joints(&posed(&rig, 1.0));
            for leg in LEGS.as_flattened().iter().chain([&HIPS]) {
                let moved = (now[usize::from(leg.0)] - was[usize::from(leg.0)]).length();
                assert!(moved < 0.0005, "{degrees} toward {toward}, step {step}: {leg:?} moved {moved}");
            }
        }
    }
}

#[test]
fn four_legs_stand_still_on_a_slope() {
    // Catches a creature whose lower legs always seem left behind, and that steps without end where it stands.
    let ground = slope(20.0, 0.0);
    let (form, spec) = four_legged();
    let mut rig =
        Rig::new(&form, &spec, RigidPose::IDENTITY).unwrap_or_else(|refused| panic!("a sound creature: {refused:?}"));
    rig.replant(&ground);
    for (intent, steps) in [(Intent::REST, 60), (going(Vec3::Z * 1.4), 240), (Intent::REST, 240)] {
        for _ in 0..steps {
            rig.step(&intent, &ground);
        }
    }
    for step in 0..240 {
        rig.step(&Intent::REST, &ground);
        let contacts = posed(&rig, 1.0).contacts;
        assert!(contacts.iter().all(|contact| contact.load == 1.0), "step {step}: {contacts:?}");
    }
}

#[test]
fn four_legs_step_crosswise_and_hold_the_ground() {
    // Catches legs paired side by side or front with back, and a planted sole of four that is off the ground. The legs are
    // left and right, from the front back, so the first steps with the last.
    let ground = slope(12.0, 0.4);
    let (form, spec) = four_legged();
    let mut rig =
        Rig::new(&form, &spec, RigidPose::IDENTITY).unwrap_or_else(|refused| panic!("a sound creature: {refused:?}"));
    rig.replant(&ground);
    let mut together = [[0_u32; 4]; 4];
    for step in 0..600 {
        rig.step(&going(Vec3::Z * 1.4), &ground);
        let contacts = posed(&rig, 1.0).contacts;
        for (leg, contact) in contacts.iter().enumerate() {
            if contact.load == 1.0 {
                for at in [contact.heel, contact.toe] {
                    let Footing::On { height_meters, .. } = ground.under(at) else {
                        continue;
                    };
                    assert!((at.y - height_meters).abs() < LOCK_METERS, "step {step}: leg {leg} is off the ground");
                }
            }
            for (other, count) in together[leg].iter_mut().enumerate() {
                *count += u32::from(step >= 120 && contact.load == 0.0 && contacts[other].load == 0.0);
            }
        }
    }

    for (leg, across) in [(0, 3), (1, 2)] {
        let alone = together[leg][leg];
        assert!(alone > 100 && together[leg][across] > alone * 9 / 10, "legs {leg} and {across} part: {together:?}");
        for other in (0..4).filter(|other| *other != leg && *other != across) {
            assert!(together[leg][other] < alone / 10, "legs {leg} and {other} step together: {together:?}");
        }
    }
}
