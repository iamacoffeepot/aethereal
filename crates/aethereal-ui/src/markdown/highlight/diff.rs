//! A diff, line by line: its file and hunk headers, its added and removed lines, and its context.

use super::{Piece, Role, line_end};

/// How a header line of a diff starts: a file's (`diff`, `index`, `---`, `+++`) or a hunk's (`@@`).
const HEADERS: [&str; 5] = ["diff ", "index ", "--- ", "+++ ", "@@"];

/// The line of `code` starting at `at`, with its line break, and what it is.
pub(super) fn line(code: &str, at: usize) -> (usize, Piece) {
    let bytes = code.as_bytes();
    let end = (line_end(bytes, at) + 1).min(bytes.len());
    let line = bytes.get(at..end).unwrap_or_default();
    let header = HEADERS.iter().any(|header| line.starts_with(header.as_bytes()));
    let role = match line.first() {
        _ if header => Role::Heading,
        Some(b'+') => Role::Added,
        Some(b'-') => Role::Removed,
        Some(b'\\') => Role::Comment,
        Some(_) | None => Role::Plain,
    };

    (end, Piece::Token(role))
}
