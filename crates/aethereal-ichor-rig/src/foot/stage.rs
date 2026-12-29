use super::sole::SoleRates;
use super::{Print, Sole, SoleShape};
use crate::STEP_SECONDS;
use crate::easing::{Easing, smooth};
use crate::{Footing, Ground};
use aethereal_data::Plain;
use aethereal_math::Vec3;

/// The part of a swing after which the foot's place on the ground is settled.
const SETTLED_AT: f32 = 0.7;

/// What a foot is doing.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Foot {
    /// It stands on all of its sole.
    Planted { print: Print },
    /// Its heel lifts over its ball, and its forefoot stands.
    Rolling { print: Print, seconds: f32, of_seconds: f32 },
    /// It is in the air.
    Swinging(Swing),
    /// Its heel stands, and its sole comes down.
    Landing { print: Print, pitch: f32, seconds: f32, of_seconds: f32 },
}

/// A foot in the air, on its way to a place.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Swing {
    /// The foot, without its lift.
    path: Sole,
    rates: SoleRates,
    seconds: f32,
    of_seconds: f32,
    /// How high it is lifted at the middle of its way, in metres.
    lift_meters: f32,
    pub aim: Aim,
}

/// How a leg is drawn to its foot, each from 0 to 1.
#[derive(Debug, Clone, Copy)]
pub struct Tether {
    /// How far it may straighten: as far as it does on the ground at 1, and less in the middle of a swing.
    pub straight: f32,
    /// How softly it is stopped there: most as it leaves the ground, when it still lengthens fast, and least as it lands,
    /// when it is to be drawn as it will stand.
    pub soft: f32,
}

impl Tether {
    pub fn mixed(self, to: Self, amount: f32) -> Self {
        Self {
            straight: self.straight + (to.straight - self.straight) * amount,
            soft: self.soft + (to.soft - self.soft) * amount,
        }
    }
}

/// Where a foot in the air is going.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub enum Aim {
    /// Nowhere yet.
    Unset,
    /// Onto the ground.
    Ground(Print),
    /// Where the ground would be: there is none, and it does not land.
    Air(Print),
}

/// What a foot will do for as long as nothing else is wanted of it, by the time.
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    /// How long until it lifts its heel, if it stands or is to land.
    pub rolls_in: f32,
    pub rolling_seconds: f32,
    pub landing_seconds: f32,
    /// The toe's rise as the heel strikes, in radians.
    pub strike: f32,
}

impl Foot {
    /// A foot leaving the ground, or wherever it is.
    pub fn lifted(sole: Sole, of_seconds: f32, lift_meters: f32) -> Self {
        Self::Swinging(Swing {
            path: sole,
            rates: SoleRates::STILL,
            seconds: 0.0,
            of_seconds,
            lift_meters,
            aim: Aim::Unset,
        })
    }

    /// Where the foot is.
    pub fn sole(&self, shape: &SoleShape) -> Sole {
        match self {
            Self::Planted { print } => print.sole,
            Self::Rolling { print, seconds, of_seconds } => print.rolling(seconds / of_seconds),
            Self::Swinging(swing) => swing.path.moved(Vec3::Y * swing.lift()),
            Self::Landing { print, pitch, seconds, of_seconds } => {
                print.struck(shape, pitch * (1.0 - smooth(seconds / of_seconds)))
            }
        }
    }

    /// How much of the foot stands, from 0 in the air to 1.
    pub fn load(&self) -> f32 {
        match self {
            Self::Planted { .. } => 1.0,
            Self::Rolling { seconds, of_seconds, .. } => 1.0 - seconds / of_seconds,
            Self::Swinging(_) => 0.0,
            Self::Landing { seconds, of_seconds, .. } => seconds / of_seconds,
        }
    }

    /// How its leg is drawn.
    pub fn tether(&self) -> Tether {
        match self {
            Self::Planted { .. } | Self::Landing { .. } => Tether { straight: 1.0, soft: 0.0 },
            Self::Rolling { .. } => Tether { straight: 1.0, soft: 1.0 },
            Self::Swinging(swing) => {
                let part = swing.seconds / swing.of_seconds;
                let lands = smooth((part - 0.5) * 2.0);
                Tether { straight: 1.0 - smooth(part * 2.5) + lands, soft: 1.0 - lands }
            }
        }
    }

    /// The print of a foot that stands on any of its sole.
    pub fn print(&self) -> Option<&Print> {
        match self {
            Self::Planted { print } | Self::Rolling { print, .. } | Self::Landing { print, .. } => Some(print),
            Self::Swinging(_) => None,
        }
    }

    /// The print that a foot in the air is to come down on, once that is settled.
    pub fn settled(&self) -> Option<&Print> {
        match self {
            Self::Swinging(swing) => swing.settled(),
            Self::Planted { .. } | Self::Rolling { .. } | Self::Landing { .. } => None,
        }
    }

    /// From when until when it is on the ground by `plan`, from now on.
    pub fn stands(&self, plan: &Plan) -> (f32, f32) {
        let off = plan.rolls_in + plan.rolling_seconds;
        match self {
            Self::Planted { .. } | Self::Landing { .. } => (0.0, off),
            Self::Rolling { seconds, of_seconds, .. } => (0.0, of_seconds - seconds),
            Self::Swinging(swing) => match swing.aim {
                Aim::Ground(_) => (swing.left(), off),
                Aim::Unset | Aim::Air(_) => (0.0, 0.0),
            },
        }
    }

    /// Where it will be on the ground in `ahead` seconds by `plan`, or `None` if it will be in the air.
    pub fn sole_ahead(&self, shape: &SoleShape, plan: &Plan, ahead: f32) -> Option<Sole> {
        let (from, until) = self.stands(plan);
        let is_down = (from..until).contains(&ahead);
        if !is_down {
            return None;
        }

        let rolled = |print: &Print| print.rolling((ahead - plan.rolls_in) / plan.rolling_seconds);
        let landed = |print: &Print, pitch: f32, part: f32| {
            if part < 1.0 {
                print.struck(shape, pitch * (1.0 - smooth(part)))
            } else {
                rolled(print)
            }
        };
        match self {
            Self::Planted { print } => Some(rolled(print)),
            Self::Rolling { print, seconds, of_seconds } => Some(print.rolling((seconds + ahead) / of_seconds)),
            Self::Landing { print, pitch, seconds, of_seconds } => {
                Some(landed(print, *pitch, (seconds + ahead) / of_seconds))
            }
            Self::Swinging(swing) => match swing.aim {
                Aim::Ground(print) => Some(landed(&print, plan.strike, (ahead - from) / plan.landing_seconds)),
                Aim::Unset | Aim::Air(_) => None,
            },
        }
    }

    /// This foot, standing on `print` in place of its own.
    pub fn onto(self, print: Print) -> Self {
        match self {
            Self::Planted { .. } => Self::Planted { print },
            Self::Rolling { seconds, of_seconds, .. } => Self::Rolling { print, seconds, of_seconds },
            Self::Landing { pitch, seconds, of_seconds, .. } => Self::Landing { print, pitch, seconds, of_seconds },
            Self::Swinging(_) => self,
        }
    }

    /// Goes on by a step. One that stands stays, and one whose heel strikes now is given `landing_seconds` to come down in
    /// from `pitch`.
    pub fn step(self, shape: &SoleShape, landing_seconds: f32, pitch: f32) -> Self {
        match self {
            Self::Planted { .. } => self,
            Self::Rolling { print, seconds, of_seconds } => {
                Self::Rolling { print, seconds: seconds + STEP_SECONDS, of_seconds }
            }
            Self::Landing { print, seconds, of_seconds, .. } if seconds + STEP_SECONDS >= of_seconds => {
                Self::Planted { print }
            }
            Self::Landing { print, pitch, seconds, of_seconds } => {
                Self::Landing { print, pitch, seconds: seconds + STEP_SECONDS, of_seconds }
            }
            Self::Swinging(swing) => swing.step(shape, landing_seconds, pitch),
        }
    }

    /// Whether it has pushed off, and is to leave the ground.
    pub fn is_off(&self) -> bool {
        match self {
            Self::Rolling { seconds, of_seconds, .. } => seconds >= of_seconds,
            Self::Planted { .. } | Self::Swinging(_) | Self::Landing { .. } => false,
        }
    }
}

impl Swing {
    /// How long until it lands.
    pub fn left(&self) -> f32 {
        self.of_seconds - self.seconds
    }

    /// Its place on the ground, once that no longer changes.
    pub fn settled(&self) -> Option<&Print> {
        match &self.aim {
            Aim::Ground(print) if self.seconds >= self.of_seconds * SETTLED_AT => Some(print),
            Aim::Ground(_) | Aim::Unset | Aim::Air(_) => None,
        }
    }

    /// Going on from where it is, as fast as it goes, as if it had just left the ground: its place has yet to be found.
    pub fn again(self, of_seconds: f32, lift_meters: f32) -> Self {
        let rising = (self.lift_at(self.seconds + STEP_SECONDS) - self.lift()) / STEP_SECONDS;
        Self {
            path: self.path.moved(Vec3::Y * self.lift()),
            rates: self.rates.pushed(Vec3::Y * rising),
            seconds: 0.0,
            of_seconds,
            lift_meters,
            aim: Aim::Unset,
        }
    }

    /// Moved by `offset`, and lifted so that neither end of its sole is beneath the ground.
    pub fn cleared<G: Ground>(mut self, ground: &G, shape: &SoleShape, offset: Vec3) -> Self {
        self.path = self.path.moved(offset);
        let sole = self.path.moved(Vec3::Y * self.lift());
        let ends = [sole.rear(shape).apply(shape.heel), sole.fore(shape).apply(shape.toe)];
        let deepest = ends.into_iter().fold(0.0_f32, |deepest, end| match ground.under(end) {
            Footing::On { height_meters, .. } => deepest.max(height_meters - end.y),
            Footing::Air => deepest,
        });
        self.path = self.path.moved(Vec3::Y * deepest);
        self
    }

    /// Pulled along by its leg, by `offset`.
    pub fn pulled(self, offset: Vec3) -> Self {
        Self { path: self.path.moved(offset), ..self }
    }

    /// The height of its lift now, which begins and ends with no rate.
    fn lift(&self) -> f32 {
        self.lift_at(self.seconds)
    }

    fn lift_at(&self, seconds: f32) -> f32 {
        let part = (seconds / self.of_seconds).clamp(0.0, 1.0);
        let way = part * (1.0 - part);
        self.lift_meters * 16.0 * way * way
    }

    fn step(mut self, shape: &SoleShape, landing_seconds: f32, pitch: f32) -> Foot {
        let print = match self.aim {
            Aim::Unset => return Foot::Swinging(self),
            Aim::Ground(print) | Aim::Air(print) => print,
        };
        let goal = print.struck(shape, pitch);
        (self.path, self.rates) = self.rates.toward(self.path, &goal, Easing::arrival(self.left(), STEP_SECONDS));

        // Over nothing it waits, its foot hanging, for ground to come.
        let seconds = self.seconds + STEP_SECONDS;
        match self.aim {
            Aim::Air(_) => self.seconds = seconds.min(self.of_seconds * SETTLED_AT),
            Aim::Ground(_) | Aim::Unset => self.seconds = seconds,
        }
        if self.seconds < self.of_seconds {
            Foot::Swinging(self)
        } else {
            Foot::Landing { print, pitch, seconds: 0.0, of_seconds: landing_seconds }
        }
    }
}
