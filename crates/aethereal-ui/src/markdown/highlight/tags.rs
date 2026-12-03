//! HTML, XML, and SVG: text, and tags, each its name and its attributes' names and values, with comments,
//! declarations (`<!DOCTYPE ..>`, `<?xml ..?>`), and entities (`&amp;`).

use super::{Piece, Role, blank, blanks_end, byte, past};

/// Where the scan stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    /// Between tags.
    Text,
    /// Just past a tag's `<` or `</`, before its name.
    Name,
    /// Within a tag, among its attributes.
    Tag,
}

/// The most bytes an entity's name runs, past which an `&` is only itself.
const LONGEST_ENTITY: usize = 32;

/// A scan of one block of markup.
pub(super) struct Tags<'code> {
    bytes: &'code [u8],
    within: Within,
}

impl<'code> Tags<'code> {
    /// A scan of `code`.
    pub(super) const fn new(code: &'code str) -> Self {
        Self { bytes: code.as_bytes(), within: Within::Text }
    }

    /// Where the piece starting at `at` ends, and what it is.
    pub(super) fn token(&mut self, at: usize) -> (usize, Piece) {
        let first = self.byte(at);
        if blank(first) {
            return (blanks_end(self.bytes, at), Piece::Blank);
        }
        let (end, role) = match self.within {
            Within::Text => self.text(at),
            Within::Name if name_byte(first) => {
                self.within = Within::Tag;
                (self.end(at, name_byte), Role::Tag)
            }
            Within::Name | Within::Tag => self.tag(at),
        };

        (end, Piece::Token(role))
    }

    /// The token at `at` between tags.
    fn text(&mut self, at: usize) -> (usize, Role) {
        let second = self.byte(at + 1);
        if self.starts(at, b"<!--") {
            return (past(self.bytes, at + 4, b"-->"), Role::Comment);
        }
        if self.byte(at) == b'<' && matches!(second, b'!' | b'?') {
            return (past(self.bytes, at + 2, b">"), Role::Macro);
        }
        let closing = second == b'/' && name_byte(self.byte(at + 2));
        if self.byte(at) == b'<' && (closing || name_byte(second)) {
            self.within = Within::Name;
            return (at + 1 + usize::from(closing), Role::Operator);
        }
        if self.byte(at) == b'&' {
            let name = self.end(at + 1, |byte| byte.is_ascii_alphanumeric() || byte == b'#');
            let entity = self.byte(name) == b';' && name > at + 1 && name - at <= LONGEST_ENTITY;
            if entity {
                return (name + 1, Role::Constant);
            }
        }

        (self.end(at + 1, |byte| !matches!(byte, b'<' | b'&')), Role::Plain)
    }

    /// The token at `at` within a tag: its end, an attribute's value, `=`, or an attribute's name.
    fn tag(&mut self, at: usize) -> (usize, Role) {
        let first = self.byte(at);
        if first == b'>' || self.starts(at, b"/>") {
            self.within = Within::Text;
            return (past(self.bytes, at, b">"), Role::Operator);
        }
        if matches!(first, b'"' | b'\'') {
            return (past(self.bytes, at + 1, &[first]), Role::String);
        }
        if matches!(first, b'=' | b'/') {
            return (at + 1, Role::Operator);
        }

        (self.end(at, |byte| !blank(byte) && !matches!(byte, b'=' | b'>' | b'/' | b'"' | b'\'')), Role::Property)
    }

    /// Where a run of bytes `keeps` holds, starting at `at`, ends.
    fn end(&self, at: usize, keeps: impl Fn(u8) -> bool) -> usize {
        (at..self.bytes.len()).find(|at| !keeps(self.byte(*at))).unwrap_or(self.bytes.len())
    }

    /// Whether the code at `at` starts with `text`.
    fn starts(&self, at: usize, text: &[u8]) -> bool {
        self.bytes.get(at..).is_some_and(|rest| rest.starts_with(text))
    }

    /// The byte at `at`, or a NUL past the end.
    fn byte(&self, at: usize) -> u8 {
        byte(self.bytes, at)
    }
}

/// Whether `byte` is a tag's name's: a letter, a digit, or one of `-_:.`, or any byte past ASCII.
const fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.') || !byte.is_ascii()
}
