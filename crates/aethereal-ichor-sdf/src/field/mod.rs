mod form_field;
mod influences;
mod mixture;
mod range;
#[cfg(test)]
mod tests;

pub use form_field::{FormField, FormScratch};
pub use influences::{Influences, MOST_INFLUENCES};

use crate::Paint;
use aethereal_math::{Aabb, Vec3};

/// What a surface can be extracted from: the places where a distance is 0.
pub trait Field: Sized {
    /// What an evaluation works in, kept by the caller from one to the next so that none allocates.
    type Scratch: Default;

    /// How far `at` is from the surface, in metres: below zero inside. A blend and a stroke make it a bound on the
    /// true distance, never further from it than [`Self::steepness`] says.
    fn distance(&self, at: Vec3, scratch: &mut Self::Scratch) -> f32;

    /// The same distance, with the bones that pull `at` and how it is painted.
    fn sample(&self, at: Vec3, scratch: &mut Self::Scratch) -> Sample;

    /// The same field to whoever asks only for points in `region`, made of no more than can matter there. Its
    /// distances and samples there are equal to this one's, and its steepness may be less. Of a point elsewhere it
    /// says nothing.
    #[must_use]
    fn within(&self, region: Aabb, scratch: &mut Self::Scratch) -> Self;

    /// Whether it is made just as `other` is, so that every distance and sample of the two is the same. An expression
    /// leaves alone what is alike with it and without it.
    fn is_alike(&self, other: &Self) -> bool;

    /// A box that holds every point whose distance is below 0.
    fn bounds(&self) -> Aabb;

    /// The most the distance changes over a metre, at least 1: a point whose distance is `d` is at least
    /// `|d| / steepness` from the surface.
    fn steepness(&self) -> f32;
}

/// A field at one point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// What [`Field::distance`] gives there.
    pub distance: f32,
    /// The bones that pull it.
    pub influences: Influences,
    /// What it is made of.
    pub paint: Paint,
}
