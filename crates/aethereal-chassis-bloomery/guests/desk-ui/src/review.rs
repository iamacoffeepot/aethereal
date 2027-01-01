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

impl DiffLine {
    /// How it is shown.
    #[must_use]
    pub const fn kind(self) -> DiffLineKind {
        match self {
            Self::Header | Self::Hunk { .. } => DiffLineKind::Hunk,
            Self::Added => DiffLineKind::Added,
            Self::Removed => DiffLineKind::Removed,
            Self::Context => DiffLineKind::Context,
        }
    }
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

/// Which line of its file a line of a diff is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffPlace {
    /// The line of this number in the file as the change leaves it.
    Kept(u32),
    /// A line the change removed: the line `was` of the file before it, where the line `now` stands after it.
    Gone { was: u32, now: u32 },
    /// None: a header, a note, or a line of a diff that has no hunk headers to count from.
    Nowhere,
}

impl DiffPlace {
    /// The number to show beside the line: a removed one's from before the change.
    #[must_use]
    pub const fn shown(self) -> Option<u32> {
        match self {
            Self::Kept(line) | Self::Gone { was: line, .. } => Some(line),
            Self::Nowhere => None,
        }
    }

    /// The line to point at in the file as the change leaves it: a removed one's is the one that now stands there.
    #[must_use]
    pub fn standing(self) -> Option<u32> {
        match self {
            Self::Kept(line) | Self::Gone { now: line, .. } => Some(line.max(1)),
            Self::Nowhere => None,
        }
    }
}

/// Reads the lines of a unified diff in order, as [`DiffReader`] does, each with its place in the file, counted on from
/// its hunk's header.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlacedDiffReader {
    reader: DiffReader,
    next: NextLines,
}

/// The lines a hunk comes to next.
#[derive(Debug, Clone, Copy, Default)]
enum NextLines {
    /// No hunk has begun.
    #[default]
    Unknown,
    /// The line `old` of the file before the change, and `new` after it.
    At { old: u32, new: u32 },
}

impl PlacedDiffReader {
    /// What `line`, the one after the last read, is, and where it stands.
    pub fn read(&mut self, line: &str) -> (DiffLine, DiffPlace) {
        let read = self.reader.read(line);
        match read {
            DiffLine::Header => self.next = NextLines::Unknown,
            DiffLine::Hunk { old_start, new_start } => self.next = NextLines::At { old: old_start, new: new_start },
            DiffLine::Added | DiffLine::Removed | DiffLine::Context => return (read, self.place(read, line)),
        }

        (read, DiffPlace::Nowhere)
    }

    /// Where `line`, read as `read`, stands, counting on past it.
    fn place(&mut self, read: DiffLine, line: &str) -> DiffPlace {
        let NextLines::At { old, new } = &mut self.next else {
            return DiffPlace::Nowhere;
        };
        // A line on both sides is written with a space before it, or empty once that is trimmed; any other is a note.
        let noted = read == DiffLine::Context && !(line.is_empty() || line.starts_with(' '));
        if noted {
            return DiffPlace::Nowhere;
        }

        let place = match read {
            DiffLine::Removed => DiffPlace::Gone { was: *old, now: *new },
            _ => DiffPlace::Kept(*new),
        };
        if read != DiffLine::Added {
            *old = old.saturating_add(1);
        }
        if read != DiffLine::Removed {
            *new = new.saturating_add(1);
        }

        place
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
    use super::{DiffLine, DiffPlace, DiffReader, PlacedDiffReader, count_changes};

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

    #[test]
    fn each_line_is_placed_by_its_hunk_and_a_removed_one_where_the_next_line_now_stands() {
        // Catches a line numbered by its row in the diff, one counted on from the hunk before its own, and a note that
        // no side has, as of a file's missing last line break, counted as a line of it.
        let lines = [
            "diff --git a/a.rs b/a.rs",
            "@@ -200,3 +200,4 @@",
            " same",
            "-old",
            "+new",
            "+more",
            " same",
            "\\ No newline at end of file",
            "@@ -310 +311 @@",
            "-last",
            "+end",
        ];
        let mut reader = PlacedDiffReader::default();
        let places: Vec<DiffPlace> = lines.iter().map(|line| reader.read(line).1).collect();

        let (kept, nowhere) = (DiffPlace::Kept, DiffPlace::Nowhere);
        let gone = |was, now| DiffPlace::Gone { was, now };
        let first = [nowhere, nowhere, kept(200), gone(201, 201), kept(201), kept(202), kept(203), nowhere];
        assert_eq!(places, [first.as_slice(), &[nowhere, gone(310, 311), kept(311)]].concat());
    }
}
