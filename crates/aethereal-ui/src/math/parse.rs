//! Depth-bounded recursive-descent parser for LaTeX math expressions.
//!
//! Untrusted or partially streamed TeX input never panics: unmatched braces, unknown commands, and nesting past
//! [`MOST_MATH_DEPTH`], with braces or without, degrade cleanly into plain atoms. So what recurses over the tree
//! parsed, its layout, its inline text, and its drop, goes a few levels deep for each level of nesting and no more.

use super::alphabets::Alphabet;
use super::ast::{AtomStyle, Delimiter, FracStyle, MathNode, MatrixKind};
use super::symbols::{Command, delimiter_str, lookup};
use aethereal_data::{Str, text};
use core::mem;

/// Maximum nesting depth for groups, fractions, radicals, scripts, and matrices.
pub const MOST_MATH_DEPTH: usize = 16;

/// TeX's thin space, `\,`, in ems: three eighteenths.
pub const THIN_SPACE: f32 = 3.0 / 18.0;

/// Parses `source` into a [`MathNode`] AST.
#[must_use]
pub fn parse(source: &str) -> MathNode {
    let mut parser = Parser { bytes: source.as_bytes(), source, pos: 0, alphabet: Alphabet::Math };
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
    /// The style letters and digits are set in here: [`Alphabet::Math`], or the one a font command such as
    /// `\mathbf{…}` sets for its argument.
    alphabet: Alphabet,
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
                        Some(prev) => prev.followed_by(prime),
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

    /// The argument of a command or a script: the group in braces, or the one atom, that follows. Past the cap a
    /// command there is taken as written, as a group is.
    fn parse_arg(&mut self, depth: usize) -> MathNode {
        self.skip_spaces();
        let next = self.peek();
        if next == Some('{') {
            self.bump();
            return self.parse_row(depth, Stop::Brace);
        }

        // Its own arguments nest again with no brace between, where no row checks the cap.
        let is_past_cap = depth >= MOST_MATH_DEPTH;
        let is_command = next == Some('\\');
        if is_past_cap && is_command {
            return self.consume_flat_command();
        }

        self.parse_atom(depth).unwrap_or_else(|| MathNode::Row(Vec::new()))
    }

    /// The command that follows as plain text, its backslash too, its arguments left for what reads on after it.
    fn consume_flat_command(&mut self) -> MathNode {
        let start = self.pos;
        self.bump();
        let _ = self.read_command_name();

        MathNode::Atom { text: Str::copy_str(&self.source[start..self.pos]), style: AtomStyle::Text }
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
                    let mut within = Parser { bytes: inner.as_bytes(), source: inner, pos: 0, alphabet: self.alphabet };
                    return Some(within.parse_row(depth, Stop::Eof));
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
                let digits = self.alphabet.style(&self.source[start..self.pos]);
                Some(MathNode::Atom { text: Str::from_owned(digits), style: AtomStyle::Number })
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
            '*' => {
                self.bump();
                Some(MathNode::Atom { text: Str::from_static("\u{2217}"), style: AtomStyle::Operator })
            }
            _ => {
                self.bump();
                let styled = self.alphabet.styled(ch);
                let style = match (ch.is_alphabetic(), self.alphabet) {
                    (true, Alphabet::Roman) | (false, _) => AtomStyle::Text,
                    (true, _) => AtomStyle::Variable,
                };
                Some(MathNode::Atom { text: text!("{styled}"), style })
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
            "frac" => self.parse_frac(FracStyle::Auto, true, depth),
            "dfrac" => self.parse_frac(FracStyle::Display, true, depth),
            "tfrac" => self.parse_frac(FracStyle::Text, true, depth),
            "cfrac" => {
                // `\cfrac[l]` and `\cfrac[r]` set the numerator to one side; it is centred here, as by default.
                let _ = self.parse_bracket_opt(depth + 1);
                self.parse_frac(FracStyle::Continued, true, depth)
            }
            "binom" | "dbinom" | "tbinom" => {
                let frac = self.parse_frac(FracStyle::Auto, false, depth);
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
            "text" | "textrm" | "textup" | "textnormal" | "mbox" => self.text_literal(Alphabet::Roman),
            "textit" => self.text_literal(Alphabet::Italic),
            "textbf" => self.text_literal(Alphabet::Bold),
            "textsf" => self.text_literal(Alphabet::SansSerif),
            "texttt" => self.text_literal(Alphabet::Monospace),
            "operatorname" | "operatorname*" => {
                // A named operator is upright, with a thin space after it, as `\sin` is.
                let named = self.text_literal(Alphabet::Roman);
                MathNode::Row(vec![named, MathNode::Space(THIN_SPACE)])
            }
            "mathrm" | "mathup" | "mathnormal" => self.styled_arg(Alphabet::Roman, depth),
            "mathit" => self.styled_arg(Alphabet::Italic, depth),
            "mathbf" => self.styled_arg(Alphabet::Bold, depth),
            "boldsymbol" | "bm" => self.styled_arg(Alphabet::BoldItalic, depth),
            "mathcal" | "mathscr" => self.styled_arg(Alphabet::Script, depth),
            "mathfrak" => self.styled_arg(Alphabet::Fraktur, depth),
            "mathbb" => self.styled_arg(Alphabet::DoubleStruck, depth),
            "mathsf" => self.styled_arg(Alphabet::SansSerif, depth),
            "mathtt" => self.styled_arg(Alphabet::Monospace, depth),
            "pmod" => {
                let modulus = self.parse_arg(depth + 1);
                MathNode::Row(vec![
                    MathNode::Space(1.0),
                    MathNode::Atom { text: Str::from_static("(mod"), style: AtomStyle::Text },
                    MathNode::Space(THIN_SPACE * 2.0),
                    modulus,
                    MathNode::Atom { text: Str::from_static(")"), style: AtomStyle::Text },
                ])
            }
            "middle" => {
                let delimiter = self.parse_delimiter();
                MathNode::Atom { text: Str::from_static(delimiter_str(delimiter, true)), style: AtomStyle::Operator }
            }
            "limits" | "nolimits" | "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" | "nonumber"
            | "notag" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "Bigl" | "biggl" | "Biggl" | "bigr" | "Bigr"
            | "biggr" | "Biggr" | "bigm" | "Bigm" | "biggm" | "Biggm" => MathNode::Row(Vec::new()),
            _ => match lookup(name) {
                Some(Command::Symbol(sym, style)) => {
                    // A Greek letter takes the style its group sets, as a Latin one does; under TeX's own, only a
                    // variable's letters are slanted, and a named function such as `sin` stays upright.
                    let variable = style == AtomStyle::Variable;
                    let set_in_a_style = style == AtomStyle::Text && self.alphabet != Alphabet::Math;

                    if variable || set_in_a_style {
                        MathNode::Atom { text: Str::from_owned(self.alphabet.style(sym)), style }
                    } else {
                        MathNode::Atom { text: Str::from_static(sym), style }
                    }
                }
                Some(Command::BigOp(sym)) => MathNode::BigOp { symbol: Str::from_static(sym), sub: None, sup: None },
                Some(Command::Accent(kind)) => {
                    let base = Box::new(self.parse_arg(depth + 1));
                    MathNode::Accent { kind, base }
                }
                Some(Command::Space(ems)) => MathNode::Space(ems),
                None => MathNode::Atom { text: text!("\\{name}"), style: AtomStyle::Unrecognised },
            },
        }
    }

    /// A fraction's numerator and denominator, sized as `style` says, with its rule when `ruled`.
    fn parse_frac(&mut self, style: FracStyle, ruled: bool, depth: usize) -> MathNode {
        let numerator = Box::new(self.parse_arg(depth + 1));
        let denominator = Box::new(self.parse_arg(depth + 1));

        MathNode::Frac { numerator, denominator, ruled, style }
    }

    /// The argument of a font command such as `\mathbf{…}`, parsed as math with its letters in `alphabet`.
    fn styled_arg(&mut self, alphabet: Alphabet, depth: usize) -> MathNode {
        let outer = mem::replace(&mut self.alphabet, alphabet);
        let styled = self.parse_arg(depth + 1);
        self.alphabet = outer;

        styled
    }

    /// The argument of a text command such as `\text{…}`, read as prose, its spaces kept, in `alphabet`.
    fn text_literal(&mut self, alphabet: Alphabet) -> MathNode {
        let prose = alphabet.style(self.read_braced_literal());

        MathNode::Atom { text: Str::from_owned(prose), style: AtomStyle::Text }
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
            Some('<' | '>') => {
                self.bump();
                Delimiter::Angle
            }
            Some('\\') => {
                self.bump();
                match self.read_command_name() {
                    "{" | "}" | "lbrace" | "rbrace" => Delimiter::Brace,
                    "|" | "Vert" | "lVert" | "rVert" => Delimiter::DoubleBar,
                    "langle" | "rangle" => Delimiter::Angle,
                    "lvert" | "rvert" | "vert" | "mid" => Delimiter::Bar,
                    "lceil" | "rceil" => Delimiter::Ceil,
                    "lfloor" | "rfloor" => Delimiter::Floor,
                    "lbrack" | "rbrack" => Delimiter::Bracket,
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
