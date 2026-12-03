//! Marks for [`Desk`](super::Desk) (ADR-0061): the hanko seal, stacked from three silhouettes tinted apart, each a small
//! SVG document of filled shapes beside this module, drawn by an [`Svg`] at any size. The toolbar's glyphs are the
//! design system's own icons, [`aethereal_lattice::icons::Icon`].
//!
//! ```text
//! Stack ── Svg seal     (vermilion, still)       a rounded-square frame: one path, its inner contour wound back
//!       ├─ Svg blossom  (sakura rose, turned +θ)  five notched petals
//!       └─ Svg stamens  (plum iron, turned −θ)    a heart and five anthers
//! ```
//!
//! While Bloomery works on a request, the blossom and its stamens turn against each other by one petal each cycle,
//! eased in and out, and rest where they began: a five-fold blossom turned by a fifth of a turn looks as it did. The
//! turn is the widget's `angle`, drawing's alone, so the stamp never lays the desk out again as it turns.
//!
//! Every document keeps to what a mark draws: filled `path`, `rect`, `circle`, `polygon`, and `g` with `transform`,
//! filled by the nonzero rule. A ring is one path whose inner contour runs against its outer one, never a stroke.

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use aethereal_ui::prelude::*;
use core::f32::consts::TAU;
use std::sync::LazyLock;

/// A document of the seal, each a layer or a frame the desk draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Document {
    /// The hero seal's frame: a broad rounded square and a fine one within it.
    SealHero,
    /// The compact seal's frame, for the chat's stamps and the folded pill: one rounded square.
    Seal,
    /// Five notched sakura petals about the seal's middle.
    Blossom,
    /// The blossom's heart and five anthers on their filaments.
    Stamens,
}

/// The hero seal's frame as the screen shares it, digested once, however often the view is built.
static SEAL_HERO: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::SealHero.text()));
/// The compact seal's frame as the screen shares it, digested once.
static SEAL: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Seal.text()));
/// The blossom as the screen shares it, digested once.
static BLOSSOM: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Blossom.text()));
/// The stamens as the screen shares them, digested once.
static STAMENS: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Document::Stamens.text()));

impl Document {
    /// Every document of the seal, in the order they are declared.
    #[cfg(test)]
    const ALL: [Self; 4] = [Self::SealHero, Self::Seal, Self::Blossom, Self::Stamens];

    /// Its name, in snake case, as its document beside this module is named.
    #[cfg(test)]
    const fn name(self) -> &'static str {
        match self {
            Self::SealHero => "seal_hero",
            Self::Seal => "seal",
            Self::Blossom => "blossom",
            Self::Stamens => "stamens",
        }
    }

    /// Its document's text.
    const fn text(self) -> &'static str {
        match self {
            Self::SealHero => include_str!("seal_hero.svg"),
            Self::Seal => include_str!("seal.svg"),
            Self::Blossom => include_str!("blossom.svg"),
            Self::Stamens => include_str!("stamens.svg"),
        }
    }

    /// Its document, shared: a count, once it has been digested the first time it was asked for.
    fn source(self) -> SvgSource {
        let source: &LazyLock<SvgSource> = match self {
            Self::SealHero => &SEAL_HERO,
            Self::Seal => &SEAL,
            Self::Blossom => &BLOSSOM,
            Self::Stamens => &STAMENS,
        };

        SvgSource::clone(source)
    }
}

/// The turn of one petal, a fifth of a turn: what the blossom turns by in one cycle and still looks as it did.
const PETAL_TURN: f32 = TAU / 5.0;

/// The hanko seal's frame: the hero's double frame when `twin`, else the compact one.
#[must_use]
pub fn seal(twin: bool) -> SvgSource {
    if twin {
        Document::SealHero.source()
    } else {
        Document::Seal.source()
    }
}

/// The seal's five-petal blossom.
#[must_use]
pub fn blossom() -> SvgSource {
    Document::Blossom.source()
}

/// The blossom's heart and stamens.
#[must_use]
pub fn stamens() -> SvgSource {
    Document::Stamens.source()
}

/// The blossom's turn, in radians clockwise, at `phase` of its cycle in `[0, 1)`: none at rest, one petal at its end,
/// eased so it leaves and comes to rest without a jolt.
#[must_use]
pub fn bloom_turn(phase: f32) -> f32 {
    let eased = phase - (TAU * phase).sin() / TAU;

    PETAL_TURN * eased
}
