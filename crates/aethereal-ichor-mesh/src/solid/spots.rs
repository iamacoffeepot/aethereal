use super::crossings::Crossing;
use super::probe::Probe;
use crate::pack::Skin;
use crate::place::Place;
use crate::work::Work;
use crate::{BakeRefused, Progress};
use aethereal_ichor_sdf::{Field, Paint, Sample};
use aethereal_math::Vec3;

/// How many steps a vertex takes toward where its crossings' planes meet. Each halves what is left on a square edge.
const STEPS: u32 = 16;

/// The one vertex of a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub cell: Place,
    pub at: Vec3,
    pub normal: Vec3,
    /// The field's distance there, which is all but 0.
    pub distance: f32,
    pub skin: Skin,
    pub paint: Paint,
}

/// A vertex for each cell that has a crossing on one of its edges, in the order of the cells.
///
/// The cells are those about each crossing, and not those the search found, so every crossing has its four and no face
/// can lack a corner.
#[derive(Debug)]
pub struct Spots {
    crossings: Vec<Crossing>,
    /// Each cell with each of its crossings, in the order of the cells.
    touching: Vec<(Place, u32)>,
    /// How many of those have been read.
    read: usize,
    made: Vec<Spot>,
}

impl Spots {
    /// `touching` is each cell with each of its crossings, in the order of the cells.
    pub fn of(crossings: Vec<Crossing>, touching: Vec<(Place, u32)>) -> Self {
        // A closed surface that enters a cell crosses three of its edges at the least.
        let made = Vec::with_capacity(touching.len() / 3 + 1);
        Self { crossings, touching, read: 0, made }
    }

    /// The crossings and the spots, once every spot is placed.
    pub fn placed(self) -> (Vec<Crossing>, Vec<Spot>) {
        (self.crossings, self.made)
    }

    pub fn advance<F: Field>(&mut self, probe: &mut Probe<'_, F>, work: &mut Work) -> Result<Progress, BakeRefused> {
        while let Some((cell, _)) = self.touching.get(self.read).copied() {
            if work.is_spent() {
                return Ok(Progress::More);
            }
            let ahead = &self.touching[self.read..];
            let own = &ahead[..ahead.iter().take_while(|(other, _)| *other == cell).count()];
            let crossings: Vec<&Crossing> = own.iter().map(|(_, number)| &self.crossings[*number as usize]).collect();
            let spot = spot(probe, cell, &crossings)?;
            self.read += own.len();
            self.made.push(spot);
            work.spend(1);
        }
        Ok(Progress::Done)
    }
}

fn spot<F: Field>(probe: &mut Probe<'_, F>, cell: Place, crossings: &[&Crossing]) -> Result<Spot, BakeRefused> {
    probe.go(cell, 0);
    let least = probe.lattice.at(cell);
    let greatest = least + Vec3::splat(probe.lattice.finest);
    // Kept in its cell, so that the faces about it lie as their cells do.
    let met = held(meeting(crossings), least, greatest);
    let at = held(probe.settled(met), least, greatest);

    let facing = crossings.iter().fold(Vec3::ZERO, |sum, crossing| sum + crossing.normal);
    let normal = probe.facing(at, probe.fine_reach(), facing.normalize_or(crossings[0].normal));
    let Sample { distance, influences, paint } = probe.sample(at);
    let skin = Skin::of(&influences).map_err(|dropped| BakeRefused::Crowded {
        at,
        fifth: dropped.fifth,
        dropped: dropped.weight,
    })?;
    Ok(Spot { cell, at, normal, distance, skin, paint })
}

/// `at` with each coordinate kept from `least`'s to `greatest`'s. It compares, where the least of `0` and `-0` that
/// `f32::min` gives depends on the host.
fn held(at: Vec3, least: Vec3, greatest: Vec3) -> Vec3 {
    Vec3::new(at.x.clamp(least.x, greatest.x), at.y.clamp(least.y, greatest.y), at.z.clamp(least.z, greatest.z))
}

/// Where the planes of `crossings` meet, sought from their middle by going toward each plane at once.
///
/// On an edge or in a corner of the solid the planes stand apart, and it comes to where they meet. On a smooth surface
/// they are all but one plane, and it stays at the middle in every way but across them, where an exact solution would
/// run off along the surface.
fn meeting(crossings: &[&Crossing]) -> Vec3 {
    #[expect(clippy::cast_precision_loss, reason = "a cell has twelve edges")]
    let count = crossings.len() as f32;
    let middle = crossings.iter().fold(Vec3::ZERO, |sum, crossing| sum + crossing.at) / count;
    (0..STEPS).fold(middle, |at, _| {
        let toward = |crossing: &&Crossing| crossing.normal * crossing.normal.dot(crossing.at - at);
        at + crossings.iter().map(toward).fold(Vec3::ZERO, |sum, step| sum + step) / count
    })
}
