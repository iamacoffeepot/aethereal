use aethereal_ichor_sdf::Station;
use aethereal_math::Vec3;

/// One span of a spine, from a station to the next: a piece of the centripetal Catmull–Rom curve that
/// [`Ribbon`](aethereal_ichor_sdf::Ribbon) names, as `aethereal_math::CatmullRom` has it in a plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    start: Vec3,
    end: Vec3,
    /// How fast it sets out and arrives, for a span walked in one.
    leaving: Vec3,
    arriving: Vec3,
}

impl Curve {
    /// The span from the station `span` to the next, no two neighbours of which are at one place.
    pub fn of(spine: &[Station], span: usize) -> Self {
        let (start, end) = (spine[span].at, spine[span + 1].at);
        // An end has a neighbour on one side only: the other is the next point reflected through it.
        let before = span.checked_sub(1).map_or(start + (start - end), |before| spine[before].at);
        let after = spine.get(span + 2).map_or(end + (end - start), |after| after.at);

        let knots = |from: Vec3, to: Vec3| libm::sqrtf((to - from).length());
        let (sooner, middle, later) = (knots(before, start), knots(start, end), knots(end, after));
        let onward = (end - start) / middle;
        let leaving = (start - before) / sooner - (end - before) / (sooner + middle) + onward;
        let arriving = onward - (after - start) / (middle + later) + (after - end) / later;
        Self { start, end, leaving: leaving * middle, arriving: arriving * middle }
    }

    /// Where it is, `share` of the way through.
    pub fn at(&self, share: f32) -> Vec3 {
        let squared = share * share;
        let cubed = squared * share;
        self.start * (2.0 * cubed - 3.0 * squared + 1.0)
            + self.leaving * (cubed - 2.0 * squared + share)
            + self.end * (3.0 * squared - 2.0 * cubed)
            + self.arriving * (cubed - squared)
    }

    /// Which way it goes there, or `otherwise` where it stands still.
    pub fn along(&self, share: f32, otherwise: Vec3) -> Vec3 {
        let squared = share * share;
        let speed = (self.end - self.start) * (6.0 * (share - squared))
            + self.leaving * (3.0 * squared - 4.0 * share + 1.0)
            + self.arriving * (3.0 * squared - 2.0 * share);
        if speed.length() > 0.0 {
            speed.normalize()
        } else {
            otherwise
        }
    }
}
