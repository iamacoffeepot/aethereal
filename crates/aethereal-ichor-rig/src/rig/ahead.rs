use super::gait::Cadence;
use super::height::CLIMBING;
use super::step::{GOING, SETTLING, TURNING};
use super::{Rig, facing};
use crate::STEP_SECONDS;
use crate::easing::{Eased, Easing};
use crate::foot::Sole;
use aethereal_math::Vec3;

/// How far ahead the body looks for what its legs will need of it, in seconds.
const HORIZON_SECONDS: f32 = 0.2;

/// How many times it looks at each foot, closest together where that foot begins to stand.
const LOOKS: u16 = 9;

/// What a body goes on toward for as long as nothing else is wanted of it.
#[derive(Clone, Copy)]
pub struct Course {
    /// The velocity wanted.
    pub velocity: Vec3,
    /// Which way it is to face.
    pub facing: f32,
    /// As near to that as it turns before a foot that stands is to step.
    pub heading: f32,
}

/// What a leg will need, at some time ahead.
#[derive(Clone, Copy)]
pub struct Need {
    /// How long until then, from the step before this one.
    pub seconds: f32,
    /// How far down the body is to be.
    pub down_meters: f32,
    /// How fast that grows, in metres a second.
    pub rate: f32,
}

impl Need {
    /// How hard a body that is `down` is to begin to speed up so as to be as low, or lower, by then, and to go on from there
    /// as fast as the need does, in metres a second squared.
    pub fn heave(&self, down: Eased) -> f32 {
        let behind = (self.down_meters - down.value) / self.seconds;
        let evenly = 2.0 * (behind - down.rate) / self.seconds;
        let gently = (6.0 * behind - 4.0 * down.rate - 2.0 * self.rate.max(0.0)) / self.seconds;
        evenly.max(gently)
    }
}

impl Rig {
    /// Where the hip of `leg` will be in `seconds` were the body not let down.
    ///
    /// The ground is taken to go on as it lies beneath the body now, and the body to lean as it does.
    fn hip_ahead(&self, leg: usize, course: &Course, seconds: f32) -> Vec3 {
        let travel = self.travel.after(course.velocity, GOING, seconds);
        let heading = self.heading.toward(course.heading, Easing::spring(TURNING, seconds)).value;
        let height = self.height_ahead(travel.place - self.travel.place, seconds);
        let hip = self.figure.hip_from(&self.figure.legs[leg], &self.now.turns);
        travel.place + Vec3::Y * height + (facing(heading) * self.upright) * hip
    }

    /// Calls `found` with what `leg` will need of the body, at some times in which its foot will stand: from the first of
    /// them to shortly before the last.
    pub fn needs_ahead(&self, leg: usize, course: &Course, mut found: impl FnMut(Need)) {
        let shape = &self.figure.legs[leg];
        let foot = &self.now.feet[leg];
        let cadence = Cadence::of(shape, self.travel.velocity.length());
        let plan = self.plan(leg, course, &cadence);
        let (from, until) = foot.stands(&plan);
        let span = until.min(HORIZON_SECONDS) - from;
        if span <= 0.0 {
            return;
        }

        let look = |look: u16| {
            let part = f32::from(look) / f32::from(LOOKS);
            let seconds = from + span * part * part;
            foot.sole_ahead(&shape.sole, &plan, seconds)
                .map(|sole| (seconds, self.need_ahead(leg, course, &sole, seconds)))
        };
        let mut last = look(0);
        for next in 1..LOOKS {
            let (Some((before, less)), Some((seconds, down_meters))) = (last, look(next)) else {
                return;
            };
            let rate = (down_meters - less) / (seconds - before);
            if next == 1 {
                found(Need { seconds: before + STEP_SECONDS, down_meters: less, rate });
            }
            found(Need { seconds: seconds + STEP_SECONDS, down_meters, rate });
            last = Some((seconds, down_meters));
        }
    }

    /// How far down the body is to be in `seconds` for `leg` to reach `sole`, as far short of straight as it is kept now.
    #[must_use]
    pub fn need_ahead(&self, leg: usize, course: &Course, sole: &Sole, seconds: f32) -> f32 {
        self.figure.legs[leg].need(self.hip_ahead(leg, course, seconds), sole, self.now.give)
    }

    /// The body's height in `seconds`, when it has `moved` so far.
    fn height_ahead(&self, moved: Vec3, seconds: f32) -> f32 {
        let rise = self.rise.toward(0.0, Easing::spring(SETTLING, seconds)).value;
        let by = Easing::spring(CLIMBING, seconds);
        let Some((ground, slope)) = self.ground_beneath() else {
            return self.height.toward(self.height.value, by).value + rise;
        };
        let rate = self.height.rate - slope.dot(self.travel.velocity);
        Eased { value: self.height.value, rate }.toward(ground, by).value + slope.dot(moved) + rise
    }
}

#[cfg(test)]
mod tests {
    use super::Course;
    use crate::ground::Plane;
    use crate::tests::figure::{going, rig_at, slope};
    use crate::{Intent, STEP_SECONDS};
    use aethereal_math::Vec3;

    #[test]
    fn a_hip_comes_to_where_it_was_foreseen() {
        // Catches a turn, a way to go, or a rise that is left out of what is to come: the body then comes down for where its
        // legs will not be. One turns as it stands, and one is already going evenly up a slope.
        let turn = 0.8;
        let facing = Vec3::new(libm::sinf(turn), 0.0, libm::cosf(turn));
        let climbs = slope(12.0, 0.4);
        for (before, intent, heading, ground) in
            [(3, Intent { facing, ..Intent::REST }, turn, Plane::level(0.0)), (400, going(Vec3::Z * 2.0), 0.0, climbs)]
        {
            let mut rig = rig_at(Vec3::ZERO, 0.0);
            rig.replant(&ground);
            for _ in 0..before {
                rig.step(&intent, &ground);
            }
            let course = Course { velocity: intent.velocity, facing: heading, heading };
            let foreseen: [Vec3; 2] = [0, 1].map(|leg| rig.hip_ahead(leg, &course, STEP_SECONDS * 16.0));
            for _ in 0..16 {
                rig.step(&intent, &ground);
            }
            let stance = rig.now.stance(&rig.figure);
            for (leg, foreseen) in rig.figure.legs.iter().zip(foreseen) {
                let hip = rig.figure.hip(leg, &stance);
                assert!((hip - foreseen).length() < 0.001, "after {before}: a hip is at {hip:?} and not {foreseen:?}");
            }
        }
    }
}
