use super::{Volume, ball_bounds};
use aethereal_math::{Aabb, Vec2, Vec3};

/// Two balls and all that lies between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundCone {
    from: Vec3,
    axis: Vec3,
    length: f32,
    from_radius: f32,
    to_radius: f32,
    /// The side's outward normal, as its parts away from the axis and along it.
    normal: Vec2,
}

/// The two balls' hull, which is the larger ball alone when it holds the smaller.
pub fn volume(from: Vec3, to: Vec3, from_radius: f32, to_radius: f32) -> Volume {
    let length = (to - from).length();
    let narrowing = from_radius - to_radius;
    if length <= narrowing.abs() {
        return larger_ball(from, to, from_radius, to_radius);
    }

    let along = narrowing / length;
    let away_squared = 1.0 - along * along;
    // The side is so near a flat ring that no slope is left to it.
    if away_squared <= 0.0 {
        return larger_ball(from, to, from_radius, to_radius);
    }

    Volume::RoundCone(RoundCone {
        from,
        axis: (to - from).normalize(),
        length,
        from_radius,
        to_radius,
        normal: Vec2::new(libm::sqrtf(away_squared), along),
    })
}

fn larger_ball(from: Vec3, to: Vec3, from_radius: f32, to_radius: f32) -> Volume {
    if from_radius >= to_radius {
        Volume::Ball { center: from, radius: from_radius }
    } else {
        Volume::Ball { center: to, radius: to_radius }
    }
}

impl RoundCone {
    pub fn distance(&self, at: Vec3) -> f32 {
        let from = at - self.from;
        let along = from.dot(self.axis);
        let away = (from - self.axis * along).length();
        let point = Vec2::new(away, along);

        // How far along the cone's side the point stands: before it is the first ball's, past it the second's.
        let beside = self.normal.perp_dot(point);
        if beside < 0.0 {
            point.length() - self.from_radius
        } else if beside > self.normal.x * self.length {
            Vec2::new(away, along - self.length).length() - self.to_radius
        } else {
            point.dot(self.normal) - self.from_radius
        }
    }

    pub fn bounds(&self) -> Aabb {
        let to = self.from + self.axis * self.length;
        ball_bounds(self.from, self.from_radius).union(ball_bounds(to, self.to_radius))
    }
}
