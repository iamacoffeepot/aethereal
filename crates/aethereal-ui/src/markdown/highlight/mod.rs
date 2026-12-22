//! Code blocks highlighted (ADR-0056: Markdown): the language a fence names, read whatever its case, picks a lexical
//! scanner, which reads the code into tokens, each of a [`Role`], set in that role's [`Tint`] from the style set's
//! [`Syntax`], and tokens set alike are joined into one run.
//!
//! ```text
//! language ──> Language (by any of its names) ──> its scanner ──> Tokens (end, Role) ──> runs, one per Tint in a row
//!          └─> not known, or no code ──> no Tokens ────────────────────────────────────> the code whole, in the code's colour
//! ```
//!
//! - A block's code is read into its [`Tokens`] once, when the block is read, and a block built again, as a whole
//!   document is on every view, only sets each token in its tint.
//! - Scanning is lexical, in one pass from the start, with no recursion: a token is read from where the last ended, by
//!   what starts it and a little state (what the keyword before names, the depth of a style sheet's braces, whether a
//!   shell's word is a command). A string or a comment a block leaves open runs to the end of the code, so a block
//!   streaming in reads as it will once closed.
//! - Code is untrusted, so nothing here panics on any text: the scanners compare bytes with ASCII alone, and each token
//!   is cut where the next character begins.
//! - Blanks take the tint of the token before them, as they draw nothing in a monospace face, so a line of code is a
//!   few runs.
//! - Each run's text is a slice of the code's one [`Str`] (ADR-0062): a token is read as a range of the code, tokens set
//!   alike widen one range, and each range is sliced once its run is done, so highlighting copies no text. A slice of
//!   at most 30 bytes of a code block held inline is held inline itself.

mod diff;
mod languages;
mod scan;
mod shell;
mod tags;
#[cfg(test)]
mod tests;

use super::{Inks, Syntax, Tint};
use aethereal_data::Str;
use aethereal_render::text::Run;
use core::ops::Range;
use languages::Language;
use scan::Scan;
use shell::Shell;
use std::sync::Arc;
use tags::Tags;

/// What a token is, which sets its tint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Plain,
    Keyword,
    TypeName,
    Function,
    Macro,
    Attribute,
    String,
    Number,
    Constant,
    Comment,
    Operator,
    Variable,
    Property,
    Tag,
    Heading,
    Added,
    Removed,
}

/// A piece of code a scanner reads: blanks, or a token of a role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Blank,
    Token(Role),
}

impl Syntax {
    /// The tint a token of `role` is set in.
    const fn tint(&self, role: Role) -> Tint {
        match role {
            Role::Plain => self.plain,
            Role::Keyword => self.keyword,
            Role::TypeName => self.type_name,
            Role::Function => self.function,
            Role::Macro => self.macro_name,
            Role::Attribute => self.attribute,
            Role::String => self.string,
            Role::Number => self.number,
            Role::Constant => self.constant,
            Role::Comment => self.comment,
            Role::Operator => self.operator,
            Role::Variable => self.variable,
            Role::Property => self.property,
            Role::Tag => self.tag,
            Role::Heading => self.heading,
            Role::Added => self.diff_add,
            Role::Removed => self.diff_del,
        }
    }
}

impl Tint {
    /// `text`, set in it.
    fn run(self, text: Str) -> Run {
        Run::new(text, self.colour).weighted(self.weight).slanted(self.slant)
    }
}

/// A code block's tokens as the language its fence names reads them, read once with the block so building it again
/// only sets each in its tint: each the end of its bytes in the code, the next starting where it ends, and its role.
/// Blanks are part of the token before them, or a plain one when they begin the code, and tokens of one role in a row
/// are one. None for a language not known, or no code. Shared, so a block kept as a reply grows compares them at once.
#[derive(Debug, Clone)]
pub struct Tokens(Arc<[(usize, Role)]>);

impl Tokens {
    /// The tokens of `code`, in a block whose fence names `language`.
    #[must_use]
    pub fn read(language: &str, code: &str) -> Self {
        let known = languages::named(language);
        let Some(language) = known.filter(|_| !code.is_empty()) else {
            return Self(Arc::new([]));
        };
        let mut tokens = Vec::new();
        match language {
            Language::Code(profile) => {
                let mut scan = Scan::new(code, profile);
                read(code, &mut tokens, |at| scan.token(at));
            }
            Language::Shell => {
                let mut shell = Shell::new(code);
                read(code, &mut tokens, |at| shell.token(at));
            }
            Language::Markup => {
                let mut tags = Tags::new(code);
                read(code, &mut tokens, |at| tags.token(at));
            }
            Language::Diff => read(code, &mut tokens, |at| diff::line(code, at)),
        }

        Self(tokens.into())
    }

    /// The runs `code`, which these tokens were read from, is drawn in: each token set as `inks.syntax` sets its role,
    /// tokens set alike joined into one run, or the code whole in the code's colour when there are none. Each run's
    /// text is a slice of `code`, sharing its storage.
    #[must_use]
    pub fn runs(&self, code: &Str, inks: &Inks) -> Vec<Run> {
        if self.0.is_empty() {
            return vec![Run::new(code.clone(), inks.code.colour)];
        }
        let mut runs: Vec<(Range<usize>, Tint)> = Vec::new();
        let mut start = 0;
        for (end, role) in self.0.iter().copied() {
            let tint = inks.syntax.tint(role);
            match runs.last_mut() {
                Some((last, set)) if *set == tint => last.end = end,
                Some(_) | None => runs.push((start..end, tint)),
            }
            start = end;
        }

        runs.into_iter().map(|(range, tint)| tint.run(code.slice(range))).collect()
    }
}

impl PartialEq for Tokens {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Eq for Tokens {}

/// `code` read into `tokens` by `next`, which gives the end of the piece starting at a byte and what it is. Each piece
/// is cut at the first character boundary at or past its end, and at least one byte on, so a scanner that ends a token
/// within a character, or not past its start, still ends the reading, and never splits one.
fn read(code: &str, tokens: &mut Vec<(usize, Role)>, mut next: impl FnMut(usize) -> (usize, Piece)) {
    let mut at = 0;
    while at < code.len() {
        let (end, piece) = next(at);
        let end = (end.max(at + 1)..=code.len()).find(|end| code.is_char_boundary(*end)).unwrap_or(code.len());
        let last = tokens.last_mut();
        match (piece, last) {
            (Piece::Blank, Some((last_end, _))) => *last_end = end,
            (Piece::Token(role), Some((last_end, last_role))) if *last_role == role => *last_end = end,
            (Piece::Blank, None) => tokens.push((end, Role::Plain)),
            (Piece::Token(role), Some(_) | None) => tokens.push((end, role)),
        }
        at = end;
    }
}

/// Whether `byte` is a blank between tokens.
const fn blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c')
}

/// The byte of `bytes` at `at`, or a NUL past their end, which no scanner reads as anything but itself.
fn byte(bytes: &[u8], at: usize) -> u8 {
    bytes.get(at).copied().unwrap_or(0)
}

/// Where the line `at` is on ends: at its line break, or the end of `bytes`.
fn line_end(bytes: &[u8], at: usize) -> usize {
    bytes.get(at..).and_then(|rest| rest.iter().position(|byte| *byte == b'\n')).map_or(bytes.len(), |found| at + found)
}

/// Where the first `close` at or after `from` in `bytes` ends, or the end of `bytes`.
fn past(bytes: &[u8], from: usize, close: &[u8]) -> usize {
    bytes
        .get(from..)
        .and_then(|rest| rest.windows(close.len()).position(|window| window == close))
        .map_or(bytes.len(), |found| from + found + close.len())
}

/// Where the blanks starting at `at` in `bytes` end.
fn blanks_end(bytes: &[u8], at: usize) -> usize {
    bytes.get(at..).and_then(|rest| rest.iter().position(|byte| !blank(*byte))).map_or(bytes.len(), |found| at + found)
}

/// How many bytes the character starting at `at` in `code` takes, or one where none starts there.
fn width(code: &str, at: usize) -> usize {
    code.get(at..).and_then(|rest| rest.chars().next()).map_or(1, char::len_utf8)
}
