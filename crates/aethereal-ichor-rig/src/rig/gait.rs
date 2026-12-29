use super::ahead::Course;
use super::{Rig, facing, home};
use crate::easing::Easing;
use crate::figure::LegShape;
use crate::foot::{Aim, Foot, Plan, Print, Sole};
use crate::ground::Plane;
use crate::rig::step::{GOING, TURNING};
use crate::{Ground, STEP_SECONDS};
use aethereal_data::Plain;
use aethereal_math::Vec3;

/// How long a foot is in the air.
const SWING_SECONDS: f32 = 0.36;

/// The longest a foot stands while the character goes, and how far the body goes over it meanwhile, as a part of the
/// leg's length.
const MOST_STANDING_SECONDS: f32 = 0.62;
const STRIDE: f32 = 0.75;

/// How long a sole takes to come down and a heel to lift, each at the most, and each as a part of the time it stands.
const LANDING: (f32, f32) = (0.07, 0.25);
const ROLLING: (f32, f32) = (0.12, 0.4);

/// How far the toe is raised as the heel strikes at speed, in radians: 15 degrees.
const STRIKE: f32 = 0.261_799_4;

/// The part of a cycle after its time to roll in which a planted foot still does.
const WINDOW: f32 = 0.45;

/// How slowly a body goes that stands, in metres a second.
const SLOW: f32 = 0.05;

/// The farthest from beneath its hip a foot lands, as a part of the leg's length.
const MOST_AHEAD: f32 = 0.42;

/// How far from its place under the body, in metres, and how far turned from it, as the sine of half the angle, a foot
/// may stand.
const ASTRAY_METERS: f32 = 0.05;
const ASTRAY_TURN: f32 = 0.1;

/// How far from where the body faces as it lands a foot is turned, in radians.
const MOST_TOE: f32 = 0.6;

/// The part of the most a body is let down that a foot may ask as it lands, and how many times the place where it asks no
/// more is halved in on.
const MOST_ASKED: f32 = 0.8;
const HALVINGS: usize = 6;

/// How long a leg is to have some of its length left once its foot is off, in seconds: it still lengthens then, as the foot
/// has yet to gather speed, and is not to be stopped short.
const COASTING_SECONDS: f32 = 0.04;

/// When the feet step.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Gait {
    /// They do not.
    Standing,
    /// Each in its turn, `phase` of the way through a cycle.
    Going { phase: f32 },
}

/// How feet step at a speed.
#[derive(Clone, Copy)]
pub struct Cadence {
    standing_seconds: f32,
    pub landing_seconds: f32,
    pub rolling_seconds: f32,
    /// The toe's rise as the heel strikes, in radians.
    pub strike: f32,
    lift_meters: f32,
}

impl Cadence {
    pub fn of(leg: &LegShape, speed: f32) -> Self {
        let standing_seconds = (STRIDE * leg.length()).min(MOST_STANDING_SECONDS * speed) / speed.max(1e-3);
        let standing_seconds = if speed > SLOW {
            standing_seconds
        } else {
            MOST_STANDING_SECONDS
        };
        let square = speed * speed;
        Self {
            standing_seconds,
            landing_seconds: LANDING.0.min(LANDING.1 * standing_seconds),
            rolling_seconds: ROLLING.0.min(ROLLING.1 * standing_seconds),
            strike: STRIKE * square / (square + 1.0),
            lift_meters: leg.length() * (0.07 + 0.02 * speed.min(4.0)),
        }
    }

    fn cycle_seconds(&self) -> f32 {
        self.standing_seconds + SWING_SECONDS
    }

    /// The part of its cycle at which a foot begins to roll, counted from when it lands.
    fn rolls_at(&self) -> f32 {
        (self.standing_seconds - self.rolling_seconds) / self.cycle_seconds()
    }
}

impl Rig {
    /// Moves every foot on by a step. The body has moved, and the feet are as they were.
    pub fn step_feet<G: Ground>(&mut self, course: &Course, ground: &G) {
        let speed = self.travel.velocity.length();
        self.keep_time(self.is_going(course), speed);

        for index in 0..self.figure.legs.len() {
            let leg = self.figure.legs[index];
            let cadence = Cadence::of(&leg, speed);
            let mut foot = self.now.feet[index];

            if let Foot::Planted { print } = foot {
                let due = self.rolls_in(index, course, &cadence) <= 0.0;
                let left_behind = self.is_left_behind(index, course, &cadence, &print);
                if due || left_behind {
                    foot = Foot::Rolling { print, seconds: 0.0, of_seconds: cadence.rolling_seconds };
                }
            }
            if let Foot::Swinging(swing) = &mut foot {
                let is_lost =
                    swing.settled().is_some_and(|print| self.is_lost(index, course, &cadence, print, swing.left()));
                if is_lost {
                    *swing = swing.again(SWING_SECONDS, cadence.lift_meters);
                }
                if swing.settled().is_none() {
                    swing.aim = self.aim(index, course, swing.left(), ground);
                }
            }

            foot = foot.step(&leg.sole, cadence.landing_seconds, cadence.strike);
            if foot.is_off() {
                foot = lifted(&foot, &leg, speed);
            }
            self.now.feet[index] = foot;
        }
    }

    fn is_going(&self, course: &Course) -> bool {
        self.travel.velocity.length() > SLOW || course.velocity.length() > SLOW
    }

    /// What a foot will do as things are.
    #[must_use]
    pub fn plan(&self, leg: usize, course: &Course, cadence: &Cadence) -> Plan {
        let rolls_in = match &self.now.feet[leg] {
            Foot::Swinging(swing) => swing.left() + cadence.standing_seconds - cadence.rolling_seconds,
            Foot::Planted { .. } | Foot::Rolling { .. } | Foot::Landing { .. } => self.rolls_in(leg, course, cadence),
        };
        Plan {
            rolls_in,
            rolling_seconds: cadence.rolling_seconds,
            landing_seconds: cadence.landing_seconds,
            strike: cadence.strike,
        }
    }

    /// Whether a planted foot is to lift its heel now, whatever the time: were it to begin a step later, the body could not
    /// be counted on to come down for it until it is off, and a little longer.
    fn is_left_behind(&self, index: usize, course: &Course, cadence: &Cadence, print: &Print) -> bool {
        let off = cadence.rolling_seconds + COASTING_SECONDS;
        [(print.sole, 0.0), (print.rolling(1.0), off)].into_iter().any(|(sole, seconds)| {
            let need = self.need_ahead(index, course, &sole, seconds + STEP_SECONDS);
            !self.can_be_down(need, seconds + STEP_SECONDS * 2.0)
        })
    }

    /// Whether a foot that is to come down on `print` in `left` seconds is to be given another place: the body could not be
    /// counted on to come down for it until its sole is down and it has rolled off again, however soon it is to go.
    fn is_lost(&self, index: usize, course: &Course, cadence: &Cadence, print: &Print, left: f32) -> bool {
        let off = left + cadence.landing_seconds + cadence.rolling_seconds;
        !self.can_be_down(self.need_ahead(index, course, &print.rolling(1.0), off), off + STEP_SECONDS)
    }

    /// Runs the clock the feet step by, which stands while they do.
    fn keep_time(&mut self, is_going: bool, speed: f32) {
        let Some(first) = self.figure.legs.first() else {
            return;
        };
        let cadence = Cadence::of(first, speed);
        let astray = (0..self.now.feet.len()).any(|leg| self.is_astray(leg));
        let planted = self.now.feet.iter().all(|foot| matches!(foot, Foot::Planted { .. }));
        self.gait = match self.gait {
            Gait::Standing if is_going || astray => {
                Gait::Going { phase: turned_back(cadence.rolls_at() - beat(self.leading())) }
            }
            Gait::Going { .. } if planted && !is_going && !astray => Gait::Standing,
            Gait::Going { phase } => Gait::Going { phase: turned_back(phase + STEP_SECONDS / cadence.cycle_seconds()) },
            Gait::Standing => Gait::Standing,
        };
    }

    /// How long until it is the turn of this leg, which stands, to lift its heel: 0 from then on.
    fn rolls_in(&self, leg: usize, course: &Course, cadence: &Cadence) -> f32 {
        let steps = self.is_going(course) || self.is_astray(leg);
        match self.gait {
            Gait::Going { phase } if steps => {
                let late = turned_back(phase + beat(leg)) - cadence.rolls_at();
                if (0.0..WINDOW).contains(&late) {
                    0.0
                } else {
                    turned_back(-late) * cadence.cycle_seconds()
                }
            }
            Gait::Standing | Gait::Going { .. } => f32::INFINITY,
        }
    }

    /// The leg that steps first: the one that will soon be farthest from its place.
    fn leading(&self) -> usize {
        let place =
            self.travel.place + (self.travel.velocity + self.travel.acceleration * SWING_SECONDS) * SWING_SECONDS;
        let mut leading = (0, 0.0);
        for (index, (foot, leg)) in self.now.feet.iter().zip(&self.figure.legs).enumerate() {
            if let Some(print) = foot.print() {
                let away = level(home(leg.sole.ball, place, self.heading.value) - print.ball).length();
                // Two legs as far, all but a rounding, begin with the first on every host.
                if away > leading.1 + 1e-4 {
                    leading = (index, away);
                }
            }
        }
        leading.0
    }

    /// Whether a foot stands away from its place under the body, or turned from it.
    fn is_astray(&self, index: usize) -> bool {
        let leg = &self.figure.legs[index];
        self.now.feet[index].print().is_some_and(|print| {
            let turned = (facing(self.heading.value) * leg.sole.ahead - print.heading).length() * 0.5;
            self.away(leg, print) > ASTRAY_METERS || turned > ASTRAY_TURN
        })
    }

    /// How far a foot stands from its place under the body, seen from above.
    fn away(&self, leg: &LegShape, print: &Print) -> f32 {
        level(home(leg.sole.ball, self.travel.place, self.heading.value) - print.ball).length()
    }

    /// Where a foot that lands in `left` seconds is to stand: under where its hip will be halfway through its standing, or
    /// as near to that as its leg will reach as it lands.
    ///
    /// Where the body will be is worked out from its own spring, so the place does not move while nothing new is wanted.
    fn aim<G: Ground>(&self, index: usize, course: &Course, left: f32, ground: &G) -> Aim {
        let leg = &self.figure.legs[index];
        let landing = self.travel.after(course.velocity, GOING, left);
        let half = Cadence::of(leg, landing.velocity.length()).standing_seconds * 0.5;
        let place = landing.after(course.velocity, GOING, half).place + Vec3::Y * self.height.value;
        // It is set down turned the way the body is to go on, as far as an ankle lets it, though that be held back now.
        let faces = |goal: f32, seconds: f32| self.heading.toward(goal, Easing::spring(TURNING, seconds)).value;
        let lands = faces(course.heading, left);
        let heading = faces(course.facing, left + half).clamp(lands - MOST_TOE, lands + MOST_TOE);

        let beneath = home(leg.sole.ball, landing.place + Vec3::Y * self.height.value, heading);
        let off = level(home(leg.sole.ball, place, heading) - beneath);
        let most = MOST_AHEAD * leg.length();
        let ahead = facing(heading) * leg.sole.ahead;
        let print = |part: f32| Print::on(ground, &leg.sole, beneath + off * part, ahead);
        let is_near = |print: &Print| {
            self.need_ahead(index, course, &print.sole, left) <= MOST_ASKED * self.figure.most_let_down()
        };
        let mut far = most / off.length().max(most);
        let Some(farthest) = print(far) else {
            let hanging = Print::on(&Plane::level(place.y), &leg.sole, beneath + off * far, ahead);
            return hanging.map_or(Aim::Unset, Aim::Air);
        };
        if is_near(&farthest) {
            return Aim::Ground(farthest);
        }

        let mut near = 0.0;
        for _ in 0..HALVINGS {
            let middle = (near + far) * 0.5;
            let nearer = print(middle).filter(is_near);
            if nearer.is_some() {
                near = middle;
            } else {
                far = middle;
            }
        }
        Aim::Ground(print(near).unwrap_or(farthest))
    }
}

/// `foot` leaving the ground, at `speed`.
pub fn lifted(foot: &Foot, leg: &LegShape, speed: f32) -> Foot {
    Foot::lifted(foot.sole(&leg.sole), SWING_SECONDS, Cadence::of(leg, speed).lift_meters)
}

/// A foot in the air from `sole`, of a body that stands.
pub fn lifted_from(sole: Sole, leg: &LegShape) -> Foot {
    Foot::lifted(sole, SWING_SECONDS, Cadence::of(leg, 0.0).lift_meters)
}

/// The part of a cycle by which a leg steps before the first: legs step by turns, and those of the next pair crosswise.
fn beat(leg: usize) -> f32 {
    if (leg + leg / 2).is_multiple_of(2) {
        0.0
    } else {
        0.5
    }
}

/// `phase` in its first turn.
fn turned_back(phase: f32) -> f32 {
    phase - libm::floorf(phase)
}

fn level(offset: Vec3) -> Vec3 {
    Vec3::new(offset.x, 0.0, offset.z)
}
