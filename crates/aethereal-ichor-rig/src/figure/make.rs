use super::extent::extents;
use super::{Figure, LegShape, RestBone, Role};
use crate::foot::SoleShape;
use crate::strand::Strand;
use crate::{Chain, GazeJoint, Habit, Hinge, Leg, RigRefused, RigSpec, STEP_NANOS, Sway};
use aethereal_ichor_sdf::{BoneId, ExpressionId, Form, LEAST_METERS, MOST_METERS, Parent};
use aethereal_math::Vec3;
use alloc::vec::Vec;
use core::f32::consts::PI;
use core::ops::RangeInclusive;

/// The longest a habit's times and a gaze's lag may be.
const HOUR_NANOS: u64 = 3_600_000_000_000;

const MASSES: RangeInclusive<f32> = 1e-6..=1e6;
const STIFFNESSES: RangeInclusive<f32> = 0.125..=30.0;
const DAMPINGS: RangeInclusive<f32> = 0.0..=4.0;

impl Figure {
    /// Reads both documents, or says the first thing wrong with either.
    pub fn new(form: &Form, spec: &RigSpec) -> Result<Self, RigRefused> {
        form.check()?;
        if !MASSES.contains(&spec.mass_kilograms) {
            return Err(RigRefused::Mass);
        }

        let bones = form.skeleton.bones.iter().zip(extents(form));
        let mut figure = Self {
            center: spec.center,
            mass_kilograms: spec.mass_kilograms,
            bones: bones
                .map(|(bone, extent)| RestBone {
                    parent: bone.parent,
                    joint: bone.rest.translation,
                    role: Role::Turned,
                    extent,
                })
                .collect(),
            legs: Vec::with_capacity(spec.legs.len()),
            strands: Vec::new(),
            hinges: Vec::with_capacity(spec.hinges.len()),
            expressions: form.expressions.iter().map(|expression| expression.name.clone()).collect(),
        };
        figure.named(spec.center)?;
        for leg in &spec.legs {
            figure.add_leg(leg)?;
        }
        for chain in &spec.chains {
            figure.add_chain(chain)?;
        }
        for hinge in &spec.hinges {
            figure.add_hinge(hinge)?;
        }
        for joint in &spec.gaze {
            figure.check_gaze(joint)?;
        }
        for (place, sway) in spec.sways.iter().enumerate() {
            figure.check_sway(sway, &spec.gaze, &spec.sways[..place])?;
        }
        for habit in &spec.habits {
            figure.check_habit(habit)?;
        }
        Ok(figure)
    }

    fn named(&self, bone: BoneId) -> Result<&RestBone, RigRefused> {
        self.bones.get(usize::from(bone.0)).ok_or(RigRefused::Bone { bone })
    }

    /// Gives `bone` to a leg or a chain, which no other has.
    fn give(&mut self, bone: BoneId, role: Role) -> Result<(), RigRefused> {
        let held = self.named(bone)?.role != Role::Turned;
        let centered = bone == self.center;
        if held || centered {
            return Err(RigRefused::Shared { bone });
        }
        self.bones[usize::from(bone.0)].role = role;
        Ok(())
    }

    /// Checks that each of `bones` is there, and that each but the first hangs from the one before it.
    fn check_linked(&self, bones: &[BoneId]) -> Result<(), RigRefused> {
        for bone in bones {
            self.named(*bone)?;
        }
        for pair in bones.windows(2) {
            if self.bone(pair[1]).parent != Parent::Bone(pair[0]) {
                return Err(RigRefused::Unlinked { bone: pair[1] });
            }
        }
        Ok(())
    }

    fn add_leg(&mut self, leg: &Leg) -> Result<(), RigRefused> {
        let bones = [leg.hip, leg.knee, leg.ankle, leg.ball];
        self.check_linked(&bones)?;
        let refused = RigRefused::Number { bone: leg.hip };
        let [hip, knee, ankle, hinge] = bones.map(|bone| self.bone(bone).joint);
        let sole = sole_shape(leg, hinge).ok_or(refused)?;
        let sized = [(hip, knee), (knee, ankle), (hip, ankle)].into_iter().all(|(from, to)| is_apart(from, to));
        if !sized {
            return Err(refused);
        }

        let role = Role::Leg(u16::try_from(self.legs.len()).unwrap_or(u16::MAX));
        for bone in bones {
            self.give(bone, role)?;
        }
        self.legs.push(LegShape::new(bones, [hip, knee, ankle], sole));
        Ok(())
    }

    fn add_chain(&mut self, chain: &Chain) -> Result<(), RigRefused> {
        self.check_linked(&chain.bones)?;
        let Some(first) = chain.bones.first() else {
            return Ok(());
        };
        let refused = RigRefused::Number { bone: *first };
        let stiff = STIFFNESSES.contains(&chain.stiffness);
        let damped = DAMPINGS.contains(&chain.damping);
        let wide = (0.0..=MOST_METERS).contains(&chain.radius_meters);
        let joints: Vec<Vec3> = chain.bones.iter().map(|bone| self.bone(*bone).joint).collect();
        let spread = joints.windows(2).all(|pair| is_apart(pair[0], pair[1]));
        if !(stiff && damped && wide && spread) {
            return Err(refused);
        }

        self.give(*first, Role::Carried)?;
        for place in 1..joints.len() {
            // The last bone is as long as the one before it, which ends where it begins.
            let joint = joints[place];
            let end = joints.get(place + 1).copied().unwrap_or(joint * 2.0 - joints[place - 1]);
            let strand = u16::try_from(self.strands.len()).unwrap_or(u16::MAX);
            self.give(chain.bones[place], Role::Strand(strand))?;
            self.strands.push(Strand::new(chain, chain.bones[place], joint, end));
        }
        Ok(())
    }

    fn add_hinge(&mut self, hinge: &Hinge) -> Result<(), RigRefused> {
        let Hinge { bone, expression, turn } = *hinge;
        self.give(bone, Role::Hinged(u16::try_from(self.hinges.len()).unwrap_or(u16::MAX)))?;
        if !is_turn(turn) {
            return Err(RigRefused::Number { bone });
        }
        self.check_known(expression)?;
        self.hinges.push(*hinge);
        Ok(())
    }

    fn check_known(&self, expression: ExpressionId) -> Result<(), RigRefused> {
        if usize::from(expression.0) < self.expressions.len() {
            Ok(())
        } else {
            Err(RigRefused::Expression { expression })
        }
    }

    fn check_gaze(&self, joint: &GazeJoint) -> Result<(), RigRefused> {
        let bone = joint.bone;
        if self.named(bone)?.role != Role::Turned {
            return Err(RigRefused::Shared { bone });
        }
        let shared = (0.0..=1.0).contains(&joint.share);
        let prompt = joint.lag_nanos <= HOUR_NANOS;
        if shared && prompt {
            Ok(())
        } else {
            Err(RigRefused::Number { bone })
        }
    }

    /// Checks a sway against what else would turn its bone: a role, the center's lean, a look, or a sway `before` it.
    fn check_sway(&self, sway: &Sway, gaze: &[GazeJoint], before: &[Sway]) -> Result<(), RigRefused> {
        let bone = sway.bone;
        let has_role = self.named(bone)?.role != Role::Turned;
        let leans = bone == self.center;
        let looks = gaze.iter().any(|joint| joint.bone == bone);
        let sways = before.iter().any(|other| other.bone == bone);
        if has_role || leans || looks || sways {
            return Err(RigRefused::Shared { bone });
        }

        let has_leg = usize::from(sway.leg) < self.legs.len();
        let turns = [sway.ahead, sway.behind, sway.running].into_iter().all(is_turn);
        if has_leg && turns {
            Ok(())
        } else {
            Err(RigRefused::Number { bone })
        }
    }

    fn check_habit(&self, habit: &Habit) -> Result<(), RigRefused> {
        let (expression, sound) = match *habit {
            Habit::Breath { expression, cycle_nanos, depth } => {
                let timed = (STEP_NANOS..=HOUR_NANOS).contains(&cycle_nanos);
                (expression, timed && (0.0..=1.0).contains(&depth))
            }
            Habit::Blink { expression, mean_nanos, shut_nanos, seed: _ } => {
                (expression, mean_nanos <= HOUR_NANOS && (STEP_NANOS..=mean_nanos / 2).contains(&shut_nanos))
            }
        };
        if sound {
            self.check_known(expression)
        } else {
            Err(RigRefused::Expression { expression })
        }
    }
}

/// Whether `turn` is an axis as long as a turn of at most half round. A longer one's short way is the other.
fn is_turn(turn: Vec3) -> bool {
    (0.0..=PI).contains(&turn.length())
}

/// Whether two places are far enough apart to give a direction, and not too far to be measured.
fn is_apart(from: Vec3, to: Vec3) -> bool {
    (LEAST_METERS..=MOST_METERS).contains(&(to - from).length())
}

/// A foot's shape, or `None` where its ball is not between its heel and its toe, or it points nowhere.
fn sole_shape(leg: &Leg, hinge: Vec3) -> Option<SoleShape> {
    let line = leg.toe - leg.heel;
    let level = Vec3::new(line.x, 0.0, line.z);
    let held = is_apart(Vec3::ZERO, level) && leg.heel.length() <= MOST_METERS;
    let part = (hinge - leg.heel).dot(level) / level.length_squared();
    let sound = held && part > 0.0 && part < 1.0;
    if !sound {
        return None;
    }

    let ahead = level.normalize();
    let along = line.normalize();
    let up = (Vec3::Y - along * along.y).normalize();
    Some(SoleShape {
        hinge,
        heel: leg.heel,
        ball: leg.heel + line * part,
        toe: leg.toe,
        ahead,
        up,
        side: up.cross(along).normalize(),
    })
}
