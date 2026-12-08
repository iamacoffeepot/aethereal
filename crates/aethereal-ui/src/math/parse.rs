//! Depth-bounded recursive-descent parser for LaTeX math expressions.
//!
//! Untrusted or partially streamed TeX input never panics: unmatched braces, unknown commands, and nesting past
//! [`MOST_MATH_DEPTH`] degrade cleanly into plain atoms.

use super::ast::{AtomStyle, Delimiter, MathNode, MatrixKind};
use super::symbols::{Command, lookup};
use aethereal_data::Str;
use core::mem;

/// Maximum nesting depth for groups, fractions, radicals, scripts, and matrices.
pub const MOST_MATH_DEPTH: usize = 16;

/// Parses `source` into a [`MathNode`] AST.
#[must_use]
pub fn parse(source: &str) -> MathNode {
    let mut parser = Parser { bytes: source.as_bytes(), source, pos: 0 };
    parser.parse_row(0, Stop::Eof)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Eof,
    Brace,
    Right,
    CellOrEnd,
}

struct Parser<'a> {
    bytes: &'a [u8],
    source: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(ch) if ch.is_whitespace()) {
            self.bump();
        }
    }

    fn starts_with(&self, needle: &str) -> bool {
        self.source[self.pos..].starts_with(needle)
    }

    fn parse_row(&mut self, depth: usize, stop: Stop) -> MathNode {
        if depth >= MOST_MATH_DEPTH {
            return self.consume_flat(stop);
        }
        let mut items = Vec::new();
        loop {
            self.skip_spaces();
            let Some(ch) = self.peek() else {
                break;
            };
            match stop {
                Stop::Brace if ch == '}' => {
                    self.bump();
                    break;
                }
                Stop::Right if self.starts_with("\\right") => break,
                Stop::CellOrEnd if ch == '&' || self.starts_with("\\\\") || self.starts_with("\\end") => break,
                _ => {}
            }
            if ch == '}' {
                self.bump();
                continue;
            }
            if let Some(node) = self.parse_scripted(depth) {
                items.push(node);
            }
        }

        MathNode::row(items)
    }

    fn consume_flat(&mut self, stop: Stop) -> MathNode {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            match stop {
                Stop::Brace if ch == '}' => {
                    let text = self.source[start..self.pos].trim();
                    self.bump();
                    return MathNode::Atom { text: Str::copy_str(text), style: AtomStyle::Text };
                }
                Stop::Right if self.starts_with("\\right") => break,
                Stop::CellOrEnd if ch == '&' || self.starts_with("\\\\") || self.starts_with("\\end") => break,
                _ => {
                    self.bump();
                }
            }
        }
        let text = self.source[start..self.pos].trim();
        MathNode::Atom { text: Str::copy_str(text), style: AtomStyle::Text }
    }

    fn parse_scripted(&mut self, depth: usize) -> Option<MathNode> {
        let base = self.parse_atom(depth)?;
        let mut sub: Option<Box<MathNode>> = None;
        let mut sup: Option<Box<MathNode>> = None;

        loop {
            self.skip_spaces();
            match self.peek() {
                Some('_') => {
                    self.bump();
                    let arg = self.parse_arg(depth + 1);
                    sub = Some(Box::new(arg));
                }
                Some('^') => {
                    self.bump();
                    let arg = self.parse_arg(depth + 1);
                    sup = Some(Box::new(arg));
                }
                Some('\'') => {
                    self.bump();
                    let prime = MathNode::Atom { text: Str::from_static("\u{2032}"), style: AtomStyle::Text };
                    sup = Some(Box::new(match sup {
                        None => prime,
                        Some(prev) => MathNode::row(vec![*prev, prime]),
                    }));
                }
                _ => break,
            }
        }

        if sub.is_none() && sup.is_none() {
            return Some(base);
        }
        match base {
            MathNode::BigOp { symbol, sub: prior_lower, sup: prior_upper } => {
                Some(MathNode::BigOp { symbol, sub: sub.or(prior_lower), sup: sup.or(prior_upper) })
            }
            other => Some(MathNode::Script { base: Box::new(other), sub, sup }),
        }
    }

    fn parse_arg(&mut self, depth: usize) -> MathNode {
        self.skip_spaces();
        if self.peek() == Some('{') {
            self.bump();
            return self.parse_row(depth, Stop::Brace);
        }
        self.parse_atom(depth).unwrap_or_else(|| MathNode::Row(Vec::new()))
    }

    fn parse_bracket_opt(&mut self, depth: usize) -> Option<MathNode> {
        self.skip_spaces();
        if self.peek() != Some('[') {
            return None;
        }
        self.bump();
        let start = self.pos;
        let mut nest = 0_u32;
        while let Some(ch) = self.peek() {
            if ch == '[' {
                nest += 1;
            } else if ch == ']' {
                if nest == 0 {
                    let inner = &self.source[start..self.pos];
                    self.bump();
                    return Some(Parser { bytes: inner.as_bytes(), source: inner, pos: 0 }.parse_row(depth, Stop::Eof));
                }
                nest -= 1;
            }
            self.bump();
        }
        None
    }

    fn parse_atom(&mut self, depth: usize) -> Option<MathNode> {
        self.skip_spaces();
        let ch = self.peek()?;
        match ch {
            '{' => {
                self.bump();
                Some(self.parse_row(depth + 1, Stop::Brace))
            }
            '\\' => Some(self.parse_command(depth)),
            '0'..='9' => {
                let start = self.pos;
                while matches!(self.peek(), Some('0'..='9' | '.')) {
                    self.bump();
                }
                Some(MathNode::Atom { text: Str::copy_str(&self.source[start..self.pos]), style: AtomStyle::Number })
            }
            '+' | '=' | '<' | '>' => {
                self.bump();
                Some(MathNode::Atom {
                    text: Str::copy_str(&self.source[self.pos - ch.len_utf8()..self.pos]),
                    style: AtomStyle::Operator,
                })
            }
            '-' => {
                self.bump();
                Some(MathNode::Atom { text: Str::from_static("\u{2212}"), style: AtomStyle::Operator })
            }
            ',' | ';' | ':' => {
                self.bump();
                Some(MathNode::Atom {
                    text: Str::copy_str(&self.source[self.pos - ch.len_utf8()..self.pos]),
                    style: AtomStyle::Punctuation,
                })
            }
            '(' | ')' | '[' | ']' | '|' | '/' | '!' | '?' => {
                self.bump();
                Some(MathNode::Atom {
                    text: Str::copy_str(&self.source[self.pos - ch.len_utf8()..self.pos]),
                    style: AtomStyle::Text,
                })
            }
            '_' | '^' => {
                // Standalone script without an explicit base attaches to an empty base.
                Some(MathNode::Atom { text: Str::empty(), style: AtomStyle::Text })
            }
            _ => {
                self.bump();
                let slice = &self.source[self.pos - ch.len_utf8()..self.pos];
                let style = if ch.is_alphabetic() {
                    AtomStyle::Variable
                } else {
                    AtomStyle::Text
                };
                Some(MathNode::Atom { text: Str::copy_str(slice), style })
            }
        }
    }

    fn read_command_name(&mut self) -> &'a str {
        let start = self.pos;
        if let Some(first) = self.peek() {
            if first.is_ascii_alphabetic() {
                while matches!(self.peek(), Some(ch) if ch.is_ascii_alphabetic()) {
                    self.bump();
                }
                if self.peek() == Some('*') {
                    self.bump();
                }
            } else {
                self.bump();
            }
        }
        &self.source[start..self.pos]
    }

    fn parse_command(&mut self, depth: usize) -> MathNode {
        self.bump(); // consume '\'
        let name = self.read_command_name();
        match name {
            "frac" | "dfrac" | "tfrac" => {
                let numerator = Box::new(self.parse_arg(depth + 1));
                let denominator = Box::new(self.parse_arg(depth + 1));
                MathNode::Frac { numerator, denominator, ruled: true }
            }
            "binom" | "dbinom" | "tbinom" => {
                let numerator = Box::new(self.parse_arg(depth + 1));
                let denominator = Box::new(self.parse_arg(depth + 1));
                let frac = MathNode::Frac { numerator, denominator, ruled: false };
                MathNode::Delimited { left: Delimiter::Paren, right: Delimiter::Paren, inner: Box::new(frac) }
            }
            "sqrt" => {
                let index = self.parse_bracket_opt(depth + 1).map(Box::new);
                let radicand = Box::new(self.parse_arg(depth + 1));
                MathNode::Sqrt { index, radicand }
            }
            "left" => self.parse_delimited(depth + 1),
            "right" => {
                let _ = self.parse_delimiter();
                MathNode::Row(Vec::new())
            }
            "begin" => self.parse_environment(depth + 1),
            "text" | "textrm" | "mathrm" | "operatorname" => {
                let raw = self.read_braced_literal();
                MathNode::Atom { text: Str::copy_str(raw), style: AtomStyle::Text }
            }
            "mathbf" | "textbf" | "boldsymbol" | "mathbb" | "bm" => {
                let raw = self.read_braced_literal();
                MathNode::Atom { text: Str::copy_str(raw), style: AtomStyle::Bold }
            }
            "mathit" | "mathcal" | "mathscr" => {
                let raw = self.read_braced_literal();
                MathNode::Atom { text: Str::copy_str(raw), style: AtomStyle::Variable }
            }
            "limits" | "nolimits" | "displaystyle" | "textstyle" | "scriptstyle" | "big" | "Big" | "bigg" | "Bigg" => {
                MathNode::Row(Vec::new())
            }
            _ => match lookup(name) {
                Some(Command::Symbol(sym, style)) => MathNode::Atom { text: Str::from_static(sym), style },
                Some(Command::BigOp(sym)) => MathNode::BigOp { symbol: Str::from_static(sym), sub: None, sup: None },
                Some(Command::Accent(kind)) => {
                    let base = Box::new(self.parse_arg(depth + 1));
                    MathNode::Accent { kind, base }
                }
                Some(Command::Space(ems)) => MathNode::Space(ems),
                None => MathNode::Atom { text: Str::copy_str(name), style: AtomStyle::Text },
            },
        }
    }

    fn read_braced_literal(&mut self) -> &'a str {
        self.skip_spaces();
        if self.peek() != Some('{') {
            let start = self.pos;
            let _ = self.bump();
            return &self.source[start..self.pos];
        }
        self.bump();
        let start = self.pos;
        let mut nest = 0_u32;
        while let Some(ch) = self.peek() {
            if ch == '{' {
                nest += 1;
            } else if ch == '}' {
                if nest == 0 {
                    let out = &self.source[start..self.pos];
                    self.bump();
                    return out;
                }
                nest -= 1;
            }
            self.bump();
        }
        &self.source[start..self.pos]
    }

    fn parse_delimiter(&mut self) -> Delimiter {
        self.skip_spaces();
        match self.peek() {
            Some('.') => {
                self.bump();
                Delimiter::None
            }
            Some('(' | ')') => {
                self.bump();
                Delimiter::Paren
            }
            Some('[' | ']') => {
                self.bump();
                Delimiter::Bracket
            }
            Some('|') => {
                self.bump();
                Delimiter::Bar
            }
            Some('\\') => {
                self.bump();
                match self.read_command_name() {
                    "{" | "}" | "lbrace" | "rbrace" => Delimiter::Brace,
                    "|" | "Vert" | "lVert" | "rVert" => Delimiter::DoubleBar,
                    "langle" | "rangle" => Delimiter::Angle,
                    "lvert" | "rvert" => Delimiter::Bar,
                    _ => Delimiter::None,
                }
            }
            _ => Delimiter::None,
        }
    }

    fn parse_delimited(&mut self, depth: usize) -> MathNode {
        let left = self.parse_delimiter();
        let inner = Box::new(self.parse_row(depth, Stop::Right));
        let right = if self.starts_with("\\right") {
            self.pos += "\\right".len();
            self.parse_delimiter()
        } else {
            Delimiter::None
        };
        MathNode::Delimited { left, right, inner }
    }

    fn parse_environment(&mut self, depth: usize) -> MathNode {
        let env = self.read_braced_literal().trim();
        let kind = match env {
            "pmatrix" => MatrixKind::Paren,
            "bmatrix" => MatrixKind::Bracket,
            "Bmatrix" => MatrixKind::Brace,
            "vmatrix" => MatrixKind::Bar,
            "Vmatrix" => MatrixKind::DoubleBar,
            "cases" => MatrixKind::Cases,
            "aligned" | "align" | "align*" | "gather" | "gather*" | "split" => MatrixKind::Aligned,
            _ => MatrixKind::Plain,
        };
        let mut rows = Vec::new();
        let mut row = Vec::new();
        while self.pos < self.bytes.len() {
            let cell = self.parse_row(depth, Stop::CellOrEnd);
            row.push(cell);
            self.skip_spaces();
            if self.peek() == Some('&') {
                self.bump();
            } else if self.starts_with("\\\\") {
                self.pos += 2;
                rows.push(mem::take(&mut row));
            } else if self.starts_with("\\end") {
                self.pos += "\\end".len();
                let _ = self.read_braced_literal();
                break;
            } else {
                break;
            }
        }
        if !row.is_empty() {
            rows.push(row);
        }

        MathNode::Matrix { kind, rows }
    }
}
