//! Bounded, coalescing undo/redo history for [`super::TextInput`].

use crate::edit::Edit;
use aethereal_data::Plain;

/// Maximum undo or redo snapshots kept per [`super::TextInput`] so long editing sessions stay memory-bounded.
pub const MAX_HISTORY_ENTRIES: usize = 128;

/// Maximum total serialized-equivalent bytes retained across undo and redo snapshots so [`super::Editing`] stays
/// safely under the per-widget state budget (`MOST_STATE_BYTES = 64 KiB`).
pub const MAX_HISTORY_BYTES: usize = 32 * 1024;

/// Conservative per-snapshot framing overhead in bytes (`caret`, `anchor`, and length prefix).
const SNAPSHOT_OVERHEAD_BYTES: usize = 16;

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
                    push_bounded(&mut self.undo, &mut self.redo, before);
                    self.group = EditGroup::Insert;
                }
            }
            EditKind::InsertSeparator => {
                if self.group != EditGroup::Insert {
                    push_bounded(&mut self.undo, &mut self.redo, before);
                }
                self.group = EditGroup::None;
            }
            EditKind::DeleteChar => {
                if self.group != EditGroup::Delete {
                    push_bounded(&mut self.undo, &mut self.redo, before);
                    self.group = EditGroup::Delete;
                }
            }
            EditKind::Atomic => {
                push_bounded(&mut self.undo, &mut self.redo, before);
                self.group = EditGroup::None;
            }
        }
    }

    /// Steps backward one snapshot, pushing `current` onto the redo stack.
    #[must_use]
    pub fn undo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let previous = self.undo.pop()?;
        push_bounded(&mut self.redo, &mut self.undo, current);
        self.group = EditGroup::None;
        Some(previous)
    }

    /// Steps forward one snapshot, pushing `current` onto the undo stack.
    #[must_use]
    pub fn redo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let next = self.redo.pop()?;
        push_bounded(&mut self.undo, &mut self.redo, current);
        self.group = EditGroup::None;
        Some(next)
    }

    /// Total estimated serialized byte size across both undo and redo stacks.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        stack_bytes(&self.undo).saturating_add(stack_bytes(&self.redo))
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

/// Estimated serialized byte footprint of one [`Snapshot`].
const fn snapshot_bytes(snapshot: &Snapshot) -> usize {
    snapshot.text.len().saturating_add(SNAPSHOT_OVERHEAD_BYTES)
}

/// Sum of estimated serialized byte footprints across all snapshots in `stack`.
fn stack_bytes(stack: &[Snapshot]) -> usize {
    stack.iter().map(snapshot_bytes).fold(0_usize, usize::saturating_add)
}

/// Pushes `snapshot` onto `target`, enforcing both [`MAX_HISTORY_ENTRIES`] and the combined [`MAX_HISTORY_BYTES`]
/// budget across `target` and `other` by evicting oldest snapshots first.
fn push_bounded(target: &mut Vec<Snapshot>, other: &mut Vec<Snapshot>, snapshot: Snapshot) {
    let incoming = snapshot_bytes(&snapshot);
    if incoming > MAX_HISTORY_BYTES {
        target.clear();
        other.clear();
        return;
    }
    if target.len() >= MAX_HISTORY_ENTRIES {
        let excess = target.len() + 1 - MAX_HISTORY_ENTRIES;
        target.drain(..excess);
    }
    let mut total = stack_bytes(target).saturating_add(stack_bytes(other));
    if total.saturating_add(incoming) > MAX_HISTORY_BYTES {
        let mut drop_other = 0_usize;
        while drop_other < other.len() && total.saturating_add(incoming) > MAX_HISTORY_BYTES {
            total = total.saturating_sub(snapshot_bytes(&other[drop_other]));
            drop_other += 1;
        }
        if drop_other > 0 {
            other.drain(..drop_other);
        }
        let mut drop_target = 0_usize;
        while drop_target < target.len() && total.saturating_add(incoming) > MAX_HISTORY_BYTES {
            total = total.saturating_sub(snapshot_bytes(&target[drop_target]));
            drop_target += 1;
        }
        if drop_target > 0 {
            target.drain(..drop_target);
        }
    }
    target.push(snapshot);
}
