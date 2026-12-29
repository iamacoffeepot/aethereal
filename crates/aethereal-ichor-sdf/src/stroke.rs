use crate::Stroke;
use crate::volume::grown;
use aethereal_math::{Aabb, Vec3};

/// A stroke, ready to evaluate: how much it adds to the distance beneath it.
///
/// Each acts only within its width or radii, and comes to nothing there with no step in its slope.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Relief {
    /// Clay laid on: `-height * (1 - r²)^power`.
    Strip { line: Line, width: f32, height: f32, power: f32 },
    /// A groove pressed in: `depth * (1 - r)²`, a V whose floor is the line.
    Crease { line: Line, width: f32, depth: f32 },
    /// A bowl pressed in: `depth * (1 - r²)²`.
    Hollow { center: Vec3, radii: Vec3, depth: f32 },
}

impl From<Stroke> for Relief {
    fn from(stroke: Stroke) -> Self {
        match stroke {
            Stroke::Strip { from, to, width_meters, height_meters, sharpness } => Self::Strip {
                line: Line::between(from, to),
                width: width_meters,
                height: height_meters,
                power: 2.0 + sharpness,
            },
            Stroke::Crease { from, to, width_meters, depth_meters } => {
                Self::Crease { line: Line::between(from, to), width: width_meters, depth: depth_meters }
            }
            Stroke::Hollow { center, radii_meters, depth_meters } => {
                Self::Hollow { center, radii: radii_meters, depth: depth_meters }
            }
        }
    }
}

impl Relief {
    /// What the stroke adds to the distance at `at`: below zero where it lays clay on.
    pub fn at(&self, at: Vec3) -> f32 {
        match *self {
            Self::Strip { line, width, height, power } => {
                let offset = line.offset(at) / width;
                -height * bump(offset.length_squared(), power)
            }
            Self::Crease { line, width, depth } => {
                let offset = line.offset(at) / width;
                let inward = (1.0 - offset.length()).max(0.0);
                depth * inward * inward
            }
            Self::Hollow { center, radii, depth } => {
                let offset = at - center;
                let scaled = Vec3::new(offset.x / radii.x, offset.y / radii.y, offset.z / radii.z);
                depth * bump(scaled.length_squared(), 2.0)
            }
        }
    }

    /// The most that what it adds changes over a metre.
    pub fn steepness(&self) -> f32 {
        match *self {
            Self::Strip { width, height, power, .. } => height / width * bump_slope(power),
            Self::Crease { width, depth, .. } => 2.0 * depth / width,
            Self::Hollow { radii, depth, .. } => depth / radii.x.min(radii.y).min(radii.z) * bump_slope(2.0),
        }
    }

    /// A box that holds every point it adds anything at.
    pub fn touched(&self) -> Aabb {
        match *self {
            Self::Strip { line, width, .. } | Self::Crease { line, width, .. } => grown(line.bounds(), width),
            Self::Hollow { center, radii, .. } => Aabb { min: center - radii, max: center + radii },
        }
    }

    /// The least it adds anywhere, which is 0 or below.
    pub fn least(&self) -> f32 {
        match *self {
            Self::Strip { height, .. } => -height,
            Self::Crease { .. } | Self::Hollow { .. } => 0.0,
        }
    }

    /// The most it adds anywhere, which is 0 or above.
    pub fn greatest(&self) -> f32 {
        match *self {
            Self::Strip { .. } => 0.0,
            Self::Crease { depth, .. } | Self::Hollow { depth, .. } => depth,
        }
    }

    /// A box that holds what is solid beneath the stroke or by it, given one that holds what is solid beneath.
    pub fn bounds(&self, beneath: Aabb) -> Aabb {
        match *self {
            Self::Strip { height, .. } => {
                let laid = grown(beneath, height).intersection(self.touched());
                beneath.union(laid)
            }
            Self::Crease { .. } | Self::Hollow { .. } => beneath,
        }
    }
}

/// One at the middle and nothing from a length of one outward: `(1 - r²)^power`, by the square of `r`.
fn bump(length_squared: f32, power: f32) -> f32 {
    if length_squared >= 1.0 {
        return 0.0;
    }
    libm::powf((1.0 - length_squared).max(0.0), power)
}

/// The steepest [`bump`] is, at `r² = 1 / (2 * power - 1)`.
fn bump_slope(power: f32) -> f32 {
    let twice = 2.0 * power;
    let left = (twice - 2.0) / (twice - 1.0);
    twice / libm::sqrtf(twice - 1.0) * libm::powf(left.max(0.0), power - 1.0)
}

/// A line a stroke is drawn along, or the one point of a stroke that goes nowhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    from: Vec3,
    direction: Vec3,
    length: f32,
}

impl Line {
    fn between(from: Vec3, to: Vec3) -> Self {
        Self { from, direction: (to - from).normalize(), length: (to - from).length() }
    }

    /// From the nearest point of the line to `at`.
    fn offset(self, at: Vec3) -> Vec3 {
        let from = at - self.from;
        from - self.direction * from.dot(self.direction).clamp(0.0, self.length)
    }

    fn bounds(self) -> Aabb {
        Aabb::from_points(&[self.from, self.from + self.direction * self.length])
    }
}
