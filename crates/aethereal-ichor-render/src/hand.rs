//! What a mood is to the hand that paints a sitter: its three lights, its shade, and its paper (ICDR-0004).

use aethereal_data::Plain;
#[cfg(feature = "host")]
use aethereal_math::Vec3;

/// Each is four numbers, as `Scene` in `scene.wesl` says of the field of the same name. Colours are linear, and ways
/// toward a light are the world's.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Hand {
    /// Toward the key, and what is left of it in a cast shadow.
    pub key: [f32; 4],
    pub key_tint: [f32; 4],
    pub shade_tint: [f32; 4],
    pub shade_hues: [f32; 4],
    pub fill: [f32; 4],
    pub fill_tint: [f32; 4],
    pub rim: [f32; 4],
    pub rim_tint: [f32; 4],
    pub paper: [f32; 4],
    pub wash_thin: [f32; 4],
    pub wash_pool: [f32; 4],
    pub glow: [f32; 4],
    pub glow_place: [f32; 4],
    /// How much of the picture each of four sheets has, which come to 1: each has blots of its own.
    pub sheets: [f32; 4],
}

#[cfg(feature = "host")]
impl Hand {
    /// Of [`StorybookMood::MorningAtelierPaper`].
    pub const ATELIER: Self = Self {
        key: [-0.4477, 0.7431, 0.4973, 0.26],
        key_tint: [1.06, 1.01, 0.95, 0.016],
        shade_tint: [0.95, 1.01, 1.1, 0.78],
        shade_hues: [0.02, -0.034, 0.016, -0.03],
        fill: [0.8152, 0.2756, 0.5094, 0.34],
        fill_tint: [0.84, 0.92, 1.14, 0.0],
        rim: [0.6824, 0.5, -0.5332, 0.16],
        rim_tint: [0.8, 0.94, 1.15, 0.0],
        paper: [0.9216, 0.855, 0.7231, 0.9],
        wash_thin: [0.8228, 0.7231, 0.552, 0.95],
        wash_pool: [0.3968, 0.4851, 0.5395, 0.6],
        glow: [0.9647, 0.8796, 0.7157, 0.34],
        glow_place: [-0.3, -0.22, 0.42, 0.0],
        sheets: [1.0, 0.0, 0.0, 0.0],
    };

    /// Of [`StorybookMood::GoldenRembrandt`].
    pub const REMBRANDT: Self = Self {
        key: [-0.718, 0.5, 0.4843, 0.08],
        key_tint: [1.25, 1.03, 0.74, 0.011],
        shade_tint: [0.9, 0.86, 1.0, 0.98],
        shade_hues: [0.026, -0.036, 0.032, -0.032],
        fill: [0.8864, -0.2419, 0.3947, 0.34],
        fill_tint: [1.12, 0.78, 0.62, 0.0],
        rim: [0.6679, 0.4384, -0.6014, 1.15],
        rim_tint: [1.7, 1.05, 0.44, 0.0],
        paper: [0.9387, 0.8388, 0.6445, 0.9],
        wash_thin: [0.8714, 0.6038, 0.305, 1.0],
        wash_pool: [0.5841, 0.2747, 0.1441, 0.6],
        glow: [1.0, 0.8148, 0.4564, 0.4],
        glow_place: [-0.34, -0.12, 0.36, 0.0],
        sheets: [0.0, 1.0, 0.0, 0.0],
    };

    /// Of [`StorybookMood::MoonlitDream`].
    pub const MOONLIT: Self = Self {
        key: [0.5174, 0.6947, 0.4997, 0.12],
        key_tint: [0.89, 0.92, 1.25, 0.013],
        shade_tint: [0.6, 0.64, 0.96, 0.8],
        shade_hues: [0.022, -0.026, 0.018, -0.04],
        fill: [-0.6533, -0.5592, 0.5104, 0.95],
        fill_tint: [1.3, 0.72, 0.26, 0.0],
        rim: [-0.6197, 0.5878, -0.52, 0.7],
        rim_tint: [0.66, 0.86, 1.32, 0.0],
        paper: [0.8148, 0.8388, 0.8714, 0.8],
        wash_thin: [0.0497, 0.107, 0.2874, 1.12],
        wash_pool: [0.0091, 0.0194, 0.0802, 0.42],
        glow: [0.3968, 0.5271, 0.7454, 0.17],
        glow_place: [0.27, -0.26, 0.26, 1.0],
        sheets: [0.0, 0.0, 1.0, 0.0],
    };

    /// Of [`StorybookMood::CandlelitEmber`].
    pub const CANDLELIT: Self = Self {
        key: [-0.5624, -0.4067, 0.7199, 0.16],
        key_tint: [1.3, 1.02, 0.76, 0.016],
        shade_tint: [0.72, 0.65, 0.8, 0.92],
        shade_hues: [0.022, -0.03, 0.024, -0.03],
        fill: [0.6436, 0.6691, 0.3716, 0.22],
        fill_tint: [0.6, 0.68, 1.15, 0.0],
        rim: [0.5547, 0.5592, -0.6161, 0.45],
        rim_tint: [0.66, 0.76, 1.2, 1.5],
        paper: [0.8228, 0.6939, 0.4678, 1.0],
        wash_thin: [0.5841, 0.3864, 0.1845, 1.0],
        wash_pool: [0.2705, 0.147, 0.0908, 0.6],
        glow: [0.9387, 0.6867, 0.314, 0.42],
        glow_place: [-0.26, 0.2, 0.3, 0.0],
        sheets: [0.0, 0.0, 0.0, 1.0],
    };

    /// `part` of the way from this to `to`. Its lights come from ways as long as theirs did, and one sheet fades into the
    /// other.
    pub fn toward(self, to: Self, part: f32) -> Self {
        let mut blended = to;
        for (blended, from) in blended.rows_mut().into_iter().zip(self.rows()) {
            for (to, from) in blended.iter_mut().zip(from) {
                *to = (*to - from).mul_add(part, from);
            }
        }
        for light in [&mut blended.key, &mut blended.fill, &mut blended.rim] {
            let [x, y, z, _] = *light;
            let way = Vec3::new(x, y, z).normalize();
            light[..3].copy_from_slice(&way.to_array());
        }
        blended
    }

    /// Toward where a sitter's shadow is cast from: the key, but from no lower than 5 degrees up, as a light below her
    /// would throw it up over her face.
    pub fn casts_from(&self) -> Vec3 {
        const LEAST_RISE: f32 = 0.0872;
        let [x, y, z, _] = self.key;
        let level = Vec3::new(x, 0.0, z);
        if y >= LEAST_RISE {
            return Vec3::new(x, y, z).normalize();
        }
        level.normalize() * LEAST_RISE.mul_add(-LEAST_RISE, 1.0).sqrt() + Vec3::Y * LEAST_RISE
    }

    /// Its rows, in the order the shaders' `Scene` holds them.
    pub const fn rows(&self) -> [[f32; 4]; 14] {
        [
            self.key,
            self.key_tint,
            self.shade_tint,
            self.shade_hues,
            self.fill,
            self.fill_tint,
            self.rim,
            self.rim_tint,
            self.paper,
            self.wash_thin,
            self.wash_pool,
            self.glow,
            self.glow_place,
            self.sheets,
        ]
    }

    const fn rows_mut(&mut self) -> [&mut [f32; 4]; 14] {
        [
            &mut self.key,
            &mut self.key_tint,
            &mut self.shade_tint,
            &mut self.shade_hues,
            &mut self.fill,
            &mut self.fill_tint,
            &mut self.rim,
            &mut self.rim_tint,
            &mut self.paper,
            &mut self.wash_thin,
            &mut self.wash_pool,
            &mut self.glow,
            &mut self.glow_place,
            &mut self.sheets,
        ]
    }
}

#[cfg(all(test, feature = "host"))]
mod tests {
    use super::*;

    #[test]
    fn a_candle_below_a_face_casts_from_just_above_the_level() {
        // Catches a shadow thrown up over a face from under it, one that falls to another side than the light, and a light
        // from above that is lowered.
        let toward = |hand: Hand| Vec3::new(hand.key[0], hand.key[1], hand.key[2]);
        let (candle, cast) = (toward(Hand::CANDLELIT), Hand::CANDLELIT.casts_from());
        let rise = cast.y.asin().to_degrees();

        assert!((rise - 5.0).abs() < 0.01 && (cast.length() - 1.0).abs() < 1e-3, "it is cast from {rise} degrees up");
        let level = |way: Vec3| Vec3::new(way.x, 0.0, way.z).normalize();
        assert!(level(cast).dot(level(candle)) > 0.999_99, "from {cast:?} for a candle at {candle:?}");

        for hand in [Hand::ATELIER, Hand::REMBRANDT, Hand::MOONLIT] {
            assert!((hand.casts_from() - toward(hand)).length() < 1e-3);
        }
    }

    #[test]
    fn a_light_is_as_strong_half_way_between_two_moods_as_in_either() {
        // Catches ways that are mixed and left short: a light from the left turned to one from the right would dim to
        // half of itself on the way.
        for (from, to) in [(Hand::ATELIER, Hand::MOONLIT), (Hand::REMBRANDT, Hand::CANDLELIT)] {
            let half = from.toward(to, 0.5);
            for [x, y, z, _] in [half.key, half.fill, half.rim] {
                let long = Vec3::new(x, y, z).length();
                assert!((long - 1.0).abs() < 1e-3, "a way {long} long");
            }
        }
    }
}
