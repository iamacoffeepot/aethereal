use super::Rig;
use super::ahead::Course;
use crate::easing::{Easing, Travel};
use crate::{Footing, STEP_SECONDS};
use aethereal_math::Vec3;

/// How strongly the body is drawn to the ground's height, and to how far it crouches, in radians a second.
pub const CLIMBING: f32 = 12.0;
const SINKING: f32 = 10.0;

/// How far a body crouches as it runs, as a part of its legs' length, and the square of the speed at which it is halfway
/// there.
const CROUCH: f32 = 0.06;
const CROUCH_SQUARE: f32 = 4.0;

/// The most the legs speed the body up or down, in metres a second squared.
const MOST_HEAVE: f32 = 60.0;

/// The fastest push upward that its legs hold, in metres a second: one faster dies away sooner than they could slow it, and
/// they would pull it down.
pub const MOST_HOLD: f32 = MOST_HEAVE / (2.0 * CLIMBING);

/// How fast the body can be counted on to come down for a foot, in metres a second squared: one that needs more is to go.
const COUNTED_ON: f32 = 30.0;

impl Rig {
    /// Eases its height to the ground beneath it, which rises and falls as it goes over it, from `last` to where it is.
    pub fn climb(&mut self, last: &Travel) {
        let by = Easing::spring(CLIMBING, STEP_SECONDS);
        let Some((ground, slope)) = self.ground_beneath() else {
            self.height = self.height.toward(self.height.value, by);
            return;
        };
        if self.figure.legs.is_empty() {
            return;
        }

        // The ground's own rise is taken out, so that on an even slope the body keeps to it and does not trail behind.
        self.height.rate -= slope.dot(last.velocity);
        self.height = self.height.toward(ground, by);
        self.height.rate += slope.dot(self.travel.velocity);
        self.height.value += slope.dot(self.travel.place - last.place);
    }

    /// The height of the ground beneath the body, and how much it rises for each metre along `X` and `Z`.
    #[must_use]
    pub fn ground_beneath(&self) -> Option<(f32, Vec3)> {
        match self.now.floor {
            Footing::On { height_meters, normal } => {
                Some((height_meters, Vec3::new(-normal.x, 0.0, -normal.z) / normal.y))
            }
            Footing::Air => None,
        }
    }

    /// Comes down as its legs will need it to, and otherwise eases to its crouch.
    pub fn sink(&mut self, course: &Course) {
        let most = self.figure.most_let_down();
        let down = self.down;
        let mut heave = SINKING * (SINKING * (self.running_crouch() - down.value) - 2.0 * down.rate);
        for leg in 0..self.figure.legs.len() {
            self.needs_ahead(leg, course, |need| {
                // A foot that asks for more is to go, and what it asks is not begun.
                if need.down_meters <= most {
                    heave = heave.max(need.heave(down));
                }
            });
        }
        // Whatever takes it down, it can still stop at the lowest it goes, with half of what its legs have in hand.
        let fastest = libm::sqrtf(MOST_HEAVE * (most - down.value).max(0.0));
        let held = heave.min((fastest - down.rate) / STEP_SECONDS).clamp(-MOST_HEAVE, MOST_HEAVE);
        self.down.value += (self.down.rate + held * STEP_SECONDS * 0.5) * STEP_SECONDS;
        self.down.rate += held * STEP_SECONDS;
        self.now.down_meters = self.down.value;
    }

    /// Whether the body can be counted on to be `down_meters` down in `seconds` from the step before.
    #[must_use]
    pub fn can_be_down(&self, down_meters: f32, seconds: f32) -> bool {
        let soonest = self.down.value + (self.down.rate + COUNTED_ON * seconds * 0.5) * seconds;
        down_meters <= soonest.min(self.figure.most_let_down())
    }

    /// How far it crouches as it runs.
    fn running_crouch(&self) -> f32 {
        let square = self.travel.velocity.length_squared();
        CROUCH * self.figure.longest_leg() * square / (square + CROUCH_SQUARE)
    }
}
