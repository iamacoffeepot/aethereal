use super::Placed;
use crate::easing::soft_max;
use crate::foot::{Sole, SoleShape, Tether};
use crate::turn::{aligning, arc, holding};
use aethereal_data::Plain;
use aethereal_ichor_sdf::{BoneId, RigidPose};
use aethereal_math::Vec3;

/// The most of its length a leg is stretched to, so that its knee never locks.
const STRETCH: f32 = 0.9999;

/// The most a leg is stretched in the middle of its swing, and how far short of any bound that begins to be felt, at the
/// least and at the most, each as a part of its length.
const BENT_IN_AIR: f32 = 0.98;
const LEAST_BAND: f32 = 0.01;
const MOST_BAND: f32 = 0.045;

/// The part of a leg's length its knee must be off the line from hip to ankle for the form to say which way it bends.
const BENT: f32 = 0.01;

/// A leg at rest, in rest space.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct LegShape {
    pub hip: BoneId,
    pub knee: BoneId,
    pub ankle: BoneId,
    pub ball: BoneId,
    pub sole: SoleShape,
    hip_joint: Vec3,
    knee_joint: Vec3,
    ankle_joint: Vec3,
    /// Which way the knee goes as the leg bends.
    bend: Vec3,
}

impl LegShape {
    pub fn new(bones: [BoneId; 4], joints: [Vec3; 3], sole: SoleShape) -> Self {
        let [hip, knee, ankle, ball] = bones;
        let [hip_joint, knee_joint, ankle_joint] = joints;
        let down = (ankle_joint - hip_joint).normalize();
        let off = knee_joint - hip_joint;
        let aside = off - down * off.dot(down);
        let ahead = sole.ahead - down * sole.ahead.dot(down);
        let length = (knee_joint - hip_joint).length() + (ankle_joint - knee_joint).length();
        let bend = if aside.length() >= BENT * length {
            aside.normalize()
        } else {
            ahead.normalize_or(Vec3::Z)
        };
        Self { hip, knee, ankle, ball, sole, hip_joint, knee_joint, ankle_joint, bend }
    }

    /// Which of the leg's bones, from hip to ball, the one at `index` is.
    pub fn part(&self, index: usize) -> usize {
        let bones = [self.hip, self.knee, self.ankle, self.ball];
        bones.iter().position(|bone| usize::from(bone.0) == index).unwrap_or(0)
    }

    pub fn length(&self) -> f32 {
        self.thigh() + self.shin()
    }

    /// How far the hip must come down from `hip` to reach the ankle of `sole` with a leg that is `give` short of straight:
    /// below 0 where it is nearer than it need be.
    pub fn need(&self, hip: Vec3, sole: &Sole, give: f32) -> f32 {
        let away = sole.rear(&self.sole).apply(self.ankle_joint) - hip;
        let reach = self.length() * (STRETCH - give);
        let across = away.x * away.x + away.z * away.z;
        // Past its reach on the level no height would do, and the need is more than any body is let down.
        let under = reach * reach - across;
        if under > 0.0 {
            -away.y - libm::sqrtf(under)
        } else {
            f32::MAX
        }
    }

    /// The moves of the leg's bones from `parent`, the hip's parent's move, to its foot.
    pub fn solve(&self, parent: RigidPose, placed: &Placed, give: f32) -> [RigidPose; 4] {
        let hip = parent.apply(self.hip_joint);
        let (thigh, shin) = (self.thigh(), self.shin());
        let wanted = placed.sole.rear(&self.sole).apply(self.ankle_joint);
        let away = wanted - hip;
        let least = ((thigh - shin).abs() * 1.001).max(0.05 * thigh);
        let reach = away.length();
        let drawn = reach + (self.stretched(reach, placed.tether, give) - reach) * placed.loose;
        let distance = drawn.clamp(least, self.length() * STRETCH);
        let down = away.normalize_or(-Vec3::Y);

        // A foot in the air goes no farther than its leg. One on the ground stays where it stands.
        let sole = if placed.is_held() {
            placed.sole
        } else {
            placed.sole.moved(hip + down * distance - wanted)
        };

        // The knee goes round with the leg as that swings from rest, so it has a way to bend for a leg that points level ahead
        // or behind, and lacks one only for a leg that points straight up.
        let hangs = (self.ankle_joint - self.hip_joint).normalize();
        let swung = parent.rotation.conjugate() * down;
        let bend = parent.rotation * (arc(hangs, swung) * self.bend);
        let aside = (bend - down * bend.dot(down)).normalize_or(parent.rotation * self.sole.ahead);
        let along = (thigh * thigh - shin * shin + distance * distance) / (2.0 * distance);
        let out = libm::sqrtf((thigh * thigh - along * along).max(0.0));
        let knee = hip + down * along + aside * out;
        let ankle = hip + down * distance;

        let axis = down.cross(aside).normalize();
        let bone = |from: Vec3, to: Vec3, at: Vec3, end: Vec3| {
            let rest = (to - from).normalize();
            let rest_axis = hangs.cross(self.bend);
            let side = (rest_axis - rest * rest_axis.dot(rest)).normalize();
            holding(aligning(rest, side, (end - at).normalize(), axis), from, at)
        };
        [
            bone(self.hip_joint, self.knee_joint, hip, knee),
            bone(self.knee_joint, self.ankle_joint, knee, ankle),
            sole.rear(&self.sole),
            sole.fore(&self.sole),
        ]
    }

    /// How far the foot in the air of `placed` is to be moved so that its leg, from `hip`, is stretched no more than is seen.
    pub fn drawn_in(&self, hip: Vec3, placed: &Placed, give: f32) -> Vec3 {
        let away = placed.sole.rear(&self.sole).apply(self.ankle_joint) - hip;
        let (most, band) = self.stretch(placed.tether, give);
        let distance = away.length();
        away * ((most + band) / distance.max(most + band) - 1.0)
    }

    /// How long a leg is drawn whose foot, in the air, is `distance` from its hip. It stays a little bent, for in the last of
    /// its reach a leg's knee snaps straight.
    fn stretched(&self, distance: f32, tether: Tether, give: f32) -> f32 {
        let (most, band) = self.stretch(tether, give);
        -soft_max(-distance, -most, band)
    }

    /// The longest a leg is drawn whose foot is in the air, and how far to either side of that it is stopped, in metres.
    fn stretch(&self, tether: Tether, give: f32) -> (f32, f32) {
        let most = BENT_IN_AIR + (STRETCH - give * 0.5 - BENT_IN_AIR) * tether.straight;
        // The nearer straight it is let go, the later it is stopped, or it would be shorter in the air than on the ground.
        let least = LEAST_BAND + give;
        let band = least + (MOST_BAND - least) * tether.soft;
        (most * self.length(), band * self.length())
    }

    fn thigh(&self) -> f32 {
        (self.knee_joint - self.hip_joint).length()
    }

    fn shin(&self) -> f32 {
        (self.ankle_joint - self.knee_joint).length()
    }
}

#[cfg(test)]
mod tests {
    use super::LegShape;
    use crate::figure::Placed;
    use crate::foot::{Sole, SoleShape, Tether};
    use aethereal_ichor_sdf::{BoneId, RigidPose};
    use aethereal_math::{Quat, Vec3};

    #[test]
    fn a_knee_goes_round_with_its_leg() {
        // Catches a knee with no way to bend for a leg that points level ahead or behind, which spins there: as a bent leg
        // swings evenly from 100 degrees behind to 100 ahead, its knee moves no farther in any step than a leg's swing takes it.
        let ankle = Vec3::Y * 0.08;
        let sole = SoleShape {
            heel: Vec3::new(0.0, 0.0, -0.05),
            toe: Vec3::new(0.0, 0.0, 0.2),
            hinge: Vec3::new(0.0, 0.03, 0.12),
            ball: Vec3::Z * 0.12,
            ahead: Vec3::Z,
            up: Vec3::Y,
            side: Vec3::X,
        };
        let joints = [Vec3::Y * 0.9, Vec3::new(0.0, 0.5, 0.03), ankle];
        let leg = LegShape::new([0, 1, 2, 3].map(BoneId), joints, sole);
        let knee = |degrees: i16| {
            let swung = Quat::from_axis_angle(Vec3::X, -f32::from(degrees).to_radians());
            let wanted = joints[0] + swung * (ankle - joints[0]) * 0.8 + Vec3::X * 0.002;
            let laid = Sole { hinge: sole.hinge, laid: Quat::IDENTITY, rear_pitch: 0.0, fore_pitch: 0.0 };
            let off = wanted - laid.rear(&sole).apply(ankle);
            let tether = Tether { straight: 1.0, soft: 0.0 };
            let placed = Placed { sole: laid.moved(off), load: 1.0, tether, loose: 0.0 };
            leg.solve(RigidPose::IDENTITY, &placed, 0.0)[1].apply(joints[1])
        };
        for degrees in -100..100 {
            let moved = (knee(degrees + 1) - knee(degrees)).length();
            assert!(moved < 0.015, "at {degrees} degrees the knee moves {moved}");
        }
    }
}
