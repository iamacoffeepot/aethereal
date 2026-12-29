use super::crossings::Crossing;
use super::follow::Moves;
use super::merge::Merged;
use super::spots::Spot;
use crate::Progress;
use crate::order::Ordering;
use crate::work::Work;
use aethereal_ichor_sdf::MaterialId;

/// A corner of a triangle: a spot, as one material has it.
pub type Corner = (u32, MaterialId);

/// The triangles between the spots that are left.
#[derive(Debug)]
pub struct Faces {
    crossings: Vec<Crossing>,
    merged: Merged,
    /// How many crossings have their face.
    faced: usize,
    triangles: Vec<[Corner; 3]>,
    corners: Ordering<Corner>,
    /// The merged spots about a triangle that faces the other way from its surface.
    folded: Vec<u32>,
}

/// What [`Faces`] makes.
#[derive(Debug)]
pub struct Faced {
    pub spots: Vec<Spot>,
    /// What each expression moves of them.
    pub moves: Vec<Moves>,
    pub triangles: Vec<[Corner; 3]>,
    /// Every corner any triangle has: the vertices of the mesh.
    pub corners: Ordering<Corner>,
}

impl Faces {
    pub fn across(crossings: Vec<Crossing>, merged: Merged) -> Self {
        let triangles = Vec::with_capacity(crossings.len() * 2);
        Self { crossings, merged, faced: 0, triangles, corners: Ordering::new(), folded: Vec::new() }
    }

    pub fn advance(&mut self, work: &mut Work) -> Progress {
        loop {
            while let Some(crossing) = self.crossings.get(self.faced) {
                if work.is_spent() {
                    return Progress::More;
                }
                let face = crossing.cells().map(|cell| self.merged.leader(cell));
                for triangle in triangles_of(face, &self.merged.spots) {
                    self.lay(triangle);
                }
                self.faced += 1;
                work.spend(1);
            }
            if self.folded.is_empty() {
                return Progress::Done;
            }
            self.unfold();
        }
    }

    /// Adds a triangle, or notes whose merging has folded it over.
    fn lay(&mut self, triangle: [u32; 3]) {
        let spots = &self.merged.spots;
        let level = triangle.map(|spot| self.merged.level(spot)).into_iter().fold(0, u32::max);
        let is_merged = level > 0;
        let folds = is_folded(triangle, spots);
        if is_merged && folds {
            self.folded.extend(triangle.into_iter().filter(|spot| self.merged.level(*spot) == level));
        }
        let material = material_of(triangle, spots);
        let corners = triangle.map(|spot| (spot, material));
        self.triangles.push(corners);
        self.corners.add(corners);
    }

    /// Takes apart what folded a triangle, and begins again. It ends, as there is less left to take apart each time.
    fn unfold(&mut self) {
        self.folded.sort_unstable();
        self.folded.dedup();
        for leader in self.folded.drain(..) {
            self.merged.split(leader);
        }
        self.faced = 0;
        self.triangles.clear();
        self.corners = Ordering::new();
    }

    pub fn faced(self) -> Faced {
        let Merged { spots, moves, .. } = self.merged;
        Faced { spots, moves, triangles: self.triangles, corners: self.corners }
    }
}

/// The triangles of a face: two, cut along its shorter way across unless that alone folds it, one where two of its
/// corners were merged, and none where it was merged to a line or a point.
fn triangles_of(face: [u32; 4], spots: &[Spot]) -> impl Iterator<Item = [u32; 3]> + use<> {
    let [first, second, third, fourth] = face;
    let across = |one: u32, other: u32| (spots[one as usize].at - spots[other as usize].at).length_squared();
    let folds = |triangles: [[u32; 3]; 2]| triangles.into_iter().any(|triangle| is_folded(triangle, spots));
    let one_way = [[first, second, third], [first, third, fourth]];
    let other_way = [[first, second, fourth], [second, third, fourth]];
    let (shorter, longer) = if across(first, third) <= across(second, fourth) {
        (one_way, other_way)
    } else {
        (other_way, one_way)
    };
    let shorter_folds = folds(shorter);
    let longer_folds = folds(longer);
    let triangles = if shorter_folds && !longer_folds {
        longer
    } else {
        shorter
    };

    // A face whose opposite corners are one is a line there and back, whichever way it is cut.
    let folded = first == third || second == fourth;
    triangles.into_iter().filter(move |[one, two, three]| {
        let apart = one != two && two != three && three != one;
        apart && !folded
    })
}

/// Whether the triangle faces the other way from the surface at its corners.
fn is_folded(triangle: [u32; 3], spots: &[Spot]) -> bool {
    let [one, two, three] = triangle.map(|spot| &spots[spot as usize]);
    let facing = (two.at - one.at).cross(three.at - one.at);
    facing.dot(one.normal + two.normal + three.normal) < 0.0
}

/// The material two of the triangle's corners have, or the least where all three differ.
fn material_of(triangle: [u32; 3], spots: &[Spot]) -> MaterialId {
    let mut materials = triangle.map(|spot| spots[spot as usize].paint.material);
    materials.sort_unstable();
    let [least, middle, greatest] = materials;
    if middle == greatest {
        middle
    } else {
        least
    }
}
