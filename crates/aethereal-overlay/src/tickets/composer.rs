//! [`Composer`], a part (ADR-0056: Parts) that drafts a new ticket: its text, a note for each colour the owner painted
//! with when there are two or more, its tags, the console logs attached to it, and whether a screenshot goes with it;
//! and its footer, which opens the paint toolbar, the `Logs` tab, and files the ticket.

use super::logs::LogEntry;
use super::styles::{color_dot, color_notes_col, label_col};
use super::{SWATCH_NAMES, SWATCHES};
use aethereal_data::{Plain, Str};
use aethereal_lattice::controls::{ChromeButton, InputBox, PrimaryButton, RuleH, Tone};
use aethereal_lattice::controls::{TagEditor, TagEditorOut, TagEditorProps, TagSuggestion};
use aethereal_lattice::palette::{Ink, Palette};
use aethereal_lattice::styles::{gap, mono_small, row_bar, row_between, rule_spaced};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use core::iter;

/// The tag a ticket drafted from a console log is given.
const BUG_TAG: &str = "Bug";

/// What a [`Composer`] hands up to its holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerOut {
    /// File the ticket drafted.
    Create,
    /// Open or close the paint toolbar.
    TogglePaint,
    /// Show the `Logs` tab, to attach a log.
    ShowLogs,
    /// The owner typed into the ticket's text.
    Typed,
    /// What its tag editor handed up.
    Tags(TagEditorOut),
}

/// One colour's note, shown while the strokes use two colours or more.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorNoteItem {
    pub idx: u8,
    pub name: String,
    pub colour: Colour,
    pub text: String,
}

/// A new ticket, as the owner drafts it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_composer")]
pub struct Composer {
    body: String,
    tags: TagEditor,
    color_notes: Vec<String>,
    include_screenshot: bool,
    attached_logs: Vec<String>,
}

impl Default for Composer {
    fn default() -> Self {
        Self {
            body: String::new(),
            tags: TagEditor::default(),
            color_notes: vec![String::new(); SWATCHES.len()],
            include_screenshot: true,
            attached_logs: Vec::new(),
        }
    }
}

aethereal_ui::part! {
    Composer,
    (palette: Palette, noted: Vec<u8>, painting: bool, paint_label: String, forced_shot: bool, frozen: bool, logs: usize)
        -> ComposerOut,
    Column { style: row_between { gap: gap(0.0, 8.0) },
        Row { style: row_bar { width: Length::Share(1.0) },
            Row { style: label_col,
                Text { style: mono_small(&palette, Ink::Dim), "Ticket:" }
            }
            InputBox {
                palette: palette,
                text: self.body,
                most_lines: 8,
                enter: Enter::Submits,
                change => self.type_body(),
                submit => self.create(),
                blur: Raises::Nothing,
            }
        }

        Column { show: !noted.is_empty(), style: color_notes_col, items: self.color_notes(noted) as cn key cn.idx,
            Row { style: row_bar { width: Length::Share(1.0) },
                Row { style: label_col,
                    Row { style: color_dot { background: cn.colour } }
                    Text { style: mono_small(&palette, Ink::Text), "{cn.name}:" }
                }
                InputBox {
                    palette: palette,
                    text: cn.text,
                    most_lines: 1,
                    enter: Enter::Submits,
                    change => self.edit_color_note(cn.idx),
                    submit => self.create(),
                    blur: Raises::Nothing,
                }
            }
        }

        Row { style: row_bar { width: Length::Share(1.0) },
            Row { style: label_col,
                Text { style: mono_small(&palette, Ink::Dim), "Tags:" }
            }
            self.tags: TagEditor { palette: palette, out => self.tagged() }
        }

        Row { show: self.has_attached_logs(), style: row_between,
            Text { style: mono_small(&palette, Ink::Mark), "{self.attached_logs_summary()}" }
            ChromeButton { palette: palette, tone: Tone::Muted, click => || self.attached_logs.clear(), "Clear Logs" }
        }

        RuleH { style: rule_spaced, palette: palette }

        Row { style: row_between,
            Row { style: row_bar,
                ChromeButton { palette: palette, tone: Tone::active_if(painting), click => self.toggle_paint(), "{paint_label}" }
                ChromeButton {
                    show: !forced_shot,
                    palette: palette,
                    tone: Tone::when(self.include_screenshot, Tone::Active, Tone::Muted),
                    click => || self.include_screenshot = !self.include_screenshot,
                    if self.include_screenshot { "+ Screen" } else { "Text Only" }
                }
                Text { show: forced_shot, style: mono_small(&palette, Ink::Lichen), "Shot + Paint" }
                ChromeButton { palette: palette, tone: self.logs_tone(logs), click => self.show_logs(), "{self.logs_label(logs)}" }
            }
            Row { style: row_bar,
                Text { show: frozen, style: mono_small(&palette, Ink::Mark), "Frozen 1:1" }
                PrimaryButton { palette: palette, tone: Tone::Active, click => self.create(), "Create Ticket" }
            }
        }
    }
}

#[aethereal_ui::events]
impl Composer {
    /// Takes the ticket's text as typed: what it hands up.
    fn type_body(&mut self, text: String) -> ComposerOut {
        self.body = text;

        ComposerOut::Typed
    }

    /// Takes the note of the colour `idx` as typed.
    fn edit_color_note(&mut self, idx: u8, text: String) {
        let at = usize::from(idx);
        if at >= self.color_notes.len() {
            self.color_notes.resize(SWATCHES.len(), String::new());
        }
        if let Some(slot) = self.color_notes.get_mut(at) {
            *slot = text;
        }
    }

    /// Hands up what its tag editor handed up.
    #[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
    fn tagged(&mut self, out: TagEditorOut) -> ComposerOut {
        ComposerOut::Tags(out)
    }

    #[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
    const fn create(&mut self) -> ComposerOut {
        ComposerOut::Create
    }

    #[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
    const fn toggle_paint(&mut self) -> ComposerOut {
        ComposerOut::TogglePaint
    }

    #[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
    const fn show_logs(&mut self) -> ComposerOut {
        ComposerOut::ShowLogs
    }
}

impl Composer {
    /// Offers `suggestions` in its tag editor.
    pub fn set_suggestions(&mut self, suggestions: impl IntoIterator<Item = TagSuggestion>) {
        self.tags.set_suggestions(suggestions);
    }

    /// Adds the tags typed into its tag editor's unsubmitted input: each tag typed.
    pub fn commit_tags(&mut self) -> Vec<String> {
        self.tags.commit_draft()
    }

    /// The tags chosen.
    #[must_use]
    pub fn labels(&self) -> Vec<String> {
        self.tags.tags().to_vec()
    }

    /// The console log lines attached.
    #[must_use]
    pub fn attached_logs(&self) -> Vec<String> {
        self.attached_logs.clone()
    }

    /// Whether the owner asked for a screenshot.
    #[must_use]
    pub const fn include_screenshot(&self) -> bool {
        self.include_screenshot
    }

    /// Attaches the console log `line`, or detaches it when it is attached.
    pub fn toggle_log(&mut self, line: String) {
        match self.attached_logs.iter().position(|attached| *attached == line) {
            Some(at) => {
                self.attached_logs.remove(at);
            }
            None => self.attached_logs.push(line),
        }
    }

    /// Drafts a `[Bug]` ticket from `entry`: attached, tagged first as a bug, and described by it unless the owner
    /// wrote something already, with no screenshot.
    pub fn draft_from(&mut self, entry: &LogEntry) {
        let line = entry.formatted();
        if !self.attached_logs.contains(&line) {
            self.attached_logs.push(line);
        }
        if !self.tags.contains(BUG_TAG) {
            let tags: Vec<String> = iter::once(String::from(BUG_TAG)).chain(self.labels()).collect();
            self.tags.set_tags(tags);
        }
        if self.body.trim().is_empty() {
            self.body = format!("Console error in {}: {}", entry.actor, entry.text);
        }
        self.include_screenshot = false;
    }

    /// The ticket's text: what the owner wrote, then the note of each of `noted`, the swatches that want one.
    #[must_use]
    pub fn body(&self, noted: &[u8]) -> Str {
        let main = self.body.trim();
        let noted = noted.iter().filter_map(|&idx| {
            let note = self.color_notes.get(usize::from(idx))?.trim();
            (!note.is_empty()).then(|| format!("[{}] {note}", SWATCH_NAMES[usize::from(idx)]))
        });

        Str::from_owned(
            iter::once(main.to_owned()).filter(|main| !main.is_empty()).chain(noted).collect::<Vec<_>>().join("\n"),
        )
    }

    /// Starts afresh, as a ticket is filed, keeping its tags and whether a screenshot goes with the next one.
    pub fn reset(&mut self) {
        self.body.clear();
        for note in &mut self.color_notes {
            note.clear();
        }
        self.attached_logs.clear();
    }

    /// Whether any console log is attached.
    #[must_use]
    pub const fn has_attached_logs(&self) -> bool {
        !self.attached_logs.is_empty()
    }

    /// The note of each of `noted`.
    fn color_notes(&self, noted: Vec<u8>) -> Vec<ColorNoteItem> {
        noted
            .into_iter()
            .map(|idx| {
                let at = usize::from(idx);
                ColorNoteItem {
                    idx,
                    name: String::from(SWATCH_NAMES[at]),
                    colour: SWATCHES[at],
                    text: self.color_notes.get(at).cloned().unwrap_or_default(),
                }
            })
            .collect()
    }

    fn attached_logs_summary(&self) -> String {
        let first = self.attached_logs.first().map_or("", String::as_str);
        match self.attached_logs.len() {
            0 | 1 => format!("Attached log: {first}"),
            count => format!("Attached logs ({count}): {first}"),
        }
    }

    /// The label of the button that shows the `Logs` tab, counting those attached, or else the `logs` listed.
    fn logs_label(&self, logs: usize) -> String {
        let attached = self.attached_logs.len();
        if attached > 0 {
            format!("Logs ({attached} pinned)")
        } else if logs > 0 {
            format!("+ Logs ({logs})")
        } else {
            String::from("+ Logs")
        }
    }

    /// The tone of the button that shows the `Logs` tab: marked while any is attached, muted while none is listed.
    fn logs_tone(&self, logs: usize) -> Tone {
        if self.has_attached_logs() {
            Tone::Mark
        } else if logs > 0 {
            Tone::Neutral
        } else {
            Tone::Muted
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Composer;
    use crate::tickets::logs::LogEntry;

    fn entry() -> LogEntry {
        LogEntry { is_error: true, actor: String::from("overlay:0"), text: String::from("boom") }
    }

    #[test]
    fn colour_notes_join_the_body_in_the_painted_order() {
        // Catches empty notes added, notes out of the painted order, or notes added for no colour.
        let mut composer = Composer::default();
        composer.type_body(String::from(" Broken layout "));
        composer.edit_color_note(3, String::from("this box"));
        composer.edit_color_note(0, String::from("  "));
        composer.edit_color_note(1, String::from("that arrow"));

        assert_eq!(composer.body(&[]), "Broken layout");
        assert_eq!(composer.body(&[3, 0, 1]), "Broken layout\n[Cyan] this box\n[Amber] that arrow");
    }

    #[test]
    fn drafting_from_a_log_attaches_it_once_and_tags_it_first_as_a_bug() {
        // Catches a log attached twice, a second `Bug` tag, or the owner's own text overwritten.
        let mut composer = Composer::default();
        composer.tags.set_tags([String::from("UI")]);
        composer.type_body(String::from("mine"));
        composer.draft_from(&entry());
        composer.draft_from(&entry());

        assert_eq!(composer.attached_logs(), [entry().formatted()]);
        assert_eq!(composer.labels(), ["Bug", "UI"]);
        assert_eq!(composer.body(&[]), "mine");
        assert!(!composer.include_screenshot());
    }

    #[test]
    fn toggling_a_log_attaches_then_detaches_it() {
        // Catches a toggle that attaches a line twice rather than detaching it.
        let mut composer = Composer::default();
        composer.toggle_log(entry().formatted());
        composer.toggle_log(entry().formatted());

        assert!(!composer.has_attached_logs());
    }
}
