//! Unified diffs read a line at a time: what each line is, for the surfaces that show a patch and those that count one.

/// Semantic kind of one unified diff line shown for review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
    Hunk,
}

/// What a line of a unified diff is, as [`DiffReader`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLine {
    /// A line of a file's header, `diff --git`, `index`, a file mode, `---`, or `+++`: no line of the file.
    Header,
    /// The header of a hunk, `@@ -old_start,n +new_start,m @@`: the first line it shows of each side.
    Hunk { old_start: u32, new_start: u32 },
    /// A line the change adds.
    Added,
    /// A line the change removes.
    Removed,
    /// A line on both sides, or a note beside them.
    Context,
}

/// How a line of a file's header starts.
const HEADERS: [&str; 6] = ["diff --git ", "index ", "new file mode", "deleted file mode", "--- ", "+++ "];

/// Reads the lines of a unified diff in order, by how many lines of each side the hunk it is in still has.
///
/// A removed line is written with a `-` before it, so one that itself begins with `-- `, a comment in SQL, Lua, or
/// Haskell, looks like the `--- ` of a file's header, and an added one that begins with `++ ` like its `+++ `. Only the
/// counts in the hunk's own header tell them apart, so a line is a file's header only once those are spent.
#[derive(Debug, Clone, Copy, Default)]
pub struct DiffReader {
    old_left: u32,
    new_left: u32,
}

impl DiffReader {
    /// What `line`, the one after the last read, is.
    ///
    /// A hunk cut short of its counts, as a diff cut to fit is, ends at the first line that starts as no line in a hunk
    /// does. A changed line outside any hunk, as a diff with no hunk headers has, is read as one unless it looks like a
    /// header.
    pub fn read(&mut self, line: &str) -> DiffLine {
        if let Some(hunk) = HunkHeader::read(line) {
            (self.old_left, self.new_left) = (hunk.old_count, hunk.new_count);
            return DiffLine::Hunk { old_start: hunk.old_start, new_start: hunk.new_start };
        }
        match line.as_bytes().first() {
            Some(b'-') if self.old_left > 0 => {
                self.old_left -= 1;
                DiffLine::Removed
            }
            Some(b'+') if self.new_left > 0 => {
                self.new_left -= 1;
                DiffLine::Added
            }
            Some(b' ') | None => {
                self.old_left = self.old_left.saturating_sub(1);
                self.new_left = self.new_left.saturating_sub(1);
                DiffLine::Context
            }
            // `\ No newline at end of file`, which is on neither side.
            Some(b'\\') => DiffLine::Context,
            _ => {
                let is_header = HEADERS.iter().any(|header| line.starts_with(header));
                if is_header {
                    *self = Self::default();
                    return DiffLine::Header;
                }
                outside(line)
            }
        }
    }
}

/// What `line` is outside any hunk, when it is no header.
fn outside(line: &str) -> DiffLine {
    match line.as_bytes().first() {
        Some(b'+') => DiffLine::Added,
        Some(b'-') => DiffLine::Removed,
        _ => DiffLine::Context,
    }
}

/// How many lines the unified diff `lines` adds, and how many it removes.
#[must_use]
pub fn count_changes<'a>(lines: impl IntoIterator<Item = &'a str>) -> (usize, usize) {
    let mut reader = DiffReader::default();
    let (mut added, mut removed) = (0, 0);
    for line in lines {
        match reader.read(line) {
            DiffLine::Added => added += 1,
            DiffLine::Removed => removed += 1,
            DiffLine::Header | DiffLine::Hunk { .. } | DiffLine::Context => {}
        }
    }

    (added, removed)
}

/// A hunk's header: the first line it shows of each side, and how many.
struct HunkHeader {
    old_start: u32,
    old_count: u32,
    new_start: u32,
    new_count: u32,
}

impl HunkHeader {
    /// `line` as `@@ -start,count +start,count @@`, whatever follows it, if it is one.
    fn read(line: &str) -> Option<Self> {
        let (old, after) = line.strip_prefix("@@ -")?.split_once(" +")?;
        let (new, _) = after.split_once(" @@")?;
        let (old_start, old_count) = side(old)?;
        let (new_start, new_count) = side(new)?;

        Some(Self { old_start, old_count, new_start, new_count })
    }
}

/// One side of a hunk's header, `start,count`, or `start` alone for one line.
fn side(written: &str) -> Option<(u32, u32)> {
    let (start, count) = written.split_once(',').unwrap_or((written, "1"));

    Some((start.parse().ok()?, count.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::{DiffLine, DiffReader, count_changes};

    /// What each of `lines` is, read in order.
    fn read(lines: &[&str]) -> Vec<DiffLine> {
        let mut reader = DiffReader::default();

        lines.iter().map(|line| reader.read(line)).collect()
    }

    #[test]
    fn a_changed_line_that_looks_like_a_file_s_header_is_a_change_within_its_hunk_and_a_header_after_it() {
        // Catches a removed `-- ` comment or an added `++ ` line taken for a header and hidden from who approves the
        // patch; and the next file's own headers, with no `diff --git` before them, taken for changes.
        let lines = [
            "--- a/q.sql",
            "+++ b/q.sql",
            "@@ -1,3 +1,3 @@",
            " select 1;",
            "--- only admins",
            "+++ x",
            "",
            "--- a/r.sql",
            "+++ b/r.sql",
            "@@ -4 +4 @@",
            "--- one",
            "+++ two",
        ];

        let (header, context) = (DiffLine::Header, DiffLine::Context);
        let (removed, added) = (DiffLine::Removed, DiffLine::Added);
        let hunk = |start| DiffLine::Hunk { old_start: start, new_start: start };
        let expected =
            [header, header, hunk(1), context, removed, added, context, header, header, hunk(4), removed, added];
        assert_eq!(read(&lines), expected);
        assert_eq!(count_changes(lines), (2, 2));
    }

    #[test]
    fn a_hunk_cut_short_ends_at_the_next_file() {
        // Catches the counts of a hunk cut to fit carried into the file after it, whose headers are then changes.
        let lines = ["@@ -1,9 +1,9 @@", "-a", "diff --git a/b.rs b/b.rs", "--- a/b.rs", "+++ b/b.rs"];

        assert_eq!(count_changes(lines), (0, 1));
    }
}
