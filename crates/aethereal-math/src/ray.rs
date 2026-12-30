use aethereal_data::Plain;

use crate::{Mat4, Vec2, Vec3};

/// A half-line with an origin and a direction.
#[derive(Plain, Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct Ray {
    /// Where the ray starts.
    pub origin: Vec3,
    /// Where the ray goes. Need not be a unit vector.
    pub direction: Vec3,
}

impl Ray {
    /// Returns `origin + direction * distance`.
    #[inline]
    pub fn at(self, distance: f32) -> Vec3 {
        self.origin + self.direction * distance
    }

    /// Returns the ray through `ndc` (x and y from -1 to 1, y up) from the near plane toward the
    /// far plane, for the inverse of a `projection * view`. Its direction is a unit vector. `None`
    /// when either end cannot be projected or the two coincide.
    #[inline]
    #[must_use]
    pub fn unproject(inverse_view_projection: Mat4, ndc: Vec2) -> Option<Self> {
        let start = Vec3::new(ndc.x, ndc.y, 0.0);
        let end = Vec3::new(ndc.x, ndc.y, 1.0);
        let near = inverse_view_projection.project_point(start)?;
        let far = inverse_view_projection.project_point(end)?;
        let span = far - near;
        let separated = span.length_squared() > 0.0;
        if separated {
            Some(Self { origin: near, direction: span.normalize() })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approx::close_vec3;
    use core::f32::consts::FRAC_PI_2;

    // The centre of the screen runs from the near plane straight at the target.
    #[test]
    fn centre_ray_runs_from_near_plane_to_target() {
        let view = Mat4::look_at(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        let Some(projection) = Mat4::perspective(FRAC_PI_2, 1.0, 1.0, 10.0) else {
            panic!("a valid frustum builds a perspective projection");
        };
        let Some(inverse) = (projection * view).inverse() else {
            panic!("a view-projection inverts");
        };
        let Some(ray) = Ray::unproject(inverse, Vec2::new(0.0, 0.0)) else {
            panic!("the centre unprojects");
        };
        let starts_near = close_vec3(ray.origin, Vec3::new(0.0, 0.0, 4.0), 1e-5);
        let points_forward = close_vec3(ray.direction, Vec3::new(0.0, 0.0, -1.0), 1e-5);
        let reaches_target = close_vec3(ray.at(4.0), Vec3::ZERO, 1e-5);
        assert!(starts_near);
        assert!(points_forward);
        assert!(reaches_target);
    }

    // An orthographic projection casts parallel rays offset by the screen position.
    #[test]
    fn orthographic_rays_are_parallel_and_offset() {
        let Some(projection) = Mat4::orthographic(-2.0, 2.0, -2.0, 2.0, 0.1, 10.0) else {
            panic!("a valid box builds an orthographic projection");
        };
        let Some(inverse) = (projection * Mat4::IDENTITY).inverse() else {
            panic!("an orthographic projection inverts");
        };
        let Some(left) = Ray::unproject(inverse, Vec2::new(-0.5, 0.0)) else {
            panic!("the left ray unprojects");
        };
        let Some(right) = Ray::unproject(inverse, Vec2::new(0.5, 0.0)) else {
            panic!("the right ray unprojects");
        };
        let forward = Vec3::new(0.0, 0.0, -1.0);
        let left_forward = close_vec3(left.direction, forward, 1e-5);
        let parallel = close_vec3(right.direction, left.direction, 1e-5);
        let left_placed = close_vec3(left.origin, Vec3::new(-1.0, 0.0, -0.1), 1e-5);
        let right_placed = close_vec3(right.origin, Vec3::new(1.0, 0.0, -0.1), 1e-5);
        assert!(left_forward);
        assert!(parallel);
        assert!(left_placed);
        assert!(right_placed);
    }

    // A matrix that flattens depth leaves no span to normalize.
    #[test]
    fn unproject_through_flat_depth_is_none() {
        let flattened = Mat4::from_scale(Vec3::new(1.0, 1.0, 0.0));
        assert_eq!(Ray::unproject(flattened, Vec2::new(0.0, 0.0)), None);
    }
}
