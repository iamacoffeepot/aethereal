#[cfg(feature = "host")]
use crate::stage::Block;
use aethereal_data::Plain;
use aethereal_ichor_sdf::MaterialId;
use aethereal_math::Vec3;

/// The most any channel of an emission may be: a target of floats holds at most 65504.
#[cfg(feature = "host")]
const MOST_EMISSION: f32 = 64.0;

/// What a surface is made of, as its author writes it.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Material {
    /// What it is painted in.
    pub medium: Medium,
    /// How wide a glossy medium's highlight is, from 0 to 1.
    pub roughness: f32,
    /// A veil's alpha, seen face on, from 0 to below 1.
    pub cover: f32,
    /// Its colour, linear, each channel from 0 to 1.
    pub base: Vec3,
    /// How strongly the paper shows, from 0 to 1.
    pub granulation: f32,
    /// The light it gives, linear, each channel from 0 to 64. What is past 1 blooms.
    pub emission: Vec3,
    /// Its share of the mood's grazing light, from 0 to 1.
    pub rim: f32,
    /// How far across the air carries the tips of its ribbons at most, from 0 to 1, in metres. A ribbon goes by how far
    /// along it a place is, and a solid of the material does not move. At most six tenths of the length of its shortest
    /// ribbon keeps every one within an eighth of its length in any wind, and more draws them out.
    pub sway_meters: f32,
}

/// What a surface is painted in, which says how it takes the light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Medium {
    /// Wet watercolour, whose shadows are modelled by blush.
    Skin,
    /// Wet watercolour that brightens toward its foot, with a catchlight.
    Iris,
    /// Coloured pencil along the lock, with a band of light across it.
    Hair,
    /// A broad wash, hatched in its shadows.
    Cloth,
    /// Antique metal in painted planes, with a small cream glint and patina in its grooves. Its darks are brass's.
    Brass,
    /// Enamel where its pigment has colour, and leatherette where it is near black.
    Enamel,
    /// A broad wash over dry brush.
    Stone,
    /// Dry brush along the grain.
    Bark,
    /// A wash that light comes through from behind.
    Foliage,
    /// Glass, metal, or water, with a crisp highlight.
    Gloss,
    /// Wet ink, violet where it thins.
    Ink,
    /// A round lens on a veil, whose base is the light it lets through where its wash is laid once. It has no cover: it
    /// tints what is behind it channel by channel, and shines toward the key. A vertex says where on the lens it is by how
    /// far across and along its ribbon it is, 0 to 1 from edge to edge, and by its flow, which is up.
    Glass,
}

impl Medium {
    /// Its number in the shaders' `media`.
    #[cfg(feature = "host")]
    const fn code(self) -> u32 {
        match self {
            Self::Skin => 0,
            Self::Iris => 1,
            Self::Hair => 2,
            Self::Cloth => 3,
            Self::Brass => 4,
            Self::Enamel => 5,
            Self::Stone => 6,
            Self::Bark => 7,
            Self::Foliage => 8,
            Self::Gloss => 9,
            Self::Ink => 10,
            Self::Glass => 11,
        }
    }
}

/// Why a list of materials is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialsRefused {
    Count { given: u32, named: u16 },
    Material { material: MaterialId },
}

#[cfg(feature = "host")]
impl Material {
    fn is_sound(&self) -> bool {
        let part = |value: f32| (0.0..=1.0).contains(&value);
        let shares =
            [self.roughness, self.granulation, self.rim, self.sway_meters].into_iter().chain(self.base.to_array());
        let are_shares = shares.into_iter().all(part);
        let is_seen_through = (0.0..1.0).contains(&self.cover);
        let glows = self.emission.to_array().into_iter().all(|channel| (0.0..=MOST_EMISSION).contains(&channel));
        are_shares && is_seen_through && glows
    }

    /// Whether `materials` are as many as a document says and each in its range.
    pub fn check(materials: &[Self], named: u16) -> Result<(), MaterialsRefused> {
        if materials.len() != usize::from(named) {
            let given = u32::try_from(materials.len()).unwrap_or(u32::MAX);
            return Err(MaterialsRefused::Count { given, named });
        }
        for (place, material) in (0..).zip(materials) {
            if !material.is_sound() {
                return Err(MaterialsRefused::Material { material: MaterialId(place) });
            }
        }
        Ok(())
    }

    /// The rows of `materials` as the shaders' `Row`s are laid out: 48 bytes each. A form of no materials has one, as
    /// storage holds something.
    #[must_use]
    pub fn rows(materials: &[Self]) -> Vec<u8> {
        let mut block = Block::default();
        for each in materials {
            block.vector(each.base, each.roughness);
            block.vector(each.emission, each.granulation);
            block.whole(each.medium.code());
            block.floats(&[each.cover, each.rim, each.sway_meters]);
        }
        if materials.is_empty() {
            block.floats(&[0.0; 12]);
        }
        block.into_bytes()
    }
}

#[cfg(all(test, feature = "host"))]
mod tests {
    use super::*;

    const PAPER: Material = Material {
        medium: Medium::Cloth,
        roughness: 1.0,
        cover: 0.0,
        base: Vec3::ONE,
        granulation: 0.0,
        emission: Vec3::new(0.0, 64.0, 0.0),
        rim: 1.0,
        sway_meters: 1.0,
    };

    #[test]
    fn a_material_at_the_ends_of_its_ranges_is_taken_and_one_past_them_is_refused_at_its_place() {
        // Catches a range left out or shut at the wrong end: a cover of 1 has no optical depth, and one bad emission
        // is spread over the picture by the blur.
        assert_eq!(Material::check(&[PAPER, PAPER], 2), Ok(()));
        let bad = [
            Material { roughness: 1.01, ..PAPER },
            Material { cover: 1.0, ..PAPER },
            Material { base: Vec3::new(0.0, -0.01, 0.0), ..PAPER },
            Material { granulation: f32::NAN, ..PAPER },
            Material { emission: Vec3::new(0.0, 0.0, 64.5), ..PAPER },
            Material { emission: Vec3::new(f32::INFINITY, 0.0, 0.0), ..PAPER },
            Material { rim: -0.1, ..PAPER },
            Material { sway_meters: f32::NAN, ..PAPER },
        ];
        for material in bad {
            let refused = Err(MaterialsRefused::Material { material: MaterialId(1) });
            assert_eq!(Material::check(&[PAPER, material], 2), refused, "{material:?}");
        }

        assert_eq!(Material::check(&[PAPER], 2), Err(MaterialsRefused::Count { given: 1, named: 2 }));
    }
}
