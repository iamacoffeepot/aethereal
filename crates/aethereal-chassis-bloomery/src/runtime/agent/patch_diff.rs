//! [`ShownDiff`]: a patch's diff as who reviews it is shown it, in which every file says what is not shown of it.

use aethereal_bloomery_tree::programs::{ChangeStatus, DiffFile, EntryKind};
use aethereal_data::{Str, text};

/// Most lines of hunks carried on a registered patch.
const MOST_DISPLAY_LINES: usize = 600;

/// A patch's diff as its reviewer is shown it, with the counts of the whole of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShownDiff {
    /// The lines a registered patch carries, at most [`MOST_DISPLAY_LINES`] of them from hunks.
    pub lines: Vec<Str>,
    /// Every line the diff was made with, for the patch's blob.
    pub text: Str,
    /// How many files the patch changes.
    pub files: u32,
    /// How many of them `lines` does not show in full.
    pub cut_files: u32,
    /// How many lines the patch adds, shown or not.
    pub added_lines: u32,
    /// How many lines the patch removes, shown or not.
    pub removed_lines: u32,
}

impl ShownDiff {
    /// What is shown of the changed `files`.
    pub fn of(files: &[DiffFile]) -> Self {
        let mut shown = Self::default();
        let mut text = String::new();
        let mut lines_left = MOST_DISPLAY_LINES;
        for file in files.iter().filter(|file| file.kind != EntryKind::Directory) {
            shown.files = shown.files.saturating_add(1);
            shown.added_lines = shown.added_lines.saturating_add(file.added_lines);
            shown.removed_lines = shown.removed_lines.saturating_add(file.removed_lines);

            for line in ShownFile::of(file, usize::MAX).lines {
                text.push_str(line.as_str());
                text.push('\n');
            }

            let displayed = ShownFile::of(file, lines_left);
            lines_left = lines_left.saturating_sub(displayed.hunk_lines);
            shown.cut_files = shown.cut_files.saturating_add(u32::from(displayed.is_cut));
            shown.lines.extend(displayed.lines);
        }
        shown.text = Str::from_owned(text);

        shown
    }

    /// The patch's size in words, and how many of its files are not shown in full.
    pub fn summary(&self) -> Str {
        let Self { added_lines, removed_lines, cut_files, .. } = self;
        let counts = text!("{} changed (+{added_lines}/-{removed_lines})", self.files_touched());
        if *cut_files == 0 {
            return counts;
        }

        text!("{counts}, {cut_files} not shown in full")
    }

    /// How many files the patch changes, in words.
    pub fn files_touched(&self) -> Str {
        match self.files {
            1 => text!("1 file"),
            files => text!("{files} files"),
        }
    }
}

/// What is shown of one changed file: its header, its hunks, and a line in the place of what is not shown.
struct ShownFile {
    lines: Vec<Str>,
    hunk_lines: usize,
    is_cut: bool,
}

impl ShownFile {
    /// `file` with at most `most_lines` lines of its hunks.
    fn of(file: &DiffFile, most_lines: usize) -> Self {
        let path = &file.path;
        let hunks = file.patch.as_ref().map_or("", Str::as_str);
        let shown: Vec<Str> = hunks.lines().take(most_lines).map(Str::copy_str).collect();
        let hunk_lines = shown.len();
        let changes_shown = shown.iter().filter(|line| line.starts_with(['+', '-'])).count();
        let changes_shown = u32::try_from(changes_shown).unwrap_or(u32::MAX);
        let changes = file.added_lines.saturating_add(file.removed_lines);
        let is_cut = changes_shown < changes;

        let mut lines = vec![text!("diff --git a/{path} b/{path}")];
        lines.extend(shown);
        // Written as the header of a hunk of no lines, which every reader of a diff shows and counts as no change.
        lines.extend(note(file, changes_shown, changes).map(|note| text!("@@ -0,0 +0,0 @@ {note}")));

        Self { lines, hunk_lines, is_cut }
    }
}

/// What the lines shown of `file`, which hold `shown` of its `changes` changed lines, do not say of it.
fn note(file: &DiffFile, shown: u32, changes: u32) -> Option<Str> {
    if file.binary {
        return Some(text!("binary or oversized file changed"));
    }
    if shown == 0 && changes > 0 {
        return Some(text!("not shown, as the patch is too long: {changes} changed lines"));
    }
    if shown < changes {
        return Some(text!("cut, as the patch is too long: {} of {changes} changed lines not shown", changes - shown));
    }

    let status = match file.status {
        ChangeStatus::Added => "added",
        ChangeStatus::Modified => "changed",
        ChangeStatus::Removed => "removed",
    };
    match &file.kind {
        EntryKind::Symlink { target } => Some(text!("symlink to `{target}` {status}")),
        EntryKind::Link { head, .. } => Some(text!("link to `{head}` {status}")),
        EntryKind::File | EntryKind::Executable if changes == 0 => Some(text!("{status} with no line changed")),
        EntryKind::File | EntryKind::Executable | EntryKind::Directory => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{MOST_DISPLAY_LINES, ShownDiff};
    use aethereal_bloomery_tree::TreePath;
    use aethereal_bloomery_tree::programs::{ChangeStatus, DiffFile, EntryKind};
    use aethereal_data::{Str, text};

    /// A file the patch adds, of `added` lines, `shown` of them in the diff that was made.
    fn added(path: &str, added: usize, shown: usize) -> DiffFile {
        let hunk: String = (0..shown).map(|line| format!("+line {line}\n")).collect();
        let patch = (shown > 0).then(|| text!("@@ -0,0 +1,{added} @@\n{hunk}"));

        DiffFile {
            path: TreePath::parse(path).unwrap_or_else(|error| panic!("{path} is a path: {error:?}")),
            status: ChangeStatus::Added,
            kind: EntryKind::File,
            added_lines: u32::try_from(added).unwrap_or(u32::MAX),
            removed_lines: 0,
            binary: false,
            patch,
        }
    }

    #[test]
    fn a_file_cut_or_left_out_says_so_in_its_place() {
        // Catches a file past what a review holds shown as a bare header, which reads as one with nothing changed, in
        // the lines a queued patch carries and in the patch's blob; and a file shown whole told as cut.
        let long = MOST_DISPLAY_LINES;
        let shown = ShownDiff::of(&[added("a.rs", 2, 2), added("b.rs", long, long), added("c.rs", 9, 0)]);

        let text: Vec<&str> = shown.text.lines().collect();
        let not_shown = "@@ -0,0 +0,0 @@ not shown, as the patch is too long: 9 changed lines";
        assert_eq!(
            text[..5],
            ["diff --git a/a.rs b/a.rs", "@@ -0,0 +1,2 @@", "+line 0", "+line 1", "diff --git a/b.rs b/b.rs"]
        );
        assert_eq!(text[text.len() - 3..], ["+line 599", "diff --git a/c.rs b/c.rs", not_shown]);

        let last: Vec<&str> = shown.lines[shown.lines.len() - 4..].iter().map(Str::as_str).collect();
        // The three lines of `a.rs`'s hunk and the header of `b.rs`'s leave four of its lines without a place.
        let cut = "@@ -0,0 +0,0 @@ cut, as the patch is too long: 4 of 600 changed lines not shown";
        assert_eq!(last, ["+line 595", cut, "diff --git a/c.rs b/c.rs", not_shown]);
        assert_eq!(shown.summary().as_str(), "3 files changed (+611/-0), 2 not shown in full");
    }
}
