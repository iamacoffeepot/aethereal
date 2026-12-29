use super::corners::Corners;
use super::probe::Probe;
use crate::Progress;
use crate::order::Ordering;
use crate::place::Place;
use crate::work::Work;
use aethereal_ichor_sdf::Field;
use aethereal_math::Vec3;

/// The surface crossing the edge from one corner to the next along an axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossing {
    /// The corner the edge begins at.
    pub from: Place,
    pub axis: usize,
    /// Whether the edge leaves the solid there, or enters it.
    pub leaves: bool,
    pub at: Vec3,
    /// Which way the surface faces there.
    pub normal: Vec3,
}

impl Crossing {
    /// The four cells about the edge, counter-clockwise seen from where the surface faces.
    pub fn cells(&self) -> [Place; 4] {
        let (right, up) = ((self.axis + 1) % 3, (self.axis + 2) % 3);
        let below = self.from.before(up);
        let mut cells = [below.before(right), below, self.from, self.from.before(right)];
        if !self.leaves {
            cells.reverse();
        }
        cells
    }
}

/// Every crossing, in the order of the corners they begin at.
#[derive(Debug)]
pub struct Crossings {
    corners: Corners,
    /// How many corners have been looked along.
    looked: usize,
    found: Vec<Crossing>,
    /// Each cell with each of its crossings.
    touching: Ordering<(Place, u32)>,
}

impl Crossings {
    pub fn between(corners: Corners) -> Self {
        let found = Vec::with_capacity(corners.len());
        Self { corners, looked: 0, found, touching: Ordering::new() }
    }

    /// The crossings, and each cell with the number of each of its crossings.
    pub fn found(self) -> (Vec<Crossing>, Ordering<(Place, u32)>) {
        (self.found, self.touching)
    }

    pub fn advance<F: Field>(&mut self, probe: &mut Probe<'_, F>, work: &mut Work) -> Progress {
        while let Some((from, start)) = self.corners.get(self.looked) {
            if work.is_spent() {
                return Progress::More;
            }
            for axis in 0..3 {
                let Some(end) = self.corners.find(from.after(axis)) else {
                    continue;
                };
                let is_crossed = (start < 0.0) != (end < 0.0);
                if is_crossed {
                    let crossing = crossing(probe, from, axis, [start, end]);
                    #[expect(clippy::cast_possible_truncation, reason = "the search holds a solid to 2^22 cells")]
                    let number = self.found.len() as u32;
                    self.touching.add(crossing.cells().map(|cell| (cell, number)));
                    self.found.push(crossing);
                }
            }
            self.looked += 1;
            work.spend(1);
        }
        Progress::Done
    }
}

/// The crossing of the edge along `axis` from `from`, at whose ends the distances are `ends`, one of them below 0.
fn crossing<F: Field>(probe: &mut Probe<'_, F>, from: Place, axis: usize, [start, end]: [f32; 2]) -> Crossing {
    let leaves = start < 0.0;
    let (low, high) = (probe.lattice.at(from), probe.lattice.at(from.after(axis)));
    let share = start / (start - end);
    let first = low.lerp(high, share);
    probe.go(from, 0);

    // Once more, between the first guess and the end it is still apart from: a rounded edge bends within a cell.
    let distance = probe.distance(first);
    let at = if (distance < 0.0) == leaves {
        first.lerp(high, distance / (distance - end))
    } else {
        low.lerp(first, start / (start - distance))
    };

    let along = (high - low).normalize();
    let outward = if leaves {
        along
    } else {
        -along
    };
    let normal = probe.facing(at, probe.fine_reach(), outward);
    Crossing { from, axis, leaves, at, normal }
}
