use crate::{MaterialId, Paint};

/// Paints mixed by how much of a point each has.
///
/// A pigment is weighed by how much of it there is as well, so a side with none thins the other's colour and does not
/// darken it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Mixture {
    colour: [f32; 3],
    cover: f32,
    ink: f32,
}

impl Mixture {
    /// Adds `paint`, which has `share` of the point.
    pub fn add(&mut self, paint: Paint, share: f32) {
        let [red, green, blue, cover] = paint.pigment.map(f32::from);
        let covered = cover * share;
        for (sum, channel) in self.colour.iter_mut().zip([red, green, blue]) {
            *sum += channel * covered;
        }
        self.cover += covered;
        self.ink += paint.ink * share;
    }

    /// The mix, in the material of `heaviest`. With no pigment in it, it keeps that paint's colour, which none sees.
    pub fn paint(&self, heaviest: Paint) -> Paint {
        let material: MaterialId = heaviest.material;
        let ink = self.ink.min(1.0);
        if self.cover <= 0.0 {
            return Paint { material, pigment: heaviest.pigment, ink };
        }

        let [red, green, blue] = self.colour.map(|sum| byte(sum / self.cover));
        Paint { material, pigment: [red, green, blue, byte(self.cover)], ink }
    }
}

/// The nearest byte to a level from 0 to 255.
fn byte(level: f32) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a mean of bytes, rounded, and `as` holds what rounding puts past 255"
    )]
    let nearest = libm::roundf(level) as u8;
    nearest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_side_with_no_pigment_thins_the_other_and_does_not_darken_it() {
        // Catches colours averaged without their cover: a dark fringe around every stain that ends on bare material.
        let stained = Paint { material: MaterialId(0), pigment: [200, 40, 10, 255], ink: 1.0 };
        let bare = Paint { material: MaterialId(1), pigment: [0, 0, 0, 0], ink: 0.0 };
        let mut mixture = Mixture::default();
        mixture.add(stained, 0.25);
        mixture.add(bare, 0.75);

        assert_eq!(mixture.paint(bare), Paint { material: MaterialId(1), pigment: [200, 40, 10, 64], ink: 0.25 });
    }
}
