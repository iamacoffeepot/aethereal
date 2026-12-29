use super::probe::Probe;
use crate::Progress;
use crate::place::Place;
use crate::work::Work;
use aethereal_ichor_sdf::Field;

/// The corners of the cells near a surface, each once and in order, and the distance at each.
#[derive(Debug)]
pub struct Corners {
    places: Vec<Place>,
    /// Those measured so far.
    distances: Vec<f32>,
}

impl Corners {
    pub fn at(places: Vec<Place>) -> Self {
        let distances = Vec::with_capacity(places.len());
        Self { places, distances }
    }

    pub fn advance<F: Field>(&mut self, probe: &mut Probe<'_, F>, work: &mut Work) -> Progress {
        while let Some(place) = self.places.get(self.distances.len()) {
            if work.is_spent() {
                return Progress::More;
            }
            probe.go(*place, 0);
            let distance = probe.distance(probe.lattice.at(*place));
            self.distances.push(distance);
            work.spend(1);
        }
        Progress::Done
    }

    /// How many there are.
    pub fn len(&self) -> usize {
        self.places.len()
    }

    /// The corner at `index`, and the distance there.
    pub fn get(&self, index: usize) -> Option<(Place, f32)> {
        self.places.get(index).copied().zip(self.distances.get(index).copied())
    }

    /// The distance at `place`, if it is a corner of a cell near the surface.
    pub fn find(&self, place: Place) -> Option<f32> {
        self.places.binary_search(&place).ok().map(|index| self.distances[index])
    }
}
