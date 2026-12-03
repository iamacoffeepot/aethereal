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

/// The hero seal's frame: a broad rounded square and a fine one within it.
const SEAL_HERO: &str = include_str!("seal_hero.svg");
/// The compact seal's frame, for the chat's stamps and the folded pill: one rounded square.
const SEAL: &str = include_str!("seal.svg");
/// Five notched sakura petals about the seal's middle.
const BLOSSOM: &str = include_str!("blossom.svg");
/// The blossom's heart and five anthers on their filaments.
const STAMENS: &str = include_str!("stamens.svg");
/// Every document of the seal, by name, in the order [`Sources`] holds them.
pub const DOCUMENTS: [(&str, &str); 4] =
    [("seal_hero", SEAL_HERO), ("seal", SEAL), ("blossom", BLOSSOM), ("stamens", STAMENS)];

/// The seal's documents as the screen shares them, each digested once, however often the view is built.
static SOURCES: LazyLock<[SvgSource; 4]> = LazyLock::new(|| DOCUMENTS.map(|(_, text)| SvgSource::new(text)));

/// The turn of one petal, a fifth of a turn: what the blossom turns by in one cycle and still looks as it did.
const PETAL_TURN: f32 = TAU / 5.0;

/// The hanko seal's frame: the hero's double frame when `twin`, else the compact one.
#[must_use]
pub fn seal(twin: bool) -> SvgSource {
    if twin {
        SOURCES[0].clone()
    } else {
        SOURCES[1].clone()
    }
}

/// The seal's five-petal blossom.
#[must_use]
pub fn blossom() -> SvgSource {
    SOURCES[2].clone()
}

/// The blossom's heart and stamens.
#[must_use]
pub fn stamens() -> SvgSource {
    SOURCES[3].clone()
}

/// The blossom's turn, in radians clockwise, at `phase` of its cycle in `[0, 1)`: none at rest, one petal at its end,
/// eased so it leaves and comes to rest without a jolt.
#[must_use]
pub fn bloom_turn(phase: f32) -> f32 {
    let eased = phase - (TAU * phase).sin() / TAU;

    PETAL_TURN * eased
}
