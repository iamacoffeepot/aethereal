//! Isolated UI Scratchpad / Corkboard `Pinned` guest crate for Bloomery.
//!
//! Because this crate is small and depends only on prebuilt Sabi base-layer crates (including
//! [`aethereal_bloomery_desk_ui`] for shared Studio theme tokens), the in-engine agent can prototype skeletal layouts,
//! side-by-side variants, and widget experiments directly in this file and hot-reload only `guests/scratchpad` with
//! zero blast radius on `Desk`, `Pong`, or `Sandbox`.
//!
//! Drop prototypes directly inside `specimen_stage` using the reusable [`specimen_card`], [`specimen_header`],
//! [`specimen_title`], [`specimen_subtitle`], and [`specimen_body`] styles so Paint, Pin, and Universal X-Ray work
//! live on every element.

#![forbid(unsafe_code)]

use aethereal_actor::{Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Upgrade, Upgrades, actor};
use aethereal_bloomery_desk_ui::styles::{self, WorkbenchTheme};
use aethereal_bloomery_stage::{Stage, stage};
use aethereal_data::Bound;
use aethereal_render::pass::Interface;
use aethereal_render::text::Font;
use aethereal_ui::prelude::*;

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Scratchpad);

/// Isolated UI corkboard actor pinned on Bloomery's `Board` layer under `PinName::new("scratchpad")`.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.scratchpad")]
pub struct Scratchpad {
    ui: Screen,
    theme_dark: bool,
    active: bool,
}

impl Scratchpad {
    /// Active Studio theme synced from `StageBus`.
    #[must_use]
    pub const fn theme(&self) -> WorkbenchTheme {
        if self.theme_dark {
            WorkbenchTheme::Sumi
        } else {
            WorkbenchTheme::Washi
        }
    }

    /// Whether this scratchpad is currently the foreground `Board` lens.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }
}

aethereal_ui::style! {
    /// Full-bleed corkboard root filling the stage well assigned by `CorkBoard`.
    pub board_root(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: styles::chrome(theme).sidebar_bg,
    }

    /// Compact top banner identifying the isolated scratchpad crate.
    pub top_bar(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(34.0),
        padding: Edges { left: Space::Pixels(14.0), right: Space::Pixels(14.0), top: Space::Pixels(0.0), bottom: Space::Pixels(0.0) },
        gap: 10,
        align_items: Alignment::Center,
        background: styles::chrome(theme).header_bg,
    }

    /// Crisp 1px horizontal divider separating the banner from the corkboard scroll area.
    pub hairline(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        height: Length::Pixels(1.0),
        background: styles::chrome(theme).header_rim,
    }

    /// Quiet pill badge in the scratchpad banner.
    pub badge(theme: WorkbenchTheme) {
        padding: Edges { left: Space::Pixels(8.0), right: Space::Pixels(8.0), top: Space::Pixels(2.0), bottom: Space::Pixels(2.0) },
        radius: 6.0,
        background: styles::chrome(theme).pill_bg,
        border: Border { width: 1.0, colour: styles::chrome(theme).pill_border },
    }

    pub badge_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11,
        colour: styles::chrome(theme).ink_primary,
    }

    pub path_text(theme: WorkbenchTheme) {
        font: Font::Mono,
        font_size: 11,
        colour: styles::chrome(theme).ink_muted,
    }

    pub spacer {
        grow: 1.0,
    }

    /// Scrollable workspace surface hosting side-by-side specimens or full-width prototypes.
    pub canvas_scroll(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        grow: 1.0,
        min_height: Length::Pixels(0.0),
        shrink: 1.0,
        basis: Length::Pixels(0.0),
        colour: styles::chrome(theme).scroll_thumb,
    }

    /// Inner padded column inside the corkboard scroll area.
    pub canvas_inner {
        width: Length::Share(1.0),
        padding: 20,
        gap: 16,
    }

    /// Reusable framed container for one UI prototype or side-by-side variant on the corkboard.
    pub specimen_card(theme: WorkbenchTheme, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        radius: 10.0,
        background: styles::chrome(theme).card_bg,
        border: Border { width: 1.0, colour: styles::chrome(theme).card_border },
    }

    /// Top caption strip inside a [`specimen_card`].
    pub specimen_header(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: Edges { left: Space::Pixels(14.0), right: Space::Pixels(14.0), top: Space::Pixels(10.0), bottom: Space::Pixels(10.0) },
        gap: 2,
        background: styles::chrome(theme).drawer_card_bg,
    }

    /// Primary title text for a [`specimen_card`].
    pub specimen_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 13,
        colour: styles::chrome(theme).ink_primary,
    }

    /// Secondary subtitle or technical note inside a [`specimen_card`].
    pub specimen_subtitle(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 11,
        colour: styles::chrome(theme).ink_secondary,
    }

    /// Padded body container inside a [`specimen_card`].
    pub specimen_body {
        width: Length::Share(1.0),
        padding: 14,
        gap: 10,
    }
}

impl Controls for Scratchpad {}

aethereal_ui::view! { Scratchpad, ui,
    Column { name: scratchpad_root, style: board_root(self.theme()),
        Row { name: scratchpad_bar, style: top_bar(self.theme()),
            Column { style: badge(self.theme()),
                Text { style: badge_text(self.theme()), "Scratchpad" }
            }
            Text { style: path_text(self.theme()), "guests/scratchpad/src/lib.rs" }
            Column { style: spacer }
            Text { style: specimen_subtitle(self.theme()), "Paint, Pin & X-Ray work live here" }
        }
        Column { style: hairline(self.theme()) }
        Scroll { .., name: specimen_stage, style: canvas_scroll(self.theme()),
            Column { style: canvas_inner,
                Column { name: empty_specimen, style: specimen_card(self.theme(), 440.0),
                    Column { style: specimen_header(self.theme()),
                        Text { style: specimen_title(self.theme()), "Isolated UI Corkboard" }
                        Text { style: specimen_subtitle(self.theme()), "Zero blast radius on Desk · fast Sabi hot-reload" }
                    }
                    Column { style: hairline(self.theme()) }
                    Column { style: specimen_body,
                        Text {
                            style: specimen_subtitle(self.theme()),
                            "Ask Main to prototype layouts, controls, or side-by-side variants here using Bloomery's real widgets and theme tokens."
                        }
                    }
                }
            }
        }
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Scratchpad {
    const PIN: PinName = PinName::new("scratchpad");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Board;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_SCRATCHPAD_WASM"));
}

impl Stage for Scratchpad {
    const PUBLISHES_STATE: bool = false;

    fn title(&self) -> Str {
        Str::from_static("Scratchpad")
    }

    fn active(&self) -> bool {
        self.active
    }

    fn on_active(&mut self, active: bool) {
        self.active = active;
    }

    fn on_theme(&mut self, dark: bool) {
        self.theme_dark = dark;
    }
}

aethereal_bloomery_stage::stage!(Scratchpad);

#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]
impl Scratchpad {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        let pad = Self { ui, theme_dark: true, active: false };
        stage::begin(&pad, turn)?;
        Ok(pad)
    }
}

impl Upgrades for Scratchpad {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        Ok(Self {
            ui: old.form.ui?.ok_or_else(|| TakeOverError::missing("ui"))?,
            theme_dark: old.form.theme_dark.ok().flatten().unwrap_or(true),
            active: old.form.active.ok().flatten().unwrap_or(false),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specimen_styles_match_studio_dark_and_light_themes() {
        let dark_root = board_root(WorkbenchTheme::Sumi);
        let light_root = board_root(WorkbenchTheme::Washi);
        assert_ne!(dark_root.background, light_root.background);

        let card = specimen_card(WorkbenchTheme::Sumi, 360.0);
        assert_eq!(card.width, Length::Pixels(360.0));
    }

    #[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
    #[test]
    fn default_pin_targets_board_layer_as_scratchpad() {
        assert_eq!(<Scratchpad as aethereal_ui::DefaultPin>::PIN, PinName::new("scratchpad"));
        assert_eq!(<Scratchpad as aethereal_ui::DefaultPin>::LAYER, aethereal_ui::PinLayer::Board);
    }

    #[test]
    fn scratchpad_conforms_to_stage_actor_and_freezes_strictly_stage_guest() {
        // Catches Scratchpad dropping StageActor/Pinned conformance or freezing unrelated StageBus handlers.
        use aethereal_actor::{Conforms, Declared, Listed};
        use aethereal_bloomery_stage::{StageActor, StageBus, StageGuest};
        use aethereal_data::Kind;
        use aethereal_ui::Pinned;

        fn assert_stage_actor<T: Conforms<StageActor> + Conforms<Pinned>>() {}
        assert_stage_actor::<Scratchpad>();

        let declared = Declared::of::<Scratchpad>();
        let stage_dep = declared
            .depends()
            .find(|segment| segment.name == StageBus::NAME)
            .expect("Scratchpad declares a dependency on StageBus");
        assert_eq!(stage_dep.relying.as_slice(), StageGuest::RELYING);
    }
}
