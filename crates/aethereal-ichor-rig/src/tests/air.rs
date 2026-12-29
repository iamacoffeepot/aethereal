//! The air: a field that no frame rate, turn of the wind, or passer-by makes jump.

use crate::{Air, WAKE_REACH_METERS, Wake, Wind};
use aethereal_math::Vec3;

const FRAME_NANOS: u64 = 16_666_667;

const BREEZE: Wind = Wind { velocity: Vec3::new(1.5, 0.0, -0.8), gusts: 0.7 };

/// Places over sixteen metres of a meadow.
fn places() -> impl Iterator<Item = Vec3> {
    (0_u8..=32).flat_map(|row| {
        (0_u8..=32).map(move |column| Vec3::new(f32::from(column) * 0.5 - 8.0, 0.1, f32::from(row) * 0.5 - 8.0))
    })
}

fn blown_for(frames: u32, nanos: u64, wind: Wind) -> Air {
    let mut air = Air::STILL;
    for _ in 0..frames {
        air.pass(nanos, wind);
    }
    air
}

#[test]
fn a_gust_never_turns_the_wind_about_and_is_felt_across_a_meadow() {
    // Catches shares that sum past one, by which a lull would blow backwards, and gusts that are alike at every place.
    let air = blown_for(600, FRAME_NANOS, BREEZE);
    let (speed, ahead) = (BREEZE.velocity.length(), BREEZE.velocity.normalize());
    let blown = || places().map(|place| air.at(place, &[]).dot(ahead));
    let (least, most) = (blown().fold(f32::MAX, f32::min), blown().fold(f32::MIN, f32::max));
    assert!(least > 0.0 && most < speed * 1.71, "{least} to {most}");
    assert!(most - least > speed * 0.6, "{least} to {most}");
}

#[test]
fn a_wind_is_held_to_a_range_in_which_the_air_stays_finite() {
    // Catches a speed with no end to it: the phases overflow in one long tick, and every wind after that is no number.
    let fastest = Wind { velocity: Vec3::new(0.0, 0.0, -40.0), gusts: 1.0 };
    assert!(Wind::STILL.is_sound() && fastest.is_sound());
    let air = blown_for(2_400, 250_000_000, fastest);
    assert!(places().all(|place| air.at(place, &[]).length() < 90.0), "{air:?}");
    let bad = [
        Wind { velocity: Vec3::new(3.0e38, 0.0, 3.0e38), ..fastest },
        Wind { velocity: Vec3::X * 40.1, ..fastest },
        Wind { velocity: Vec3::new(0.0, f32::NAN, 0.0), ..fastest },
        Wind { gusts: 1.01, ..fastest },
        Wind { gusts: f32::NAN, ..fastest },
    ];
    for wind in bad {
        assert!(!wind.is_sound(), "{wind:?}");
    }
}

#[test]
fn a_gust_is_carried_the_way_the_wind_blows() {
    // Catches waves that run into the wind, or stand as the wind passes through them. The field a moment on is likest
    // to this one moved downwind by about as far as the wind went.
    let mut air = blown_for(600, FRAME_NANOS, BREEZE);
    let before = air;
    for _ in 0..12 {
        air.pass(FRAME_NANOS, BREEZE);
    }
    let apart = |shift: f32| {
        let off = |place: Vec3| air.at(place, &[]) - before.at(place - BREEZE.velocity * shift, &[]);
        places().map(|place| off(place).length_squared()).sum::<f32>()
    };
    let (downwind, still, upwind) = (apart(0.2), apart(0.0), apart(-0.2));
    assert!(downwind < still * 0.6 && still < upwind, "{downwind}, {still}, {upwind}");
}

#[test]
fn the_air_is_the_same_at_any_frame_rate() {
    // Catches an easing or a phase that depends on how a second is cut into frames.
    let (coarse, fine) = (blown_for(30, 100_000_000, BREEZE), blown_for(720, 4_166_667, BREEZE));
    for place in places() {
        let off = (coarse.at(place, &[]) - fine.at(place, &[])).length();
        assert!(off < 0.005, "{off} metres a second at {place:?}");
    }
}

#[test]
fn a_wind_that_turns_about_makes_no_place_jump() {
    // Catches gusts laid along the wind itself, which a turn of it would sweep across a far place in one frame.
    let mut air = blown_for(600, FRAME_NANOS, BREEZE);
    let about = Wind { velocity: BREEZE.velocity * -2.0, gusts: 1.0 };
    for frame in 0..240 {
        let before = air;
        air.pass(FRAME_NANOS, about);
        for place in places().map(|place| place * 20.0) {
            let jump = (air.at(place, &[]) - before.at(place, &[])).length();
            assert!(jump < 0.55, "{jump} metres a second in frame {frame} at {place:?}");
        }
    }
}

#[test]
fn who_runs_by_stirs_the_air_beside_and_behind_her_and_it_comes_to_rest() {
    // Catches a wake that leads, one that blows inward, one felt out of its reach, and one that never dies away.
    let (still, pace) = (Air::STILL, Vec3::new(0.0, 0.0, 4.0));
    let mut wake = Wake::new(Vec3::Y);
    let mut at = Vec3::Y;
    for _ in 0..120 {
        at += pace / 60.0;
        wake.follow(FRAME_NANOS, at);
    }
    let felt = |wake: &Wake, off: Vec3| still.at(at + off, &[*wake]);
    let (right, left) = (felt(&wake, Vec3::X * 0.4), felt(&wake, Vec3::X * -0.4));
    assert!(right.x > 0.5 && left.x < -0.5 && right.z > 1.0, "{right:?} and {left:?}");
    assert!(felt(&wake, Vec3::Z * -0.8).z > 1.0, "behind her");
    let out = [Vec3::X * WAKE_REACH_METERS, Vec3::Z * (WAKE_REACH_METERS + 0.01), Vec3::Z * -4.0];
    for off in out {
        assert_eq!(felt(&wake, off), Vec3::ZERO, "{off:?} from her");
    }

    let mut last = right.length();
    for _ in 0..180 {
        wake.follow(FRAME_NANOS, at);
        let now = felt(&wake, Vec3::X * 0.4).length();
        assert!(now <= last && last - now < 0.4, "from {last} to {now}");
        last = now;
    }
    assert_eq!(last, 0.0);
}

#[test]
fn a_wake_is_as_long_at_any_frame_rate() {
    // Catches a tail that catches up by so much a frame, by which grass would part wider on a slower machine.
    let run = |frames: u16, nanos: u64| {
        let mut wake = Wake::new(Vec3::ZERO);
        for frame in 1..=frames {
            let part = f32::from(frame) / f32::from(frames);
            wake.follow(nanos, Vec3::new(1.5, 0.0, 3.0) * part);
        }
        wake
    };
    let (coarse, fine) = (run(15, 66_666_667), run(240, 4_166_667));
    let off = (coarse.tail - fine.tail).length();
    assert!(off < 0.001, "{off} metres apart: {coarse:?} and {fine:?}");
}

#[test]
fn who_stands_and_sways_stirs_nothing_and_who_is_flung_no_more_than_the_fastest() {
    // Catches grass that shivers about whoever breathes beside it, and a storm where a body is set down far away.
    let mut wake = Wake::new(Vec3::ZERO);
    for frame in 0..240_u8 {
        wake.follow(FRAME_NANOS, Vec3::X * (0.02 * libm::sinf(f32::from(frame) * 0.05)));
        assert_eq!(wake.velocity(), Vec3::ZERO, "frame {frame}");
    }
    wake.follow(FRAME_NANOS, Vec3::X * 500.0);
    let speed = wake.velocity().length();
    assert!((7.0..=8.0).contains(&speed), "{speed} metres a second");
}
