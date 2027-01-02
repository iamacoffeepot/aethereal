//! How a vertex's numbers are packed: directions, weights, and parts of a whole.

use crate::coat::Coat;
use crate::{Delta, MOST_DROPPED_WEIGHT, RestVertex};
use aethereal_ichor_sdf::{BoneId, Influences, MaterialId};
use aethereal_math::{Vec2, Vec3};

/// The bones a vertex keeps.
const KEPT: usize = 4;

/// What the weights of a vertex sum to.
const WHOLE: u16 = u16::MAX;

/// The bones that move a vertex, the heaviest first, and their weights, which sum to 65535. A place with no bone has a
/// weight of 0, and names the heaviest, so that every place names a bone that is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skin {
    pub bones: [u16; KEPT],
    pub weights: [u16; KEPT],
}

/// More weight than a vertex may drop: the heaviest bone that found no place, and the sum of all that did not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dropped {
    pub fifth: BoneId,
    pub weight: f32,
}

impl Skin {
    /// The skin of what one bone moves alone.
    pub fn whole(bone: BoneId) -> Self {
        Self { bones: [bone.0; KEPT], weights: [WHOLE, 0, 0, 0] }
    }

    /// The four heaviest of `influences`, scaled up to a whole, or what they would drop when that is too much.
    pub fn of(influences: &Influences) -> Result<Self, Dropped> {
        let (kept, light) = influences.bones().split_at(influences.bones().len().min(KEPT));
        let dropped = light.iter().map(|(_, pull)| pull).sum::<f32>() + influences.rest();
        if dropped > MOST_DROPPED_WEIGHT {
            if let Some((fifth, _)) = light.first() {
                return Err(Dropped { fifth: *fifth, weight: dropped });
            }
        }
        let Some(((heaviest, _), lighter)) = kept.split_first() else {
            return Ok(Self::whole(BoneId(0)));
        };

        let sum: f32 = kept.iter().map(|(_, pull)| pull).sum();
        let mut skin = Self::whole(*heaviest);
        for (place, (bone, pull)) in (1..).zip(lighter) {
            let weight = fraction16(pull / sum);
            skin.bones[place] = bone.0;
            skin.weights[place] = weight;
            // The heaviest takes what rounding leaves. The rest are each no more than it, so it never runs out.
            skin.weights[0] -= weight;
        }
        Ok(skin)
    }

    /// The weight `bone` has.
    pub fn weight(&self, bone: u16) -> u16 {
        self.bones.iter().zip(&self.weights).filter(|(held, _)| **held == bone).map(|(_, weight)| *weight).sum()
    }

    /// The most any bone's weight differs between this and `other`.
    pub fn furthest(&self, other: &Self) -> u16 {
        let bones = self.bones.iter().chain(&other.bones);
        bones.map(|bone| self.weight(*bone).abs_diff(other.weight(*bone))).max().unwrap_or(0)
    }
}

/// `part` of 65535, from 0 to all.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to 0 to 65535")]
pub fn fraction16(part: f32) -> u16 {
    libm::roundf(part.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16
}

/// `part` of 255, from 0 to all.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to 0 to 255")]
pub fn fraction8(part: f32) -> u8 {
    libm::roundf(part.clamp(0.0, 1.0) * f32::from(u8::MAX)) as u8
}

/// The unit `direction` as the octahedron's two coordinates, each a signed 16-bit fraction, the first in the low half:
/// what WGSL's `unpack2x16snorm` reads.
#[must_use]
pub fn pack_direction(direction: Vec3) -> u32 {
    let flat = direction / (direction.x.abs() + direction.y.abs() + direction.z.abs());
    let folded = if flat.z < 0.0 {
        fold(Vec2::new(flat.x, flat.y))
    } else {
        Vec2::new(flat.x, flat.y)
    };
    u32::from(signed16(folded.x)) | u32::from(signed16(folded.y)) << 16
}

/// The unit direction a vertex's `normal`, `mass_normal`, or `flow` holds: the reference the shader is held to.
pub fn unpack_direction(packed: u32) -> Vec3 {
    let [low, high, low_y, high_y] = packed.to_le_bytes();
    let flat = Vec2::new(unsigned16([low, high]), unsigned16([low_y, high_y]));
    let height = 1.0 - flat.x.abs() - flat.y.abs();
    let spread = if height < 0.0 {
        fold(flat)
    } else {
        flat
    };
    Vec3::new(spread.x, spread.y, height).normalize()
}

/// The lower half of the octahedron, turned out over the corners of the square its upper half fills, and back.
fn fold(flat: Vec2) -> Vec2 {
    let side = |part: f32| {
        if part < 0.0 {
            -1.0
        } else {
            1.0
        }
    };
    Vec2::new((1.0 - flat.y.abs()) * side(flat.x), (1.0 - flat.x.abs()) * side(flat.y))
}

#[expect(clippy::cast_possible_truncation, reason = "held to -32767 to 32767")]
fn signed16(part: f32) -> u16 {
    (libm::roundf(part.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).cast_unsigned()
}

fn unsigned16(bytes: [u8; 2]) -> f32 {
    f32::from(i16::from_le_bytes(bytes)) / f32::from(i16::MAX)
}

/// Packs a procedural surface sample into a [`RestVertex`].
#[must_use]
pub fn rest_vertex(
    position: Vec3,
    normal: Vec3,
    mass_normal: Vec3,
    flow: Vec3,
    skin: Skin,
    material: MaterialId,
    coat: &Coat,
) -> RestVertex {
    RestVertex {
        position,
        normal: pack_direction(normal),
        mass_normal: pack_direction(mass_normal),
        flow: pack_direction(flow),
        bones: skin.bones,
        weights: skin.weights,
        material: material.0,
        crest: coat.crest(),
        cover: coat.cover(),
        paint: coat.paint(),
        line: coat.line(),
        wash: coat.wash(),
    }
}

/// Appends little-endian `u32` triangle indices to `out`.
pub fn write_indices(indices: &[u32], out: &mut Vec<u8>) {
    out.reserve(indices.len() * 4);
    for index in indices {
        out.extend(index.to_le_bytes());
    }
}

/// Serializes `vertices` into the tightly packed 56-byte GPU vertex buffer layout.
#[must_use]
pub fn pack_vertices(vertices: &[RestVertex]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vertices.len() * RestVertex::BYTES);
    for vertex in vertices {
        vertex.write(&mut bytes);
    }
    bytes
}

/// Serializes `indices` into little-endian 32-bit index buffer bytes.
#[must_use]
pub fn pack_indices(indices: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(indices.len() * 4);
    write_indices(indices, &mut bytes);
    bytes
}

/// Serializes `deltas` into the tightly packed 16-byte GPU morph-delta storage layout.
#[must_use]
pub fn pack_deltas(deltas: &[Delta]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(deltas.len() * Delta::BYTES);
    for delta in deltas {
        delta.write(&mut bytes);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direction_comes_back_as_it_was_packed() {
        // Catches a fold that turns the lower half onto the wrong corner, or an axis on the seam sent to the other side.
        for step in 0_u16..4096 {
            let turn = f32::from(step) * 2.399_963;
            let height = f32::from(step) / 2047.5 - 1.0;
            let width = libm::sqrtf((1.0 - height * height).max(0.0));
            let direction = Vec3::new(width * libm::cosf(turn), height, width * libm::sinf(turn));
            let back = unpack_direction(pack_direction(direction));

            assert!((back - direction).length() < 1e-4, "{direction:?} came back {back:?}");
        }
    }

    #[test]
    fn weights_sum_to_a_whole_and_what_is_dropped_is_counted_together() {
        // Catches weights rounded one by one, which miss a whole, and bones each light enough to drop that together are
        // not.
        let thirds = [(BoneId(1), 1.0 / 3.0), (BoneId(2), 1.0 / 3.0), (BoneId(3), 1.0 / 3.0)];
        let sound = Skin::of(&Influences::gather(&mut thirds.to_vec()));
        let crowd = |light: f32| {
            let light = (4..8).map(|bone| (BoneId(bone), light));
            let heavy = (0..4).map(|bone| (BoneId(bone), 0.25));
            Skin::of(&Influences::gather(&mut heavy.chain(light).collect::<Vec<_>>()))
        };

        assert!(sound.is_ok_and(|skin| skin.weights.iter().map(|weight| u32::from(*weight)).sum::<u32>() == 65_535));
        assert!(crowd(0.9 / 4.0 / 512.0).is_ok());
        assert_eq!(
            crowd(0.9 / 512.0),
            Err(Dropped { fifth: BoneId(4), weight: 0.9 / 512.0 * 4.0 }),
            "each is under the bound, and all four are not"
        );
    }
}
