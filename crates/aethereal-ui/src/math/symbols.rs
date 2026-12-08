//! TeX control-sequence symbol tables and compact inline Unicode math formatting.
//!
//! Every Unicode glyph emitted here is verified present in the bundled `IBMPlexSans-Regular` font so math never
//! produces missing-glyph tofu boxes.

use super::ast::{AccentKind, AtomStyle, Delimiter, MathNode, MatrixKind};
use super::parse::parse;
use aethereal_data::Str;

/// Classification of a recognized TeX control sequence.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command<'a> {
    Symbol(&'a str, AtomStyle),
    BigOp(&'a str),
    Accent(AccentKind),
    Space(f32),
}

/// Resolves a TeX command name (without leading backslash) to a symbol, operator, accent, or space.
#[must_use]
#[allow(clippy::too_many_lines, reason = "flat static TeX command symbol lookup table")]
pub fn lookup(name: &str) -> Option<Command<'static>> {
    let cmd = match name {
        // Lowercase Greek
        "alpha" => Command::Symbol("\u{03b1}", AtomStyle::Variable),
        "beta" => Command::Symbol("\u{03b2}", AtomStyle::Variable),
        "gamma" => Command::Symbol("\u{03b3}", AtomStyle::Variable),
        "delta" => Command::Symbol("\u{03b4}", AtomStyle::Variable),
        "epsilon" | "varepsilon" => Command::Symbol("\u{03b5}", AtomStyle::Variable),
        "zeta" => Command::Symbol("\u{03b6}", AtomStyle::Variable),
        "eta" => Command::Symbol("\u{03b7}", AtomStyle::Variable),
        "theta" | "vartheta" => Command::Symbol("\u{03b8}", AtomStyle::Variable),
        "iota" => Command::Symbol("\u{03b9}", AtomStyle::Variable),
        "kappa" => Command::Symbol("\u{03ba}", AtomStyle::Variable),
        "lambda" => Command::Symbol("\u{03bb}", AtomStyle::Variable),
        "mu" => Command::Symbol("\u{03bc}", AtomStyle::Variable),
        "nu" => Command::Symbol("\u{03bd}", AtomStyle::Variable),
        "xi" => Command::Symbol("\u{03be}", AtomStyle::Variable),
        "pi" | "varpi" => Command::Symbol("\u{03c0}", AtomStyle::Variable),
        "rho" | "varrho" => Command::Symbol("\u{03c1}", AtomStyle::Variable),
        "sigma" | "varsigma" => Command::Symbol("\u{03c3}", AtomStyle::Variable),
        "tau" => Command::Symbol("\u{03c4}", AtomStyle::Variable),
        "upsilon" => Command::Symbol("\u{03c5}", AtomStyle::Variable),
        "phi" | "varphi" => Command::Symbol("\u{03c6}", AtomStyle::Variable),
        "chi" => Command::Symbol("\u{03c7}", AtomStyle::Variable),
        "psi" => Command::Symbol("\u{03c8}", AtomStyle::Variable),
        "omega" => Command::Symbol("\u{03c9}", AtomStyle::Variable),

        // Uppercase Greek
        "Gamma" => Command::Symbol("\u{0393}", AtomStyle::Text),
        "Delta" => Command::Symbol("\u{0394}", AtomStyle::Text),
        "Theta" => Command::Symbol("\u{0398}", AtomStyle::Text),
        "Lambda" => Command::Symbol("\u{039b}", AtomStyle::Text),
        "Xi" => Command::Symbol("\u{039e}", AtomStyle::Text),
        "Pi" => Command::Symbol("\u{03a0}", AtomStyle::Text),
        "Sigma" => Command::Symbol("\u{03a3}", AtomStyle::Text),
        "Phi" => Command::Symbol("\u{03a6}", AtomStyle::Text),
        "Psi" => Command::Symbol("\u{03a8}", AtomStyle::Text),
        "Omega" => Command::Symbol("\u{03a9}", AtomStyle::Text),

        // Big operators
        "sum" => Command::BigOp("\u{2211}"),
        "prod" => Command::BigOp("\u{220f}"),
        "int" | "oint" => Command::BigOp("\u{222b}"),
        "iint" => Command::BigOp("\u{222b}\u{222b}"),
        "iiint" => Command::BigOp("\u{222b}\u{222b}\u{222b}"),
        "lim" => Command::BigOp("lim"),
        "limsup" => Command::BigOp("lim sup"),
        "liminf" => Command::BigOp("lim inf"),
        "sup" => Command::BigOp("sup"),
        "inf" => Command::BigOp("inf"),
        "max" => Command::BigOp("max"),
        "min" => Command::BigOp("min"),
        "argmax" => Command::BigOp("arg max"),
        "argmin" => Command::BigOp("arg min"),

        // Named functions
        "sin" => Command::Symbol("sin", AtomStyle::Text),
        "cos" => Command::Symbol("cos", AtomStyle::Text),
        "tan" => Command::Symbol("tan", AtomStyle::Text),
        "cot" => Command::Symbol("cot", AtomStyle::Text),
        "sec" => Command::Symbol("sec", AtomStyle::Text),
        "csc" => Command::Symbol("csc", AtomStyle::Text),
        "arcsin" => Command::Symbol("arcsin", AtomStyle::Text),
        "arccos" => Command::Symbol("arccos", AtomStyle::Text),
        "arctan" => Command::Symbol("arctan", AtomStyle::Text),
        "sinh" => Command::Symbol("sinh", AtomStyle::Text),
        "cosh" => Command::Symbol("cosh", AtomStyle::Text),
        "tanh" => Command::Symbol("tanh", AtomStyle::Text),
        "log" => Command::Symbol("log", AtomStyle::Text),
        "ln" => Command::Symbol("ln", AtomStyle::Text),
        "exp" => Command::Symbol("exp", AtomStyle::Text),
        "det" => Command::Symbol("det", AtomStyle::Text),
        "dim" => Command::Symbol("dim", AtomStyle::Text),
        "ker" => Command::Symbol("ker", AtomStyle::Text),
        "gcd" => Command::Symbol("gcd", AtomStyle::Text),
        "deg" => Command::Symbol("deg", AtomStyle::Text),
        "arg" => Command::Symbol("arg", AtomStyle::Text),
        "Pr" => Command::Symbol("Pr", AtomStyle::Text),
        "mod" | "bmod" => Command::Symbol("mod", AtomStyle::Operator),

        // Operators, relations, arrows, and constants
        "pm" => Command::Symbol("\u{00b1}", AtomStyle::Operator),
        "mp" => Command::Symbol("\u{2212}/+", AtomStyle::Operator),
        "times" => Command::Symbol("\u{00d7}", AtomStyle::Operator),
        "cdot" | "bullet" => Command::Symbol("\u{00b7}", AtomStyle::Operator),
        "div" => Command::Symbol("\u{00f7}", AtomStyle::Operator),
        "neq" | "ne" => Command::Symbol("\u{2260}", AtomStyle::Operator),
        "leq" | "le" => Command::Symbol("\u{2264}", AtomStyle::Operator),
        "geq" | "ge" => Command::Symbol("\u{2265}", AtomStyle::Operator),
        "approx" | "simeq" | "cong" => Command::Symbol("\u{2248}", AtomStyle::Operator),
        "sim" | "propto" => Command::Symbol("~", AtomStyle::Operator),
        "equiv" => Command::Symbol("==", AtomStyle::Operator),
        "to" | "rightarrow" | "mapsto" => Command::Symbol("\u{2192}", AtomStyle::Operator),
        "leftarrow" => Command::Symbol("\u{2190}", AtomStyle::Operator),
        "leftrightarrow" => Command::Symbol("\u{2194}", AtomStyle::Operator),
        "Rightarrow" | "implies" => Command::Symbol("=>", AtomStyle::Operator),
        "Leftarrow" => Command::Symbol("<=", AtomStyle::Operator),
        "Leftrightarrow" | "iff" => Command::Symbol("<=>", AtomStyle::Operator),
        "infty" => Command::Symbol("\u{221e}", AtomStyle::Number),
        "partial" => Command::Symbol("\u{2202}", AtomStyle::Text),
        "nabla" => Command::Symbol("grad", AtomStyle::Text),
        "neg" | "lnot" => Command::Symbol("\u{00ac}", AtomStyle::Text),
        "forall" => Command::Symbol("for all", AtomStyle::Operator),
        "exists" => Command::Symbol("exists", AtomStyle::Operator),
        "in" => Command::Symbol("in", AtomStyle::Operator),
        "notin" => Command::Symbol("not in", AtomStyle::Operator),
        "subset" | "subseteq" => Command::Symbol("subset", AtomStyle::Operator),
        "cup" => Command::Symbol("U", AtomStyle::Operator),
        "cap" => Command::Symbol("n", AtomStyle::Operator),
        "emptyset" | "varnothing" => Command::Symbol("{}", AtomStyle::Number),
        "ldots" | "dots" | "cdots" | "vdots" | "ddots" => Command::Symbol("\u{2026}", AtomStyle::Punctuation),
        "circ" | "degree" => Command::Symbol("\u{00b0}", AtomStyle::Text),
        "prime" => Command::Symbol("\u{2032}", AtomStyle::Text),
        "dagger" => Command::Symbol("\u{2020}", AtomStyle::Text),
        "ddagger" => Command::Symbol("\u{2021}", AtomStyle::Text),
        "mid" => Command::Symbol("|", AtomStyle::Operator),
        "Vert" | "|" => Command::Symbol("||", AtomStyle::Text),
        "langle" => Command::Symbol("<", AtomStyle::Text),
        "rangle" => Command::Symbol(">", AtomStyle::Text),
        "{" => Command::Symbol("{", AtomStyle::Text),
        "}" => Command::Symbol("}", AtomStyle::Text),
        "%" => Command::Symbol("%", AtomStyle::Text),
        "$" => Command::Symbol("$", AtomStyle::Text),
        "_" => Command::Symbol("_", AtomStyle::Text),
        "&" => Command::Symbol("&", AtomStyle::Text),
        "#" => Command::Symbol("#", AtomStyle::Text),

        // Accents
        "bar" => Command::Accent(AccentKind::Bar),
        "overline" => Command::Accent(AccentKind::Overline),
        "underline" => Command::Accent(AccentKind::Underline),
        "hat" | "widehat" => Command::Accent(AccentKind::Hat),
        "tilde" | "widetilde" => Command::Accent(AccentKind::Tilde),
        "vec" => Command::Accent(AccentKind::Vec),
        "dot" => Command::Accent(AccentKind::Dot),
        "ddot" => Command::Accent(AccentKind::Ddot),

        // Explicit spacing
        "," => Command::Space(0.18),
        ":" | ">" => Command::Space(0.24),
        ";" | " " => Command::Space(0.30),
        "!" => Command::Space(-0.12),
        "quad" => Command::Space(1.0),
        "qquad" => Command::Space(2.0),
        _ => return None,
    };

    Some(cmd)
}

/// Formats an inline TeX math expression (`$...$`) into crisp Unicode prose for flowing `Rich` paragraphs.
#[must_use]
pub fn format_inline(source: &str) -> Str {
    let ast = parse(source);
    let mut out = String::new();
    write_inline(&ast, &mut out);
    Str::from_owned(out)
}

#[allow(clippy::too_many_lines, reason = "exhaustive inline formatter over MathNode variants")]
fn write_inline(node: &MathNode, out: &mut String) {
    match node {
        MathNode::Row(items) => {
            for item in items {
                write_inline(item, out);
            }
        }
        MathNode::Atom { text, style } => match style {
            AtomStyle::Operator => {
                if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('(') && !out.ends_with('[') {
                    out.push(' ');
                }
                out.push_str(text.as_str());
                out.push(' ');
            }
            AtomStyle::Punctuation => {
                out.push_str(text.as_str());
                out.push(' ');
            }
            AtomStyle::Variable | AtomStyle::Number | AtomStyle::Text | AtomStyle::Bold => {
                out.push_str(text.as_str());
            }
        },
        MathNode::Frac { numerator, denominator, ruled } => {
            let mut num = String::new();
            let mut den = String::new();
            write_inline(numerator, &mut num);
            write_inline(denominator, &mut den);
            let num = num.trim();
            let den = den.trim();
            if *ruled {
                write_grouped(num, out);
                out.push('/');
                write_grouped(den, out);
            } else {
                out.push('(');
                out.push_str(num);
                out.push_str(" choose ");
                out.push_str(den);
                out.push(')');
            }
        }
        MathNode::Sqrt { index, radicand } => {
            if let Some(idx) = index {
                let mut idx_text = String::new();
                write_inline(idx, &mut idx_text);
                write_script(idx_text.trim(), true, out);
            }
            out.push('\u{221a}');
            let mut body = String::new();
            write_inline(radicand, &mut body);
            write_grouped(body.trim(), out);
        }
        MathNode::Script { base, sub, sup } => {
            write_inline(base, out);
            if let Some(sub) = sub {
                let mut sub_text = String::new();
                write_inline(sub, &mut sub_text);
                write_script(sub_text.trim(), false, out);
            }
            if let Some(sup) = sup {
                let mut sup_text = String::new();
                write_inline(sup, &mut sup_text);
                write_script(sup_text.trim(), true, out);
            }
        }
        MathNode::BigOp { symbol, sub, sup } => {
            out.push_str(symbol.as_str());
            if let Some(sub) = sub {
                let mut sub_text = String::new();
                write_inline(sub, &mut sub_text);
                write_script(sub_text.trim(), false, out);
            }
            if let Some(sup) = sup {
                let mut sup_text = String::new();
                write_inline(sup, &mut sup_text);
                write_script(sup_text.trim(), true, out);
            }
            out.push(' ');
        }
        MathNode::Delimited { left, right, inner } => {
            out.push_str(delimiter_str(*left, true));
            write_inline(inner, out);
            out.push_str(delimiter_str(*right, false));
        }
        MathNode::Accent { kind, base } => {
            write_inline(base, out);
            match kind {
                AccentKind::Hat => out.push('^'),
                AccentKind::Tilde => out.push('~'),
                AccentKind::Bar | AccentKind::Overline => out.push('\u{00af}'),
                AccentKind::Vec => out.push('\u{2192}'),
                AccentKind::Dot => out.push('\u{02d9}'),
                AccentKind::Ddot => out.push_str("\u{02d9}\u{02d9}"),
                AccentKind::Underline => {}
            }
        }
        MathNode::Matrix { kind, rows } => {
            let (left, right) = matrix_delimiters(*kind);
            out.push_str(delimiter_str(left, true));
            for (row_idx, row) in rows.iter().enumerate() {
                if row_idx > 0 {
                    out.push_str("; ");
                }
                for (col_idx, cell) in row.iter().enumerate() {
                    if col_idx > 0 {
                        out.push_str(", ");
                    }
                    write_inline(cell, out);
                }
            }
            out.push_str(delimiter_str(right, false));
        }
        MathNode::Space(ems) => {
            if *ems > 0.0 && !out.ends_with(' ') {
                out.push(' ');
            }
        }
    }
}

fn write_grouped(text: &str, out: &mut String) {
    let simple = !text.is_empty() && text.chars().all(char::is_alphanumeric);
    if simple {
        out.push_str(text);
    } else {
        out.push('(');
        out.push_str(text);
        out.push(')');
    }
}

fn write_script(text: &str, is_sup: bool, out: &mut String) {
    if !text.is_empty() && text.chars().all(|ch| to_script_digit(ch, is_sup).is_some()) {
        for ch in text.chars() {
            if let Some(mapped) = to_script_digit(ch, is_sup) {
                out.push(mapped);
            }
        }
        return;
    }
    out.push(if is_sup {
        '^'
    } else {
        '_'
    });
    write_grouped(text, out);
}

const fn to_script_digit(ch: char, is_sup: bool) -> Option<char> {
    if is_sup {
        match ch {
            '0' => Some('\u{2070}'),
            '1' => Some('\u{00b9}'),
            '2' => Some('\u{00b2}'),
            '3' => Some('\u{00b3}'),
            '4' => Some('\u{2074}'),
            '5' => Some('\u{2075}'),
            '6' => Some('\u{2076}'),
            '7' => Some('\u{2077}'),
            '8' => Some('\u{2078}'),
            '9' => Some('\u{2079}'),
            _ => None,
        }
    } else {
        match ch {
            '0' => Some('\u{2080}'),
            '1' => Some('\u{2081}'),
            '2' => Some('\u{2082}'),
            '3' => Some('\u{2083}'),
            '4' => Some('\u{2084}'),
            '5' => Some('\u{2085}'),
            '6' => Some('\u{2086}'),
            '7' => Some('\u{2087}'),
            '8' => Some('\u{2088}'),
            '9' => Some('\u{2089}'),
            _ => None,
        }
    }
}

/// Returns the pair of enclosing delimiters for a matrix or alignment environment.
#[must_use]
pub const fn matrix_delimiters(kind: MatrixKind) -> (Delimiter, Delimiter) {
    match kind {
        MatrixKind::Plain | MatrixKind::Aligned => (Delimiter::None, Delimiter::None),
        MatrixKind::Paren => (Delimiter::Paren, Delimiter::Paren),
        MatrixKind::Bracket => (Delimiter::Bracket, Delimiter::Bracket),
        MatrixKind::Brace => (Delimiter::Brace, Delimiter::Brace),
        MatrixKind::Bar => (Delimiter::Bar, Delimiter::Bar),
        MatrixKind::DoubleBar => (Delimiter::DoubleBar, Delimiter::DoubleBar),
        MatrixKind::Cases => (Delimiter::Brace, Delimiter::None),
    }
}

/// Glyph string for a delimiter on the `left` or right side.
#[must_use]
pub const fn delimiter_str(delimiter: Delimiter, left: bool) -> &'static str {
    match (delimiter, left) {
        (Delimiter::None, _) => "",
        (Delimiter::Paren, true) => "(",
        (Delimiter::Paren, false) => ")",
        (Delimiter::Bracket, true) => "[",
        (Delimiter::Bracket, false) => "]",
        (Delimiter::Brace, true) => "{",
        (Delimiter::Brace, false) => "}",
        (Delimiter::Bar, _) => "|",
        (Delimiter::DoubleBar, _) => "||",
        (Delimiter::Angle, true) => "<",
        (Delimiter::Angle, false) => ">",
    }
}
