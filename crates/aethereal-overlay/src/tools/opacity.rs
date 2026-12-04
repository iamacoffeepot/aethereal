//! The `set_opacity` tool (ADR-0053: Colours): switches the overlay's panel opacity preset (`translucent`, `clear`, or
//! `solid`) for the next frame; named nothing, it lists the presets and says which is in use. Offered in every engine,
//! trusted or not, and called by anyone: it changes nothing but how this engine's overlay looks.

use aethereal_data::{Plain, Schema, SchemaNodes, Str};
use aethereal_lattice::palette::{Opacity, Palette};
use aethereal_tools::{Output, ToolSheet};

/// The tool that sets the overlay's panel opacity preset.
pub const SET_OPACITY: &str = "set_opacity";

/// Sets the overlay's panel opacity to `opacity`, or with none named lists the presets.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.choose_opacity")]
pub struct ChooseOpacity {
    /// The opacity preset: `translucent` (default: band 85%, console 96%), `clear` (band 70%, console 85%), or `solid`
    /// (100% opaque). Left out, the presets are listed and nothing changes.
    #[flag(position)]
    opacity: Option<Opacity>,
}

/// What a call of `set_opacity` asks the overlay for: list the presets, or switch the palette's opacity while keeping
/// its theme. Answered with [`OpacitiesShown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.opacity_choice")]
pub enum OpacityChoice {
    List,
    Switch(Opacity),
}

impl ChooseOpacity {
    /// The input that names `opacity`, as a caller writes it.
    #[cfg(test)]
    pub const fn naming(opacity: Opacity) -> Self {
        Self { opacity: Some(opacity) }
    }

    /// The input that lists presets without switching, as a caller writes it.
    #[cfg(test)]
    pub const fn listing() -> Self {
        Self { opacity: None }
    }

    /// What it asks for.
    pub fn choice(self) -> OpacityChoice {
        self.opacity.map_or(OpacityChoice::List, OpacityChoice::Switch)
    }
}

/// The opacity presets, and the one the overlay is drawn in now: the overlay's answer to an [`OpacityChoice`], and
/// what `set_opacity` answers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.opacities_shown")]
pub struct OpacitiesShown {
    pub current: Str,
    pub opacities: Vec<Str>,
}

impl OpacitiesShown {
    /// Every opacity preset, and `current`.
    fn of(current: Opacity) -> Self {
        Self {
            current: Str::from_static(current.name()),
            opacities: Opacity::ALL.map(|opacity| Str::from_static(opacity.name())).into(),
        }
    }
}

/// The sheet of `set_opacity`.
pub fn opacity_sheet() -> ToolSheet {
    let description = "Sets the dev overlay's panel opacity preset: `translucent` (default: band 85%, console 96%),                        `clear` (band 70%, console 85%), or `solid` (100% opaque over dark scenes), preserving the                        active theme. Named nothing, it changes nothing. Either way it answers the presets and the one                        in use. The choice is this engine's alone and lasts until it ends.";

    ToolSheet::of::<ChooseOpacity>(
        Str::from_static(SET_OPACITY),
        Str::from_static(description),
        Output::Value(SchemaNodes::of(&OpacitiesShown::SHAPE)),
    )
}

/// `palette` after `choice`: rebuilt with the new opacity while preserving its theme, or unchanged when listing; and
/// what the tool answers.
pub fn chosen_opacity(palette: &Palette, choice: OpacityChoice) -> (Palette, OpacitiesShown) {
    let palette = match choice {
        OpacityChoice::Switch(opacity) => palette.with_opacity(opacity),
        OpacityChoice::List => *palette,
    };

    (palette, OpacitiesShown::of(palette.opacity()))
}
