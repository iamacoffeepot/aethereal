use aethereal_ichor_sdf::{BoneId, Parent, Skeleton};
use aethereal_math::Vec3;

/// Which way the grain runs where nothing says: down, as cloth hangs.
const DOWN: Vec3 = Vec3::new(0.0, -1.0, 0.0);

/// The least a direction may leave along a surface and still say which way.
const LEAST_ALONG: f32 = 1.0 / 64.0;

/// Which way the grain of a solid runs at each bone: along the limb, from the bone toward those it carries. A bone that
/// carries none goes on as its parent does, and one that stands alone runs down.
#[derive(Debug, Clone, PartialEq)]
pub struct Grains(Vec<Vec3>);

impl Grains {
    pub fn of(skeleton: &Skeleton) -> Self {
        let at = |bone: BoneId| skeleton.bones[usize::from(bone.0)].rest.translation;
        let mut grains = vec![Vec3::ZERO; skeleton.bones.len()];
        for bone in &skeleton.bones {
            if let Parent::Bone(parent) = bone.parent {
                grains[usize::from(parent.0)] += (bone.rest.translation - at(parent)).normalize_or(Vec3::ZERO);
            }
        }

        // A parent comes before its child, so its grain is settled first.
        for (place, bone) in skeleton.bones.iter().enumerate() {
            let onward = match bone.parent {
                Parent::Root => DOWN,
                Parent::Bone(parent) => grains[usize::from(parent.0)],
            };
            grains[place] = grains[place].normalize_or(onward);
        }
        Self(grains)
    }

    /// The grain of `bone`.
    pub fn at(&self, bone: u16) -> Vec3 {
        self.0.get(usize::from(bone)).copied().unwrap_or(DOWN)
    }
}

/// `grain` laid along a surface that faces `normal`: down it where the grain stands on it, and forward where down does
/// too.
pub fn laid(grain: Vec3, normal: Vec3) -> Vec3 {
    let along = |direction: Vec3| direction - normal * normal.dot(direction);
    let directions = [grain, DOWN, Vec3::Z];
    let found = directions.into_iter().map(along).find(|along| along.length() >= LEAST_ALONG);
    found.unwrap_or(Vec3::Z).normalize()
}
