/// Two distances joined by the cubic smooth minimum.
///
/// With `h = max(k - |a - b|, 0) / k` the distance is `min(a, b) - h³k/6`. Its partial derivatives by the farther and
/// the nearer distance are `h²/2` and `1 - h²/2`, which are the shares the two sides have of the result. The shares
/// and their slopes are continuous where the band begins and where the sides trade places.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blend {
    pub distance: f32,
    pub nearer: Nearer,
    /// The farther side's share, from 0 to a half.
    pub farther_share: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nearer {
    Left,
    Right,
}

impl Blend {
    /// Joins `left` and `right` over a band of `blend` metres: at 0, the plain minimum. A tie is `left`'s.
    pub fn join(left: f32, right: f32, blend: f32) -> Self {
        // Chosen by comparison and not by `f32::min`, whose zero of a tie between `0` and `-0` depends on the host.
        let (nearer, least) = if left <= right {
            (Nearer::Left, left)
        } else {
            (Nearer::Right, right)
        };
        let gap = (left - right).abs();

        // Also the hard edge of a blend of 0, which has no band to divide by.
        if gap >= blend {
            return Self { distance: least, nearer, farther_share: 0.0 };
        }

        let depth = (blend - gap) / blend;
        let farther_share = depth * depth * 0.5;
        Self { distance: least - farther_share * depth * blend / 3.0, nearer, farther_share }
    }

    /// The distance to `from` with `cutter` taken out of it, the edge rounded over `blend` metres.
    pub fn carve(from: f32, cutter: f32, blend: f32) -> f32 {
        -Self::join(-from, cutter, blend).distance
    }

    /// How far below the nearer distance a join over `blend` metres can fall.
    pub fn deepest(blend: f32) -> f32 {
        blend / 6.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blend_of_nothing_is_the_minimum_and_a_tie_is_the_left_s() {
        // Catches a hard edge worked out as 0/0, on a tie above all, where the gap is no wider than the band.
        assert_eq!(Blend::join(0.25, 0.25, 0.0), Blend { distance: 0.25, nearer: Nearer::Left, farther_share: 0.0 });
        assert_eq!(Blend::join(0.5, 0.25, 0.0), Blend { distance: 0.25, nearer: Nearer::Right, farther_share: 0.0 });
    }

    #[test]
    fn the_shares_are_the_distance_s_own_derivatives() {
        // Catches a share that is not the slope of the distance it is a share of, as the quadratic's `h/2` beside the
        // cubic's distance: a weight that says other than what the surface does.
        let blend = 0.5;
        let step = 1.0 / 256.0;
        for tick in -12_i8..=12 {
            let left = f32::from(tick) / 32.0;
            let Blend { nearer, farther_share, .. } = Blend::join(left, 0.0, blend);
            let slope = (Blend::join(left + step, 0.0, blend).distance - Blend::join(left - step, 0.0, blend).distance)
                / (2.0 * step);
            let share = match nearer {
                Nearer::Left => 1.0 - farther_share,
                Nearer::Right => farther_share,
            };

            assert!((slope - share).abs() < 2e-4, "at {left}: slope {slope}, share {share}");
        }
    }
}
