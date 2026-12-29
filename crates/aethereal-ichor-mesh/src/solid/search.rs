use super::probe::Probe;
use crate::order::Ordering;
use crate::place::Place;
use crate::work::Work;
use crate::{BakeRefused, Progress};
use aethereal_ichor_sdf::Field;
use aethereal_math::{Aabb, Vec3};

/// The most of its finest cells one solid's surface may pass near.
const MOST_NEAR: usize = 1 << 22;

/// The finest cells the surface may pass, found by halving the cube that holds the lattice and letting go of each half
/// that is farther from the surface than it reaches.
#[derive(Debug)]
pub struct Search {
    /// The cubes still to look at, the next one last, each with how often it has been doubled.
    ahead: Vec<(Place, u32)>,
    /// How many cells have been found.
    near: usize,
    corners: Ordering<Place>,
}

impl Search {
    pub fn new() -> Self {
        Self { ahead: vec![(Place::LEAST, Place::BITS)], near: 0, corners: Ordering::new() }
    }

    /// Every corner of the cells found.
    pub fn corners(self) -> Ordering<Place> {
        self.corners
    }

    pub fn advance<F: Field>(&mut self, probe: &mut Probe<'_, F>, work: &mut Work) -> Result<Progress, BakeRefused> {
        let bounds = probe.near.whole().bounds();
        while let Some((place, level)) = self.ahead.pop() {
            if may_pass(probe, bounds, place, level) {
                if level == 0 {
                    self.near += 1;
                    self.corners.add(place.corners());
                } else {
                    // Turned round, so that the first half is the next one looked at and the cells come out in order.
                    self.ahead.extend(place.halves(level).rev().map(|half| (half, level - 1)));
                }
            }
            if self.near > MOST_NEAR {
                return Err(BakeRefused::Detail);
            }

            work.spend(1);
            if work.is_spent() {
                return Ok(Progress::More);
            }
        }
        Ok(Progress::Done)
    }
}

/// Whether the surface may pass through the cube at `place`. No distance changes faster than the field's steepness, so
/// one that is far enough at the middle is of one sign all through.
fn may_pass<F: Field>(probe: &mut Probe<'_, F>, bounds: Aabb, place: Place, level: u32) -> bool {
    let half = probe.lattice.side(level) * 0.5;
    let middle = probe.lattice.at(place) + Vec3::splat(half);
    let cube = Aabb::from_half_extents(Vec3::splat(half + probe.lattice.slack)).translate(middle);
    if !cube.intersects(bounds) {
        return false;
    }

    probe.go(place, level);
    // Half of a cube's diagonal, and a little over.
    let reach = half * 1.7333 * probe.near.field().steepness() + probe.lattice.slack;
    probe.distance(middle).abs() <= reach
}
