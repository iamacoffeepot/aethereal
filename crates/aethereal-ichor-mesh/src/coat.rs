//! How a baker packs what a surface is painted with into a vertex: colours as Oklab, and marks as parts of 255.

use crate::pack::fraction8;
use aethereal_ichor_sdf::Paint;

/// What a packed line has for its colour where its author gave it none: no lightness, so the mood's own is laid.
const NO_INK: [u8; 3] = [0, 128, 128];

/// Shade that gathers neither more nor less than the light has it.
const EVEN_SHADE: u8 = 128;

/// How far each of Oklab's `a` and `b` is held to either side of grey.
const MOST_CHROMA: f32 = 0.25;

/// What a vertex is painted with, as a bake finds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coat {
    pub paint: Paint,
    /// How much the surface stands out, from 0 to 1.
    pub crest: f32,
    /// How much it lies in a crease, from 0 to 1.
    pub crevice: f32,
    pub strand: Strand,
}

/// Where a vertex is on the ribbon it is of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Strand {
    /// It is on a solid, or on the ground.
    Nowhere,
    /// It is so much of the way from one edge to the other, and from the root to the tip, each from 0 to 1.
    Ribbon { across: f32, along: f32 },
}

impl Coat {
    pub fn crest(&self) -> u8 {
        fraction8(self.crest)
    }

    /// How much of the material's own colour the paint lies over.
    pub const fn cover(&self) -> u8 {
        self.paint.pigment[3]
    }

    pub fn paint(&self) -> [u8; 4] {
        let [red, green, blue, _] = self.paint.pigment;
        let [lightness, a, b] = oklab([red, green, blue]);
        [lightness, a, b, u8::MAX - fraction8(self.crevice)]
    }

    pub fn line(&self) -> [u8; 4] {
        let [lightness, a, b] = NO_INK;
        [fraction8(self.paint.ink), lightness, a, b]
    }

    pub fn wash(&self) -> [u8; 4] {
        let (across, along) = match self.strand {
            Strand::Nowhere => (0, 0),
            Strand::Ribbon { across, along } => (fraction8(across).max(1), fraction8(along)),
        };
        [EVEN_SHADE, 0, across, along]
    }
}

/// An sRGB colour in Oklab as a vertex has it: its lightness of 255, and `a` and `b` from -0.25 at 0 to 0.25 at 255.
fn oklab(colour: [u8; 3]) -> [u8; 3] {
    let [red, green, blue] = colour.map(linear);
    let cone = |of_red: f32, of_green: f32, of_blue: f32| libm::cbrtf(of_red * red + of_green * green + of_blue * blue);
    let long = cone(0.412_221_46, 0.536_332_55, 0.051_445_995);
    let middle = cone(0.211_903_5, 0.680_699_5, 0.107_396_96);
    let short = cone(0.088_302_46, 0.281_718_85, 0.629_978_7);

    let lightness = 0.210_454_26 * long + 0.793_617_8 * middle - 0.004_072_047 * short;
    let a = 1.977_998_5 * long - 2.428_592_2 * middle + 0.450_593_7 * short;
    let b = 0.025_904_037 * long + 0.782_771_77 * middle - 0.808_675_77 * short;
    let chroma = |part: f32| fraction8(part / (2.0 * MOST_CHROMA) + 0.5);
    [fraction8(lightness), chroma(a), chroma(b)]
}

/// One sRGB channel as linear light, from 0 to 1.
fn linear(channel: u8) -> f32 {
    let encoded = f32::from(channel) / f32::from(u8::MAX);
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        libm::powf((encoded + 0.055) / 1.055, 2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the shaders make of a packed colour: `from_oklab` of the renderer's `colour`, and its `encode`.
    fn shown([lightness, a, b]: [u8; 3]) -> [f32; 3] {
        let part = |byte: u8| f32::from(byte) / 255.0;
        let (lightness, a, b) = (part(lightness), (part(a) - 0.5) / 2.0, (part(b) - 0.5) / 2.0);
        let cube = |root: f32| root * root * root;
        let long = cube(lightness + 0.396_337_78 * a + 0.215_803_76 * b);
        let middle = cube(lightness - 0.105_561_346 * a - 0.063_854_17 * b);
        let short = cube(lightness - 0.089_484_18 * a - 1.291_485_5 * b);
        let linear = [
            4.076_741_7 * long - 3.307_711_6 * middle + 0.230_969_94 * short,
            -1.268_438 * long + 2.609_757_4 * middle - 0.341_319_4 * short,
            -0.004_196_086_3 * long - 0.703_418_6 * middle + 1.707_614_7 * short,
        ];
        linear.map(|channel| {
            let channel = channel.clamp(0.0, 1.0);
            let encoded = if channel <= 0.003_130_8 {
                12.92 * channel
            } else {
                1.055 * libm::powf(channel, 1.0 / 2.4) - 0.055
            };
            encoded * 255.0
        })
    }

    #[test]
    fn a_pigment_is_shown_as_the_colour_its_author_wrote() {
        // Catches a matrix's rows or two of its channels in the wrong order, `a` and `b` packed about another middle than
        // the shader unpacks them from, and a colour left encoded. A step of 255 in Oklab is up to four in sRGB.
        let authored = [[238, 196, 170], [92, 120, 150], [150, 70, 40], [54, 30, 28], [255, 255, 255], [40, 90, 60]];
        for colour in authored {
            let back = shown(oklab(colour));
            let apart = colour.iter().zip(back).map(|(channel, back)| (f32::from(*channel) - back).abs());
            assert!(apart.fold(0.0, f32::max) < 4.0, "{colour:?} is shown as {back:?}");
        }
    }
}
