use aethereal_data::Plain;
use aethereal_math::Vec3;
use core::f32::consts::TAU;

/// The most bodies whose wakes stir the air at once, those that go fastest.
pub const MOST_WAKES: usize = 8;

/// How many waves a gust is made of.
pub const GUST_WAVES: usize = 4;

/// How far from the line of a wake the air is still moved, in metres.
pub const WAKE_REACH_METERS: f32 = 0.9;

/// How long the air takes to take up most of a new wind, and to come to rest behind whoever passed, in seconds.
const WIND_LAG_SECONDS: f32 = 1.0;
const WAKE_LAG_SECONDS: f32 = 0.35;

/// A body slower than this stirs nothing, in metres a second: whoever stands still breathes and shifts her weight.
const STANDS: f32 = 0.15;

/// The fastest a wake blows, in metres a second.
const FASTEST: f32 = 8.0;

/// The fastest a wind may be, in metres a second: a hurricane's.
const FASTEST_WIND: f32 = 40.0;

/// The waves of a gust: how many radians each turns through over a metre of `x` and of `z`, how many in a second in air
/// that is still, and its share of the whole. They are 9.0, 4.4, 2.3, and 1.3 metres long, and go different ways, so
/// that no row of crests is seen in a meadow. The shares make one.
const WAVES: [([f32; 2], f32, f32); GUST_WAVES] =
    [([0.62, 0.32], 0.35, 0.42), ([-0.55, 1.32], 0.60, 0.28), ([2.40, -1.31], 0.95, 0.19), ([3.05, 3.74], 1.40, 0.11)];

/// The wind a place has: how it blows, and how gustily.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Wind {
    /// Which way it blows and how fast, in metres a second, at most 40.
    pub velocity: Vec3,
    /// How far a gust departs from that, as a part of it from 0 to 1. At 1 the air all but stops in a lull.
    pub gusts: f32,
}

impl Wind {
    /// No wind at all.
    pub const STILL: Self = Self { velocity: Vec3::ZERO, gusts: 0.0 };

    /// Whether it is no faster than it may be, and its gusts a part. No number that is not finite is either.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        self.velocity.length() <= FASTEST_WIND && (0.0..=1.0).contains(&self.gusts)
    }
}

/// One wave of a gust as it stands, by which the air at a place is worked out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wave {
    /// How many radians it turns through over a metre of `x`, and of `z`.
    pub turns: [f32; 2],
    /// How far it has gone, in radians.
    pub phase: f32,
    /// Its share of the gust.
    pub share: f32,
}

/// The moving air of a world: one field, which grass in a shader and whatever swings in a rig read alike. The shaders'
/// `air` works out the same sum as [`Air::at`].
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Air {
    wind: Wind,
    phases: [f32; GUST_WAVES],
}

impl Air {
    /// Air that nothing has moved yet.
    pub const STILL: Self = Self { wind: Wind::STILL, phases: [0.0; GUST_WAVES] };

    /// Moves it on by `nanos`, in which its wind eases toward `toward`.
    ///
    /// The wind carries its gusts along: each wave goes on by how far the wind went across it. So a wind that turns
    /// about turns where they go, and never makes the gust at a place jump.
    #[expect(clippy::cast_precision_loss, reason = "a frame's time")]
    pub fn pass(&mut self, nanos: u64, toward: Wind) {
        let seconds = nanos as f32 / 1.0e9;
        let left = libm::expf(-seconds / WIND_LAG_SECONDS);
        let was = self.wind;
        self.wind = Wind {
            velocity: toward.velocity + (was.velocity - toward.velocity) * left,
            gusts: toward.gusts + (was.gusts - toward.gusts) * left,
        };
        // How far the wind went while it eased.
        let gone = toward.velocity * seconds + (was.velocity - toward.velocity) * (WIND_LAG_SECONDS * (1.0 - left));
        for (phase, ([over_x, over_z], rate, _)) in self.phases.iter_mut().zip(WAVES) {
            let on = over_x * gone.x + over_z * gone.z;
            *phase = libm::fmodf(*phase + rate * seconds + on, TAU);
        }
    }

    /// The wind as it blows now, without its gusts.
    #[must_use]
    pub const fn wind(&self) -> Wind {
        self.wind
    }

    /// The waves its gusts are made of.
    #[must_use]
    pub fn waves(&self) -> [Wave; GUST_WAVES] {
        let mut place = 0;
        WAVES.map(|(turns, _, share)| {
            let phase = self.phases[place];
            place += 1;
            Wave { turns, phase, share }
        })
    }

    /// How the air moves at `place`, stirred by `wakes`, in metres a second.
    pub fn at(&self, place: Vec3, wakes: &[Wake]) -> Vec3 {
        let Wind { velocity, gusts } = self.wind;
        let (mut along, mut aside) = (0.0, 0.0);
        for Wave { turns: [over_x, over_z], phase, share } in self.waves() {
            let angle = over_x * place.x + over_z * place.z - phase;
            along += share * libm::sinf(angle);
            aside += share * libm::cosf(angle);
        }
        let across = Vec3::new(-velocity.z, 0.0, velocity.x);
        let blown = velocity * (1.0 + gusts * along) + across * (0.5 * gusts * aside);
        wakes.iter().fold(blown, |sum, wake| sum + wake.at(place))
    }
}

/// The air that a body drags along and pushes aside: about the line from where it is back to where it lately was.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Wake {
    /// Where the body is.
    pub head: Vec3,
    /// What follows it, and catches up once it stops.
    pub tail: Vec3,
}

impl Wake {
    /// Of a body that has not moved.
    #[must_use]
    pub const fn new(at: Vec3) -> Self {
        Self { head: at, tail: at }
    }

    /// Moves it on by `nanos`, in which the body came to `to`.
    #[expect(clippy::cast_precision_loss, reason = "a frame's time")]
    pub fn follow(&mut self, nanos: u64, to: Vec3) {
        if nanos == 0 {
            return;
        }
        let part = nanos as f32 / 1.0e9 / WAKE_LAG_SECONDS;
        let left = libm::expf(-part);
        // A body that goes evenly from its last place: the tail is as far behind it as it goes in the lag.
        let pace = (to - self.head) / part;
        let behind = pace + (self.head - self.tail - pace) * left;
        let length = behind.length();
        let farthest = FASTEST * WAKE_LAG_SECONDS;
        let held = if length > farthest {
            behind * (farthest / length)
        } else {
            behind
        };
        *self = Self { head: to, tail: to - held };
    }

    /// How fast the air close behind the body goes: as the body lately did, and not at all once it is all but still.
    pub fn velocity(&self) -> Vec3 {
        let went = (self.head - self.tail) / WAKE_LAG_SECONDS;
        let speed = went.length();
        went * ((speed - STANDS).max(0.0) / speed.max(STANDS))
    }

    /// How it moves the air at `place`: along with the body, and away from its line. How high the place is does not
    /// matter, as a body is taller than what it stirs.
    fn at(&self, place: Vec3) -> Vec3 {
        let level = |along: Vec3| Vec3::new(along.x, 0.0, along.z);
        let (line, from) = (level(self.head - self.tail), level(place - self.tail));
        let part = (from.dot(line) / line.dot(line).max(1.0e-6)).clamp(0.0, 1.0);
        let out = (from - line * part) / WAKE_REACH_METERS;
        let near = (1.0 - out.dot(out)).max(0.0);
        let velocity = self.velocity();
        (velocity * 0.7 + out * (velocity.length() * 1.4)) * (near * near * (0.2 + 0.8 * part))
    }
}
