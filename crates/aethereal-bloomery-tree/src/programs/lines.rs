//! Line slicing, numbering, and line-range editing over UTF-8 file text.

use super::edit::{TextEdit, replaced};
use super::fault;
use crate::TreePath;
use aethereal_bloomery_program::FaultError;
use aethereal_data::{Str, text};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::iter;

/// Byte boundaries of one 1-indexed line in a UTF-8 buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LineSpan {
    /// 1-indexed line number.
    pub number: u32,
    /// Byte offset where this line starts.
    pub start_byte: usize,
    /// Byte offset just before this line's trailing `\n` or `\r\n` (or EOF).
    pub content_end_byte: usize,
    /// Byte offset immediately after this line's trailing `\n` (or EOF).
    pub end_byte: usize,
}

impl LineSpan {
    /// The line text without its trailing line ending.
    #[must_use]
    pub(super) fn text(self, source: &str) -> &str {
        &source[self.start_byte..self.content_end_byte]
    }

    /// Whether this line ends with a newline byte in `source`.
    #[must_use]
    pub(super) const fn has_newline(self) -> bool {
        self.end_byte > self.content_end_byte
    }
}

/// The line-numbered slice produced for [`ReadFile`](super::ReadFile).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NumberedSlice {
    /// Formatted `"{line} | {text}"` lines joined by `\n`.
    pub content: Str,
    /// First returned 1-indexed line, or `0` when empty.
    pub start_line: u32,
    /// Last returned 1-indexed line, or `0` when empty.
    pub end_line: u32,
    /// Total lines in the file.
    pub total_lines: u32,
    /// Whether the returned slice was cut short by the line or byte budget.
    pub truncated: bool,
}

/// Splits `text` into 1-indexed [`LineSpan`]s.
///
/// An empty string has 0 lines; `"a"` and `"a\n"` each have 1 line; `"a\nb"` has 2 lines.
#[must_use]
pub(super) fn line_spans(text: &str) -> Vec<LineSpan> {
    if text.is_empty() {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0;
    let mut number = 1u32;

    while start < bytes.len() {
        let mut cursor = start;
        while cursor < bytes.len() && bytes[cursor] != b'\n' {
            cursor += 1;
        }
        let content_end = if cursor > start && bytes[cursor - 1] == b'\r' {
            cursor - 1
        } else {
            cursor
        };
        let end = if cursor < bytes.len() {
            cursor + 1
        } else {
            cursor
        };
        spans.push(LineSpan { number, start_byte: start, content_end_byte: content_end, end_byte: end });
        start = end;
        number = number.saturating_add(1);
    }

    spans
}

/// How many lines `text` contains.
#[must_use]
pub(super) fn count_lines(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let bytes = text.as_bytes();
    let newlines = bytes.iter().fold(0usize, |count, &byte| count + usize::from(byte == b'\n'));
    let lines = if bytes.last() == Some(&b'\n') {
        newlines
    } else {
        newlines + 1
    };

    u32::try_from(lines).unwrap_or(u32::MAX)
}

/// Zero-allocation iterator over 1-indexed `(line_number, line_without_eol)` pairs in `source`.
pub(super) fn iter_lines(source: &str) -> impl Iterator<Item = (u32, &str)> {
    let bytes = source.as_bytes();
    let mut start = 0usize;
    let mut number = 1u32;

    iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        let rest = &bytes[start..];
        let rel = rest.iter().position(|&byte| byte == b'\n');
        let line_end = rel.map_or(bytes.len(), |offset| start + offset);
        let content_end = if line_end > start && bytes[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        let line_no = number;
        let body = &source[start..content_end];
        start = rel.map_or(bytes.len(), |offset| start + offset + 1);
        number = number.saturating_add(1);
        Some((line_no, body))
    })
}

/// Formats a bounded 1-indexed slice of `source` with `"{line} | {text}"` prefixes in one pass and one output buffer.
pub(super) fn format_numbered_slice(
    source: &str,
    start_line: u32,
    end_line: Option<u32>,
    max_bytes: usize,
    max_lines: u32,
) -> Result<NumberedSlice, FaultError> {
    if start_line == 0 {
        return Err(FaultError::new(text!("start_line must be at least 1")));
    }
    if let Some(end) = end_line
        && end < start_line
    {
        return Err(FaultError::new(text!("end_line ({end}) is before start_line ({start_line})")));
    }
    if source.is_empty() {
        return Ok(NumberedSlice {
            content: Str::default(),
            start_line: 0,
            end_line: 0,
            total_lines: 0,
            truncated: false,
        });
    }

    let line_capped_end = end_line.map_or_else(
        || start_line.saturating_add(max_lines.saturating_sub(1)),
        |end| start_line.saturating_add(max_lines.saturating_sub(1)).min(end),
    );
    let estimated_capacity =
        max_bytes.min(source.len().saturating_add(usize::try_from(max_lines).unwrap_or(400).saturating_mul(8)));
    let mut out = String::with_capacity(estimated_capacity);
    let mut actual_end = 0u32;
    let mut byte_truncated = false;
    let mut total_lines = 0u32;

    for (line_no, body) in iter_lines(source) {
        total_lines = line_no;
        if line_no < start_line || line_no > line_capped_end || byte_truncated {
            continue;
        }
        let before_len = out.len();
        if !out.is_empty() {
            out.push('\n');
        }
        let _ = write!(out, "{line_no} | {body}");

        if out.len() > max_bytes {
            if actual_end > 0 {
                out.truncate(before_len);
            } else {
                // Even the very first line exceeds the byte cap: keep a UTF-8 prefix so we never return empty.
                let cut = out.floor_char_boundary(max_bytes);
                out.truncate(cut);
                actual_end = line_no;
            }
            byte_truncated = true;
            continue;
        }
        actual_end = line_no;
    }

    if start_line > total_lines {
        return Ok(NumberedSlice {
            content: Str::default(),
            start_line: 0,
            end_line: 0,
            total_lines,
            truncated: false,
        });
    }

    let requested_end = end_line.map_or(total_lines, |end| end.min(total_lines));
    let truncated = byte_truncated || actual_end < requested_end || (end_line.is_none() && actual_end < total_lines);

    Ok(NumberedSlice { content: Str::from_owned(out), start_line, end_line: actual_end, total_lines, truncated })
}

/// Replaces lines `start_line..=end_line` (1-indexed inclusive) in `source` with `replacement`.
///
/// When `end_line + 1 == start_line`, inserts `replacement` before `start_line` (`start_line == 1, end_line == 0`
/// prepends; `start_line == total_lines + 1, end_line == total_lines` appends).
pub(super) fn replace_lines(
    path: &TreePath,
    source: &str,
    start_line: u32,
    end_line: u32,
    replacement: &str,
) -> Result<String, FaultError> {
    if start_line == 0 {
        return Err(FaultError::new(text!("start_line must be at least 1")));
    }
    let spans = line_spans(source);
    let total_lines = u32::try_from(spans.len()).unwrap_or(u32::MAX);

    let is_insert = end_line.checked_add(1) == Some(start_line);
    if is_insert {
        if start_line > total_lines.saturating_add(1) {
            return Err(fault(format_args!("{path} has {total_lines} lines: cannot insert before line {start_line}")));
        }
        if replacement.is_empty() {
            return Ok(String::from(source));
        }
        let insert_at = if start_line > total_lines {
            source.len()
        } else {
            spans[usize::try_from(start_line - 1).unwrap_or(usize::MAX)].start_byte
        };
        let needs_leading_newline = insert_at > 0 && source.as_bytes()[insert_at - 1] != b'\n';
        let needs_trailing_newline = insert_at < source.len() && !replacement.ends_with('\n');
        let keep_eof_newline = insert_at == source.len() && source.ends_with('\n') && !replacement.ends_with('\n');

        let mut out = String::with_capacity(source.len() + replacement.len() + 2);
        out.push_str(&source[..insert_at]);
        if needs_leading_newline {
            out.push('\n');
        }
        out.push_str(replacement);
        if needs_trailing_newline || keep_eof_newline {
            out.push('\n');
        }
        out.push_str(&source[insert_at..]);
        return Ok(out);
    }

    if end_line < start_line {
        return Err(fault(format_args!(
            "end_line ({end_line}) is before start_line ({start_line}); use end_line = start_line - 1 to insert"
        )));
    }
    if end_line > total_lines {
        return Err(fault(format_args!(
            "{path} has {total_lines} lines: cannot replace lines {start_line}..={end_line}"
        )));
    }

    let first = spans[usize::try_from(start_line - 1).unwrap_or(usize::MAX)];
    let last = spans[usize::try_from(end_line - 1).unwrap_or(usize::MAX)];
    let start_byte = first.start_byte;
    let end_byte = last.end_byte;
    let had_newline = last.has_newline();
    let has_following = end_byte < source.len();

    let mut out = String::with_capacity(source.len().saturating_sub(end_byte - start_byte) + replacement.len() + 1);
    out.push_str(&source[..start_byte]);
    if !replacement.is_empty() {
        out.push_str(replacement);
        if (had_newline || has_following) && !replacement.ends_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(&source[end_byte..]);

    Ok(out)
}

/// Applies a batch of [`TextEdit`]s to `source`.
///
/// All `ReplaceLines` edits are validated as non-overlapping against `source`'s original line numbers and applied
/// bottom-up first; `Replace` edits then run in order.
pub(super) fn apply_batch(path: &TreePath, source: &str, edits: &[TextEdit]) -> Result<String, FaultError> {
    if edits.is_empty() {
        return Err(FaultError::new(text!("batch edit list is empty")));
    }

    let mut line_edits: Vec<(u32, u32, &str)> = Vec::new();
    let mut text_edits: Vec<(&str, &str, bool)> = Vec::new();

    for edit in edits {
        match edit {
            TextEdit::ReplaceLines { start_line, end_line, content } => {
                line_edits.push((*start_line, *end_line, content.as_str()));
            }
            TextEdit::Replace { old, new, replace_all } => {
                text_edits.push((old.as_str(), new.as_str(), *replace_all));
            }
        }
    }

    let total_lines = count_lines(source);
    for &(start_line, end_line, _) in &line_edits {
        if start_line == 0 {
            return Err(FaultError::new(text!("start_line must be at least 1")));
        }
        let is_insert = end_line.checked_add(1) == Some(start_line);
        if is_insert {
            if start_line > total_lines.saturating_add(1) {
                return Err(fault(format_args!(
                    "{path} has {total_lines} lines: cannot insert before line {start_line}"
                )));
            }
        } else if end_line < start_line {
            return Err(fault(format_args!(
                "end_line ({end_line}) is before start_line ({start_line}); use end_line = start_line - 1 to insert"
            )));
        } else if end_line > total_lines {
            return Err(fault(format_args!(
                "{path} has {total_lines} lines: cannot replace lines {start_line}..={end_line}"
            )));
        }
    }

    // Sort ascending to verify no two line edits overlap or collide on the same insertion point.
    line_edits.sort_by_key(|&(start, end, _)| (start, end));
    for pair in line_edits.windows(2) {
        let (s1, e1, _) = pair[0];
        let (s2, e2, _) = pair[1];
        let first_is_insert = e1.checked_add(1) == Some(s1);
        let second_is_insert = e2.checked_add(1) == Some(s2);
        let overlaps = if first_is_insert && second_is_insert {
            s1 == s2
        } else if first_is_insert {
            false
        } else {
            s2 <= e1
        };
        if overlaps {
            return Err(fault(format_args!("overlapping line edits in batch on {path}: {s1}..={e1} and {s2}..={e2}")));
        }
    }

    // Apply bottom-up so earlier edits never shift line numbers of later ones.
    let mut current = String::from(source);
    for &(start_line, end_line, content) in line_edits.iter().rev() {
        current = replace_lines(path, &current, start_line, end_line, content)?;
    }
    for (old, new, replace_all) in text_edits {
        current = replaced(path, &current, old, new, replace_all)?;
    }

    Ok(current)
}
