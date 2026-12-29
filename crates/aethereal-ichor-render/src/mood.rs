use crate::hand::Hand;
use aethereal_data::Plain;
use aethereal_math::Vec3;

/// The light a scene is painted in, on characters and world alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.ichor.render.mood")]
pub enum StorybookMood {
    /// Cool north light on cream paper.
    #[default]
    MorningAtelierPaper,
    /// A low warm key against umber.
    GoldenRembrandt,
    /// Moonlight on indigo, with a silver rim.
    MoonlitDream,
    /// A low candle, and cool dark around it.
    CandlelitEmber,
}

/// Told to [`Stage`](crate::Stage): the mood to turn to, over so long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ichor.render.set_mood")]
pub struct SetMood {
    /// The mood.
    pub mood: StorybookMood,
    /// How long the turn takes. At 0 it is there at the next frame.
    pub over_nanos: u64,
}

/// A mood's lights and paper, or what is between two moods'. Colours are linear.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Palette {
    /// Toward the key light: of any length above nothing.
    pub key_toward: Vec3,
    pub key: Vec3,
    /// The light from above, and what the ground sends back.
    pub sky: Vec3,
    pub bounce: Vec3,
    pub rim: Vec3,
    /// How close to an edge the grazing light keeps.
    pub rim_sharpness: f32,
    /// The least light shown.
    pub floor: Vec3,
    pub ink: Vec3,
    /// How much of a line is laid at the heaviest.
    pub ink_strength: f32,
    /// What a sitter is painted by.
    pub hand: Hand,
}

#[cfg(feature = "host")]
impl StorybookMood {
    #[must_use]
    pub const fn palette(self) -> Palette {
        match self {
            Self::MorningAtelierPaper => Palette {
                key_toward: Vec3::new(-0.45, 0.74, 0.50),
                key: Vec3::new(0.80, 0.76, 0.70),
                sky: Vec3::new(0.38, 0.41, 0.47),
                bounce: Vec3::new(0.30, 0.27, 0.27),
                rim: Vec3::new(0.10, 0.10, 0.11),
                rim_sharpness: 4.0,
                floor: Vec3::new(0.034, 0.030, 0.034),
                ink: Vec3::new(0.085, 0.045, 0.030),
                ink_strength: 0.85,
                hand: Hand::ATELIER,
            },
            Self::GoldenRembrandt => Palette {
                key_toward: Vec3::new(-0.72, 0.50, 0.48),
                key: Vec3::new(1.05, 0.78, 0.46),
                sky: Vec3::new(0.20, 0.18, 0.21),
                bounce: Vec3::new(0.25, 0.16, 0.12),
                rim: Vec3::new(0.34, 0.22, 0.10),
                rim_sharpness: 3.5,
                floor: Vec3::new(0.040, 0.026, 0.022),
                ink: Vec3::new(0.050, 0.022, 0.014),
                ink_strength: 0.85,
                hand: Hand::REMBRANDT,
            },
            Self::MoonlitDream => Palette {
                key_toward: Vec3::new(0.52, 0.69, 0.50),
                key: Vec3::new(0.44, 0.52, 0.80),
                sky: Vec3::new(0.18, 0.22, 0.42),
                bounce: Vec3::new(0.17, 0.13, 0.24),
                rim: Vec3::new(0.42, 0.62, 0.92),
                rim_sharpness: 2.6,
                floor: Vec3::new(0.022, 0.024, 0.052),
                ink: Vec3::new(0.014, 0.014, 0.050),
                ink_strength: 0.80,
                hand: Hand::MOONLIT,
            },
            Self::CandlelitEmber => Palette {
                key_toward: Vec3::new(-0.62, 0.30, 0.72),
                key: Vec3::new(1.02, 0.60, 0.28),
                sky: Vec3::new(0.14, 0.13, 0.22),
                bounce: Vec3::new(0.24, 0.12, 0.08),
                rim: Vec3::new(0.26, 0.30, 0.52),
                rim_sharpness: 3.0,
                floor: Vec3::new(0.040, 0.024, 0.030),
                ink: Vec3::new(0.040, 0.016, 0.016),
                ink_strength: 0.85,
                hand: Hand::CANDLELIT,
            },
        }
    }
}

#[cfg(feature = "host")]
impl Palette {
    /// `part` of the way from this to `to`.
    pub fn toward(self, to: Self, part: f32) -> Self {
        let blend = |from: Vec3, to: Vec3| from + (to - from) * part;
        let mix = |from: f32, to: f32| (to - from).mul_add(part, from);
        Self {
            key_toward: blend(self.key_toward, to.key_toward),
            key: blend(self.key, to.key),
            sky: blend(self.sky, to.sky),
            bounce: blend(self.bounce, to.bounce),
            rim: blend(self.rim, to.rim),
            rim_sharpness: mix(self.rim_sharpness, to.rim_sharpness),
            floor: blend(self.floor, to.floor),
            ink: blend(self.ink, to.ink),
            ink_strength: mix(self.ink_strength, to.ink_strength),
            hand: self.hand.toward(to.hand, part),
        }
    }
}
