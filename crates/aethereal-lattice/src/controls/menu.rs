//! Universal action menus ([`ActionMenu`]) and right-click context menus ([`ContextMenu`]) built over [`Popup`]
//! with `Inside::Closes`, elevated [`popover_surface`], and disabled-row layout stability.
//!
//! Enforces consistent menu behavior across every screen:
//! - Always renders on the opaque elevated [`Surface::Popover`](crate::palette::Surface::Popover) with a visible
//!   border and [`Shadow::POPUP`].
//! - Enabled rows raise [`MenuChosen`] and close the menu immediately (`Inside::Closes`).
//! - Disabled rows remain visible in fixed layout order using [`Tone::Disabled`], never firing or dismissing the menu.
//! - Outside click (including transparent stage space) and `Escape` dismiss cleanly.

use super::Tone;
use crate::palette::Palette;
use crate::styles::{button, menu_item, mono_small, popover_surface};
use aethereal_data::Plain;
use aethereal_ui::prelude::*;

/// Identifier handed up when an enabled item in an [`ActionMenu`] or [`ContextMenu`] is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuChosen(pub u32);

/// One entry inside a [`MenuItems`] list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItemSpec {
    pub id: u32,
    pub label: Str,
    pub tone: Tone,
    pub enabled: bool,
}

impl MenuItemSpec {
    /// An enabled quiet action item (`Tone::Ghost`).
    #[must_use]
    pub fn action(id: u32, label: &str) -> Self {
        Self { id, label: Str::copy_str(label), tone: Tone::Ghost, enabled: true }
    }

    /// An enabled destructive action item (`Tone::ErrorText` label on a quiet borderless row).
    #[must_use]
    pub fn danger(id: u32, label: &str) -> Self {
        Self { id, label: Str::copy_str(label), tone: Tone::ErrorText, enabled: true }
    }

    /// Marks this item enabled or disabled (disabled items stay visible in layout with `Tone::Disabled`).
    #[must_use]
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The resolved visual tone for this item (`Tone::Disabled` when `!enabled`).
    #[must_use]
    pub const fn resolved_tone(&self) -> Tone {
        if self.enabled {
            self.tone
        } else {
            Tone::Disabled
        }
    }
}

/// Ordered list of items rendered by [`ActionMenu`] or [`ContextMenu`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuItems(pub Vec<MenuItemSpec>);

impl FromIterator<MenuItemSpec> for MenuItems {
    fn from_iter<Items: IntoIterator<Item = MenuItemSpec>>(items: Items) -> Self {
        Self(items.into_iter().collect())
    }
}

/// Primary-click button opening an elevated action menu that closes on selection, outside click, or `Escape`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "lattice.action_menu")]
pub struct ActionMenu;

/// Right-click (`Trigger::Secondary`) cursor-anchored context menu that closes on selection, outside click, or `Escape`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "lattice.context_menu")]
pub struct ContextMenu;

aethereal_ui::style! {
    menu_panel(p: &Palette): popover_surface(p) {
        min_width: Length::Pixels(156.0),
    }
    menu_row(p: &Palette, tone: Tone): menu_item(p, tone) {}
    context_anchor(p: &Palette, tone: Tone): button(p, tone) {}
}

aethereal_ui::part! { ActionMenu, (palette: Palette, label: Str, tone: Tone, side: Side, entries: MenuItems) -> MenuChosen,
    Popup { .., side: side, modal: false, inside: Inside::Closes,
        Row { style: button(&palette, tone),
            Text { style: mono_small(&palette, tone.label()), text: label }
        }
        Column { style: menu_panel(&palette), items: entries.0 as item key item.id,
            Column {
                Button { show: item.enabled, style: menu_row(&palette, item.resolved_tone()), click => self.choose(item.id),
                    Text { style: mono_small(&palette, item.resolved_tone().label()), text: item.label.clone() }
                }
                Row { show: !item.enabled, style: menu_row(&palette, Tone::Disabled),
                    Text { style: mono_small(&palette, Tone::Disabled.label()), text: item.label }
                }
            }
        }
    }
}

#[aethereal_ui::events]
#[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
impl ActionMenu {
    const fn choose(&mut self, id: u32) -> MenuChosen {
        MenuChosen(id)
    }
}

aethereal_ui::part! { ContextMenu, (palette: Palette, label: Str, tone: Tone, entries: MenuItems) -> MenuChosen,
    Popup { trigger: Trigger::Secondary, side: Side::Below, modal: false, inside: Inside::Closes,
        Row { style: context_anchor(&palette, tone),
            Text { style: mono_small(&palette, tone.label()), text: label }
        }
        Column { style: menu_panel(&palette), items: entries.0 as item key item.id,
            Column {
                Button { show: item.enabled, style: menu_row(&palette, item.resolved_tone()), click => self.choose(item.id),
                    Text { style: mono_small(&palette, item.resolved_tone().label()), text: item.label.clone() }
                }
                Row { show: !item.enabled, style: menu_row(&palette, Tone::Disabled),
                    Text { style: mono_small(&palette, Tone::Disabled.label()), text: item.label }
                }
            }
        }
    }
}

#[aethereal_ui::events]
#[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
impl ContextMenu {
    const fn choose(&mut self, id: u32) -> MenuChosen {
        MenuChosen(id)
    }
}
