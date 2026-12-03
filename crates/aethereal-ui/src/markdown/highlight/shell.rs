//! A shell's commands, which the shared scanner cannot read: a word is whatever stands between blanks and a shell's
//! operators, so `-` and `/` are a word's, and a word is a command or its argument by where it stands.

use super::{Piece, Role, blank, blanks_end, byte, line_end, past, width};

/// The shell's own words.
const KEYWORDS: [&str; 30] = [
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "in", "function",
    "select", "time", "return", "break", "continue", "local", "export", "declare", "readonly", "unset", "shift",
    "exit", "source", "alias", "eval", "exec",
];

/// The keywords after which a command stands, as after a line break or `;`.
const COMMANDING: [&str; 8] = ["if", "then", "else", "elif", "do", "while", "until", "time"];

/// What the next word is, by where it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// A command: at a line's start, or after `;`, `|`, `&&`, `(`, or a keyword that leads one.
    Command,
    /// An argument of the command before it.
    Argument,
    /// An assignment's value, which a command may follow.
    Value,
}

/// A scan of one block of shell commands.
pub(super) struct Shell<'code> {
    code: &'code str,
    bytes: &'code [u8],
    expect: Expect,
}

impl<'code> Shell<'code> {
    /// A scan of `code`.
    pub(super) const fn new(code: &'code str) -> Self {
        Self { code, bytes: code.as_bytes(), expect: Expect::Command }
    }

    /// Where the piece starting at `at` ends, and what it is.
    pub(super) fn token(&mut self, at: usize) -> (usize, Piece) {
        let first = self.byte(at);
        if blank(first) {
            let end = blanks_end(self.bytes, at);
            if self.bytes.get(at..end).is_some_and(|blanks| blanks.contains(&b'\n')) {
                self.expect = Expect::Command;
            }
            return (end, Piece::Blank);
        }
        let (end, role) = match first {
            b'#' => (line_end(self.bytes, at), Role::Comment),
            b'\\' => (at + 1 + width(self.code, at + 1), Role::Plain),
            b'\'' => self.argument(past(self.bytes, at + 1, b"'"), Role::String),
            b'"' => self.argument(self.quoted(at), Role::String),
            b'$' => self.variable(at),
            b';' | b'|' | b'&' | b'(' | b'`' => {
                self.expect = Expect::Command;
                (self.run(at, b";|&(`"), Role::Operator)
            }
            b')' | b'<' | b'>' | b'=' => (self.run(at, b")<>="), Role::Operator),
            b'[' | b']' => self.argument(self.run(at, b"[]"), Role::Operator),
            b'{' | b'}' => (at + 1, Role::Plain),
            _ => self.word(at),
        };

        (end, Piece::Token(role))
    }

    /// Where the double-quoted string at `at` ends: past its unescaped closing quote, or at the end of the code.
    fn quoted(&self, at: usize) -> usize {
        let mut cursor = at + 1;
        while cursor < self.bytes.len() {
            match self.byte(cursor) {
                b'\\' => cursor += 2,
                b'"' => return cursor + 1,
                _ => cursor += 1,
            }
        }

        self.bytes.len()
    }

    /// A variable at `at`'s `$`: `${..}`, `$name`, `$1`, `$?`, or the `$` of `$(..)`, which a command follows.
    fn variable(&mut self, at: usize) -> (usize, Role) {
        let second = self.byte(at + 1);
        match second {
            b'(' => {
                self.expect = Expect::Command;
                (at + 2, Role::Operator)
            }
            b'{' => self.argument(past(self.bytes, at + 2, b"}"), Role::Variable),
            b'0'..=b'9' | b'@' | b'*' | b'#' | b'?' | b'$' | b'!' | b'-' => self.argument(at + 2, Role::Variable),
            _ if second.is_ascii_alphabetic() || second == b'_' => {
                let end = (at + 1..self.bytes.len())
                    .find(|at| !matches!(self.byte(*at), b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'_'))
                    .unwrap_or(self.bytes.len());
                self.argument(end, Role::Variable)
            }
            _ => (at + 1, Role::Plain),
        }
    }

    /// The word at `at`: an assignment's name, a keyword, a command, a flag, a number, or a plain argument.
    fn word(&mut self, at: usize) -> (usize, Role) {
        let end = (at..self.bytes.len()).find(|at| !in_word(self.byte(*at))).unwrap_or(self.bytes.len());
        let word = self.code.get(at..end).unwrap_or_default();
        let named = word.find('=').filter(|equals| *equals > 0 && name(&word[..*equals]));
        if let (Expect::Command, Some(equals)) = (self.expect, named) {
            self.expect = Expect::Value;
            return (at + equals, Role::Variable);
        }
        if KEYWORDS.contains(&word) {
            self.expect = if COMMANDING.contains(&word) {
                Expect::Command
            } else {
                Expect::Argument
            };
            return (end, Role::Keyword);
        }
        if self.expect == Expect::Command {
            self.expect = Expect::Argument;
            return (end, Role::Function);
        }
        let role = self.argued(word);
        // A flag ends at its `=`, so `--name=value` is the flag, then its value.
        let end = match role {
            Role::Attribute => word.find('=').map_or(end, |equals| at + equals),
            _ => end,
        };

        self.argument(end, role)
    }

    /// What the argument or value `word` is: a flag, a number, or plain.
    fn argued(&self, word: &str) -> Role {
        let flag = word.len() > 1 && word.starts_with('-') && self.expect == Expect::Argument;
        if flag {
            return Role::Attribute;
        }
        if word.bytes().all(|byte| byte.is_ascii_digit()) {
            return Role::Number;
        }

        Role::Plain
    }

    /// `end` and `role`, a token that is a command or its argument, or an assignment's value, which a command follows.
    const fn argument(&mut self, end: usize, role: Role) -> (usize, Role) {
        self.expect = match self.expect {
            Expect::Value => Expect::Command,
            Expect::Command | Expect::Argument => Expect::Argument,
        };
        (end, role)
    }

    /// Where a run of the bytes `of` starting at `at` ends.
    fn run(&self, at: usize, of: &[u8]) -> usize {
        (at..self.bytes.len()).find(|at| !of.contains(&self.byte(*at))).unwrap_or(self.bytes.len())
    }

    /// The byte at `at`, or a NUL past the end.
    fn byte(&self, at: usize) -> u8 {
        byte(self.bytes, at)
    }
}

/// Whether `word` is a variable's name: a letter or `_`, then letters, digits, and `_`.
fn name(word: &str) -> bool {
    let mut bytes = word.bytes();
    let first = bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_');

    first && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Whether `byte` is a word's: anything but a blank, a quote, `$`, `\`, and the shell's operators.
fn in_word(byte: u8) -> bool {
    !blank(byte) && !matches!(byte, b';' | b'|' | b'&' | b'(' | b')' | b'<' | b'>' | b'"' | b'\'' | b'$' | b'\\' | b'`')
}
