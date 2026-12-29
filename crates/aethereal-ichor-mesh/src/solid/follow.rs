use super::nearby::Nearby;
use super::probe::Probe;
use super::spots::Spot;
use crate::work::Work;
use crate::{BakeRefused, Progress};
use aethereal_ichor_sdf::{ExpressionId, Field};
use aethereal_math::Vec3;
use core::ops::Range;

/// The most steps an expression's surface is reached in.
const MOST_STEPS: u8 = 64;

/// How often a spot is put onto the last surface again before it is given up.
const MOST_SETTLINGS: u32 = 16;

/// How near a surface a spot must come, of a finest cell.
const SETTLED: f32 = 1.0 / 64.0;

/// Where an expression moves one spot to, and which way its surface then faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moved {
    pub spot: usize,
    pub at: Vec3,
    pub normal: Vec3,
}

/// What one expression moves of a solid: those of its spots that it does, in their order.
#[derive(Debug)]
pub struct Moves {
    pub expression: ExpressionId,
    pub moved: Vec<Moved>,
}

impl Moves {
    /// The move of `spot`, or `None` where it stays.
    pub fn of(&self, spot: usize) -> Option<&Moved> {
        self.moved.binary_search_by_key(&spot, |moved| moved.spot).ok().map(|place| &self.moved[place])
    }

    /// The moves of those of `spots` that do not stay.
    pub fn among(&self, spots: Range<usize>) -> &[Moved] {
        let place = |spot: usize| self.moved.partition_point(|moved| moved.spot < spot);
        &self.moved[place(spots.start)..place(spots.end)]
    }
}

/// The spots of a solid on their way to the surface an expression gives it.
///
/// A spot follows the surface as its distance turns evenly from the solid's own into the expression's, going the
/// straightest way out of or into each surface between. So it stays on the side of a lid or a lip it began on, where the
/// nearest place on the last surface may be on the other.
#[derive(Debug)]
pub struct Follow<F: Field> {
    expressed: Nearby<F>,
    /// How many spots have been moved, or left.
    followed: usize,
    moves: Moves,
}

impl<F: Field> Follow<F> {
    /// What `expression` moves, whose surface is that of `expressed`, asked about as far out of a cube as the solid's
    /// own is.
    pub fn new(expression: ExpressionId, expressed: F, margin: f32) -> Self {
        let expressed = Nearby::new(expressed, margin);
        let moves = Moves { expression, moved: Vec::new() };
        Self { expressed, followed: 0, moves }
    }

    /// Goes on with following `spots`, which are the solid's as `own` has it. The expression is asked with `scratch`.
    pub fn advance(
        &mut self,
        own: &mut Probe<'_, F>,
        scratch: &mut F::Scratch,
        spots: &[Spot],
        work: &mut Work,
    ) -> Result<Progress, BakeRefused> {
        while let Some(spot) = spots.get(self.followed) {
            if work.is_spent() {
                return Ok(Progress::More);
            }
            let mut to = Probe { near: &mut self.expressed, scratch, lattice: own.lattice };
            own.go(spot.cell, 0);
            to.go(spot.cell, 0);
            work.spend(1);
            // An eye closes far from a foot, and all that is in a cube it does not reach is passed over at once.
            if let Some(level) = own.near.alike(to.near) {
                let cube = spot.cell.cube(level);
                self.followed += spots[self.followed..].partition_point(|spot| spot.cell.cube(level) == cube);
                continue;
            }

            let away = to.distance(spot.at);
            // What an expression does not reach is made of the same numbers, to the last bit.
            if away.to_bits() != spot.distance.to_bits() {
                let Some((at, normal)) = follow(own, &mut to, spot, away, work) else {
                    return Err(BakeRefused::Unsettled { expression: self.moves.expression, at: spot.at });
                };
                self.moves.moved.push(Moved { spot: self.followed, at, normal });
            }
            self.followed += 1;
        }
        Ok(Progress::Done)
    }

    /// What it moves, once every spot has been followed.
    pub fn moves(self) -> Moves {
        self.moves
    }
}

/// Where `spot` comes to, `away` from the last surface as it is, and which way that faces, or `None` where it finds no
/// place.
fn follow<F: Field>(
    from: &mut Probe<'_, F>,
    to: &mut Probe<'_, F>,
    spot: &Spot,
    away: f32,
    work: &mut Work,
) -> Option<(Vec3, Vec3)> {
    let finest = to.lattice.finest;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to 1 to 64")]
    let steps = libm::ceilf(away.abs() / finest).clamp(1.0, f32::from(MOST_STEPS)) as u8;
    let mut at = spot.at;
    for step in 1..=steps {
        at = pulled(from, to, at, f32::from(step) / f32::from(steps))?;
        work.spend(2);
    }
    for _ in 0..MOST_SETTLINGS {
        to.go_to(at);
        if to.distance(at).abs() <= finest * SETTLED {
            return Some((at, to.facing(at, to.fine_reach(), spot.normal)));
        }
        at = pulled(from, to, at, 1.0)?;
        work.spend(2);
    }
    None
}

/// `at` moved to the surface whose distance is `share` of the way from one field's to the other's, or `None` where that
/// is level and has no way out. It goes no more than two cells, as a slope tells nothing of what is farther.
fn pulled<F: Field>(from: &mut Probe<'_, F>, to: &mut Probe<'_, F>, at: Vec3, share: f32) -> Option<Vec3> {
    from.go_to(at);
    to.go_to(at);
    let reach = to.fine_reach();
    let slope = from.slope(at, reach).lerp(to.slope(at, reach), share);
    let distance = from.distance(at) * (1.0 - share) + to.distance(at) * share;
    let squared = slope.length_squared();
    if squared < 1.0 / 256.0 {
        return None;
    }
    let step = slope * (distance / squared);
    let most = to.lattice.finest * 2.0;
    Some(at - step * (most / step.length().max(most)))
}
