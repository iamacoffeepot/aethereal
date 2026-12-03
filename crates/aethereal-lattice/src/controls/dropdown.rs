//! [`Dropdown`], a part (ADR-0056: Parts) that chooses one of a list of options: a button showing the option chosen,
//! which opens a menu of them all below it in its screen's top layer, the one chosen marked, and hands up [`Chosen`]
//! when one is pressed, the menu shutting as it does.
//!
//! It is the library's [`Popup`] with its content shut by a choice (`Inside::Closes`): the popup is the button of its
//! anchor, so the anchor is a box styled as a button, not a button of its own beneath it. The choice is its holder's,
//! handed in as `chosen` each time it is placed, with its [`Options`], so the dropdown holds none.

use super::Tone;
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{button, gap, mono_small, pad, surfaced};
use aethereal_data::Plain;
use aethereal_ui::prelude::*;

/// What a [`Dropdown`] hands up when an option is pressed: its place in the options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chosen(pub u32);

/// A button that opens a menu of options and hands up the one pressed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.dropdown")]
pub struct Dropdown;

/// The options a [`Dropdown`] chooses among, in order, each its label, which its menu shares (ADR-0062).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options(Vec<Str>);

impl FromIterator<Str> for Options {
    fn from_iter<Labels: IntoIterator<Item = Str>>(labels: Labels) -> Self {
        Self(labels.into_iter().collect())
    }
}

/// Options written as literals, each borrowed.
impl FromIterator<&'static str> for Options {
    fn from_iter<Labels: IntoIterator<Item = &'static str>>(labels: Labels) -> Self {
        Self(labels.into_iter().map(Str::from_static).collect())
    }
}

impl Options {
    /// The label of the option at `chosen`, or none when it is past the options.
    #[must_use]
    pub fn label(&self, chosen: u32) -> &str {
        usize::try_from(chosen).ok().and_then(|at| self.0.get(at)).map_or("", Str::as_str)
    }

    /// The options as a menu shows them, the one at `chosen` selected.
    #[must_use]
    pub fn choices(&self, chosen: u32) -> Vec<Choice> {
        (0..)
            .zip(&self.0)
            .map(|(index, label)| Choice { index, label: label.clone(), tone: Tone::selected_if(index == chosen) })
            .collect()
    }
}

/// One option a [`Dropdown`]'s menu shows: its place, which keys it, its label, and the tone it is drawn in, selected
/// while it is the one chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub index: u32,
    pub label: Str,
    pub tone: Tone,
}

aethereal_ui::style! {
    menu(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        radius: 4.0,
        padding: pad(3.0, 3.0, 3.0, 3.0),
        gap: gap(0.0, 1.0),
        min_width: Length::Pixels(120.0),
        align_items: Alignment::Stretch,
    }
    item(p: &Palette, tone: Tone): button(p, tone) { radius: 3.0 }
}

aethereal_ui::part! { Dropdown, (palette: Palette, options: Options, chosen: u32) -> Chosen,
    Popup { side: Side::Below, modal: false, inside: Inside::Closes,
        Row { style: button(&palette, Tone::Neutral),
            Text { style: mono_small(&palette, Ink::Text), "{options.label(chosen)} ↓" }
        }
        Column { style: menu(&palette), items: options.choices(chosen) as choice key choice.index,
            Button { style: item(&palette, choice.tone), click => self.choose(choice.index),
                Text { style: mono_small(&palette, choice.tone.label()), text: choice.label }
            }
        }
    }
}

#[aethereal_ui::events]
#[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
impl Dropdown {
    /// Chooses the option at `index`: what it hands up.
    const fn choose(&mut self, index: u32) -> Chosen {
        Chosen(index)
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Options};
    use crate::controls::Tone;
    use aethereal_ui::Str;

    #[test]
    fn its_menu_marks_only_the_option_chosen_and_its_button_names_it() {
        // Catches a menu that marks by the wrong place, keys its options other than by their place, or a button that
        // names another option, or panics when the choice is past the options.
        let options: Options = ["Lichen", "Slate", "Stone"].into_iter().collect();
        let choices = options.choices(1);

        let tones: Vec<Tone> = choices.iter().map(|choice| choice.tone).collect();
        assert_eq!(tones, [Tone::Neutral, Tone::Selected, Tone::Neutral]);
        assert_eq!(choices[2], Choice { index: 2, label: Str::from_static("Stone"), tone: Tone::Neutral });
        assert_eq!(options.label(1), "Slate");
        assert_eq!(options.label(3), "");
    }
}
