//! [`TagEditor`], a part (ADR-0056: Parts) that edits a list of tags: the tags chosen, each a removable pill; the
//! suggestions not chosen yet, each a chip that adds it, and a custom one with a `×` that forgets it; and a `+` that
//! opens an inline input, which adds the comma-separated tags typed into it.
//!
//! Every tag is told apart from another case-insensitively, and each pill and chip is keyed by [`tag_key`], so removing
//! one never shifts the next one's key, or the pointer's highlight onto it.
//!
//! A suggestion's chip raises its key alone, since an event holds only `Copy` values, and a part's methods do not see
//! its props: so the editor keeps the suggestions its holder sets ([`TagEditor::set_suggestions`]) as its own state,
//! to find the label a key names.

use super::{ChipButton, InlineTagInput, TagChip, Tone};
use crate::palette::Palette;
use crate::styles::gap;
use aethereal_data::{Plain, Str};
use aethereal_ui::prelude::*;

/// The most suggestions shown at once, the first ones not chosen yet.
const MAX_SUGGESTIONS: usize = 8;

/// A stable key for a tag's label: FNV-1a over its trimmed, lowercased bytes, so a label keys the same whatever its
/// case, and keeps its key when the tags around it come and go.
#[must_use]
pub fn tag_key(label: &str) -> u64 {
    label.trim().bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte.to_ascii_lowercase())).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The tags in `csv`, split at commas and trimmed, the empty ones left out.
fn parse_csv(csv: &str) -> impl Iterator<Item = &str> {
    csv.split(',').map(str::trim).filter(|tag| !tag.is_empty())
}

/// Whether `tags` holds `tag`, told apart case-insensitively.
fn holds(tags: &[String], tag: &str) -> bool {
    tags.iter().any(|held| held.eq_ignore_ascii_case(tag))
}

/// A tag a [`TagEditor`] offers as a chip: its label, and whether the owner made it, which a `×` on its chip forgets.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.tag_suggestion")]
pub struct TagSuggestion {
    pub label: Str,
    pub custom: bool,
}

/// What a [`TagEditor`] hands up to its holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagEditorOut {
    /// The tags typed into its input and submitted, each one, whether it was chosen already or not: the holder may
    /// remember them as suggestions.
    Added(Vec<String>),
    /// A custom suggestion the owner forgot with its chip's `×`, which the editor no longer offers.
    Forgot(Str),
}

/// One tag a [`TagEditor`] shows, as a pill or a chip, under its stable key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagItem {
    pub key: u64,
    pub label: Str,
    pub custom: bool,
}

/// Edits a list of tags: the tags chosen, the suggestions not chosen yet, and an inline input for new ones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.tag_editor")]
pub struct TagEditor {
    tags: Vec<String>,
    suggestions: Vec<TagSuggestion>,
    input_open: bool,
    draft: String,
}

aethereal_ui::style! {
    tag_editor_row { grow: 1.0, gap: gap(6.0, 4.0), align_items: Alignment::Center, wrap: true }
    tag_editor_group { gap: gap(6.0, 4.0), align_items: Alignment::Center, wrap: true }
}

aethereal_ui::part! { TagEditor, (palette: Palette) -> TagEditorOut,
    Row { style: tag_editor_row,
        Row { style: tag_editor_group, items: self.pills() as pill key pill.key,
            ChipButton { palette: palette, tone: Tone::Active, click => self.remove(pill.key), "{pill.label} ×" }
        }
        Row { style: tag_editor_group, items: self.offered() as chip key chip.key,
            TagChip {
                palette: palette,
                label: chip.label,
                removable: chip.custom,
                select => self.pick(chip.key),
                remove => self.forget(chip.key),
            }
        }
        ChipButton { show: !self.input_open, palette: palette, tone: Tone::ChipAccent, click => || self.input_open = true, "+" }
        InlineTagInput {
            show: self.input_open,
            palette: palette,
            value: self.draft,
            change => |text| self.draft = text,
            submit => self.submit(),
            add => self.submit(),
            cancel => self.close_input(),
        }
    }
}

#[aethereal_ui::events]
impl TagEditor {
    /// Removes the chosen tag keyed `key`.
    fn remove(&mut self, key: u64) {
        self.tags.retain(|tag| tag_key(tag) != key);
    }

    /// Chooses the suggestion keyed `key`.
    fn pick(&mut self, key: u64) {
        if let Some(label) = self.suggestion(key).map(|found| found.label.clone()) {
            self.add_tag(&label);
        }
    }

    /// Forgets the custom suggestion keyed `key`: what it hands up, naming it.
    fn forget(&mut self, key: u64) -> Option<TagEditorOut> {
        let at = self.suggestions.iter().position(|found| found.custom && tag_key(&found.label) == key)?;

        Some(TagEditorOut::Forgot(self.suggestions.remove(at).label))
    }

    /// Adds the tags typed into the input and closes it: what it hands up, naming them, when any were typed.
    fn submit(&mut self) -> Option<TagEditorOut> {
        let added = self.commit_draft();

        (!added.is_empty()).then_some(TagEditorOut::Added(added))
    }

    /// Closes the inline input, dropping what was typed into it.
    pub fn close_input(&mut self) {
        self.input_open = false;
        self.draft.clear();
    }
}

impl TagEditor {
    /// The tags chosen, in the order they were chosen.
    #[must_use]
    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    /// Whether `tag` is chosen, told apart case-insensitively.
    #[must_use]
    pub fn contains(&self, tag: &str) -> bool {
        holds(&self.tags, tag)
    }

    /// Chooses `tags` in place of those chosen, trimmed, each kept once, at its first place.
    pub fn set_tags(&mut self, tags: impl IntoIterator<Item = String>) {
        self.tags.clear();
        for tag in tags {
            self.add_tag(&tag);
        }
    }

    /// Chooses `tag`, trimmed, unless it is empty or chosen already: whether it was added.
    pub fn add_tag(&mut self, tag: &str) -> bool {
        let tag = tag.trim();
        if tag.is_empty() || self.contains(tag) {
            return false;
        }
        self.tags.push(tag.to_owned());

        true
    }

    /// Offers `suggestions`, each label once, at its first place, the empty ones left out.
    pub fn set_suggestions(&mut self, suggestions: impl IntoIterator<Item = TagSuggestion>) {
        self.suggestions.clear();
        for suggestion in suggestions {
            let label = suggestion.label.trim();
            let offered =
                self.suggestions.iter().any(|found| found.label.as_bytes().eq_ignore_ascii_case(label.as_bytes()));
            if label.is_empty() || offered {
                continue;
            }
            self.suggestions.push(TagSuggestion { label, ..suggestion });
        }
    }

    /// Adds the comma-separated tags typed into the input, clears it, and closes it: each tag typed, whether it was
    /// chosen already or not.
    pub fn commit_draft(&mut self) -> Vec<String> {
        let typed: Vec<String> = parse_csv(&self.draft).map(str::to_owned).collect();
        for tag in &typed {
            self.add_tag(tag);
        }
        self.close_input();

        typed
    }

    /// The suggestion keyed `key`, if one is offered.
    fn suggestion(&self, key: u64) -> Option<&TagSuggestion> {
        self.suggestions.iter().find(|found| tag_key(&found.label) == key)
    }

    /// The chosen tags as pills.
    fn pills(&self) -> Vec<TagItem> {
        self.tags.iter().map(|tag| TagItem { key: tag_key(tag), label: Str::copy_str(tag), custom: false }).collect()
    }

    /// The first suggestions not chosen yet, as chips.
    fn offered(&self) -> Vec<TagItem> {
        self.suggestions
            .iter()
            .filter(|suggestion| !self.contains(&suggestion.label))
            .take(MAX_SUGGESTIONS)
            .map(|suggestion| TagItem {
                key: tag_key(&suggestion.label),
                label: suggestion.label.clone(),
                custom: suggestion.custom,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_SUGGESTIONS, TagEditor, TagEditorOut, TagSuggestion, tag_key};
    use aethereal_data::{Str, text};

    fn suggested(label: Str, custom: bool) -> TagSuggestion {
        TagSuggestion { label, custom }
    }

    fn labels(editor: &TagEditor) -> Vec<Str> {
        editor.offered().into_iter().map(|item| item.label).collect()
    }

    #[test]
    fn tag_key_is_fnv1a_of_the_trimmed_lowercased_label() {
        // Tripwire: the FNV-1a 64 offset basis keys the empty label, and "a" keys as FNV-1a's published value for it;
        // a changed constant or fold would rekey every pill and chip.
        assert_eq!(tag_key(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(tag_key("a"), 0xaf63_dc4c_8601_ec8c);
        // Catches a key that follows case or padding, which would give one tag two keys.
        assert_eq!(tag_key(" Bug "), tag_key("bug"));
        assert_ne!(tag_key("bug"), tag_key("ui"));
    }

    #[test]
    fn removing_a_pill_keeps_the_other_pills_keys() {
        // Catches pills keyed by position, which would move the next pill onto the removed one's key and highlight.
        let mut editor = TagEditor::default();
        editor.set_tags(["Bug", "UI", "Perf"].map(String::from));
        let perf = editor.pills()[2].key;
        editor.remove(tag_key("ui"));

        assert_eq!(editor.tags(), ["Bug", "Perf"]);
        assert_eq!(editor.pills()[1].key, perf);
    }

    #[test]
    fn tags_are_kept_once_whatever_their_case() {
        // Catches a case-sensitive dedupe, or one that keeps the later spelling over the first.
        let mut editor = TagEditor::default();
        editor.set_tags(["Bug", " bug ", "", "UI"].map(String::from));

        assert_eq!(editor.tags(), ["Bug", "UI"]);
        assert!(!editor.add_tag("BUG"));
        assert!(!editor.add_tag("  "));
        assert!(editor.add_tag(" Perf "));
        assert_eq!(editor.tags(), ["Bug", "UI", "Perf"]);
    }

    #[test]
    fn submitting_adds_each_typed_tag_and_closes_the_input() {
        // Catches a draft split wrongly, left open or uncleared, or a tag typed twice added twice.
        let mut editor = TagEditor::default();
        editor.set_tags([String::from("Bug")]);
        editor.input_open = true;
        editor.draft = String::from(" layout, ,bug,UI, ui ");
        let out = editor.submit();

        assert_eq!(editor.tags(), ["Bug", "layout", "UI"]);
        assert_eq!(out, Some(TagEditorOut::Added(["layout", "bug", "UI", "ui"].map(String::from).to_vec())));
        assert!(!editor.input_open);
        assert!(editor.draft.is_empty());
    }

    #[test]
    fn submitting_nothing_hands_up_nothing() {
        // Catches an empty draft handed up as an added tag.
        let mut editor = TagEditor { input_open: true, draft: String::from(" , "), ..TagEditor::default() };

        assert_eq!(editor.submit(), None);
        assert!(!editor.input_open);
    }

    #[test]
    fn suggestions_leave_out_chosen_tags_and_stop_at_the_limit() {
        // Catches a chosen tag still offered, a duplicate suggestion, or more chips than the row holds.
        let mut editor = TagEditor::default();
        let many = (0..12).map(|at| suggested(text!("t{at}"), false));
        editor.set_suggestions([suggested(text!("Bug"), false), suggested(text!("bug"), true)].into_iter().chain(many));
        editor.set_tags([String::from("BUG"), String::from("t0")]);
        let offered = labels(&editor);

        assert_eq!(offered.len(), MAX_SUGGESTIONS);
        assert_eq!(offered[0], "t1");
        assert!(!offered.iter().any(|label| label.eq_ignore_ascii_case("bug")));
    }

    #[test]
    fn picking_a_chip_chooses_its_suggestion() {
        // Catches a chip whose key finds no label, or the wrong one.
        let mut editor = TagEditor::default();
        editor.set_suggestions([suggested(text!("Bug"), false), suggested(text!("UI"), true)]);
        editor.pick(tag_key("ui"));

        assert_eq!(editor.tags(), ["UI"]);
        assert_eq!(labels(&editor), ["Bug"]);
    }

    #[test]
    fn forgetting_hands_up_only_a_custom_suggestion() {
        // Catches a built-in suggestion forgotten, or a forgotten one still offered.
        let mut editor = TagEditor::default();
        editor.set_suggestions([suggested(text!("Bug"), false), suggested(text!("Mine"), true)]);

        assert_eq!(editor.forget(tag_key("bug")), None);
        assert_eq!(editor.forget(tag_key("mine")), Some(TagEditorOut::Forgot(text!("Mine"))));
        assert_eq!(labels(&editor), ["Bug"]);
    }
}
