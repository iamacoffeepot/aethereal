//! What tells one sitter from another in the hand's own media (ICDR-0004).
use crate::stage::Block;
use aethereal_data::{Migrate, Plain};
use aethereal_math::{Vec2, Vec3};

/// The most washes a tattoo has.
pub const MOST_WASHES: usize = 3;

/// The numbers a character's skin, hair, and eyes are painted by. A woman is a row of these and never a branch of a
/// shader. Lengths are in the metres of her [`Canvas`], but for a tattoo's, which are in widths of her eye.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
#[kind(name = "ichor.render.likeness")]
pub struct Likeness {
    #[migrate(nested)]
    pub canvas: Canvas,
    #[migrate(nested)]
    pub face: Face,
    #[migrate(nested)]
    pub skin: Complexion,
    #[migrate(nested)]
    pub hair: Mane,
    /// Laid in this order. One of no strength is not there, nor is any after it.
    #[migrate(default = [Wash::NONE; MOST_WASHES])]
    pub tattoo: [Wash; MOST_WASHES],
}

/// The frame a sitter was painted in. Its `+Y` is up, and she looks down its `-Z`.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Canvas {
    /// Where at rest the foot of the canvas is.
    pub foot: Vec3,
    /// How many metres one of the canvas's is.
    pub meters: f32,
}

/// Where on the canvas the parts of a face are that light and pigment are laid by.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Face {
    /// The middle of her left eye, out and up.
    pub eye: Vec2,
    pub eye_width: f32,
    /// How high these are: the groove over her lip, the round of her cheek, the hollow under her lip, the tip of her
    /// nose, and the light that sits on it.
    pub groove: f32,
    pub cheek: f32,
    pub under_lip: f32,
    pub nose: f32,
    pub pearl: f32,
}

/// How skin is washed. All but `moles_moved` are from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Complexion {
    /// How far her vertices say where she is made up. At 0 lips are told by their redness.
    pub told: f32,
    /// How far her shadows are blushes, on washes laid evenly.
    pub blush: f32,
    /// How much light the groove over her lip is given.
    pub groove_light: f32,
    /// How much colour blooms where light turns to shade.
    pub bloom: f32,
    /// How dark the three moles are, and how far they are moved from where they are first laid.
    pub moles: f32,
    pub moles_moved: Vec2,
}

/// How hair is washed, each from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Mane {
    /// How far locks, and brows, keep their own hue in shade. What does not is warmed as brown hair is.
    pub own_hue: f32,
    pub brow_hue: f32,
    /// Above 0 locks are laid in three washes from ivory to slate, or painted as snow is.
    pub dove: f32,
    pub snow: f32,
}

/// One transparent wash of a tattoo, from the middle of either eye, outward and up.
#[derive(Debug, Clone, Copy, PartialEq, Plain, Migrate)]
pub struct Wash {
    pub at: Vec2,
    /// The way its length runs: a unit vector.
    pub along: Vec2,
    /// How far along and across it falls to a third.
    pub radii: Vec2,
    /// How far along its length it begins to run out, and where it has.
    pub ends: Vec2,
    /// How far it bends off its length, for the square of the way along.
    pub bend: f32,
    /// How much of its pigment it lays at the most, from 0 to 1.
    pub strength: f32,
    /// How far it gives way to what was laid before it, from 0 to 1.
    pub yields: f32,
    /// How wide its heart is, which has a pigment of its own.
    pub heart: f32,
    /// What it adds to the skin, in Oklab.
    pub pigment: Vec3,
    pub heart_pigment: Vec3,
}

impl Wash {
    /// No wash.
    pub const NONE: Self = Self {
        at: Vec2::ZERO,
        along: Vec2::new(1.0, 0.0),
        radii: Vec2::new(1.0, 1.0),
        ends: Vec2::new(8.0, 9.0),
        bend: 0.0,
        strength: 0.0,
        yields: 0.0,
        heart: 1.0,
        pigment: Vec3::ZERO,
        heart_pigment: Vec3::ZERO,
    };
}

impl Likeness {
    /// Of nobody: a canvas the size of the world, and no mark.
    pub const PLAIN: Self = Self {
        canvas: Canvas { foot: Vec3::ZERO, meters: 1.0 },
        face: Face {
            eye: Vec2::new(0.09, 1.24),
            eye_width: 0.1,
            groove: 1.0745,
            cheek: 1.13,
            under_lip: 1.036,
            nose: 1.145,
            pearl: 1.1515,
        },
        skin: Complexion { told: 0.0, blush: 0.0, groove_light: 0.0, bloom: 1.0, moles: 0.0, moles_moved: Vec2::ZERO },
        hair: Mane { own_hue: 0.0, brow_hue: 0.0, dove: 0.0, snow: 0.0 },
        tattoo: [Wash::NONE; MOST_WASHES],
    };
}

impl Likeness {
    /// Whether the shaders can paint by it: every number finite, every share from 0 to 1, and nothing that is divided
    /// by at 0 or below it.
    pub fn is_sound(&self) -> bool {
        let Self { canvas, face, skin, hair, tattoo } = self;
        let shares = [skin.told, skin.blush, skin.groove_light, skin.bloom, skin.moles];
        let shares = shares.into_iter().chain([hair.own_hue, hair.brow_hue, hair.dove, hair.snow]);
        let of_washes = tattoo.iter().flat_map(|wash| [wash.strength, wash.yields]);
        let are_shares = shares.chain(of_washes).all(|share| (0.0..=1.0).contains(&share));
        let widths = tattoo.iter().flat_map(|wash| [wash.radii.x, wash.radii.y, wash.heart, wash.ends.y - wash.ends.x]);
        let are_wide = widths.chain([canvas.meters, face.eye_width]).all(|width| width > 0.0);
        are_shares && are_wide && self.numbers().into_iter().all(f32::is_finite)
    }

    /// Its numbers as the shaders' `Likeness` is laid out: four to a vector.
    fn numbers(&self) -> Vec<f32> {
        let Self { canvas, face, skin, hair, tattoo } = self;
        let mut numbers = Vec::from(canvas.foot.to_array());
        numbers.extend([canvas.meters, face.eye.x, face.eye.y, face.eye_width, face.groove]);
        numbers.extend([skin.told, skin.blush, skin.groove_light, skin.bloom]);
        numbers.extend([skin.moles_moved.x, skin.moles_moved.y, skin.moles, 0.0]);
        numbers.extend([face.cheek, face.under_lip, face.nose, face.pearl]);
        numbers.extend([hair.own_hue, hair.brow_hue, hair.dove, hair.snow]);
        for wash in tattoo {
            numbers.extend([wash.at, wash.along, wash.radii, wash.ends].iter().flat_map(|pair| [pair.x, pair.y]));
            numbers.extend([wash.bend, wash.strength, wash.yields, wash.heart]);
            for pigment in [wash.pigment, wash.heart_pigment] {
                numbers.extend(pigment.to_array());
                numbers.push(0.0);
            }
        }
        numbers
    }

    pub fn write(&self, block: &mut Block) {
        block.floats(&self.numbers());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_likeness_that_would_paint_no_colour_is_told_from_a_sound_one() {
        // Catches a width of nothing, by which a wash is divided and every pixel of a face is lost, and a share past
        // its end, which lays a pigment on twice.
        let plain = Likeness::PLAIN;
        assert!(plain.is_sound());
        let washed = |wash| Likeness { tattoo: [Wash::NONE, wash, Wash::NONE], ..plain };
        let bad = [
            Likeness { canvas: Canvas { meters: 0.0, ..plain.canvas }, ..plain },
            Likeness { canvas: Canvas { foot: Vec3::new(0.0, f32::NAN, 0.0), ..plain.canvas }, ..plain },
            Likeness { face: Face { eye_width: 0.0, ..plain.face }, ..plain },
            Likeness { skin: Complexion { blush: 1.01, ..plain.skin }, ..plain },
            Likeness { hair: Mane { snow: -0.01, ..plain.hair }, ..plain },
            washed(Wash { radii: Vec2::new(1.0, 0.0), ..Wash::NONE }),
            washed(Wash { ends: Vec2::new(1.0, 1.0), ..Wash::NONE }),
            washed(Wash { heart: 0.0, ..Wash::NONE }),
            washed(Wash { strength: f32::NAN, ..Wash::NONE }),
        ];
        for (which, likeness) in bad.iter().enumerate() {
            assert!(!likeness.is_sound(), "{which}");
        }
    }
}
