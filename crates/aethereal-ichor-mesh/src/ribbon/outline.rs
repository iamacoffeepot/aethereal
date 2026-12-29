use aethereal_ichor_sdf::Section;
use aethereal_math::Vec2;
use core::f32::consts::TAU;

/// The fewest points a tube has round it, and the fewest for each of its ridges.
const LEAST_ROUND: u16 = 8;
const LEAST_RIDGE: u16 = 6;

/// The most points a tube has round it for its size. Its ridges may ask for more.
const MOST_ROUND: f32 = 256.0;

/// How far along a sheet to each side the broad form beneath a point is read, in metres.
const MASS_METERS: f32 = 0.016;

/// A section as points in its plane, `X` to the side and `Y` outward, at a scale of 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    /// Counter-clockwise when closed, and as they were given when open.
    pub points: Vec<Point>,
    /// Whether the last point is joined to the first.
    pub closed: bool,
}

/// One point of an outline, whose directions are of length one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub at: Vec2,
    pub normal: Vec2,
    /// Which way the broad form beneath faces: a lock with no ridges, and a sheet with its folds smoothed.
    pub mass: Vec2,
    /// How far out the surface stands there, along its own normal.
    pub stands: f32,
    pub crest: f32,
    pub crevice: f32,
    /// How far it is from one edge to the other, from 0 to 1.
    pub across: f32,
}

impl Outline {
    /// The outline of `section`, which its form has checked, its points about `cell` metres apart.
    pub fn of(section: &Section, cell: f32) -> Self {
        match section {
            Section::Lock { half_width_meters, half_thickness_meters, ridges, ridge_depth } => {
                Self::lock(Vec2::new(*half_width_meters, *half_thickness_meters), *ridges, *ridge_depth, cell)
            }
            Section::Sheet { profile_meters } => Self::sheet(profile_meters),
        }
    }

    /// Each point and the one it is joined to.
    pub fn sides(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let count = self.points.len();
        let sides = if self.closed {
            count
        } else {
            count - 1
        };
        (0..sides).map(move |point| (point, (point + 1) % count))
    }

    fn lock(halves: Vec2, ridges: u8, depth: f32, cell: f32) -> Self {
        let round = TAU * libm::sqrtf(halves.length_squared() * 0.5);
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to 256")]
        let wanted = (libm::ceilf(round / cell).min(MOST_ROUND) as u16).max(LEAST_ROUND);
        let ridges = u16::from(ridges);
        // An even number for each ridge, so that a point stands on every crest and in every groove.
        let count = if ridges == 0 {
            wanted
        } else {
            ridges * wanted.div_ceil(ridges).max(LEAST_RIDGE).next_multiple_of(2)
        };

        let point = |number: u16| {
            let turn = TAU * f32::from(number) / f32::from(count);
            let (sine, cosine) = (libm::sinf(turn), libm::cosf(turn));
            let wave = turn * f32::from(ridges);
            let sunk = depth * 0.5 * (1.0 - libm::cosf(wave));
            let sinks = depth * 0.5 * libm::sinf(wave) * f32::from(ridges);

            let smooth = Vec2::new(halves.x * cosine, halves.y * sine);
            let onward = Vec2::new(-halves.x * sine, halves.y * cosine) * (1.0 - sunk) - smooth * sinks;
            let mass = Vec2::new(halves.y * cosine, halves.x * sine).normalize();
            // At the bottom of a groove that reaches the middle the outline stands still.
            let normal = if onward.length() > 0.0 {
                Vec2::new(onward.y, -onward.x).normalize()
            } else {
                mass
            };
            let at = smooth * (1.0 - sunk);
            // By the turn and not by where a groove has drawn it to, so that a strand keeps its place.
            let across = 0.5 + 0.5 * cosine;
            Point { at, normal, mass, stands: at.dot(normal), crest: depth - sunk, crevice: sunk, across }
        };
        Self { points: (0..count).map(point).collect(), closed: true }
    }

    fn sheet(profile: &[Vec2]) -> Self {
        // The front of each side, and at each point the mean of the two beside it, or one where they are opposite.
        let fronts: Vec<Vec2> = profile
            .windows(2)
            .map(|side| (side[1] - side[0]).normalize())
            .map(|onward| Vec2::new(-onward.y, onward.x))
            .collect();
        let last = fronts.len() - 1;
        let last_point = profile.len() - 1;
        let normals: Vec<Vec2> = (0..profile.len())
            .map(|point| {
                let (before, after) = (fronts[point.max(1) - 1], fronts[point.min(last)]);
                let both = before + after;
                if both.length() > 0.0 {
                    both.normalize()
                } else {
                    before
                }
            })
            .collect();

        let point = |(place, at): (usize, &Vec2)| {
            let normal = normals[place];
            let mass = smoothed(profile, &normals, place);
            #[expect(clippy::cast_precision_loss, reason = "a profile has a few points")]
            let across = place as f32 / last_point as f32;
            Point { at: *at, normal, mass, stands: at.dot(normal), crest: 0.0, crevice: 0.0, across }
        };
        Self { points: profile.iter().enumerate().map(point).collect(), closed: false }
    }
}

/// The mean of the normals along `profile` about the point at `place`, the nearer the heavier.
fn smoothed(profile: &[Vec2], normals: &[Vec2], place: usize) -> Vec2 {
    let mut sum = normals[place];
    let mut reach = |points: &mut dyn Iterator<Item = usize>| {
        let mut gone = 0.0;
        let mut from = place;
        for point in points {
            gone += (profile[point] - profile[from]).length();
            from = point;
            if gone >= MASS_METERS {
                break;
            }
            sum += normals[point] * (1.0 - gone / MASS_METERS);
        }
    };
    reach(&mut (0..place).rev());
    reach(&mut (place + 1..profile.len()));
    if sum.length() > 0.0 {
        sum.normalize()
    } else {
        normals[place]
    }
}
