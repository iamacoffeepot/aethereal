mod ahead;
mod gait;
mod gaze;
mod height;
mod refit;
mod replant;
mod step;
mod sway;

use crate::easing::{Drifting, Eased, Travel};
use crate::figure::{Figure, Moment, extent};
use crate::foot::{Foot, Print};
use crate::ground::Plane;
use crate::habit::Playing;
use crate::strand::{Bead, Strand};
use crate::turn::turn_of;
use crate::{DualQuat, Footing, Posed, RigRefused, RigSpec, Weighted};
use aethereal_data::Plain;
use aethereal_ichor_sdf::{ExpressionId, Form, RigidPose};
use aethereal_math::{Aabb, Quat, Vec3};
use alloc::vec;
use alloc::vec::Vec;
use gait::Gait;
use gaze::Glance;
use sway::Swaying;

/// The fastest a character is moved, in metres a second, by an intent or by pushes: past any that a leg could follow, and
/// short of any whose square is lost.
const MOST_SPEED: f32 = 100.0;

/// A character in motion: the last two steps it took, and all that the next is made from.
///
/// It is plain, so a replay, a rollback, and a move onto new code each carry it as bytes. Bytes that no `Rig` wrote are
/// not checked, and a method may panic on them.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ichor.rig.state")]
pub struct Rig {
    figure: Figure,
    before: Moment,
    now: Moment,
    /// Its way over the ground, seen from above.
    travel: Travel,
    height: Eased,
    /// Which way it faces, in radians from `+Z` toward `+X`.
    heading: Eased,
    /// How it stood when it was made, but for its heading: level, for one with legs.
    upright: Quat,
    /// Which way and how far its center leans, as a tangent.
    lean: Drifting,
    /// How far it is let down, as it crouches and as its legs need.
    down: Eased,
    /// How far short of straight its legs are kept, as a part of their length: a knee that bends snaps where it is straight.
    give: Eased,
    /// What a change of form left of the height it had.
    rise: Eased,
    gaze: Vec<Glance>,
    sways: Vec<Swaying>,
    /// What a change of form left of the turn each bone had, on top of the one it is given.
    left_over: Vec<Drifting>,
    /// The end of each of the figure's strands.
    beads: Vec<Bead>,
    weights: Vec<Eased>,
    habits: Vec<Playing>,
    gait: Gait,
}

impl Rig {
    /// The character at rest, standing at `at` as if on level ground at its height, both of its steps the same.
    ///
    /// One with legs stands upright, facing as `at` does. One without stands just as `at` says.
    pub fn new(form: &Form, spec: &RigSpec, at: RigidPose) -> Result<Self, RigRefused> {
        let figure = Figure::new(form, spec)?;
        if !is_sound(at) {
            return Err(RigRefused::At);
        }

        let at = at.normalize();
        let heading = heading_of(at.rotation * Vec3::Z).unwrap_or(0.0);
        let upright = if figure.legs.is_empty() {
            facing(-heading) * at.rotation
        } else {
            Quat::IDENTITY
        };
        let level = Plane::level(at.translation.y);
        let mut feet = Vec::with_capacity(figure.legs.len());
        for leg in &figure.legs {
            let home = home(leg.sole.ball, at.translation, heading);
            let print = Print::on(&level, &leg.sole, home, facing(heading) * leg.sole.ahead);
            feet.push(Foot::Planted { print: print.ok_or(RigRefused::Number { bone: leg.hip })? });
        }

        let habits: Vec<Playing> = spec.habits.iter().copied().map(Playing::new).collect();
        let weights = vec![Eased::REST; figure.expressions.len()];
        let mut now = Moment {
            place: at.translation,
            facing: (facing(heading) * upright).normalize(),
            down_meters: 0.0,
            give: 0.0,
            turns: vec![Quat::IDENTITY; figure.bones.len()],
            feet,
            weights: shown(&weights, &habits),
            floor: Footing::On { height_meters: at.translation.y, normal: Vec3::Y },
        };
        now.down_meters = figure.reaching(&now.stance(&figure));
        let moves = figure.moves_as_they_are(&now.stance(&figure));
        let hung = |strand: &Strand| Bead::hung(strand, moves[usize::from(strand.bone.0)].rotation, Vec3::ZERO);
        Ok(Self {
            travel: Travel::still(Vec3::new(at.translation.x, 0.0, at.translation.z)),
            height: Eased::still(at.translation.y),
            heading: Eased::still(heading),
            upright,
            lean: Drifting::REST,
            give: Eased::REST,
            down: Eased::still(now.down_meters),
            rise: Eased::REST,
            gaze: spec.gaze.iter().map(Glance::new).collect(),
            sways: spec.sways.iter().map(Swaying::new).collect(),
            left_over: vec![Drifting::REST; figure.bones.len()],
            beads: figure.strands.iter().map(hung).collect(),
            weights,
            habits,
            gait: Gait::Standing,
            figure,
            before: now.clone(),
            now,
        })
    }

    /// Pushes the whole character, in newton seconds. One without legs is not pushed up or down, and one that stands is
    /// thrown off its feet only by a push of more than 2.5 metres a second. No push makes it faster than 100.
    pub fn push(&mut self, impulse: Vec3) {
        let change = impulse / self.figure.mass_kilograms;
        self.travel.velocity = held_to(self.travel.velocity + Vec3::new(change.x, 0.0, change.z), MOST_SPEED);
        if !self.figure.legs.is_empty() {
            self.height.rate = (self.height.rate + change.y).clamp(-MOST_SPEED, MOST_SPEED);
            // Its legs hold it as it is thrown up, and give way as it is thrown down.
            self.down.rate += change.y.clamp(0.0, height::MOST_HOLD);
        }
    }

    /// Writes the pose `between` the last two steps, from 0 to 1, over `posed`.
    pub fn pose(&self, between: f32, posed: &mut Posed) {
        let amount = between.clamp(0.0, 1.0);
        let stance = self.before.between(&self.now, &self.figure, amount);
        let moves = self.figure.moves_as_they_are(&stance);

        posed.palette.clear();
        posed.palette.extend(moves.iter().copied().map(DualQuat::from_pose));
        posed.contacts.clear();
        let feet = stance.feet.iter().enumerate();
        posed.contacts.extend(feet.map(|(leg, placed)| self.figure.contact(leg, placed, &moves)));
        posed.expressions.clear();
        let weights = self.before.weights.iter().zip(&self.now.weights);
        let weighted = (0..=u16::MAX)
            .map(ExpressionId)
            .zip(weights)
            .map(|(expression, (before, now))| Weighted { expression, weight: before + (now - before) * amount });
        posed.expressions.extend(weighted.filter(|shown| shown.weight > 0.0));
        let extents = self.figure.bones.iter().zip(&moves).filter(|(bone, _)| !bone.extent.is_empty());
        posed.bounds = extents.map(|(bone, pose)| extent::moved(bone.extent, *pose)).fold(Aabb::EMPTY, Aabb::union);
    }
}

/// How much of each expression shows, by what is wanted of it and what habits add.
fn shown(weights: &[Eased], habits: &[Playing]) -> Vec<f32> {
    let mut shown: Vec<f32> = weights.iter().map(|weight| weight.value).collect();
    for habit in habits {
        shown[usize::from(habit.expression().0)] += habit.weight();
    }
    for weight in &mut shown {
        *weight = weight.clamp(0.0, 1.0);
    }
    shown
}

/// `offset`, or as much of it as is `most` long.
fn held_to(offset: Vec3, most: f32) -> Vec3 {
    // One whose square is past what an `f32` holds has a length without end, and a direction all the same.
    if offset.length() <= most {
        offset
    } else {
        offset.normalize_or(Vec3::ZERO) * most
    }
}

/// The rotation that faces `heading`.
fn facing(heading: f32) -> Quat {
    Quat::from_axis_angle(Vec3::Y, heading)
}

/// The heading of a direction, or `None` for one that has none seen from above.
fn heading_of(direction: Vec3) -> Option<f32> {
    let level = Vec3::new(direction.x, 0.0, direction.z).normalize_or(Vec3::ZERO);
    let faces = level != Vec3::ZERO;
    faces.then(|| libm::atan2f(level.x, level.z))
}

/// Where a point of the form at rest is, seen from above, for a body at `place`.
fn home(point: Vec3, place: Vec3, heading: f32) -> Vec3 {
    place + facing(heading) * Vec3::new(point.x, 0.0, point.z)
}

fn is_sound(at: RigidPose) -> bool {
    let Quat { x, y, z, w } = at.rotation;
    let turned = [x, y, z, w];
    let numbers = turned.into_iter().chain(at.translation.to_array());
    numbers.into_iter().all(f32::is_finite) && turned.into_iter().any(|part| part != 0.0)
}

/// `turn` and then what is left over of an earlier one.
fn with_left_over(turn: Quat, left: Drifting) -> Quat {
    if left == Drifting::REST {
        turn
    } else {
        (turn_of(left.at) * turn).normalize()
    }
}
