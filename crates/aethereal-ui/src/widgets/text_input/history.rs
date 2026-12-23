//! Bounded, coalescing undo/redo history for [`super::TextInput`].

use crate::edit::Edit;
use aethereal_data::Plain;

/// Maximum undo or redo snapshots kept per [`super::TextInput`] so long editing sessions stay memory-bounded.
pub const MAX_HISTORY_ENTRIES: usize = 128;

/// One reversible text-input snapshot: its text and caret/selection byte offsets.
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
pub struct Snapshot {
    pub text: String,
    pub caret: u32,
    pub anchor: u32,
}

impl Snapshot {
    /// Captures `edit`'s text, caret, and selection anchor.
    #[must_use]
    pub fn of(edit: &Edit) -> Self {
        Self { text: edit.text.clone(), caret: super::kept(edit.caret), anchor: super::kept(edit.anchor) }
    }

    /// Reconstructs an [`Edit`] at this snapshot's text, caret, and selection anchor.
    #[must_use]
    pub fn into_edit(self) -> Edit {
        Edit::new(&self.text, super::offset(self.caret), super::offset(self.anchor))
    }
}

/// Which kind of contiguous edit is currently coalescing into one undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
pub enum EditGroup {
    /// The next edit always records a fresh undo snapshot.
    #[default]
    None,
    /// Contiguous single-character typing of non-whitespace without replacing a selection.
    Insert,
    /// Contiguous single-character backspace or delete without an active selection.
    Delete,
}

/// Classification of one edit mutation for undo coalescing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// A single non-whitespace character typed with no selection active.
    InsertWordChar,
    /// Whitespace typed with no selection active; attaches to the current word run and closes it.
    InsertSeparator,
    /// A single-character backspace or forward-delete with no selection active.
    DeleteChar,
    /// A multi-character paste, IME commit, line break, word delete, cut, or selection replacement.
    Atomic,
}

/// Bounded undo and redo stacks kept inside [`super::Editing`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
pub struct History {
    pub undo: Vec<Snapshot>,
    pub redo: Vec<Snapshot>,
    pub group: EditGroup,
}

impl History {
    /// Clears all undo/redo entries and closes any open coalescing group.
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.group = EditGroup::None;
    }

    /// Closes any open coalescing group so the next edit begins a new undo step.
    pub fn seal(&mut self) {
        self.group = EditGroup::None;
    }

    /// Records the pre-edit snapshot `before` when an edit actually changed the text.
    pub fn record(&mut self, before: Snapshot, after_text: &str, kind: EditKind) {
        if before.text == after_text {
            return;
        }
        self.redo.clear();
        match kind {
            EditKind::InsertWordChar => {
                if self.group != EditGroup::Insert {
                    push_bounded(&mut self.undo, before);
                    self.group = EditGroup::Insert;
                }
            }
            EditKind::InsertSeparator => {
                if self.group != EditGroup::Insert {
                    push_bounded(&mut self.undo, before);
                }
                self.group = EditGroup::None;
            }
            EditKind::DeleteChar => {
                if self.group != EditGroup::Delete {
                    push_bounded(&mut self.undo, before);
                    self.group = EditGroup::Delete;
                }
            }
            EditKind::Atomic => {
                push_bounded(&mut self.undo, before);
                self.group = EditGroup::None;
            }
        }
    }

    /// Steps backward one snapshot, pushing `current` onto the redo stack.
    #[must_use]
    pub fn undo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let previous = self.undo.pop()?;
        push_bounded(&mut self.redo, current);
        self.group = EditGroup::None;
        Some(previous)
    }

    /// Steps forward one snapshot, pushing `current` onto the undo stack.
    #[must_use]
    pub fn redo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let next = self.redo.pop()?;
        push_bounded(&mut self.undo, current);
        self.group = EditGroup::None;
        Some(next)
    }
}

/// Classifies a `typed(text)` edit for undo coalescing.
#[must_use]
pub fn classify_typed(text: &str, had_selection: bool) -> EditKind {
    if had_selection {
        return EditKind::Atomic;
    }
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return EditKind::Atomic;
    };
    if chars.next().is_some() || matches!(first, '\n' | '\r') {
        return EditKind::Atomic;
    }
    if first.is_whitespace() {
        EditKind::InsertSeparator
    } else {
        EditKind::InsertWordChar
    }
}

/// Pushes `snapshot` onto `stack`, evicting the oldest entry past [`MAX_HISTORY_ENTRIES`].
fn push_bounded(stack: &mut Vec<Snapshot>, snapshot: Snapshot) {
    if stack.len() >= MAX_HISTORY_ENTRIES {
        let excess = stack.len() + 1 - MAX_HISTORY_ENTRIES;
        stack.drain(..excess);
    }
    stack.push(snapshot);
}
