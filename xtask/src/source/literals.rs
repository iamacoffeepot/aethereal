//! Where the comments and literals of a Rust source end, read from its bytes: a check that scans for something else
//! skips them whole, so a bracket, a quote, or a path in one is not read as code.

use std::iter;

/// The end of the comment or literal starting at `cursor`, or `None` where none starts.
pub fn skipped_end(bytes: &[u8], cursor: usize) -> Option<usize> {
    comment_end(bytes, cursor).or_else(|| literal_end(bytes, cursor))
}

/// The end of the comment starting at `cursor`, or `None` where none starts: a line comment's newline, or the offset
/// just past a block comment's last `*/`.
pub fn comment_end(bytes: &[u8], cursor: usize) -> Option<usize> {
    let rest = &bytes[cursor..];
    if rest.starts_with(b"//") {
        return Some(rest.iter().position(|byte| *byte == b'\n').map_or(bytes.len(), |newline| cursor + newline));
    }

    rest.starts_with(b"/*").then(|| block_comment_end(bytes, cursor))
}

/// The end of the literal starting at `cursor`, or `None` where none starts: a `'` opening a lifetime, or an `r` that
/// is an identifier's.
pub fn literal_end(bytes: &[u8], cursor: usize) -> Option<usize> {
    match bytes[cursor] {
        b'"' => Some(quoted_end(bytes, cursor + 1)),
        b'\'' => char_literal_end(bytes, cursor),
        b'r' if !preceded_by_identifier(bytes, cursor) => raw_string_end(bytes, cursor),
        _ => None,
    }
}

/// The offset just past the block comment, and those nested in it, opening at `start`.
fn block_comment_end(bytes: &[u8], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut cursor = start;
    while cursor < bytes.len() {
        let rest = &bytes[cursor..];
        if rest.starts_with(b"/*") {
            depth += 1;
            cursor += 2;
        } else if rest.starts_with(b"*/") {
            depth -= 1;
            cursor += 2;
            if depth == 0 {
                return cursor;
            }
        } else {
            cursor += 1;
        }
    }
    bytes.len()
}

/// The offset just past a `"`-quoted literal whose body starts at `body`.
fn quoted_end(bytes: &[u8], body: usize) -> usize {
    let mut cursor = body;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'\\' => cursor += 2,
            b'"' => return cursor + 1,
            _ => cursor += 1,
        }
    }
    bytes.len()
}

/// The offset just past the raw string opening at `start`, or `None` where the `r` opens none (`r#ident`, or an
/// identifier starting with `r`).
fn raw_string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let hashes = bytes[start + 1..].iter().take_while(|byte| **byte == b'#').count();
    let quote = start + 1 + hashes;
    if bytes.get(quote) != Some(&b'"') {
        return None;
    }

    let terminator: Vec<u8> = iter::once(b'"').chain(iter::repeat_n(b'#', hashes)).collect();
    let body = quote + 1;
    let end = bytes[body..].windows(terminator.len()).position(|window| window == terminator.as_slice());
    Some(end.map_or(bytes.len(), |offset| body + offset + terminator.len()))
}

/// The end of a character literal, or `None` for a lifetime: a character literal closes within a few bytes (`'x'`,
/// `'\n'`, `'\u{1f600}'`), and a lifetime never does.
fn char_literal_end(bytes: &[u8], start: usize) -> Option<usize> {
    const LONGEST: usize = 12;
    let mut cursor = start + 1;
    if bytes.get(cursor) == Some(&b'\\') {
        cursor += 2;
    }
    let limit = (start + LONGEST).min(bytes.len());
    (cursor..limit).find(|offset| bytes[*offset] == b'\'').map(|offset| offset + 1)
}

/// Whether the byte before `index` continues an identifier; `b`, a byte string's prefix (`br"…"`), does not count.
fn preceded_by_identifier(bytes: &[u8], index: usize) -> bool {
    let Some(previous) = index.checked_sub(1).map(|before| bytes[before]) else {
        return false;
    };
    previous != b'b' && (previous.is_ascii_alphanumeric() || previous == b'_')
}
