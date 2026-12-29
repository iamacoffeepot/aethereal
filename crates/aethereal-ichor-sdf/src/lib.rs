//! A character as a plain document, the field its nodes describe, and the ground it stands on (ICDR-0001).
//!
//! A [`Form`] is a skeleton, a flat list of signed distance nodes, ribbons, expressions, and glows. [`Form::check`]
//! names the first thing wrong with one, and [`FormField`] is one solid of a checked form, ready to evaluate: how far
//! a point is from it, which bones pull that point, and how it is painted. A [`Terrain`] is the ground, and
//! [`Heights`] the one reading of it.
//!
//! A distance is in metres and an angle in radians. A form stands at the origin of its rest space, `Y` up, facing `+Z`.
//! Every result is made with `f32` arithmetic and `libm` alone, so it has the same bits on every host.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod blend;
mod field;
mod form;
mod ids;
mod number;
mod pose;
#[cfg(test)]
mod samples;
mod stroke;
mod terrain;
mod volume;

pub use field::{Field, FormField, FormScratch, Influences, MOST_INFLUENCES, Sample};
pub use form::{
    Bone, Expression, Form, FormRefused, Glow, MOST_NODES, NodeChange, Paint, Parent, Part, Ribbon, SdfNode, Section,
    Shape, Skeleton, Solid, Station, Stroke, Surface,
};
pub use ids::{BoneId, ExpressionId, MaterialId, NodeId};
pub use number::{LEAST_METERS, MOST_GLOW, MOST_METERS, MOST_SHARPNESS};
pub use pose::RigidPose;
pub use terrain::{Cell, Facet, Heights, Terrain, TerrainRefused};
