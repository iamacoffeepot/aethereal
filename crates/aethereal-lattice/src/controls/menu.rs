//! Universal action menus ([`ActionMenu`]) and right-click context menus ([`ContextMenu`]) built over [`Popup`]
//! with `Inside::Closes`, elevated [`popover_surface`], and disabled-row layout stability.
//!
//! Enforces consistent menu behavior across every screen:
//! - Always renders on the opaque elevated [`Surface::Popover`](crate::palette::Surface::Popover) with a visible
//!   border and [`Shadow::POPUP`].
//! - Supports optional leading [`Icon`], checkmarks (`checked`), right-aligned muted shortcut hints (`shortcut`),
//!   1px horizontal dividers ([`MenuItemSpec::separator`]), and hover-triggered nested submenus (`submenu`).
//! - Enabled rows raise [`MenuChosen`] and close the menu immediately (`Inside::Closes`).
//! - Disabled rows remain visible in fixed layout order using [`Tone::Disabled`], never firing or dismissing the menu.
//! - Outside click (including transparent stage space) and `Escape` dismiss cleanly.

use super::Tone;
use crate::icons::Icon;
use crate::palette::{Ink, Palette};
use crate::styles::{DIVIDER_PIXELS, Spacing, button, margin, menu_item, mono_small, popover_surface, rule_across};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::PictureFit;
use aethereal_ui::{Handed, Shortcut, ShortcutStyle};

/// High bit tagging separator item keys so multiple separators never collide with item IDs.
const SEPARATOR_KEY_TAG: u64 = 1 << 63;

/// Leading icon/checkmark slot width in logical pixels when any item in a menu shows one.
const LEADING_SLOT_PIXELS: f32 = 16.0;

/// Leading icon and checkmark glyph size in logical pixels.
const MENU_ICON_PIXELS: f32 = 14.0;

/// Trailing submenu chevron size in logical pixels.
const SUBMENU_CHEVRON_PIXELS: f32 = 12.0;

/// Identifier handed up when an enabled item in an [`ActionMenu`] or [`ContextMenu`] is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuChosen(pub u32);

impl Handed for MenuChosen {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        u32::handed(raised).map(Self)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        self.0.raise(event)
    }
}

/// One entry inside a [`MenuItems`] list: an action item, a destructive action, a separator, or a nested submenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItemSpec {
    pub id: u32,
    pub label: Str,
    pub tone: Tone,
    pub enabled: bool,
    pub icon: Option<Icon>,
    pub checked: bool,
    pub shortcut: Str,
    pub separator: bool,
    pub submenu: Vec<Self>,
}

impl MenuItemSpec {
    /// An enabled quiet action item (`Tone::Ghost`).
    #[must_use]
    pub fn action(id: u32, label: &str) -> Self {
        Self {
            id,
            label: Str::copy_str(label),
            tone: Tone::Ghost,
            enabled: true,
            icon: None,
            checked: false,
            shortcut: Str::from_static(""),
            separator: false,
            submenu: Vec::new(),
        }
    }

    /// Alias for [`MenuItemSpec::action`]: an enabled quiet action item (`Tone::Ghost`).
    #[must_use]
    pub fn new(id: u32, label: &str) -> Self {
        Self::action(id, label)
    }

    /// An enabled destructive action item (`Tone::ErrorText` label on a quiet borderless row).
    #[must_use]
    pub fn danger(id: u32, label: &str) -> Self {
        Self { tone: Tone::ErrorText, ..Self::action(id, label) }
    }

    /// A non-interactive 1px horizontal divider between groups of menu items.
    #[must_use]
    pub const fn separator() -> Self {
        Self {
            id: 0,
            label: Str::from_static(""),
            tone: Tone::Disabled,
            enabled: false,
            icon: None,
            checked: false,
            shortcut: Str::from_static(""),
            separator: true,
            submenu: Vec::new(),
        }
    }

    /// Marks this item enabled or disabled (disabled items stay visible in layout with `Tone::Disabled`).
    #[must_use]
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Sets an optional leading [`Icon`] rendered before this item's label.
    #[must_use]
    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Marks this item as checked, rendering a crisp check indicator in its leading slot.
    #[must_use]
    pub const fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Sets a right-aligned muted shortcut hint (e.g. `"⌘Z"`).
    #[must_use]
    pub fn shortcut(mut self, shortcut: Str) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// Formats and sets a right-aligned shortcut hint directly from a declarative [`Shortcut`].
    #[must_use]
    pub fn shortcut_for(mut self, shortcut: Shortcut, style: ShortcutStyle) -> Self {
        self.shortcut = shortcut.label(style);
        self
    }

    /// Attaches child items that open in a hover-triggered nested submenu to the right of this row.
    #[must_use]
    pub fn submenu(mut self, items: impl IntoIterator<Item = Self>) -> Self {
        self.submenu = items.into_iter().collect();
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

/// Prepared menu row with stable key and uniform leading-slot flag for rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MenuRow {
    key: u64,
    id: u32,
    label: Str,
    tone: Tone,
    enabled: bool,
    separator: bool,
    has_leading_column: bool,
    leading_icon: Option<Icon>,
    leading_ink: Ink,
    shortcut: Str,
    submenu: Vec<SubmenuRow>,
}

/// Prepared leaf row inside a nested submenu panel.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SubmenuRow {
    key: u64,
    id: u32,
    label: Str,
    tone: Tone,
    enabled: bool,
    separator: bool,
    has_leading_column: bool,
    leading_icon: Option<Icon>,
    leading_ink: Ink,
    shortcut: Str,
}

impl MenuItems {
    /// Prepares top-level menu rows with unique separator keys and aligned leading icon/check slots.
    fn prepare_rows(&self) -> Vec<MenuRow> {
        prepare_menu_rows(&self.0)
    }
}

/// Prepares top-level menu rows with unique separator keys and aligned leading icon/check slots.
fn prepare_menu_rows(items: &[MenuItemSpec]) -> Vec<MenuRow> {
    let has_leading_column = items.iter().any(|item| !item.separator && (item.checked || item.icon.is_some()));
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let key = if item.separator {
                SEPARATOR_KEY_TAG | (index as u64)
            } else {
                u64::from(item.id)
            };
            let leading_icon = if item.checked {
                Some(Icon::Check)
            } else {
                item.icon
            };
            let tone = item.resolved_tone();
            let icon_ink = leading_ink(item.checked, tone, item.enabled);
            let submenu = prepare_submenu_rows(&item.submenu);
            MenuRow {
                key,
                id: item.id,
                label: item.label.clone(),
                tone,
                enabled: item.enabled,
                separator: item.separator,
                has_leading_column,
                leading_icon,
                leading_ink: icon_ink,
                shortcut: item.shortcut.clone(),
                submenu,
            }
        })
        .collect()
}

/// Prepares nested submenu rows with unique separator keys and aligned leading icon/check slots.
fn prepare_submenu_rows(items: &[MenuItemSpec]) -> Vec<SubmenuRow> {
    if items.is_empty() {
        return Vec::new();
    }
    let has_leading_column = items.iter().any(|item| !item.separator && (item.checked || item.icon.is_some()));
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let key = if item.separator {
                SEPARATOR_KEY_TAG | (index as u64)
            } else {
                u64::from(item.id)
            };
            let leading_icon = if item.checked {
                Some(Icon::Check)
            } else {
                item.icon
            };
            let tone = item.resolved_tone();
            let icon_ink = leading_ink(item.checked, tone, item.enabled);
            SubmenuRow {
                key,
                id: item.id,
                label: item.label.clone(),
                tone,
                enabled: item.enabled,
                separator: item.separator,
                has_leading_column,
                leading_icon,
                leading_ink: icon_ink,
                shortcut: item.shortcut.clone(),
            }
        })
        .collect()
}

impl MenuRow {
    /// Resolves this row's optional leading icon into an SVG source (safe fallback when hidden by `show`).
    fn leading_source(&self) -> SvgSource {
        self.leading_icon.unwrap_or(Icon::Check).source()
    }
}

impl SubmenuRow {
    /// Resolves this submenu row's optional leading icon into an SVG source (safe fallback when hidden by `show`).
    fn leading_source(&self) -> SvgSource {
        self.leading_icon.unwrap_or(Icon::Check).source()
    }
}

/// Resolves the ink colour for a row's leading icon or checkmark.
const fn leading_ink(checked: bool, tone: Tone, enabled: bool) -> Ink {
    if !enabled {
        return Ink::Dim;
    }
    if checked {
        return Ink::Lichen;
    }

    tone.label()
}

aethereal_ui::style! {
    menu_panel(p: &Palette): popover_surface(p) {
        min_width: Length::Pixels(172.0),
    }
    menu_row(p: &Palette, tone: Tone): menu_item(p, tone) {
        justify_content: Distribute::SpaceBetween,
        gap: Spacing::Md.gap_columns(),
    }
    menu_row_left {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
    }
    menu_leading_slot {
        width: Length::Pixels(LEADING_SLOT_PIXELS),
        height: Length::Pixels(LEADING_SLOT_PIXELS),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    menu_leading_icon(p: &Palette, ink: Ink) {
        width: Length::Pixels(MENU_ICON_PIXELS),
        height: Length::Pixels(MENU_ICON_PIXELS),
        colour: p.ink(ink),
        shrink: 0.0,
    }
    menu_submenu_chevron(p: &Palette) {
        width: Length::Pixels(SUBMENU_CHEVRON_PIXELS),
        height: Length::Pixels(SUBMENU_CHEVRON_PIXELS),
        colour: p.ink(Ink::Dim),
        shrink: 0.0,
    }
    menu_separator(p: &Palette): rule_across(p) {
        width: Length::Auto,
        align_self: SelfAlign::Own(Alignment::Stretch),
        height: Length::Pixels(DIVIDER_PIXELS),
        margin: margin(4.0, 4.0, 3.0, 3.0),
        shrink: 0.0,
    }
    context_anchor(p: &Palette, tone: Tone): button(p, tone) {}
}

aethereal_ui::widget! {
    /// Internal shared panel rendering menu entries with icons, checkmarks, shortcuts, separators, and hover submenus.
    struct MenuPanel {
        palette: Palette,
        rows: Vec<MenuRow>,
    }
    raises choose(MenuChosen);

    Column { style: menu_panel(&palette), items: rows as item key item.key,
        Column {
            Row { show: item.separator, style: menu_separator(&palette) }
            Button {
                show: !item.separator && item.enabled && item.submenu.is_empty(),
                style: menu_row(&palette, item.tone),
                click => choose(MenuChosen(item.id)),
                Row { style: menu_row_left,
                    Row { show: item.has_leading_column, style: menu_leading_slot,
                        Svg { ..,
                            show: item.leading_icon.is_some(),
                            style: menu_leading_icon(&palette, item.leading_ink),
                            source: item.leading_source(),
                            fit: PictureFit::Contain,
                        }
                    }
                    Text { style: mono_small(&palette, item.tone.label()), text: item.label.clone() }
                }
                Text {
                    show: !item.shortcut.is_empty(),
                    style: mono_small(&palette, Ink::Dim),
                    text: item.shortcut.clone(),
                }
            }
            Popup { ..,
                show: !item.separator && item.enabled && !item.submenu.is_empty(),
                trigger: Trigger::Hover,
                side: Side::Right,
                modal: false,
                inside: Inside::Closes,
                Row { style: menu_row(&palette, item.tone),
                    Row { style: menu_row_left,
                        Row { show: item.has_leading_column, style: menu_leading_slot,
                            Svg { ..,
                                show: item.leading_icon.is_some(),
                                style: menu_leading_icon(&palette, item.leading_ink),
                                source: item.leading_source(),
                                fit: PictureFit::Contain,
                            }
                        }
                        Text { style: mono_small(&palette, item.tone.label()), text: item.label.clone() }
                    }
                    Svg { .., style: menu_submenu_chevron(&palette), source: Icon::ChevronRight.source(), fit: PictureFit::Contain }
                }
                Column { style: menu_panel(&palette), items: item.submenu as sub key sub.key,
                    Column {
                        Row { show: sub.separator, style: menu_separator(&palette) }
                        Button {
                            show: !sub.separator && sub.enabled,
                            style: menu_row(&palette, sub.tone),
                            click => choose(MenuChosen(sub.id)),
                            Row { style: menu_row_left,
                                Row { show: sub.has_leading_column, style: menu_leading_slot,
                                    Svg { ..,
                                        show: sub.leading_icon.is_some(),
                                        style: menu_leading_icon(&palette, sub.leading_ink),
                                        source: sub.leading_source(),
                                        fit: PictureFit::Contain,
                                    }
                                }
                                Text { style: mono_small(&palette, sub.tone.label()), text: sub.label.clone() }
                            }
                            Text {
                                show: !sub.shortcut.is_empty(),
                                style: mono_small(&palette, Ink::Dim),
                                text: sub.shortcut.clone(),
                            }
                        }
                        Row { show: !sub.separator && !sub.enabled, style: menu_row(&palette, Tone::Disabled),
                            Row { style: menu_row_left,
                                Row { show: sub.has_leading_column, style: menu_leading_slot,
                                    Svg { ..,
                                        show: sub.leading_icon.is_some(),
                                        style: menu_leading_icon(&palette, sub.leading_ink),
                                        source: sub.leading_source(),
                                        fit: PictureFit::Contain,
                                    }
                                }
                                Text { style: mono_small(&palette, Tone::Disabled.label()), text: sub.label }
                            }
                            Text {
                                show: !sub.shortcut.is_empty(),
                                style: mono_small(&palette, Ink::Dim),
                                text: sub.shortcut,
                            }
                        }
                    }
                }
            }
            Row { show: !item.separator && !item.enabled, style: menu_row(&palette, Tone::Disabled),
                Row { style: menu_row_left,
                    Row { show: item.has_leading_column, style: menu_leading_slot,
                        Svg { ..,
                            show: item.leading_icon.is_some(),
                            style: menu_leading_icon(&palette, item.leading_ink),
                            source: item.leading_source(),
                            fit: PictureFit::Contain,
                        }
                    }
                    Text { style: mono_small(&palette, Tone::Disabled.label()), text: item.label }
                }
                Text {
                    show: !item.shortcut.is_empty(),
                    style: mono_small(&palette, Ink::Dim),
                    text: item.shortcut,
                }
            }
        }
    }
}

aethereal_ui::widget! {
    /// Primary-click button opening an elevated action menu that closes on selection, outside click, or `Escape`.
    pub struct ActionMenu {
        palette: Palette,
        label: Str,
        tone: Tone = Tone::Ghost,
        side: Side = Side::Below,
        entries: MenuItems,
    }
    raises choose(MenuChosen);

    Popup { .., side: side, modal: false, inside: Inside::Closes,
        Row { style: button(&palette, tone),
            Text { style: mono_small(&palette, tone.label()), text: label }
        }
        MenuPanel { palette: palette, rows: entries.prepare_rows(), choose => choose }
    }
}

aethereal_ui::widget! {
    /// Right-click (`Trigger::Secondary`) cursor-anchored context menu that closes on selection, outside click, or
    /// `Escape`. Wraps caller-supplied `children` as the right-click target when provided, or renders a labelled
    /// fallback anchor when `children` is empty.
    pub struct ContextMenu {
        palette: Palette,
        label: Str = Str::from_static(""),
        tone: Tone = Tone::Ghost,
        entries: MenuItems,
    }
    raises choose(MenuChosen);

    Popup { .., trigger: Trigger::Secondary, side: Side::Below, modal: false, inside: Inside::Closes,
        Stack {
            Row { show: children.is_empty(), style: context_anchor(&palette, tone),
                Text { style: mono_small(&palette, tone.label()), text: label }
            }
            Column { show: !children.is_empty(), children }
        }
        MenuPanel { palette: palette, rows: entries.prepare_rows(), choose => choose }
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuItemSpec, prepare_menu_rows};
    use crate::icons::Icon;
    use aethereal_ui::{Shortcut, ShortcutStyle};

    #[test]
    fn menu_rows_assign_distinct_separator_keys_and_align_leading_slots() {
        // Catches duplicate separator keys, lost icon/check flags, or broken submenu preparation.
        let items = [
            MenuItemSpec::new(1, "Copy").icon(Icon::Copy).shortcut_for(Shortcut::primary("KeyC"), ShortcutStyle::Mac),
            MenuItemSpec::separator(),
            MenuItemSpec::action(2, "Snap to Grid").checked(true),
            MenuItemSpec::separator(),
            MenuItemSpec::action(3, "Export").submenu([
                MenuItemSpec::action(30, "PNG"),
                MenuItemSpec::separator(),
                MenuItemSpec::action(31, "glTF").enabled(false),
            ]),
        ];
        let rows = prepare_menu_rows(&items);

        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].shortcut, "⌘C");
        assert!(rows[0].has_leading_column);
        assert_eq!(rows[0].leading_icon, Some(Icon::Copy));
        assert!(rows[1].separator);
        assert!(rows[3].separator);
        assert_ne!(rows[1].key, rows[3].key);
        assert_eq!(rows[2].leading_icon, Some(Icon::Check));
        assert_eq!(rows[4].submenu.len(), 3);
        assert!(rows[4].submenu[1].separator);
        assert!(!rows[4].submenu[2].enabled);
    }
}
