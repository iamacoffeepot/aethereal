//! How the overlay's actor answers its tools' worker (ADR-0053: Commands are tools): the overlay serves no tool itself.
//! As it begins it spawns [`OverlayTools`] and offers its tools, `mark`, `memory`, `set_theme`, and `set_opacity`. The
//! worker mails the overlay what needs the overlay's state: a mark, kept to be pinned; and a theme's [`Choice`] or an
//! [`OpacityChoice`], whose palette the next frame is drawn in.

use super::Overlay;
use super::console::Offering;
use crate::tools::{
    Choice, Marked, OpacitiesShown, OpacityChoice, OverlayTools, OverlayToolsConfig, ThemesShown, chosen,
    chosen_opacity,
};
use aethereal_actor::{Beginning, Fault, Spawn, path};
use aethereal_data::{Kind, Str};
use aethereal_tools::{Offer, Tools, Unlisted};

impl Overlay {
    /// Spawns the worker of the overlay's tools and offers them to the engine's tools root, as it begins. A worker refused as it was spawned is a program built wrong, as it is for a toolbox, and the overlay
    /// does not begin.
    pub(super) fn spawn_tools(turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        let overlay = turn.me().protocol();
        let Ok(tools) = turn.spawn::<OverlayTools>(&(), OverlayToolsConfig { overlay }) else {
            return Err(Fault::new(&Unlisted::Unspawned(Str::copy_str(OverlayTools::NAME.as_str())))?);
        };
        let offer = Offer { tools: OverlayTools::sheets(), worker: OverlayTools::worker(tools) };
        turn.to(path::<Tools>(())).ask(&offer, &Offering)?;

        Ok(())
    }
}

impl Overlay {
    /// A mark, kept to be pinned at the next `Tick`'s time: its tick is drawn on the chart from then, and it is printed
    /// in the mark's ink then.
    #[allow(clippy::unnecessary_wraps, reason = "its handler's body, which answers a fault as every handler does")]
    pub(super) fn handle_marked(&mut self, marked: Marked) -> Result<(), Fault> {
        self.marks.wait(marked.text);

        Ok(())
    }

    /// A theme chosen through `set_theme`: the palette changed to the theme it names, preserving its surface opacity,
    /// for the next frame to draw in, and answered the themes and the one in use.
    #[allow(clippy::unnecessary_wraps, reason = "its handler's body, which answers a fault as every handler does")]
    pub(super) fn handle_choice(&mut self, choice: Choice) -> Result<ThemesShown, Fault> {
        let (palette, shown) = chosen(&self.palette, choice);
        self.palette = palette;

        Ok(shown)
    }

    /// An opacity preset chosen through `set_opacity`: the palette rebuilt with that surface opacity, preserving its
    /// theme, for the next frame to draw in, and answered the presets and the one in use.
    #[allow(clippy::unnecessary_wraps, reason = "its handler's body, which answers a fault as every handler does")]
    pub(super) fn handle_opacity_choice(&mut self, choice: OpacityChoice) -> Result<OpacitiesShown, Fault> {
        let (palette, shown) = chosen_opacity(&self.palette, choice);
        self.palette = palette;

        Ok(shown)
    }
}
