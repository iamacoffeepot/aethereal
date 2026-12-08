//! The faces a text's runs are set in (ADR-0052: Weights and slants): each run's font, its text's or one it names, in
//! its weight and slant. The renderer's own proportional and monospace fonts are a face for each weight and slant; its
//! math font, and a font an actor made, are one face, so a run in it is set in that face whatever weight and slant it asks for. Layout reads each face's metrics,
//! and its fallbacks', from whoever holds them: the render root, which keeps every face, or an actor, which asked for
//! the metrics of each face it sets text in.

use super::{Font, Run, Slant, Weight};
use crate::font::Metrics;
use aethereal_data::Plain;
use core::iter;

/// A font in a weight and a slant: what a run is set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.render.face")]
pub struct Face {
    pub font: Font,
    pub weight: Weight,
    pub slant: Slant,
}

/// A face whose metrics a text was laid out without: a run is set in it, or it is the text's own font's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unheld(pub Face);

/// The metrics of the faces texts are laid out in: for each face, its own and its fallbacks', in the order they are
/// tried.
pub trait Faces {
    /// What a fallback's metrics are held as.
    type Fallback: AsRef<Metrics>;

    /// The metrics of `face`, which is [resolved](Face::resolved), and its fallbacks': none when they are not held.
    fn metrics(&self, face: Face) -> Option<(&Metrics, &[Self::Fallback])>;
}

impl Face {
    /// `font`, regular and upright: the face a text's lines are spaced by.
    #[must_use]
    pub const fn regular(font: Font) -> Self {
        Self { font, weight: Weight::Regular, slant: Slant::Upright }
    }

    /// Every face a text in `font` of `runs` is set in: its own font's regular face, which spaces its lines, then each
    /// run's, in order, a face met twice given twice.
    pub fn of_text(font: Font, runs: &[Run]) -> impl Iterator<Item = Self> + '_ {
        iter::once(Self::regular(font)).chain(runs.iter().map(move |run| run.face(font)))
    }

    /// The face that draws it: itself in the renderer's own proportional or monospace font, and in its math font or
    /// a font an actor made, each of which has one face, regular and upright, whatever it asked for. Two faces that draw alike resolve to the same face, so each
    /// face's metrics are asked for, kept, and looked up once.
    #[must_use]
    pub const fn resolved(self) -> Self {
        match self.font {
            Font::Sans | Font::Mono => self,
            Font::Math | Font::Made(_) => Self::regular(self.font),
        }
    }
}
