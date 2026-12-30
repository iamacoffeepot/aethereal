use aethereal_data::Plain;

use crate::Vec2;

/// An axis-aligned rectangle as two corners.
#[derive(Plain, Debug, Clone, Copy, PartialEq)]
#[must_use]
pub struct Rect2 {
    /// The smallest corner.
    pub min: Vec2,
    /// The largest corner.
    pub max: Vec2,
}

impl Rect2 {
    /// The empty rectangle, with `min` at positive infinity and `max` at negative infinity.
    pub const EMPTY: Self = Self { min: Vec2::splat(f32::INFINITY), max: Vec2::splat(f32::NEG_INFINITY) };

    /// Returns the rectangle from `origin` to `origin + size`. A negative size gives an empty
    /// rectangle.
    #[inline]
    pub fn from_origin_size(origin: Vec2, size: Vec2) -> Self {
        Self { min: origin, max: origin + size }
    }

    /// Returns the smallest rectangle holding every point.
    #[inline]
    pub fn from_points(points: &[Vec2]) -> Self {
        points.iter().fold(Self::EMPTY, |bound, point| bound.including(*point))
    }

    /// Returns true when `min` is above `max` on any axis.
    #[inline]
    #[must_use]
    pub fn is_empty(self) -> bool {
        let empty_x = self.min.x > self.max.x;
        let empty_y = self.min.y > self.max.y;
        empty_x || empty_y
    }

    /// Returns true when every bound is finite.
    #[inline]
    #[must_use]
    pub fn is_finite(self) -> bool {
        let finite_min_x = self.min.x.is_finite();
        let finite_min_y = self.min.y.is_finite();
        let finite_max_x = self.max.x.is_finite();
        let finite_max_y = self.max.y.is_finite();
        finite_min_x && finite_min_y && finite_max_x && finite_max_y
    }

    /// Returns `max - min`, or `Vec2::ZERO` when `self` is empty.
    #[inline]
    pub fn size(self) -> Vec2 {
        if self.is_empty() {
            return Vec2::ZERO;
        }
        self.max - self.min
    }

    /// Returns the width of `self`, or `0.0` when `self` is empty.
    #[inline]
    #[must_use]
    pub fn width(self) -> f32 {
        if self.is_empty() {
            return 0.0;
        }
        self.max.x - self.min.x
    }

    /// Returns the height of `self`, or `0.0` when `self` is empty.
    #[inline]
    #[must_use]
    pub fn height(self) -> f32 {
        if self.is_empty() {
            return 0.0;
        }
        self.max.y - self.min.y
    }

    /// Returns the centre of `self`, or `Vec2::ZERO` when `self` is empty.
    #[inline]
    pub fn center(self) -> Vec2 {
        if self.is_empty() {
            return Vec2::ZERO;
        }
        (self.min + self.max) * 0.5
    }

    /// Returns the four corners in order: (`min`,`min`) (`max`,`min`) (`min`,`max`) (`max`,`max`).
    #[inline]
    pub fn corners(self) -> [Vec2; 4] {
        [self.min, Vec2::new(self.max.x, self.min.y), Vec2::new(self.min.x, self.max.y), self.max]
    }

    /// Returns true when `point` lies inside `self`, boundary included.
    #[inline]
    #[must_use]
    pub fn contains_point(self, point: Vec2) -> bool {
        let empty = self.is_empty();
        if empty {
            return false;
        }
        let above_low_x = point.x >= self.min.x;
        let below_high_x = point.x <= self.max.x;
        let inside_x = above_low_x && below_high_x;
        let above_low_y = point.y >= self.min.y;
        let below_high_y = point.y <= self.max.y;
        let inside_y = above_low_y && below_high_y;
        inside_x && inside_y
    }

    /// Returns the smallest rectangle holding `self` and `point`.
    #[inline]
    pub fn including(self, point: Vec2) -> Self {
        Self { min: self.min.min(point), max: self.max.max(point) }
    }

    /// Returns the smallest rectangle holding `self` and `other`.
    #[inline]
    pub fn union(self, other: Self) -> Self {
        Self { min: self.min.min(other.min), max: self.max.max(other.max) }
    }

    /// Returns the rectangle shared by `self` and `other`.
    #[inline]
    pub fn intersection(self, other: Self) -> Self {
        Self { min: self.min.max(other.min), max: self.max.min(other.max) }
    }

    /// Returns true when `self` and `other` share a point.
    #[inline]
    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        let shared = self.intersection(other);
        let empty = shared.is_empty();
        !empty
    }

    /// Returns `self` moved by `offset`.
    #[inline]
    pub fn translate(self, offset: Vec2) -> Self {
        let empty = self.is_empty();
        if empty {
            self
        } else {
            Self { min: self.min + offset, max: self.max + offset }
        }
    }

    /// Returns `self` with every edge pulled inward; past the centre the result is empty.
    #[inline]
    pub fn inset(self, amount: Vec2) -> Self {
        let empty = self.is_empty();
        if empty {
            return self;
        }
        Self { min: self.min + amount, max: self.max - amount }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(low_x: f32, low_y: f32, high_x: f32, high_y: f32) -> Rect2 {
        Rect2 { min: Vec2::new(low_x, low_y), max: Vec2::new(high_x, high_y) }
    }

    // The empty rectangle is the identity for union.
    #[test]
    fn empty_unions_as_identity() {
        let plain = rect(0.0, 0.0, 1.0, 1.0);
        assert_eq!(Rect2::EMPTY.union(plain), plain);
        assert_eq!(plain.union(Rect2::EMPTY), plain);
    }

    // Flat is a value, not an absence: it still holds its edge.
    #[test]
    fn flat_rect_holds_its_edge() {
        let flat = rect(0.0, 0.0, 1.0, 0.0);
        assert!(!flat.is_empty());
        assert!(flat.contains_point(Vec2::new(0.5, 0.0)));
    }

    // A point on an edge or a corner is held, and one just past an edge is not.
    #[test]
    fn contains_point_holds_its_edges_and_nothing_past_them() {
        let plain = rect(10.0, 20.0, 40.0, 50.0);
        assert!(plain.contains_point(Vec2::new(10.0, 20.0)));
        assert!(plain.contains_point(Vec2::new(25.0, 35.0)));
        assert!(plain.contains_point(Vec2::new(40.0, 50.0)));
        assert!(!plain.contains_point(Vec2::new(9.5, 35.0)));
        assert!(!plain.contains_point(Vec2::new(25.0, 50.5)));
    }

    // Touching is sharing; apart shares nothing.
    #[test]
    fn touching_intersects_apart_does_not() {
        let left = rect(0.0, 0.0, 1.0, 1.0);
        let touching = rect(1.0, 0.0, 2.0, 1.0);
        let apart = rect(1.5, 0.0, 2.5, 1.0);
        assert!(left.intersects(touching));
        assert!(!left.intersects(apart));
        assert!(left.intersection(apart).is_empty());
    }

    // Empty holds nothing and meets nothing.
    #[test]
    fn empty_meets_and_holds_nothing() {
        let plain = rect(0.0, 0.0, 1.0, 1.0);
        assert!(!Rect2::EMPTY.intersects(plain));
        assert!(!plain.intersects(Rect2::EMPTY));
        assert!(!Rect2::EMPTY.contains_point(Vec2::ZERO));
    }

    // A backwards size gets nothing, not something plausible.
    #[test]
    fn negative_size_is_empty() {
        let origin = Vec2::new(4.0, 4.0);
        let size = Vec2::new(-1.0, 2.0);
        assert!(Rect2::from_origin_size(origin, size).is_empty());
    }

    // Padding past the centre crosses the bounds, which means empty.
    #[test]
    fn inset_past_centre_is_empty() {
        let plain = rect(0.0, 0.0, 4.0, 10.0);
        assert!(plain.inset(Vec2::splat(3.0)).is_empty());
    }

    // Catches `Rect2::EMPTY.center()` producing NaN and `size()`/`width()`/`height()` producing negative infinity.
    #[test]
    fn empty_center_and_size_are_zero() {
        assert_eq!(Rect2::EMPTY.center(), Vec2::ZERO);
        assert_eq!(Rect2::EMPTY.size(), Vec2::ZERO);
        assert_eq!(Rect2::EMPTY.width(), 0.0);
        assert_eq!(Rect2::EMPTY.height(), 0.0);
    }
}
