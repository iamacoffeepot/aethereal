use super::spine::Curve;
use crate::{BakeRefused, Progress};
use aethereal_ichor_sdf::Station;
use aethereal_math::Vec3;
use core::f32::consts::PI;

/// How many places a span is first walked in, to find how long it is and how far it turns.
const SURVEY: u16 = 16;

/// The most the spine and the section turn from one ring to the next, together: 15 degrees.
const MOST_TURN: f32 = PI / 12.0;

/// The fewest rings from one bone to another, so that the pull is handed on smoothly.
const LEAST_HANDING: f32 = 4.0;

/// One place along a ribbon at which its section stands.
///
/// `side`, `outward`, and `along` are each of length one and square to the others: across the section, the way it faces,
/// and toward the tip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ring {
    pub at: Vec3,
    pub along: Vec3,
    pub outward: Vec3,
    pub side: Vec3,
    /// The station before it, or the last but one at the tip.
    pub span: usize,
    /// How much of the pull is the station's after it.
    pub share: f32,
    pub scale: f32,
    /// How much `scale` grows over a metre.
    pub growth: f32,
    /// How far from the root it is along the spine, in metres.
    pub reached: f32,
}

/// A place along a span, before its section is turned.
#[derive(Debug, Clone, Copy)]
struct Step {
    at: Vec3,
    along: Vec3,
    /// The way the section would face if nothing turned it but the spine.
    carried: Vec3,
    /// How far along the span it is, in metres.
    gone: f32,
}

/// The rings of a spine, found a span at a time.
#[derive(Debug)]
pub struct Rings {
    pub made: Vec<Ring>,
    /// How long the spine is so far, in metres.
    pub length: f32,
    coarsest: f32,
    finest: f32,
    most: usize,
    /// How many spans have been walked.
    walked: usize,
    /// Which way the section faces at the end of the last of them.
    facing: Vec3,
}

impl Rings {
    /// None yet. They will stand `coarsest` metres or two of them apart where the spine runs straight, and no nearer
    /// than `finest`, and be `most` at the most.
    pub const fn new(coarsest: f32, finest: f32, most: usize) -> Self {
        Self { made: Vec::new(), length: 0.0, coarsest, finest, most, walked: 0, facing: Vec3::ZERO }
    }

    /// Walks the next span of `spine`, which its form has checked, and says whether that was the last.
    pub fn walk(&mut self, spine: &[Station]) -> Result<Progress, BakeRefused> {
        let span = self.walked;
        let [from, to] = [spine[span], spine[span + 1]];
        let curve = Curve::of(spine, span);
        let chord = (to.at - from.at).normalize();
        let last = curve.along(1.0, chord);
        let facing = if span == 0 {
            squared(from.outward, curve.along(0.0, chord))
        } else {
            self.facing
        };
        let next = squared(to.outward, last);

        let survey = carried(&curve, facing, chord, SURVEY);
        let count = count(&survey, twist(&survey, next), from.bone != to.bone, [self.coarsest, self.finest]);
        // Before they are made: a fine enough detail asks for more than there is room for.
        if usize::from(count) + self.made.len() >= self.most {
            return Err(BakeRefused::Detail);
        }

        let steps = carried(&curve, facing, chord, count);
        let twist = twist(&steps, next);
        let whole = steps[steps.len() - 1].gone;
        let growth = (to.scale - from.scale) / whole;
        // Two spans share the ring between them, which leans as the mean of both.
        if let Some(shared) = self.made.last_mut() {
            shared.growth = (shared.growth + growth) * 0.5;
        }
        for step in steps.iter().skip(usize::from(span > 0)) {
            let part = step.gone / whole;
            let share = part * part * (3.0 - 2.0 * part);
            let outward = turned(step.carried, step.along, twist * share);
            self.made.push(Ring {
                at: step.at,
                along: step.along,
                outward,
                side: outward.cross(step.along),
                span,
                share,
                scale: from.scale + (to.scale - from.scale) * part,
                growth,
                reached: self.length + step.gone,
            });
        }
        self.length += whole;
        self.facing = next;
        self.walked += 1;

        if self.walked + 1 < spine.len() {
            Ok(Progress::More)
        } else {
            Ok(Progress::Done)
        }
    }
}

/// `outward` turned the least that makes it square to the spine, which its form has checked it is not along.
fn squared(outward: Vec3, along: Vec3) -> Vec3 {
    let outward = outward.normalize();
    (outward - along * along.dot(outward)).normalize()
}

/// `count` steps along `curve`, carrying `facing` with it from one to the next and turning it only as the spine turns.
///
/// It is carried by two reflections, which never fail however the spine bends. An `outward` drawn straight from one
/// station's to the next's may come to lie along the spine between them, and has no side to face there.
fn carried(curve: &Curve, facing: Vec3, chord: Vec3, count: u16) -> Vec<Step> {
    let mut steps = vec![Step { at: curve.at(0.0), along: curve.along(0.0, chord), carried: facing, gone: 0.0 }];
    for number in 1..=count {
        let before = steps[steps.len() - 1];
        let share = f32::from(number) / f32::from(count);
        let at = curve.at(share);
        let along = curve.along(share, before.along);
        let moved = at - before.at;
        let mirrored = reflected(before.along, moved);
        let carried = reflected(reflected(before.carried, moved), along - mirrored);
        let carried = (carried - along * along.dot(carried)).normalize_or(before.carried);
        steps.push(Step { at, along, carried, gone: before.gone + moved.length() });
    }
    steps
}

/// `direction` reflected in the plane square to `across`, or as it is where that has no length.
fn reflected(direction: Vec3, across: Vec3) -> Vec3 {
    let squared = across.length_squared();
    if squared > 0.0 {
        direction - across * (2.0 * across.dot(direction) / squared)
    } else {
        direction
    }
}

/// How far what was carried to the end of `steps` is still to turn about the spine to face `next`: at most half round,
/// either way.
fn twist(steps: &[Step], next: Vec3) -> f32 {
    let Step { along, carried, .. } = steps[steps.len() - 1];
    libm::atan2f(along.dot(carried.cross(next)), carried.dot(next))
}

/// `direction`, square to the unit `axis`, turned about it by `angle` and still square to it.
fn turned(direction: Vec3, axis: Vec3, angle: f32) -> Vec3 {
    let turned = direction.rotate_about(axis, angle);
    (turned - axis * axis.dot(turned)).normalize()
}

/// How many rings a span takes: enough for its length and its turning, and no more than its finest cells.
fn count(survey: &[Step], twist: f32, hands_on: bool, [coarsest, finest]: [f32; 2]) -> u16 {
    let length = survey[survey.len() - 1].gone;
    let turn = |pair: &[Step]| libm::acosf(pair[0].along.dot(pair[1].along).clamp(-1.0, 1.0));
    let turning = survey.windows(2).map(turn).sum::<f32>() + twist.abs();
    let handing = if hands_on {
        LEAST_HANDING
    } else {
        1.0
    };
    let wanted = (length / (2.0 * coarsest)).max(turning / MOST_TURN).max(handing);
    let count = libm::ceilf(wanted.min(length / finest)).clamp(1.0, f32::from(u16::MAX));
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to 1 to 65535")]
    let count = count as u16;
    count
}
