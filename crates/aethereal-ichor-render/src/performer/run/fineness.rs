//! Which of its levels each part is drawn at (ICDR-0004).

use crate::performer::Vantage;
use crate::performer::state::Cut;
use aethereal_ichor_mesh::BakedLevel;
use aethereal_ichor_rig::Posed;
use aethereal_math::{Aabb, Vec3};

/// The most of a pixel that a level's error may cover.
const MOST_PIXELS: f32 = 0.5;

/// How much nearer than where it got coarser a part comes before it gets finer again.
const RETURN: f32 = 0.8;

/// The five words that an indirect draw reads, in bytes.
pub const RECORD_BYTES: u64 = 20;

impl Cut {
    /// Whether it is drawn at one of several levels, and so by an indirect record.
    pub const fn has_levels(&self) -> bool {
        self.levels.len() > 1
    }

    /// The level it is to be drawn at in the pose, seen from `vantage`.
    pub fn picked(&self, posed: &Posed, vantage: &Vantage) -> u32 {
        let Some(bone) = posed.palette.get(usize::from(self.bone.0)) else {
            return self.drawn;
        };
        let meters = away(self.bounds, bone.undo(vantage.eye));
        level(&self.levels, self.drawn, meters * vantage.pixel_ratio)
    }

    /// The box about where the pose brings what it holds at rest.
    pub fn moved(&self, posed: &Posed) -> Aabb {
        let Some(bone) = posed.palette.get(usize::from(self.bone.0)) else {
            return Aabb::EMPTY;
        };
        self.bounds.corners().iter().fold(Aabb::EMPTY, |bounds, corner| bounds.including(bone.point(*corner)))
    }

    /// The indirect records of the level `drawn`: what is seen, and then what casts, which is one coarser, as no one
    /// sees a shadow's facets.
    pub fn records(&self, drawn: u32) -> Vec<u8> {
        let last = self.levels.len().saturating_sub(1);
        let at = |level: usize| &self.levels[level.min(last)];
        let seen = drawn as usize;
        let records = [at(seen), at(seen + 1)].map(|level| [level.indices, 1, level.first_index, 0, 0]);
        records.as_flattened().iter().flat_map(|word| word.to_le_bytes()).collect()
    }
}

/// The coarsest of `levels` that is off by less than half a pixel, where a pixel is `pixel_meters`, or the finest where
/// none is. One that is `drawn` stays until what it is drawn on has come well within where it would be too coarse.
fn level(levels: &[BakedLevel], drawn: u32, pixel_meters: f32) -> u32 {
    let coarsest = |pixel_meters: f32| {
        let is_fine = |level: &BakedLevel| level.error_meters < MOST_PIXELS * pixel_meters;
        let place = levels.iter().rposition(is_fine).unwrap_or(0);
        u32::try_from(place).unwrap_or(0)
    };
    drawn.clamp(coarsest(pixel_meters), coarsest(pixel_meters / RETURN))
}

/// How far `at` is from the nearest of `bounds`, and 0 within it.
fn away(bounds: Aabb, at: Vec3) -> f32 {
    (at.max(bounds.min).min(bounds.max) - at).length()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_ichor_mesh::Layer;
    use aethereal_ichor_rig::DualQuat;
    use aethereal_ichor_sdf::{BoneId, RigidPose};
    use aethereal_math::Quat;

    const LEVELS: [BakedLevel; 3] = [
        BakedLevel { error_meters: 0.0, first_index: 0, indices: 300 },
        BakedLevel { error_meters: 0.001, first_index: 300, indices: 90 },
        BakedLevel { error_meters: 0.003, first_index: 390, indices: 30 },
    ];

    /// A part a metre wide at rest about the origin, moved by the second bone, and drawn at its finest.
    fn cut() -> Cut {
        let bounds = Aabb { min: Vec3::splat(-0.5), max: Vec3::splat(0.5) };
        Cut {
            layer: Layer::Solid,
            label: aethereal_ichor_mesh::PartLabel::FormLayer(Layer::Solid),
            material: crate::pick::CutMaterial::Mixed,
            spans: Vec::new(),
            levels: LEVELS.to_vec(),
            drawn: 0,
            bone: BoneId(1),
            bounds,
        }
    }

    /// The levels drawn as a pixel grows and shrinks through `millimeters`.
    fn drawn(millimeters: &[f32]) -> Vec<u32> {
        let next = |held: &mut u32, pixel: &f32| {
            *held = level(&LEVELS, *held, pixel * 0.001);
            Some(*held)
        };
        millimeters.iter().scan(0, next).collect()
    }

    #[test]
    fn a_level_gets_coarser_at_half_a_pixel_and_finer_only_well_within_it() {
        // Catches a level that flickers where it changes, one that is held past where it is too coarse to be, and a
        // step of two levels taken as one.
        assert_eq!(drawn(&[1.0, 1.9, 2.1, 1.9, 1.7, 1.5, 1.9]), [0, 0, 1, 1, 1, 0, 0]);
        assert_eq!(drawn(&[7.0, 5.0, 4.7, 1.0, 7.0]), [2, 2, 1, 0, 2]);
    }

    #[test]
    fn what_casts_is_one_level_coarser_than_what_is_seen() {
        // Catches a shadow drawn from another part's run of indices, and one past the coarsest level.
        let cut = cut();
        let runs = |drawn| {
            let records = cut.records(drawn);
            let words: Vec<u32> = records.as_chunks().0.iter().map(|word| u32::from_le_bytes(*word)).collect();
            let runs: Vec<_> =
                words.as_chunks::<5>().0.iter().map(|[indices, .., first, _, _]| (*first, *indices)).collect();
            runs
        };
        assert_eq!(runs(0), [(0, 300), (300, 90)]);
        assert_eq!(runs(2), [(390, 30), (390, 30)]);
    }

    #[test]
    fn a_part_is_as_far_as_the_nearest_of_it() {
        // Catches a distance to the middle, from which long hair before the eye is drawn as if it were a metre off.
        let bounds = Aabb { min: Vec3::new(-1.0, 0.0, -1.0), max: Vec3::new(1.0, 2.0, 1.0) };
        let far = [Vec3::new(0.0, 1.0, 4.0), Vec3::new(0.5, 1.0, 0.5), Vec3::new(4.0, 6.0, 0.0)];
        assert_eq!(far.map(|at| away(bounds, at)), [3.0, 0.0, 5.0]);
    }

    #[test]
    fn a_part_is_as_far_as_where_its_bone_has_taken_it() {
        // Catches a distance to where a part is at rest: whoever walks away from the origin would be drawn by how far
        // the origin is.
        let walked =
            RigidPose { rotation: Quat::from_axis_angle(Vec3::Y, 1.0), translation: Vec3::new(30.0, 0.0, 0.0) };
        let still = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
        let palette = [still, walked].map(DualQuat::from_pose).to_vec();
        let posed = Posed { palette, ..Posed::EMPTY };
        let picked = |eye: Vec3| cut().picked(&posed, &Vantage { eye, pixel_ratio: 0.001 });

        assert_eq!([picked(Vec3::ZERO), picked(Vec3::new(30.0, 0.0, 2.0))], [2, 0]);
    }
}
