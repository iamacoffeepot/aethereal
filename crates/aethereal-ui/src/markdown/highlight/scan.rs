//! The scanner every C-like, scripting, data, and style sheet language shares, read as its [`Profile`] says: a
//! token at a time, from what starts it, with only what the keyword before names, whether a line has begun, and the
//! depth of a style sheet's braces and whether its statement is a selector carried from one token to the next.

use core::mem::replace;

use super::languages::{Blocks, Dialect, Keyed, Profile};
use super::{Piece, Role, blank, blanks_end, byte, line_end, past, width};

/// What the next name is, as the token before it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Whatever its own text makes it.
    Name,
    /// A function's, after `fn` or `def`.
    Function,
    /// A type's, after `struct` or `class`.
    Type,
    /// A header's, after `#include`, so `<..>` is a string.
    Header,
}

/// Whether anything but blanks stands before a token on its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    Fresh,
    Begun,
}

/// A scan of one code block in one language.
pub(super) struct Scan<'code> {
    code: &'code str,
    bytes: &'code [u8],
    profile: &'static Profile,
    next: Next,
    line: Line,
    /// How many braces of a style sheet are open.
    depth: usize,
    /// Whether a style sheet's statement is a selector or a declaration.
    rule: Rule,
}

/// What a style sheet's statement is: a selector, which a `{` ends, or a declaration, which a `;` or `}` ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    Selector,
    Declaration,
}

impl<'code> Scan<'code> {
    /// A scan of `code` as `profile` reads it.
    pub(super) fn new(code: &'code str, profile: &'static Profile) -> Self {
        let scan = Self {
            code,
            bytes: code.as_bytes(),
            profile,
            next: Next::Name,
            line: Line::Fresh,
            depth: 0,
            rule: Rule::Selector,
        };
        let rule = match profile.dialect {
            Dialect::Css => scan.rule(0),
            _ => Rule::Selector,
        };

        Self { rule, ..scan }
    }

    /// What the style sheet's statement starting at `at` is: a selector when a `{` ends it, a declaration when a `;` or
    /// a `}` does, or, unended, as its depth says.
    fn rule(&self, at: usize) -> Rule {
        let ends = (at..self.bytes.len()).find(|at| matches!(self.byte(*at), b'{' | b';' | b'}'));
        match ends.map(|end| self.byte(end)) {
            Some(b'{') => Rule::Selector,
            None if self.depth == 0 => Rule::Selector,
            Some(_) | None => Rule::Declaration,
        }
    }

    /// Where the piece starting at `at` ends, and what it is.
    pub(super) fn token(&mut self, at: usize) -> (usize, Piece) {
        if blank(self.byte(at)) {
            let end = blanks_end(self.bytes, at);
            if self.bytes.get(at..end).is_some_and(|blanks| blanks.contains(&b'\n')) {
                self.line = Line::Fresh;
            }
            return (end, Piece::Blank);
        }
        let next = replace(&mut self.next, Next::Name);
        let line = replace(&mut self.line, Line::Begun);
        let (end, role) = self.read(at, next, line);

        (end, Piece::Token(role))
    }

    /// The token starting at `at`, which is not blank, after a token that says `next` of it, on a line `line`.
    fn read(&mut self, at: usize, next: Next, line: Line) -> (usize, Role) {
        let first = self.byte(at);
        if let Some(end) = self.comment(at) {
            return (end, Role::Comment);
        }
        if let Some(token) = self.own(at, next, line) {
            return token;
        }
        if let Some(end) = self.prefixed(at) {
            return (end, self.keyed(end, Role::String));
        }
        if self.profile.quotes.contains(&first) {
            let end = self.string(at);
            return (end, self.keyed(end, Role::String));
        }
        if first.is_ascii_digit() {
            return (self.number(at), Role::Number);
        }
        if self.starts_word(first) {
            return self.word(at, next);
        }
        if operator(first) {
            let end = (at..self.bytes.len()).find(|at| !operator(self.byte(*at))).unwrap_or(self.bytes.len());
            return (end, Role::Operator);
        }

        (at + width(self.code, at), Role::Plain)
    }

    /// Where a comment starting at `at` ends, if one does.
    fn comment(&self, at: usize) -> Option<usize> {
        // YAML's `#` begins a comment only after a blank, so a URL's fragment is not one.
        let after_word = self.profile.dialect == Dialect::Yaml && at > 0 && !blank(self.byte(at - 1));
        let lined = self.profile.line_comments.iter().any(|prefix| self.starts(at, prefix));

        if lined && !after_word {
            return Some(line_end(self.bytes, at));
        }
        if !self.starts(at, "/*") {
            return None;
        }
        match self.profile.block_comments {
            Blocks::None => None,
            Blocks::Flat => Some(past(self.bytes, at + 2, b"*/")),
            Blocks::Nested => Some(self.nested(at)),
        }
    }

    /// Where the nested block comment opened at `at` closes, or the end of the code.
    fn nested(&self, at: usize) -> usize {
        let mut depth = 0_usize;
        let mut cursor = at;
        while cursor < self.bytes.len() {
            if self.starts(cursor, "/*") {
                depth += 1;
                cursor += 2;
            } else if self.starts(cursor, "*/") {
                depth = depth.saturating_sub(1);
                cursor += 2;
                if depth == 0 {
                    return cursor;
                }
            } else {
                cursor += 1;
            }
        }

        self.bytes.len()
    }

    /// The token starting at `at` that is the dialect's own, if one is.
    fn own(&mut self, at: usize, next: Next, line: Line) -> Option<(usize, Role)> {
        let first = self.byte(at);
        let second = self.byte(at + 1);
        match self.profile.dialect {
            Dialect::Plain => None,
            Dialect::Rust => match first {
                b'#' => self.attribute(at),
                b'\'' => Some(self.quote(at)),
                _ => None,
            },
            Dialect::Python | Dialect::Script | Dialect::Annotated => {
                let decorated = first == b'@' && self.starts_word(second);
                decorated.then(|| (self.dotted(at + 1), Role::Attribute))
            }
            Dialect::Preprocessed => self.directive(at, next, line),
            Dialect::Toml => {
                let table = first == b'[' && line == Line::Fresh;
                table.then(|| (self.table(at), Role::Heading))
            }
            Dialect::Yaml => self.yaml(at, line),
            Dialect::Css => self.css(at, next),
        }
    }

    /// A Rust attribute starting at `at`, `#[..]` or `#![..]`, to its closing bracket, if one starts there.
    fn attribute(&self, at: usize) -> Option<(usize, Role)> {
        let open = if self.byte(at + 1) == b'!' {
            at + 2
        } else {
            at + 1
        };
        if self.byte(open) != b'[' {
            return None;
        }
        let mut depth = 0_usize;
        for cursor in open..self.bytes.len() {
            match self.byte(cursor) {
                b'[' => depth += 1,
                b']' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some((cursor + 1, Role::Attribute));
                    }
                }
                _ => {}
            }
        }

        Some((self.bytes.len(), Role::Attribute))
    }

    /// A Rust `'` at `at`: a character, a lifetime, or the quote alone.
    fn quote(&self, at: usize) -> (usize, Role) {
        let after = at + 1;
        if self.byte(after) == b'\\' {
            return (self.string(at), Role::String);
        }
        let held = !matches!(self.byte(after), b'\'' | b'\n') && after < self.bytes.len();
        let closed = self.byte(after + width(self.code, after)) == b'\'';

        if held && closed {
            return (after + width(self.code, after) + 1, Role::String);
        }
        if self.starts_word(self.byte(after)) {
            return (self.word_end(after), Role::Variable);
        }

        (after, Role::Operator)
    }

    /// A preprocessor directive at `at`, at the start of its line, or the header `<..>` an include names.
    fn directive(&mut self, at: usize, next: Next, line: Line) -> Option<(usize, Role)> {
        let first = self.byte(at);
        if first == b'<' && next == Next::Header {
            let end = line_end(self.bytes, at);
            let closed = self.bytes.get(at..end).and_then(|rest| rest.iter().position(|byte| *byte == b'>'));
            return Some((closed.map_or(end, |found| at + found + 1), Role::String));
        }
        if first != b'#' || line == Line::Begun {
            return None;
        }
        let name = (at + 1..self.bytes.len()).find(|at| !matches!(self.byte(*at), b' ' | b'\t')).unwrap_or(at + 1);
        let end = self.word_end(name);
        if matches!(self.code.get(name..end), Some("include" | "import")) {
            self.next = Next::Header;
        }

        Some((end, Role::Macro))
    }

    /// Where a TOML table's header starting at `at`, `[name]` or `[[name]]`, ends: past its closing bracket, or at its
    /// line's end.
    fn table(&self, at: usize) -> usize {
        let end = line_end(self.bytes, at);
        let Some(close) = self.bytes.get(at..end).and_then(|rest| rest.iter().position(|byte| *byte == b']')) else {
            return end;
        };
        let close = at + close + 1;
        if self.byte(close) == b']' {
            return close + 1;
        }

        close
    }

    /// A YAML document's marker, an anchor or alias, or a tag, if one starts at `at`.
    fn yaml(&self, at: usize, line: Line) -> Option<(usize, Role)> {
        let first = self.byte(at);
        let marked = self.starts(at, "---") || self.starts(at, "...");
        let alone = blank(self.byte(at + 3)) || at + 3 == self.bytes.len();

        if marked && alone && line == Line::Fresh {
            return Some((at + 3, Role::Heading));
        }
        if matches!(first, b'&' | b'*') && self.starts_word(self.byte(at + 1)) {
            return Some((self.word_end(at + 1), Role::Variable));
        }
        if first == b'!' && (self.starts_word(self.byte(at + 1)) || self.byte(at + 1) == b'!') {
            let end = (at..self.bytes.len()).find(|at| blank(self.byte(*at))).unwrap_or(self.bytes.len());
            return Some((end, Role::Attribute));
        }

        None
    }

    /// A style sheet's at-rule, brace, `!important`, selector, hex colour, or dashed name, if one starts at `at`.
    fn css(&mut self, at: usize, next: Next) -> Option<(usize, Role)> {
        let first = self.byte(at);
        let second = self.byte(at + 1);
        let named = self.starts_word(second);
        match first {
            b'@' | b'!' if named => Some((self.word_end(at + 1), Role::Keyword)),
            b'{' | b'}' | b';' => {
                self.depth = match first {
                    b'{' => self.depth + 1,
                    b'}' => self.depth.saturating_sub(1),
                    _ => self.depth,
                };
                self.rule = self.rule(at + 1);
                Some((at + 1, Role::Plain))
            }
            b'-' if second.is_ascii_alphabetic() || second == b'-' => Some(self.word(at, next)),
            b'.' | b'#' if named && self.rule == Rule::Selector => Some((self.word_end(at + 1), Role::TypeName)),
            b'#' if second.is_ascii_hexdigit() => Some((self.word_end(at + 1), Role::Number)),
            b':' if self.rule == Rule::Selector => {
                let name = if second == b':' {
                    at + 2
                } else {
                    at + 1
                };
                let pseudo = self.starts_word(self.byte(name));
                pseudo.then(|| (self.word_end(name), Role::Attribute))
            }
            _ => None,
        }
    }

    /// Where a string a prefix opens at `at` ends, if one does: Rust's raw, byte, and C strings, and Python's prefixed
    /// ones.
    fn prefixed(&self, at: usize) -> Option<usize> {
        match self.profile.dialect {
            Dialect::Rust => self.rust_prefixed(at),
            Dialect::Python => {
                let letters = (at..at + 3)
                    .find(|at| !matches!(self.byte(*at), b'r' | b'R' | b'b' | b'B' | b'u' | b'U' | b'f' | b'F'));
                let quote = letters.filter(|quote| *quote > at && matches!(self.byte(*quote), b'"' | b'\''))?;
                Some(self.string(quote))
            }
            Dialect::Plain
            | Dialect::Script
            | Dialect::Annotated
            | Dialect::Preprocessed
            | Dialect::Toml
            | Dialect::Yaml
            | Dialect::Css => None,
        }
    }

    /// Where a Rust string a prefix opens at `at` ends, if one does: `r"..."`, `r#"..."#`, `b"..."`, `b'.'`, `br"..."`,
    /// `c"..."`.
    fn rust_prefixed(&self, at: usize) -> Option<usize> {
        let first = self.byte(at);
        let raw = if matches!(first, b'b' | b'c') {
            at + 1
        } else {
            at
        };
        if self.byte(raw) == b'r' {
            let hashes = (raw + 1..self.bytes.len()).find(|at| self.byte(*at) != b'#').unwrap_or(self.bytes.len());
            if self.byte(hashes) != b'"' {
                return None;
            }
            let mut close = vec![b'"'];
            close.resize(hashes - raw, b'#');
            return Some(past(self.bytes, hashes + 1, &close));
        }
        let quote = self.byte(at + 1);
        let prefixed = raw > at && (quote == b'"' || (first == b'b' && quote == b'\''));

        prefixed.then(|| self.string(at + 1))
    }

    /// Where the string whose quote is at `at` ends: past its closing quote, three of them when it opens with three
    /// and the language has those, at its line's end when its strings stay on one line, or at the end of the code.
    fn string(&self, at: usize) -> usize {
        let quote = self.byte(at);
        let tripled = [quote; 3];
        let triple = self.profile.triple && self.bytes.get(at..).is_some_and(|rest| rest.starts_with(&tripled));
        let multiline = triple || self.profile.multiline.contains(&quote);
        let mut cursor = if triple {
            at + 3
        } else {
            at + 1
        };
        while cursor < self.bytes.len() {
            match self.byte(cursor) {
                b'\\' => cursor += 2,
                b'\n' if !multiline => return cursor,
                byte if byte == quote && !triple => return cursor + 1,
                byte if byte == quote && self.bytes.get(cursor..).is_some_and(|rest| rest.starts_with(&tripled)) => {
                    return cursor + 3;
                }
                _ => cursor += 1,
            }
        }

        self.bytes.len()
    }

    /// `role`, or a key's when the language marks one by what follows `end`.
    fn keyed(&self, end: usize, role: Role) -> Role {
        match self.profile.keyed {
            Keyed::By(mark) if self.follows(end) == mark => Role::Property,
            Keyed::By(_) | Keyed::No => role,
        }
    }

    /// The first byte at or past `end` that is not a space or a tab.
    fn follows(&self, end: usize) -> u8 {
        let at = (end..self.bytes.len()).find(|at| !matches!(self.byte(*at), b' ' | b'\t')).unwrap_or(end);

        self.byte(at)
    }

    /// Where the number starting at `at` ends: a radix's digits, or decimal ones with a fraction and an exponent,
    /// then any suffix (`u32`, `f`, `px`).
    fn number(&self, at: usize) -> usize {
        let digits = |from: usize| {
            (from..self.bytes.len())
                .find(|at| !matches!(self.byte(*at), b'0'..=b'9' | b'_'))
                .unwrap_or(self.bytes.len())
        };
        let radix = matches!(self.byte(at + 1).to_ascii_lowercase(), b'x' | b'b' | b'o');

        let mut end = if self.byte(at) == b'0' && radix {
            at + 2
        } else {
            digits(at)
        };
        if self.byte(end) == b'.' && self.byte(end + 1).is_ascii_digit() {
            end = digits(end + 1);
        }
        let signed = usize::from(matches!(self.byte(end + 1), b'+' | b'-'));
        let exponent = self.byte(end).eq_ignore_ascii_case(&b'e') && self.byte(end + 1 + signed).is_ascii_digit();

        if exponent {
            end = digits(end + 1 + signed);
        }
        (end..self.bytes.len())
            .find(|at| !matches!(self.byte(*at), b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'_'))
            .unwrap_or(self.bytes.len())
    }

    /// The name starting at `at`, after a token that says `next` of it, and what it is.
    fn word(&mut self, at: usize, next: Next) -> (usize, Role) {
        let end = self.word_end(at);
        let word = self.code.get(at..end).unwrap_or_default();
        let profile = self.profile;
        match next {
            Next::Function => return (end, Role::Function),
            Next::Type => return (end, Role::TypeName),
            Next::Name | Next::Header => {}
        }
        if profile.lists(profile.keywords, word) {
            if profile.lists(profile.functions, word) {
                self.next = Next::Function;
            } else if profile.lists(profile.declares, word) {
                self.next = Next::Type;
            }
            return (end, Role::Keyword);
        }
        if profile.lists(profile.constants, word) {
            return (end, Role::Constant);
        }
        if profile.lists(profile.types, word) {
            return (end, Role::TypeName);
        }

        // A Rust macro is called with `!`, which `!=` is not.
        let called = self.byte(end) == b'!' && self.byte(end + 1) != b'=';
        if profile.dialect == Dialect::Rust && called {
            return (end + 1, Role::Macro);
        }
        let css = profile.dialect == Dialect::Css;
        let declared = css && self.rule == Rule::Declaration && self.follows(end) == b':';
        if declared || self.keyed(end, Role::Plain) == Role::Property {
            return (end, Role::Property);
        }
        if profile.capitals && capitalised(word) {
            return (end, Role::TypeName);
        }
        if profile.capitals && shouted(word) {
            return (end, Role::Constant);
        }
        if self.byte(end) == b'(' {
            return (end, Role::Function);
        }
        match (css, self.rule) {
            (true, Rule::Selector) => (end, Role::Tag),
            (true, Rule::Declaration) => (end, Role::Constant),
            (false, _) => (end, Role::Plain),
        }
    }

    /// Where a decorator's dotted name starting at `at` ends: `name`, `name.more`.
    fn dotted(&self, at: usize) -> usize {
        let mut end = self.word_end(at);
        while self.byte(end) == b'.' && self.starts_word(self.byte(end + 1)) {
            end = self.word_end(end + 1);
        }

        end
    }

    /// Where the name starting at `at` ends. Every byte of a character past ASCII is a name's, so a name ends only at
    /// an ASCII byte or the end of the code, each a character's boundary.
    fn word_end(&self, at: usize) -> usize {
        (at..self.bytes.len()).find(|at| !self.continues_word(self.byte(*at))).unwrap_or(self.bytes.len())
    }

    /// Whether `byte` starts a name.
    fn starts_word(&self, byte: u8) -> bool {
        let dollar = byte == b'$' && self.profile.dialect == Dialect::Script;

        byte.is_ascii_alphabetic() || byte == b'_' || !byte.is_ascii() || dollar
    }

    /// Whether `byte` goes on with a name.
    fn continues_word(&self, byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii() || self.profile.word.contains(&byte)
    }

    /// Whether the code at `at` starts with `text`.
    fn starts(&self, at: usize, text: &str) -> bool {
        self.bytes.get(at..).is_some_and(|rest| rest.starts_with(text.as_bytes()))
    }

    /// The byte at `at`, or a NUL past the end.
    fn byte(&self, at: usize) -> u8 {
        byte(self.bytes, at)
    }
}

/// Whether `byte` is an operator's.
const fn operator(byte: u8) -> bool {
    matches!(
        byte,
        b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'<' | b'>' | b'!' | b'&' | b'|' | b'^' | b'~' | b'?' | b':' | b'@'
    )
}

/// Whether `word` is capitalised as a type is: an ASCII capital, then a lower case letter somewhere.
fn capitalised(word: &str) -> bool {
    let bytes = word.as_bytes();

    bytes.first().is_some_and(u8::is_ascii_uppercase) && bytes.iter().any(u8::is_ascii_lowercase)
}

/// Whether `word` is written all in capitals, as a constant is: two or more of capitals, digits, and `_`, starting with
/// a capital.
fn shouted(word: &str) -> bool {
    let bytes = word.as_bytes();
    let capitals = bytes.iter().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_');

    bytes.len() > 1 && bytes.first().is_some_and(u8::is_ascii_uppercase) && capitals
}
