//! Laying out, measuring, and finding carets in texts, by the renderer's own fonts' metrics and the fixture font's.

mod carets;
mod layout;
mod measure;
mod styles;
mod text;

use crate::font::Metrics;
use crate::text::{Align, Carets, Colour, Face, Faces, Font, Laid, Measured, Run, Wrap};
use crate::text::{carets as carets_of, lay_out as laid_out, measure as measured};
use aethereal_data::Str;

/// The metrics a test lays text out by: each face's own and its fallbacks', as the test lists them.
pub struct Held(Vec<(Face, Metrics, Vec<Metrics>)>);

impl Held {
    /// Faces of no metrics.
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// These, `face` held as `own` falling back to `fallbacks`.
    pub fn with(mut self, face: Face, own: &Metrics, fallbacks: &[Metrics]) -> Self {
        self.0.push((face, own.clone(), fallbacks.to_vec()));
        self
    }
}

impl Faces for Held {
    type Fallback = Metrics;

    fn metrics(&self, face: Face) -> Option<(&Metrics, &[Metrics])> {
        self.0.iter().find(|(held, ..)| *held == face).map(|(_, own, fallbacks)| (own, fallbacks.as_slice()))
    }
}

/// A text of `runs`, each regular and upright, laid out in a font whose metrics are `own`, falling back to
/// `fallbacks`: the font is named [`Font::Sans`], and is whatever `own` is.
fn alone(own: &Metrics, fallbacks: &[Metrics]) -> Held {
    Held::new().with(Face::regular(Font::Sans), own, fallbacks)
}

/// `runs` laid out in the one font `own`, falling back to `fallbacks`.
fn lay_out(own: &Metrics, fallbacks: &[Metrics], size: f32, runs: &[Run], shaping: (Wrap, Align)) -> Laid {
    laid_out(&alone(own, fallbacks), Font::Sans, size, runs, shaping).expect("the one face is held")
}

/// `runs` measured in the one font `own`, falling back to `fallbacks`.
fn measure(own: &Metrics, fallbacks: &[Metrics], size: f32, runs: &[Run], wrap: Wrap) -> Measured {
    measured(&alone(own, fallbacks), Font::Sans, size, runs, wrap).expect("the one face is held")
}

/// The carets of `text` in the one font `own`, falling back to `fallbacks`.
fn carets(own: &Metrics, fallbacks: &[Metrics], size: f32, text: &str, wrap: Wrap) -> Carets {
    let runs = [Run::new(Str::copy_str(text), Colour::WHITE)];

    carets_of(&alone(own, fallbacks), Font::Sans, size, &runs, wrap).expect("the one face is held")
}
