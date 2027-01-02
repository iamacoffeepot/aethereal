//! Rust sources read the way the checks need them: comments blanked out of the code, and the text of doc comments,
//! whose examples run as doctests, kept apart.
//!
//! Blanking replaces bytes with spaces rather than removing them, so an offset into the blanked code is an offset into
//! the file and [`RustSource::line_of`] turns a match back into the line a failure names.

use crate::source::literals::{comment_end, literal_end};
use std::fs;
use std::iter;
use std::path::{Path, PathBuf};

/// One `.rs` file, read for scanning.
pub struct RustSource {
    /// The file it was read from, absolute.
    pub path: PathBuf,
    /// The file with every comment byte a space.
    pub code: String,
    /// The file with every byte outside a doc comment's text a space: what a doctest is built from.
    pub docs: String,
}

impl RustSource {
    /// Reads `path`; `None` when it is not UTF-8 text.
    pub fn read(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        Some(Self { path: path.to_path_buf(), code: blank_comments(&text), docs: doc_text(&text) })
    }

    /// The 1-based line holding `offset`.
    pub fn line_of(&self, offset: usize) -> usize {
        let mut end = offset.min(self.code.len());
        while !self.code.is_char_boundary(end) {
            end -= 1;
        }
        self.code[..end].matches('\n').count() + 1
    }
}

/// `text` with every comment byte a space, string and character literals untouched.
fn blank_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if let Some(end) = literal_end(bytes, cursor) {
            cursor = end;
        } else if let Some(end) = comment_end(bytes, cursor) {
            out[cursor..end].iter_mut().filter(|byte| **byte != b'\n').for_each(|byte| *byte = b' ');
            cursor = end;
        } else {
            cursor += 1;
        }
    }

    String::from_utf8(out).unwrap_or_default()
}

/// The text of `text`'s line doc comments (`///` and `//!`), each line's text where it stood and every other byte a
/// space.
fn doc_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let indent = line.len() - line.trim_start().len();
        let body = line.trim_start();
        let documented = body.starts_with("///") || body.starts_with("//!");
        if documented {
            out.extend(iter::repeat_n(' ', indent + 3));
            out.push_str(&body[3..]);
        } else {
            // Byte for byte, so an offset into the doc text is an offset into the file.
            let blank = line.len() - usize::from(line.ends_with('\n'));
            out.extend(iter::repeat_n(' ', blank));
            if line.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

/// The bodies of the string literals in `code`, each with the offset it starts at. A raw string's body is verbatim; an
/// escaped one's is as written.
pub fn string_literals(code: &str) -> Vec<(usize, &str)> {
    let bytes = code.as_bytes();
    let mut literals = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let Some(end) = literal_end(bytes, cursor) else {
            cursor += 1;
            continue;
        };
        if bytes[cursor] != b'\'' {
            literals.extend(body_of(code, cursor, end));
        }
        cursor = end;
    }

    literals
}

/// The body of the string literal from `start` to `end`, raw or not, with the offset it starts at: `None` for an
/// unterminated one.
fn body_of(code: &str, start: usize, end: usize) -> Option<(usize, &str)> {
    let literal = code.get(start..end)?;
    let opened = literal.strip_prefix('r').unwrap_or(literal);
    let quoted = opened.trim_start_matches('#');
    let hashes = opened.len() - quoted.len();
    let body = quoted.strip_prefix('"')?.strip_suffix(&opened[..hashes])?.strip_suffix('"')?;

    Some((end - hashes - 1 - body.len(), body))
}

#[cfg(test)]
mod tests {
    use super::{blank_comments, doc_text, string_literals};

    #[test]
    fn blanking_keeps_offsets_and_literals_and_docs_keep_only_doc_text() {
        // Catches a blanker that moves a byte, which sends a failure to the wrong line, one that eats a `//` inside a
        // string, which loses the path a check reads, and doc text that keeps code, which scans a file twice.
        let text = "let path = \"a//b\"; // \"comment\"\n/// \"doc/path\"\nlet raw = r#\"x /* y */ z\"#;\n";
        let code = blank_comments(text);
        let docs = doc_text(text);

        assert_eq!(code.len(), text.len());
        assert_eq!(docs.lines().count(), text.lines().count());
        let in_code: Vec<&str> = string_literals(&code).into_iter().map(|(_, literal)| literal).collect();
        assert_eq!(in_code, ["a//b", "x /* y */ z"]);
        let in_docs: Vec<&str> = string_literals(&docs).into_iter().map(|(_, literal)| literal).collect();
        assert_eq!(in_docs, ["doc/path"]);
    }

    #[test]
    fn an_escaped_quote_s_literal_ends_at_its_own_quote() {
        // Catches a character literal ended at the quote it escapes: its closing quote then opens another, which takes the
        // opening quote of the next string, so the path after it is read as code and the one between as a path.
        let code = "let quotes = [b'\\'', b'\"']; let path = \"a/b\"; let next = \"c/d\";";
        let literals: Vec<&str> = string_literals(code).into_iter().map(|(_, literal)| literal).collect();

        assert_eq!(literals, ["a/b", "c/d"]);
    }
}
