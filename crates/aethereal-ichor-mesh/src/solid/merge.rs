use super::follow::Moves;
use super::spots::Spot;
use crate::Progress;
use crate::detail::Lattice;
use crate::place::Place;
use crate::work::Work;
use aethereal_math::Vec3;
use core::ops::Range;

/// How far a vertex that is merged away may lie from the plane of the one that stands for it, of a finest cell.
const MOST_LIFT: f32 = 0.25;

/// The least cosine between the two's normals: 18 degrees.
const LEAST_AGREEMENT: f32 = 0.951;

/// The most a bone's weight may differ between them, of 65535: a sixteenth.
const MOST_WEIGHT: u16 = 1 << 12;

/// The most their ink and each part of their pigment may differ, of 255.
const MOST_PIGMENT: u8 = 16;

/// How many spots are compared for each cell counted: a comparison asks nothing of the field.
const COMPARED_PER_CELL: usize = 16;

/// Every spot, and for each the one that stands for it, itself where it is alone.
///
/// Eight halves of a cell become one where a single vertex says what all of theirs do, at rest and under every
/// expression. Nothing is moved and nothing is asked of the field again: the vertices that are left are ones that were
/// placed, and a face goes from the leaders of its corners. So cells of any two sizes meet with no seam, as they do with
/// one size, and nothing need keep them within a halving of each other.
#[derive(Debug)]
pub struct Merged {
    pub spots: Vec<Spot>,
    /// What each expression moves of them.
    pub moves: Vec<Moves>,
    /// One for each spot looked at so far.
    leaders: Vec<Leader>,
    /// How often the cells looked at now have been doubled, and the first spot of the next of them.
    level: u32,
    next: usize,
}

/// The spot that stands for another, and how often the cell has been doubled that it does so in.
#[derive(Debug, Clone, Copy)]
struct Leader {
    spot: u32,
    level: u32,
}

impl Merged {
    pub fn of(spots: Vec<Spot>, moves: Vec<Moves>) -> Self {
        let leaders = Vec::with_capacity(spots.len());
        Self { spots, moves, leaders, level: 1, next: 0 }
    }

    /// Goes on by whole cells of one size, and by the next size when there are no more of it.
    pub fn advance(&mut self, lattice: &Lattice, work: &mut Work) -> Progress {
        while self.leaders.len() < self.spots.len() {
            if work.is_spent() {
                return Progress::More;
            }
            let first = self.leaders.len();
            let end = self.spots.len().min(first + COMPARED_PER_CELL);
            self.leaders.extend((first..end).map(|spot| Leader::at(spot, 0)));
            work.spend(1);
        }

        while self.level <= lattice.halvings {
            while let Some(next) = self.spots.get(self.next) {
                if work.is_spent() {
                    return Progress::More;
                }
                let cube = next.cell.cube(self.level);
                let ahead = &self.spots[self.next..];
                let own = ahead.iter().take_while(|spot| spot.cell.cube(self.level) == cube).count();
                self.double(self.next..self.next + own, lattice.finest, work);
                self.next += own;
            }
            self.level += 1;
            self.next = 0;
        }
        Progress::Done
    }

    /// Makes the halves of the cell that holds the spots `own` one, where all of them were made one before and a single
    /// spot speaks for all.
    fn double(&mut self, own: Range<usize>, finest: f32, work: &mut Work) {
        work.spend(cells(own.len()));
        let whole = self.leaders[own.clone()].iter().all(|leader| leader.level == self.level - 1);
        if !whole {
            return;
        }

        let leader = own.start + middlemost(&self.spots[own.clone()]);
        if !self.speaks_at_rest(leader, own.clone(), finest) {
            return;
        }

        if self.speaks_expressed(leader, own.clone(), finest, work) {
            self.leaders[own].fill(Leader::at(leader, self.level));
        }
    }

    /// Whether the spot at `leader` says what each of `own` does when nothing moves them: one plane, one skin, and one
    /// paint.
    fn speaks_at_rest(&self, leader: usize, own: Range<usize>, finest: f32) -> bool {
        let leader = &self.spots[leader];
        self.spots[own].iter().all(|spot| {
            let level = is_level([leader.at, leader.normal], [spot.at, spot.normal], finest);
            let moves = leader.skin.furthest(&spot.skin) <= MOST_WEIGHT;
            level && moves && looks_alike(leader, spot)
        })
    }

    /// Whether it says where each expression moves each of them. A place that is flat at rest may be a lip or a brow in
    /// one, and all of its vertices are there to make it.
    fn speaks_expressed(&self, leader: usize, own: Range<usize>, finest: f32, work: &mut Work) -> bool {
        self.moves.iter().all(|moves| {
            let moved = moves.among(own.clone());
            if moved.is_empty() {
                return true;
            }
            work.spend(cells(own.len()));
            let placed = |spot: usize| {
                let at_rest = [self.spots[spot].at, self.spots[spot].normal];
                moves.of(spot).map_or(at_rest, |moved| [moved.at, moved.normal])
            };
            let leader = placed(leader);
            own.clone().all(|spot| is_level(leader, placed(spot), finest))
        })
    }

    /// The spot that stands for the one in `cell`, which has one.
    pub fn leader(&self, cell: Place) -> u32 {
        self.leaders[self.spots.partition_point(|spot| spot.cell < cell)].spot
    }

    /// How often the cell has been doubled that the spot at `leader` stands for.
    pub fn level(&self, leader: u32) -> u32 {
        self.leaders[leader as usize].level
    }

    /// Takes the cell that the spot at `leader` stands for apart into its halves, each with a spot of its own.
    pub fn split(&mut self, leader: u32) {
        let Leader { level, .. } = self.leaders[leader as usize];
        let Some(halved) = level.checked_sub(1) else {
            return;
        };
        let cube = self.spots[leader as usize].cell.cube(level);
        let mut first = self.spots.partition_point(|spot| spot.cell.cube(level) < cube);
        let end = self.spots.partition_point(|spot| spot.cell.cube(level) <= cube);
        for half in self.spots[first..end].chunk_by(|one, next| one.cell.cube(halved) == next.cell.cube(halved)) {
            let leader = Leader::at(first + middlemost(half), halved);
            self.leaders[first..first + half.len()].fill(leader);
            first += half.len();
        }
    }
}

impl Leader {
    fn at(spot: usize, level: u32) -> Self {
        #[expect(clippy::cast_possible_truncation, reason = "the search holds a solid to 2^22 cells")]
        let spot = spot as u32;
        Self { spot, level }
    }
}

/// How many cells comparing `spots` of them counts for.
fn cells(spots: usize) -> u32 {
    u32::try_from(spots.div_ceil(COMPARED_PER_CELL)).unwrap_or(u32::MAX)
}

/// The place of the one nearest to the middle of `spots`, the first of two as near.
fn middlemost(spots: &[Spot]) -> usize {
    #[expect(clippy::cast_precision_loss, reason = "a weight for a mean, which need not be exact")]
    let middle = spots.iter().fold(Vec3::ZERO, |sum, spot| sum + spot.at) / spots.len() as f32;
    let far = |spot: &Spot| (spot.at - middle).length_squared();
    let nearest = |best: usize, next: usize| {
        if far(&spots[next]) < far(&spots[best]) {
            next
        } else {
            best
        }
    };
    (0..spots.len()).fold(0, nearest)
}

/// Whether a spot lies in the plane of `leader`, each given as where it is and which way it faces.
///
/// Normals that agree also keep apart what only looks flat: between two sheets that face alike there is one that faces
/// the other way, so a cell with both sides of a thin cloth is never merged.
fn is_level([at, normal]: [Vec3; 2], [other, faces]: [Vec3; 2], finest: f32) -> bool {
    let flat = normal.dot(other - at).abs() <= MOST_LIFT * finest;
    let agrees = normal.dot(faces) >= LEAST_AGREEMENT;
    flat && agrees
}

fn looks_alike(one: &Spot, other: &Spot) -> bool {
    let (one, other) = (one.paint, other.paint);
    let inked = (one.ink - other.ink).abs() * f32::from(u8::MAX) <= f32::from(MOST_PIGMENT);
    let stained = one.pigment.iter().zip(other.pigment).all(|(one, other)| one.abs_diff(other) <= MOST_PIGMENT);
    one.material == other.material && inked && stained
}
