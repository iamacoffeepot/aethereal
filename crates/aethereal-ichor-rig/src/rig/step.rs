use super::ahead::Course;
use super::gait::lifted;
use super::gaze::look;
use super::{MOST_SPEED, Rig, facing, heading_of, held_to, shown, with_left_over};
use crate::easing::{Drifting, Easing};
use crate::figure::{Figure, LegShape, Moment, Swung};
use crate::foot::{Foot, Print};
use crate::strand::GRAVITY;
use crate::{Ground, Intent, STEP_SECONDS};
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::{Quat, Vec3};
use alloc::vec::Vec;
use core::f32::consts::{FRAC_PI_3, PI, TAU};

/// How strongly the body is drawn to the velocity wanted, to the way it is to face, and to the ground's height, and its
/// lean, an expression, and what a change of form left over each to their own goal, in radians a second.
pub const GOING: f32 = 6.0;
pub const TURNING: f32 = 9.0;
const LEANING: f32 = 14.0;
const GIVING: f32 = 10.0;
const SHOWING: f32 = 30.0;
pub const SETTLING: f32 = 10.0;

/// The tangent of the lean that no acceleration passes, of 18 degrees.
const MOST_LEAN: f32 = 0.324_919_7;

/// How far the body turns from a foot that stands, in radians.
const MOST_TWIST: f32 = 1.0;

/// How far from straight behind, in radians, a body that turns goes on the way it does: up to 60 degrees past it.
const BEHIND: f32 = FRAC_PI_3;

/// The most its legs are kept short of straight, as a part of their length, and the square of the speed at which they are
/// half of that.
const GIVE: f32 = 0.03;
const GIVE_SQUARE: f32 = 1.0;

impl Rig {
    /// Moves on by exactly [`STEP_NANOS`](crate::STEP_NANOS).
    pub fn step<G: Ground>(&mut self, intent: &Intent, ground: &G) {
        let was = self.figure.moves_as_they_are(&self.now.stance(&self.figure));
        self.before = self.now.clone();

        let wanted = held_to(Vec3::new(intent.velocity.x, 0.0, intent.velocity.z), MOST_SPEED);
        // Whole turns are taken out, so that one who has turned for hours is turned as finely as at first.
        self.heading.value = short_way(self.heading.value);
        let facing_goal = self.heading_goal(intent.facing);
        let course = Course { velocity: wanted, facing: facing_goal, heading: self.held_back(facing_goal) };
        let was_at = self.travel;
        self.travel = self.travel.after(wanted, GOING, STEP_SECONDS);
        self.climb(&was_at);
        self.heading = self.heading.toward(course.heading, Easing::spring(TURNING, STEP_SECONDS));
        self.rise = self.rise.toward(0.0, Easing::spring(SETTLING, STEP_SECONDS));
        self.lean();
        self.follow(intent);
        self.show(intent);

        self.now.place = self.travel.place + Vec3::Y * (self.height.value + self.rise.value);
        self.now.facing = (facing(self.heading.value) * self.upright).normalize();
        self.now.give = self.give(wanted);
        for swaying in &mut self.sways {
            swaying.follow(&self.travel, self.heading.value, &self.figure.legs, &self.now.feet);
        }
        self.now.turns = self.turns();
        self.now.weights = shown(&self.weights, &self.habits);
        self.now.floor = ground.under(self.now.place);

        self.step_feet(&course, ground);
        self.sink(&course);
        let_go(&self.figure, &mut self.now, self.travel.velocity.length());
        self.pull_feet();
        self.swing(&was, ground);
    }

    /// The heading nearest its own that faces along `direction`, or its own where that has none. While that is behind, it is
    /// on the side it is turning to: one who turns on faster than its feet follow would otherwise turn back.
    fn heading_goal(&self, direction: Vec3) -> f32 {
        let Some(goal) = heading_of(direction) else {
            return self.heading.value;
        };
        let nearest = short_way(goal - self.heading.value);
        let turns_back = nearest * self.heading.rate < 0.0;
        let is_behind = nearest.abs() > PI - BEHIND;
        let turn = if turns_back && is_behind {
            nearest - TAU.copysign(nearest)
        } else {
            nearest
        };
        self.heading.value + turn
    }

    /// `goal`, or as near to it as it may turn before a foot that stands is to step: a foot is not left behind twisted. One
    /// that is on its way down to a place that is settled counts as standing there.
    fn held_back(&self, goal: f32) -> f32 {
        let stood = self
            .now
            .feet
            .iter()
            .zip(&self.figure.legs)
            .filter_map(|(foot, leg)| self.stood(foot.print().or_else(|| foot.settled())?, leg));
        stood.fold(goal, |goal, stood| goal.clamp(stood - MOST_TWIST, stood + MOST_TWIST))
    }

    /// The heading, within half a turn of its own, at which the body faces as `leg` standing on `print` would have it.
    fn stood(&self, print: &Print, leg: &LegShape) -> Option<f32> {
        let away = heading_of(print.heading)? - heading_of(leg.sole.ahead)? - self.heading.value;
        Some(self.heading.value + short_way(away))
    }

    /// Leans into its acceleration, as far as keeps its weight over its feet, up to a bound that it nears and never meets.
    fn lean(&mut self) {
        let tangent = self.travel.acceleration / GRAVITY;
        let held = tangent / libm::sqrtf(1.0 + tangent.length_squared() / (MOST_LEAN * MOST_LEAN));
        self.lean = self.lean.toward(held, Easing::spring(LEANING, STEP_SECONDS));
    }

    fn follow(&mut self, intent: &Intent) {
        // The eyes are the first joint named, and the look is measured from there on an upright body.
        let Some(first) = self.gaze.first() else {
            return;
        };
        let eyes = self.figure.bone(first.bone).joint;
        let place = self.travel.place + Vec3::Y * self.height.value;
        let aside: f32 = self.gaze.iter().map(|glance| glance.turned.at.y).sum();
        let wanted = look(intent.gaze, eyes, place, self.heading.value, aside);
        for glance in &mut self.gaze {
            glance.follow(wanted);
        }
    }

    fn show(&mut self, intent: &Intent) {
        let by = Easing::spring(SHOWING, STEP_SECONDS);
        for (name, weight) in self.figure.expressions.iter().zip(&mut self.weights) {
            let wanted = intent.expressions.iter().filter(|wanted| wanted.expression == *name);
            let goal: f32 = wanted.map(|wanted| wanted.weight).sum();
            *weight = weight.toward(goal.clamp(0.0, 1.0), by);
        }
        for habit in &mut self.habits {
            habit.step();
        }
    }

    /// How far short of straight its legs are kept, by how fast it goes or is to go.
    fn give(&mut self, wanted: Vec3) -> f32 {
        let square = self.travel.velocity.length_squared().max(wanted.length_squared());
        self.give = self.give.toward(GIVE * square / (square + GIVE_SQUARE), Easing::spring(GIVING, STEP_SECONDS));
        self.give.value.max(0.0)
    }

    /// Every bone's turn from rest: what it is given, and what is left over. A strand's is not known yet.
    fn turns(&mut self) -> Vec<Quat> {
        let by = Easing::spring(SETTLING, STEP_SECONDS);
        for left in self.left_over.iter_mut().filter(|left| **left != Drifting::REST) {
            *left = left.toward(Vec3::ZERO, by);
            let gone = left.at.length() < 1e-6 && left.rate.length() < 1e-6;
            if gone {
                *left = Drifting::REST;
            }
        }
        let given = self.given_turns();
        given.into_iter().zip(&self.left_over).map(|(turn, left)| with_left_over(turn, *left)).collect()
    }

    /// The turn from rest that its lean, its look, and its stride give each bone.
    #[must_use]
    pub fn given_turns(&self) -> Vec<Quat> {
        let mut turns: Vec<Quat> = self.figure.bones.iter().map(|_| Quat::IDENTITY).collect();
        for glance in &self.gaze {
            turns[usize::from(glance.bone.0)] = glance.turn();
        }
        for swaying in &self.sways {
            turns[usize::from(swaying.bone().0)] = swaying.turn();
        }
        let aside = facing(-self.heading.value) * self.lean.at;
        let center = usize::from(self.figure.center.0);
        let leaning = Quat::from_axis_angle(Vec3::Y.cross(aside), libm::atanf(aside.length()));
        turns[center] = leaning * turns[center];
        turns
    }

    /// Takes each foot in the air along with a leg that is at its longest. Its way goes on from there, and is not one that
    /// would whip it back once it is to go elsewhere.
    fn pull_feet(&mut self) {
        let stance = self.now.stance(&self.figure);
        for (index, (foot, leg)) in self.now.feet.iter_mut().zip(&self.figure.legs).enumerate() {
            if let Foot::Swinging(swing) = foot {
                let hip = self.figure.hip(leg, &stance) - Vec3::Y * stance.down_meters;
                *swing = swing.pulled(leg.drawn_in(hip, &stance.feet[index], stance.give));
            }
        }
    }

    /// Swings every strand on by a step, from where its parent was to where it is.
    fn swing<G: Ground>(&mut self, was: &[RigidPose], ground: &G) {
        let Self { figure, now, beads, .. } = self;
        let mut swung = Vec::with_capacity(beads.len());
        figure.moves(&now.stance(figure), |index, strand, parent| {
            let turn = strand.swing(&mut beads[index], figure.parent_of(strand.bone, was), parent, ground);
            swung.push((usize::from(strand.bone.0), turn));
            Swung::To(turn)
        });
        for (bone, turn) in swung {
            now.turns[bone] = turn;
        }
    }
}

/// Lifts each foot of `moment` that stands where its leg does not reach it, at `speed`.
pub fn let_go(figure: &Figure, moment: &mut Moment, speed: f32) {
    let stance = moment.stance(figure);
    for (index, leg) in figure.legs.iter().enumerate() {
        let is_held = stance.feet[index].is_held();
        let is_reached = figure.is_reached(index, &stance);
        if is_held && !is_reached {
            moment.feet[index] = lifted(&moment.feet[index], leg, speed);
        }
    }
}

/// The same turn of at most a half, in radians.
fn short_way(turn: f32) -> f32 {
    turn - TAU * libm::floorf((turn + PI) / TAU)
}

#[cfg(test)]
mod tests {
    use super::PI;
    use crate::Intent;
    use crate::ground::Plane;
    use crate::tests::figure::{going, rig_at, slope};
    use aethereal_math::Vec3;

    #[test]
    fn a_foot_in_the_air_goes_no_farther_than_its_leg_is_drawn() {
        // Catches a foot pulled along as by a straighter leg than the one that is drawn: it runs on ahead of what is seen,
        // and comes back through that when the mind changes. One goes up a slope and back down.
        let ground = slope(20.0, 0.0);
        let mut rig = rig_at(Vec3::ZERO, 0.0);
        rig.replant(&ground);
        let mut pulled = 0;
        for step in 0..480 {
            let speed = if step < 240 {
                3.0
            } else {
                -3.0
            };
            rig.step(&going(Vec3::Z * speed), &ground);
            let stance = rig.now.stance(&rig.figure);
            for (index, leg) in rig.figure.legs.iter().enumerate() {
                if rig.now.feet[index].print().is_none() {
                    let hip = rig.figure.hip(leg, &stance) - Vec3::Y * stance.down_meters;
                    let over = leg.drawn_in(hip, &stance.feet[index], stance.give).length();
                    assert!(over < 1e-5, "step {step}: leg {index} has yet to pull its foot in by {over}");
                    pulled += 1;
                }
            }
        }
        assert!(pulled > 100, "a foot was in the air for only {pulled} steps");
    }

    #[test]
    fn a_heading_never_winds_up() {
        // Catches whole turns kept in the heading, whose rounding grows until, after hours of circling, it turns by jerks,
        // and a character spun back as they are taken out.
        let mut rig = rig_at(Vec3::ZERO, 0.0);
        let mut turned = 0.0;
        for step in 0..3000_u16 {
            let (sine, cosine) = libm::sincosf(f32::from(step) * 0.012);
            let last = rig.now.facing * Vec3::Z;
            rig.step(&Intent { facing: Vec3::new(sine, 0.0, cosine), ..Intent::REST }, &Plane::level(0.0));
            assert!(rig.heading.value.abs() <= PI + 0.1, "step {step}: a heading of {}", rig.heading.value);
            let by = last.cross(rig.now.facing * Vec3::Z).y;
            assert!((-1e-6..0.1).contains(&by), "step {step}: it turned by {by}");
            turned += by;
        }
        assert!(turned > 30.0, "it turned by {turned} in all");
    }
}
