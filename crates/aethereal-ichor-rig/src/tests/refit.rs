//! A character moved onto another form in the middle of what it does.

use super::figure::{BREATH, HAIR, HEAD, HIPS, LEGS, form, going, joint, joints, posed, rig_at, slope, smiling, spec};
use crate::ground::Plane;
use crate::{Intent, Posed, Rig, RigSpec, STEP_SECONDS};
use aethereal_ichor_sdf::{BoneId, Form, RigidPose};
use aethereal_math::Vec3;
use std::vec;
use std::vec::Vec;

/// The form with its legs, or all but its feet, longer by `meters`, and soles longer by `sole_meters`.
fn grown(meters: f32, sole_meters: f32) -> (Form, RigSpec) {
    let (mut form, mut spec) = (form(), spec());
    let feet = LEGS.into_iter().flat_map(|[_, _, ankle, ball]| [ankle, ball]);
    let feet: Vec<BoneId> = feet.collect();
    for (bone, content) in (0..).map(BoneId).zip(&mut form.skeleton.bones) {
        let knee = LEGS.iter().any(|leg| leg[1] == bone);
        if !feet.contains(&bone) {
            content.rest.translation.y += if knee {
                meters * 0.5
            } else {
                meters
            };
        }
    }
    for leg in &mut spec.legs {
        leg.toe.z += sole_meters;
    }
    (form, spec)
}

fn refitted(rig: &Rig, form_and_spec: &(Form, RigSpec)) -> Rig {
    let (new, spec) = form_and_spec;
    rig.refitted(&form(), new, spec).unwrap_or_else(|refused| panic!("a sound character: {refused:?}"))
}

#[test]
fn the_same_form_goes_on_as_if_nothing_were_asked() {
    // Catches anything a refit forgets: a speed, a swing, a beat, a weight, or a foot's place.
    let ground = slope(10.0, 0.3);
    let intent = going(Vec3::new(1.0, 0.0, 2.5));
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(&ground);
    for _ in 0..100 {
        rig.step(&intent, &ground);
    }
    let mut other = refitted(&rig, &(form(), spec()));
    other.replant(&ground);
    for step in 0..120 {
        for (kept, went) in joints(&posed(&other, 0.5)).into_iter().zip(joints(&posed(&rig, 0.5))) {
            assert!((kept - went).length() < 2e-4, "step {step}: {kept:?} and {went:?}");
        }
        assert_eq!(posed(&other, 1.0).expressions.len(), posed(&rig, 1.0).expressions.len());
        rig.step(&intent, &ground);
        other.step(&intent, &ground);
    }
}

#[test]
fn longer_legs_and_soles_ease_in_over_planted_feet() {
    // Catches a body that jumps to its new height, a new sole left as long as the old, and feet that move from their places.
    let ground = slope(20.0, 1.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    rig.replant(&ground);
    for _ in 0..30 {
        rig.step(&smiling(1.0), &ground);
    }
    let was = posed(&rig, 1.0);
    let changed = grown(0.1, 0.03);
    let mut other = refitted(&rig, &changed);
    other.replant(&ground);
    let mut last = posed(&other, 1.0);

    let hips = joint(BoneId(0));
    let grown_hips = hips + Vec3::Y * 0.1;
    let start = last.palette[0].point(grown_hips);
    assert!((start - was.palette[0].point(hips)).length() < 0.001, "the hips jumped to {start:?}");
    for (before, after) in was.contacts.iter().zip(&last.contacts) {
        assert!(after.load == 1.0 && (after.heel - before.heel).length() < 1e-4);
        assert!(((after.toe - after.heel).length() - 0.28).abs() < 1e-4, "a sole of {:?}", after.toe - after.heel);
        let height = |at: Vec3| at.x * libm::sinf(1.0) + at.z * libm::cosf(1.0);
        assert!((after.toe.y - height(after.toe) * libm::tanf(20.0_f32.to_radians())).abs() < 5e-4);
    }
    assert_eq!(last.expressions.len(), was.expressions.len());

    for _ in 0..180 {
        other.step(&smiling(1.0), &ground);
        let now = posed(&other, 1.0);
        let speed = (now.palette[0].point(grown_hips) - last.palette[0].point(grown_hips)).length() / STEP_SECONDS;
        assert!(speed < 0.7, "the hips rise at {speed} m/s");
        last = now;
    }
    assert!(last.palette[0].point(grown_hips).y - was.palette[0].point(hips).y > 0.05, "it never stood up");
}

#[test]
fn only_a_whole_chain_keeps_its_swing() {
    // Catches half a chain's swing carried over, which kicks the rest, and bones matched by place and not by name.
    let ground = slope(0.0, 0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    for _ in 0..25 {
        rig.step(&going(Vec3::Z * 5.0), &ground);
    }
    let swung = |posed: &Posed| {
        let [head, tip] = [HEAD, HAIR[3]].map(|bone| posed.palette[usize::from(bone.0)]);
        2.0 * libm::acosf(head.real.dot(tip.real).abs().min(1.0))
    };
    let was = swung(&posed(&rig, 1.0));
    assert!(was > 0.05, "the hair hangs still");

    let mut shorter = spec();
    shorter.chains[0].bones.truncate(3);
    let whole = refitted(&rig, &(form(), spec()));
    let cut = refitted(&rig, &(form(), shorter));
    let middle = |rig: &Rig| {
        let posed = posed(rig, 1.0);
        let [head, bone] = [HEAD, HAIR[2]].map(|bone| posed.palette[usize::from(bone.0)].real);
        2.0 * libm::acosf(head.dot(bone).abs().min(1.0))
    };

    assert!((swung(&posed(&whole, 1.0)) - was).abs() < 1e-3);
    assert!(middle(&cut) < 1e-3, "a cut chain kept {} of its swing", middle(&cut));
}

/// The most that a foot with any of its sole on the ground is off the end of its shin.
fn most_parted(posed: &Posed) -> f32 {
    let held = LEGS.iter().zip(&posed.contacts).filter(|(_, contact)| contact.load > 0.0);
    held.map(|([_, knee, ankle, _], _)| {
        let at = joint(*ankle);
        let ends = [knee, ankle].map(|bone| posed.palette[usize::from(bone.0)].point(at));
        (ends[0] - ends[1]).length()
    })
    .fold(0.0, f32::max)
}

#[test]
fn shorter_legs_let_go_of_what_they_cannot_reach() {
    // Catches a foot left on the ground with its shin above it, and a body thrown up as its height is handed on: from
    // standing and from every part of a stride, before the ground is given and after.
    let ground = Plane::level(0.0);
    for shorter in [0.01, 0.05, 0.1] {
        let changed = grown(-shorter, 0.0);
        let hips = [joint(HIPS), joint(HIPS) - Vec3::Y * shorter];
        for (speed, steps) in [(0.0, 30), (1.4, 200), (1.4, 217), (1.4, 234), (1.4, 251), (4.0, 200), (4.0, 220)] {
            let intent = going(Vec3::Z * speed);
            let mut rig = rig_at(Vec3::ZERO, 0.0);
            for _ in 0..steps {
                rig.step(&intent, &ground);
            }
            let was = posed(&rig, 1.0).palette[0].point(hips[0]);
            let mut other = refitted(&rig, &changed);
            for given in [false, true] {
                if given {
                    other.replant(&ground);
                }
                for between in [0.0, 0.4, 1.0] {
                    let posed = posed(&other, between);
                    for contact in posed.contacts.iter().filter(|contact| contact.load == 1.0) {
                        let off = contact.heel.y.abs().max(contact.toe.y.abs());
                        assert!(off < 0.0005, "{shorter} at {speed}, {between}: a foot stands {off} off the ground");
                    }
                    let parted = most_parted(&posed);
                    assert!(parted < 0.0005, "{shorter} at {speed}, given ground {given}: {parted} off its shin");
                }
                let moved = posed(&other, 1.0).palette[0].point(hips[1]) - was;
                assert!(moved.length() < 0.0005, "{shorter} at {speed}, given ground {given}: the hips jump {moved:?}");
            }

            let mut last = was;
            for step in 0..240 {
                other.step(&intent, &ground);
                let posed = posed(&other, 1.0);
                let now = posed.palette[0].point(hips[1]);
                assert!(most_parted(&posed) < 0.0005, "{shorter} at {speed}, step {step}: a foot is off its shin");
                assert!(now.y < was.y + 0.0005 || speed > 0.0, "{shorter}, step {step}: the hips rise to {}", now.y);
                assert!((now.y - last.y).abs() < 0.03, "{shorter} at {speed}, step {step}: the hips jump");
                last = now;
            }
            let stands = posed(&other, 1.0).contacts.iter().all(|contact| contact.load == 1.0);
            assert!(stands || speed > 0.0, "{shorter}: it never stood again");
        }
    }
}

#[test]
fn one_given_legs_stands_on_them() {
    // Catches new legs on a body that had none, whose feet hang or are not reached, before any step.
    let legless = RigSpec { legs: vec![], ..spec() };
    let lantern = Rig::new(&form(), &legless, RigidPose::IDENTITY)
        .unwrap_or_else(|refused| panic!("a sound lantern: {refused:?}"));
    let rig = refitted(&lantern, &(form(), spec()));
    for between in [0.0, 0.5, 1.0] {
        let posed = posed(&rig, between);
        assert!(posed.contacts.len() == 2 && posed.contacts.iter().all(|contact| contact.load == 1.0));
        assert!(most_parted(&posed) < 0.0005, "off its shin by {}", most_parted(&posed));
    }
}

#[test]
fn a_habit_that_is_dropped_eases_away() {
    // Catches an expression that snaps to nothing, between the two steps or after, when what played it is gone, and one
    // that stays.
    let ground = Plane::level(0.0);
    let mut rig = rig_at(Vec3::ZERO, 0.0);
    for _ in 0..240 {
        rig.step(&Intent::REST, &ground);
    }
    let breath = |rig: &Rig, between: f32| {
        let posed = posed(rig, between);
        posed.expressions.iter().find(|shown| shown.expression == BREATH).map_or(0.0, |shown| shown.weight)
    };
    let was = breath(&rig, 1.0);
    assert!(was > 0.7, "a breath of {was}");
    let mut without = spec();
    without.habits.remove(0);
    let mut other = refitted(&rig, &(form(), without));

    assert!((breath(&other, 1.0) - was).abs() < 1e-5 && (breath(&other, 0.5) - was).abs() < 0.01);
    let mut last = was;
    for step in 0..120 {
        other.step(&Intent::REST, &ground);
        let now = breath(&other, 1.0);
        assert!((0.0..0.1).contains(&(last - now)), "step {step}: from {last} to {now}");
        last = now;
    }
    assert!(last < 1e-3, "it still shows {last}");
}
