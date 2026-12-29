use aethereal_data::Plain;
use aethereal_ichor_sdf::MaterialId;
use aethereal_math::Vec3;

/// Told to [`Stage`](crate::Stage): how its picture lies on the paper. It opens as [`Mount::Open`].
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ichor.render.mount")]
pub enum Mount {
    /// To every edge, as a scene does.
    Open,
    /// As a sitter's portrait: paler behind her head, and run out into bare paper below her.
    Portrait {
        /// The middle of her head, in the world.
        head: Vec3,
        /// How high in the world her paint runs out.
        foot_meters: f32,
        /// How many metres one of her canvas's is, above 0.
        canvas_meters: f32,
        chinks: Chinks,
    },
}

/// What becomes of the open paper that her shoulders and the tips of her hair wall in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Chinks {
    /// It is painted over in shade, as nobody leaves white chinks there.
    Painted,
    /// So it is, but where one of its walls is of either material.
    WhiteBeside([MaterialId; 2]),
}

impl Mount {
    #[cfg(feature = "host")]
    pub fn is_sound(self) -> bool {
        match self {
            Self::Open => true,
            Self::Portrait { head, foot_meters, canvas_meters, .. } => {
                let is_finite = head.to_array().into_iter().chain([foot_meters, canvas_meters]).all(f32::is_finite);
                is_finite && canvas_meters > 0.0
            }
        }
    }
}

#[cfg(feature = "host")]
impl Chinks {
    /// The numbers `Census` has for the materials that leave them white, or 0, which it has for none.
    #[must_use]
    pub fn census(self) -> [f32; 2] {
        match self {
            Self::Painted => [0.0; 2],
            Self::WhiteBeside(materials) => materials.map(|material| f32::from(1 + material.0 % 255)),
        }
    }
}
