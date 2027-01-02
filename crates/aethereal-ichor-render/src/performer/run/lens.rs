//! The lenses that an entity wears, found in the glass it is drawn with: light comes through them to the skin behind
//! (ICDR-0004). One that takes its glasses off throws none.

use crate::stage::Block;
use crate::{Material, Medium};
use aethereal_data::Plain;
use aethereal_ichor_mesh::{RestVertex, unpack_direction};
use aethereal_ichor_sdf::{BoneId, MaterialId};
use aethereal_math::{Vec2, Vec3};

/// The most lenses that light is thrown through. Of any more it is not.
const MOST_LENSES: usize = 2;

/// A round lens at rest.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Lens {
    middle: Vec3,
    radius: f32,
    normal: Vec3,
    /// What moves it, as its vertices say: a part that is baked from a form is of many bones, and names none.
    bone: BoneId,
    /// Which material slot supplied its glass tint, so in-place material updates can refresh `glass`.
    material: MaterialId,
    /// What it lets through, as its material says.
    glass: Vec3,
}

/// Where on its lens a vertex says it is, in shares of the radius.
fn on_lens(vertex: &RestVertex) -> Vec2 {
    let [_, _, across, up] = vertex.wash.map(|part| f32::from(part) / 127.5 - 1.0);
    Vec2::new(across, up)
}

/// What one triangle of glass says of the lens it is of, at rest and in metres.
#[derive(Debug, Clone, Copy)]
struct Told {
    middle: Vec3,
    radius: f32,
    normal: Vec3,
    bone: BoneId,
    material: MaterialId,
    glass: Vec3,
    /// How far apart the two corners it is told by are, in shares of the radius: the farther, the truer.
    span: f32,
}

impl Told {
    /// What the edge from `one` to `other` says. One that is a point on its lens, or in the world, says nothing.
    fn by(one: &RestVertex, other: &RestVertex, material: MaterialId, glass: Vec3) -> Option<Self> {
        let span = (on_lens(one) - on_lens(other)).length();
        let radius = (one.position - other.position).length() / span;
        let is_told = radius.is_finite() && radius > 0.0;
        let (normal, up, at) = (unpack_direction(one.normal), unpack_direction(one.flow), on_lens(one));
        let middle = one.position - (normal.cross(up) * at.x + up * at.y) * radius;
        is_told.then_some(Self { middle, radius, normal, bone: BoneId(one.bones[0]), material, glass, span })
    }
}

impl Lens {
    /// The lenses that `triangles` of `vertices` are of. Each says where on its lens it is, so each tells the whole of
    /// it, and one whose middle is inside a lens already found is of that one.
    pub fn found(vertices: &[RestVertex], triangles: &[[u32; 3]], materials: &[Material]) -> Vec<Self> {
        let mut lenses: Vec<Told> = Vec::new();
        for told in triangles.iter().filter_map(|triangle| told(vertices, *triangle, materials)) {
            match lenses.iter_mut().find(|lens| (lens.middle - told.middle).length() < lens.radius) {
                Some(lens) if lens.span < told.span => *lens = told,
                Some(_) => {}
                None => lenses.push(told),
            }
        }

        let laid = |told: Told| Self {
            middle: told.middle,
            radius: told.radius,
            normal: told.normal,
            bone: told.bone,
            material: told.material,
            glass: told.glass,
        };
        lenses.into_iter().map(laid).take(MOST_LENSES).collect()
    }

    /// Which material slot supplied this lens's tint.
    #[must_use]
    pub const fn material(self) -> MaterialId {
        self.material
    }

    /// The current glass tint colour.
    pub const fn glass(self) -> Vec3 {
        self.glass
    }

    /// Returns this lens with its glass tint updated to `glass`.
    #[must_use]
    pub const fn with_glass(self, glass: Vec3) -> Self {
        Self { glass, ..self }
    }

    /// `lenses` as the shader's `Entity` holds them. One that is not there has no radius.
    pub fn write_all(lenses: &[Self], block: &mut Block) {
        for place in 0..MOST_LENSES {
            match lenses.get(place) {
                Some(lens) => {
                    block.vector(lens.middle, lens.radius);
                    block.vector(lens.normal, f32::from(lens.bone.0));
                    block.vector(lens.glass, 0.0);
                }
                None => (0..3).for_each(|_| block.vector(Vec3::ZERO, 0.0)),
            }
        }
    }
}

/// What the longest edge of a triangle says of its lens, if it is of glass.
fn told(vertices: &[RestVertex], triangle: [u32; 3], materials: &[Material]) -> Option<Told> {
    let [one, two, three] = triangle.map(|corner| vertices.get(corner as usize));
    let (one, two, three) = (one?, two?, three?);
    let material = materials.get(usize::from(one.material)).filter(|material| material.medium == Medium::Glass)?;
    let edges = [(one, two), (two, three), (three, one)];
    let told = edges.into_iter().filter_map(|(from, to)| Told::by(from, to, MaterialId(one.material), material.base));
    told.max_by(|one, other| one.span.total_cmp(&other.span))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_ichor_mesh::pack_direction;

    /// The rim of a disc of `material` about `middle`, `radius` metres wide to each side, that faces `+Z` and that
    /// `bone` moves: no vertex is at its middle, as a converted lens has none.
    fn disc(middle: Vec3, radius: f32, material: u16, bone: u16) -> Vec<RestVertex> {
        let normal = pack_direction(Vec3::Z);
        let vertex = |[across, up]: [u8; 2]| {
            let share = |part: u8| f32::from(part) / 127.5 - 1.0;
            RestVertex {
                position: middle + Vec3::new(-share(across), share(up), 0.0) * radius,
                normal,
                mass_normal: normal,
                flow: pack_direction(Vec3::Y),
                bones: [bone; 4],
                weights: [65_535, 0, 0, 0],
                material,
                crest: 0,
                cover: 0,
                paint: [0, 128, 128, 0],
                line: [0; 4],
                wash: [128, 0, across, up],
            }
        };
        [[255, 128], [128, 255], [0, 128], [128, 0]].map(vertex).into()
    }

    fn material(medium: Medium, base: Vec3) -> Material {
        let [roughness, cover, granulation, rim] = [0.5, 0.0, 0.0, 0.0];
        Material { medium, roughness, cover, base, granulation, emission: Vec3::ZERO, rim, sway_meters: 0.0 }
    }

    #[test]
    fn each_lens_is_found_once_and_where_it_is() {
        // Catches two lenses taken for one, a radius drawn out by the other lens, one looked for by a vertex at its
        // middle, one carried by another's bone, and silk taken for glass.
        let rose = Vec3::new(0.9, 0.6, 0.7);
        let materials = [material(Medium::Cloth, Vec3::ONE), material(Medium::Glass, rose)];
        let (left, right) = (Vec3::new(0.03, 1.5, 0.1), Vec3::new(-0.03, 1.5, 0.1));
        let vertices = [disc(left, 0.02, 1, 7), disc(Vec3::ZERO, 0.3, 0, 0), disc(right, 0.025, 1, 9)].concat();
        let triangles = [0, 4, 8].map(|first| [[first, first + 1, first + 2], [first, first + 2, first + 3]]).concat();
        let lenses = Lens::found(&vertices, &triangles, &materials);
        let wanted = [(left, 0.02, BoneId(7)), (right, 0.025, BoneId(9))];
        assert_eq!(lenses.len(), wanted.len(), "{lenses:?}");
        for (lens, (middle, radius, bone)) in lenses.iter().zip(wanted) {
            assert!((lens.middle - middle).length() < 0.002, "{lens:?} is not at {middle:?}");
            assert!((lens.radius - radius).abs() < 0.001, "{lens:?} is not {radius} wide");
            assert!((lens.normal - Vec3::Z).length() < 0.001, "{lens:?} faces the wrong way");
            assert_eq!((lens.glass, lens.bone), (rose, bone));
        }
    }
}
