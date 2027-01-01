use super::Paint;
use crate::number::{is_direction, is_fraction, is_length, is_place, is_plane_place, is_size};
use crate::{BoneId, LEAST_METERS};
use aethereal_data::{Migrate, Plain};
use aethereal_math::{Vec2, Vec3};
use alloc::vec::Vec;

/// The least a spine may turn from doubling back on itself, and an `outward` from lying along the spine: the length of
/// two unit directions' sum, and of their cross product. About a thousandth of a radian.
const LEAST_TURN: f32 = 1.0 / 1024.0;

/// A section swept along a spine: a lock of hair, or a sheet of cloth, wing, or tatter.
///
/// The spine is the centripetal Catmull–Rom curve through its stations. Its direction at one is midway between the
/// directions there from the station before and on to the station after, and at an end is that of the one it has.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
pub struct Ribbon {
    /// The points the spine passes through, from root to tip: two or more, no two neighbours at one place, and none at
    /// which it doubles straight back.
    #[migrate(nested)]
    pub spine: Vec<Station>,
    /// What is swept.
    #[migrate(nested)]
    pub section: Section,
    /// What it is made of.
    #[migrate(nested)]
    pub paint: Paint,
    /// Whether what is behind it shows through.
    #[migrate(nested)]
    pub surface: Surface,
}

/// A point of a ribbon's spine.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Station {
    /// Where it is, in rest space.
    pub at: Vec3,
    /// Which way the section faces there, of any length but none, and not along the spine.
    pub outward: Vec3,
    /// How large the section is there, as a multiple of itself.
    pub scale: f32,
    /// The bone that moves it. Between two stations the pull passes from one's bone to the next's by a smooth step.
    pub bone: BoneId,
}

/// What a ribbon sweeps along its spine.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
pub enum Section {
    /// A closed tube, flattened and ridged as a lock of hair is.
    Lock {
        /// Half of its breadth, in metres.
        half_width_meters: f32,
        /// Half of its thickness, in metres.
        half_thickness_meters: f32,
        /// How many ridges run along it.
        ridges: u8,
        /// How deep the grooves between them are, from 0 to 1, as a part of the way to its middle.
        ridge_depth: f32,
    },
    /// An open line, which sweeps one surface with two sides.
    Sheet {
        /// The line's points in the section's plane, outward along `Y`: two or more, no two neighbours at one place.
        profile_meters: Vec<Vec2>,
    },
}

/// Whether what is behind a ribbon shows through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
pub enum Surface {
    /// It hides what is behind.
    Opaque,
    /// It is blended over what is behind.
    Veil,
}

impl Ribbon {
    /// Whether it can be swept: every number in its range, a spine that goes somewhere, and a section to sweep.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        let spined = self.spine.len() >= 2 && self.spine.iter().all(Station::is_sound);
        let advances = self.spine.windows(2).all(|pair| (pair[1].at - pair[0].at).length() >= LEAST_METERS);
        spined && advances && self.is_faced() && self.section.is_sound() && self.paint.is_sound()
    }

    /// Whether its spine, no two neighbours of which are at one place, has a direction at every station, and each
    /// `outward` is off it.
    fn is_faced(&self) -> bool {
        let direction = |from: usize| (self.spine[from + 1].at - self.spine[from].at).normalize();
        let last = self.spine.len() - 1;
        self.spine.iter().enumerate().all(|(place, station)| {
            let before = direction(place.max(1) - 1);
            let after = direction(place.min(last - 1));
            let along = before + after;
            let turns = along.length() >= LEAST_TURN;
            let faces = station.outward.normalize().cross(along.normalize()).length() >= LEAST_TURN;
            turns && faces
        })
    }
}

impl Station {
    fn is_sound(&self) -> bool {
        is_place(self.at) && is_direction(self.outward) && is_length(self.scale)
    }
}

impl Section {
    fn is_sound(&self) -> bool {
        match self {
            Self::Lock { half_width_meters, half_thickness_meters, ridges: _, ridge_depth } => {
                is_size(*half_width_meters) && is_size(*half_thickness_meters) && is_fraction(*ridge_depth)
            }
            Self::Sheet { profile_meters } => {
                let advances = profile_meters.windows(2).all(|pair| (pair[1] - pair[0]).length() >= LEAST_METERS);
                profile_meters.len() >= 2 && advances && profile_meters.iter().copied().all(is_plane_place)
            }
        }
    }
}
