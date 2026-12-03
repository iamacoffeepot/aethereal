//! Code blocks highlighted (ADR-0056: Markdown): the language a fence names, read whatever its case, picks a lexical
//! scanner, which reads the code into tokens, each of a [`Role`], set in that role's [`Tint`] from the style set's
//! [`Syntax`], and tokens set alike are joined into one run.
//!
//! ```text
//! language ──> Language (by any of its names) ──> its scanner ──> tokens (text, Role) ──> runs, one per Tint in a row
//!          └─> not known, or no code ──────────────────────────────────────────────────> the code whole, in the code's colour
//! ```
//!
//! - Scanning is lexical, in one pass from the start, with no recursion: a token is read from where the last ended, by
//!   what starts it and a little state (what the keyword before names, the depth of a style sheet's braces, whether a
//!   shell's word is a command). A string or a comment a block leaves open runs to the end of the code, so a block
//!   streaming in reads as it will once closed.
//! - Code is untrusted, so nothing here panics on any text: the scanners compare bytes with ASCII alone, and each token
//!   is cut where the next character begins.
//! - Blanks take the tint of the token before them, as they draw nothing in a monospace face, so a line of code is a
//!   few runs.

mod diff;
mod languages;
mod scan;
mod shell;
mod tags;
#[cfg(test)]
mod tests;

use super::{Inks, Syntax, Tint};
use aethereal_render::text::Run;
use languages::Language;
use scan::Scan;
use shell::Shell;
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
    fn run(self, text: &str) -> Run {
        Run::new(text, self.colour).weighted(self.weight).slanted(self.slant)
    }

    /// Whether `run` is set in it, so a token in it can join the run.
    fn sets(self, run: &Run) -> bool {
        let styled = Run::new("", run.colour).weighted(run.weight).slanted(run.slant);

        styled == self.run("")
    }
}

/// The runs of a code block as they are read, each token joining the last run when they are set alike.
struct Runs<'inks> {
    syntax: &'inks Syntax,
    runs: Vec<Run>,
}

impl Runs<'_> {
    /// `text`, a token of `role`, added.
    fn token(&mut self, text: &str, role: Role) {
        let tint = self.syntax.tint(role);
        match self.runs.last_mut() {
            Some(last) if tint.sets(last) => last.text.push_str(text),
            Some(_) | None => self.runs.push(tint.run(text)),
        }
    }

    /// `text`, blanks, added to the last run, or plain when they begin the code.
    fn blank(&mut self, text: &str) {
        match self.runs.last_mut() {
            Some(last) => last.text.push_str(text),
            None => self.token(text, Role::Plain),
        }
    }
}

/// The runs `code` is drawn in, in a block whose fence names `language`: each token set as `inks.syntax` sets its role
/// when the language is known, or the code whole in the code's colour when it is not, or there is none.
pub(super) fn highlighted(language: &str, code: &str, inks: &Inks) -> Vec<Run> {
    let known = languages::named(language);
    let Some(language) = known.filter(|_| !code.is_empty()) else {
        return vec![Run::new(code, inks.code.colour)];
    };
    let mut runs = Runs { syntax: &inks.syntax, runs: Vec::new() };
    match language {
        Language::Code(profile) => {
            let mut scan = Scan::new(code, profile);
            read(code, &mut runs, |at| scan.token(at));
        }
        Language::Shell => {
            let mut shell = Shell::new(code);
            read(code, &mut runs, |at| shell.token(at));
        }
        Language::Markup => {
            let mut tags = Tags::new(code);
            read(code, &mut runs, |at| tags.token(at));
        }
        Language::Diff => read(code, &mut runs, |at| diff::line(code, at)),
    }

    runs.runs
}

/// `code` read into `runs` by `next`, which gives the end of the piece starting at a byte and what it is. Each piece
/// is cut at the first character boundary at or past its end, and at least one byte on, so a scanner that ends a token
/// within a character, or not past its start, still ends the reading, and never splits one.
fn read(code: &str, runs: &mut Runs<'_>, mut next: impl FnMut(usize) -> (usize, Piece)) {
    let mut at = 0;
    while at < code.len() {
        let (end, piece) = next(at);
        let end = (end.max(at + 1)..=code.len()).find(|end| code.is_char_boundary(*end)).unwrap_or(code.len());
        let text = &code[at..end];
        match piece {
            Piece::Blank => runs.blank(text),
            Piece::Token(role) => runs.token(text, role),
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
