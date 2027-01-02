//! Vectors, a matrix, a rotation, boxes, and a ray, and curves in a plane (ADR-0005).
//!
//! Space is right-handed with `Y` up and forward `-Z`. Angles are radians.
//! `Mat4` is column-major and multiplies a column vector on its right, so
//! `a * b` applies `b` first. Euler angles have the one order `YXZ`.
//! Clip depth runs from `0` to `1`.

#![no_std]
#![forbid(unsafe_code)]

mod aabb;
mod affine2;
#[cfg(test)]
mod approx;
mod arc;
mod cubic;
mod curve;
mod mat4;
mod quadratic;
mod quat;
mod ray;
mod rect2;
mod roots;
mod vector;

pub use aabb::Aabb;
pub use affine2::Affine2;
pub use arc::{ArcCubics, EllipticalArc};
pub use cubic::{CubicBezier, CubicQuadratics};
pub use curve::{CatmullRom, CatmullRomSamples};
pub use mat4::Mat4;
pub use quadratic::QuadraticBezier;
pub use quat::Quat;
pub use ray::Ray;
pub use rect2::Rect2;
pub use roots::{Roots, cubic_roots, quadratic_roots};
pub use vector::{Vec2, Vec3, Vec4};
