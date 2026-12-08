//! TeX control-sequence symbol tables and compact inline Unicode math formatting.
//!
//! Math is set in `Font::Math`, Libertinus Math, and every character emitted here is one it draws (the tests check each
//! against its character map), so math never produces missing-glyph boxes.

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
        // Lowercase Greek, set italic; `\epsilon`, `\phi` and their kin are the lunate and stroked forms TeX draws.
        "alpha" => Command::Symbol("\u{03b1}", AtomStyle::Variable),
        "beta" => Command::Symbol("\u{03b2}", AtomStyle::Variable),
        "gamma" => Command::Symbol("\u{03b3}", AtomStyle::Variable),
        "delta" => Command::Symbol("\u{03b4}", AtomStyle::Variable),
        "epsilon" => Command::Symbol("\u{03f5}", AtomStyle::Variable),
        "varepsilon" => Command::Symbol("\u{03b5}", AtomStyle::Variable),
        "zeta" => Command::Symbol("\u{03b6}", AtomStyle::Variable),
        "eta" => Command::Symbol("\u{03b7}", AtomStyle::Variable),
        "theta" => Command::Symbol("\u{03b8}", AtomStyle::Variable),
        "vartheta" => Command::Symbol("\u{03d1}", AtomStyle::Variable),
        "iota" => Command::Symbol("\u{03b9}", AtomStyle::Variable),
        "kappa" => Command::Symbol("\u{03ba}", AtomStyle::Variable),
        "varkappa" => Command::Symbol("\u{03f0}", AtomStyle::Variable),
        "lambda" => Command::Symbol("\u{03bb}", AtomStyle::Variable),
        "mu" => Command::Symbol("\u{03bc}", AtomStyle::Variable),
        "nu" => Command::Symbol("\u{03bd}", AtomStyle::Variable),
        "xi" => Command::Symbol("\u{03be}", AtomStyle::Variable),
        "omicron" => Command::Symbol("\u{03bf}", AtomStyle::Variable),
        "pi" => Command::Symbol("\u{03c0}", AtomStyle::Variable),
        "varpi" => Command::Symbol("\u{03d6}", AtomStyle::Variable),
        "rho" => Command::Symbol("\u{03c1}", AtomStyle::Variable),
        "varrho" => Command::Symbol("\u{03f1}", AtomStyle::Variable),
        "sigma" => Command::Symbol("\u{03c3}", AtomStyle::Variable),
        "varsigma" => Command::Symbol("\u{03c2}", AtomStyle::Variable),
        "tau" => Command::Symbol("\u{03c4}", AtomStyle::Variable),
        "upsilon" => Command::Symbol("\u{03c5}", AtomStyle::Variable),
        "phi" => Command::Symbol("\u{03d5}", AtomStyle::Variable),
        "varphi" => Command::Symbol("\u{03c6}", AtomStyle::Variable),
        "chi" => Command::Symbol("\u{03c7}", AtomStyle::Variable),
        "psi" => Command::Symbol("\u{03c8}", AtomStyle::Variable),
        "omega" => Command::Symbol("\u{03c9}", AtomStyle::Variable),

        // Uppercase Greek, set upright
        "Gamma" => Command::Symbol("\u{0393}", AtomStyle::Text),
        "Delta" => Command::Symbol("\u{0394}", AtomStyle::Text),
        "Theta" => Command::Symbol("\u{0398}", AtomStyle::Text),
        "Lambda" => Command::Symbol("\u{039b}", AtomStyle::Text),
        "Xi" => Command::Symbol("\u{039e}", AtomStyle::Text),
        "Pi" => Command::Symbol("\u{03a0}", AtomStyle::Text),
        "Sigma" => Command::Symbol("\u{03a3}", AtomStyle::Text),
        "Upsilon" => Command::Symbol("\u{03a5}", AtomStyle::Text),
        "Phi" => Command::Symbol("\u{03a6}", AtomStyle::Text),
        "Psi" => Command::Symbol("\u{03a8}", AtomStyle::Text),
        "Omega" => Command::Symbol("\u{03a9}", AtomStyle::Text),

        // Big operators
        "sum" => Command::BigOp("\u{2211}"),
        "prod" => Command::BigOp("\u{220f}"),
        "coprod" => Command::BigOp("\u{2210}"),
        "int" => Command::BigOp("\u{222b}"),
        "iint" => Command::BigOp("\u{222c}"),
        "iiint" => Command::BigOp("\u{222d}"),
        "oint" => Command::BigOp("\u{222e}"),
        "oiint" => Command::BigOp("\u{222f}"),
        "bigcup" => Command::BigOp("\u{22c3}"),
        "bigcap" => Command::BigOp("\u{22c2}"),
        "bigoplus" => Command::BigOp("\u{2a01}"),
        "bigotimes" => Command::BigOp("\u{2a02}"),
        "bigvee" => Command::BigOp("\u{22c1}"),
        "bigwedge" => Command::BigOp("\u{22c0}"),
        "bigsqcup" => Command::BigOp("\u{2a06}"),
        "lim" => Command::BigOp("lim"),
        "limsup" => Command::BigOp("lim sup"),
        "liminf" => Command::BigOp("lim inf"),
        "sup" => Command::BigOp("sup"),
        "inf" => Command::BigOp("inf"),
        "max" => Command::BigOp("max"),
        "min" => Command::BigOp("min"),
        "argmax" => Command::BigOp("arg max"),
        "argmin" => Command::BigOp("arg min"),
        "det" => Command::BigOp("det"),
        "gcd" => Command::BigOp("gcd"),
        "Pr" => Command::BigOp("Pr"),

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
        "coth" => Command::Symbol("coth", AtomStyle::Text),
        "log" => Command::Symbol("log", AtomStyle::Text),
        "lg" => Command::Symbol("lg", AtomStyle::Text),
        "ln" => Command::Symbol("ln", AtomStyle::Text),
        "exp" => Command::Symbol("exp", AtomStyle::Text),
        "dim" => Command::Symbol("dim", AtomStyle::Text),
        "ker" => Command::Symbol("ker", AtomStyle::Text),
        "deg" => Command::Symbol("deg", AtomStyle::Text),
        "arg" => Command::Symbol("arg", AtomStyle::Text),
        "hom" => Command::Symbol("hom", AtomStyle::Text),
        "tr" => Command::Symbol("tr", AtomStyle::Text),
        "sgn" => Command::Symbol("sgn", AtomStyle::Text),
        "mod" | "bmod" => Command::Symbol("mod", AtomStyle::Operator),

        // Binary operators
        "pm" => Command::Symbol("\u{00b1}", AtomStyle::Operator),
        "mp" => Command::Symbol("\u{2213}", AtomStyle::Operator),
        "times" => Command::Symbol("\u{00d7}", AtomStyle::Operator),
        "cdot" => Command::Symbol("\u{22c5}", AtomStyle::Operator),
        "bullet" => Command::Symbol("\u{2219}", AtomStyle::Operator),
        "ast" => Command::Symbol("\u{2217}", AtomStyle::Operator),
        "star" => Command::Symbol("\u{22c6}", AtomStyle::Operator),
        "circ" => Command::Symbol("\u{2218}", AtomStyle::Operator),
        "div" => Command::Symbol("\u{00f7}", AtomStyle::Operator),
        "setminus" | "smallsetminus" => Command::Symbol("\u{2216}", AtomStyle::Operator),
        "cup" => Command::Symbol("\u{222a}", AtomStyle::Operator),
        "cap" => Command::Symbol("\u{2229}", AtomStyle::Operator),
        "sqcup" => Command::Symbol("\u{2294}", AtomStyle::Operator),
        "sqcap" => Command::Symbol("\u{2293}", AtomStyle::Operator),
        "uplus" => Command::Symbol("\u{228e}", AtomStyle::Operator),
        "oplus" => Command::Symbol("\u{2295}", AtomStyle::Operator),
        "ominus" => Command::Symbol("\u{2296}", AtomStyle::Operator),
        "otimes" => Command::Symbol("\u{2297}", AtomStyle::Operator),
        "oslash" => Command::Symbol("\u{2298}", AtomStyle::Operator),
        "odot" => Command::Symbol("\u{2299}", AtomStyle::Operator),
        "wedge" | "land" => Command::Symbol("\u{2227}", AtomStyle::Operator),
        "vee" | "lor" => Command::Symbol("\u{2228}", AtomStyle::Operator),
        "wr" => Command::Symbol("\u{2240}", AtomStyle::Operator),
        "dagger" => Command::Symbol("\u{2020}", AtomStyle::Operator),
        "ddagger" => Command::Symbol("\u{2021}", AtomStyle::Operator),

        // Relations
        "neq" | "ne" => Command::Symbol("\u{2260}", AtomStyle::Operator),
        "leq" | "le" => Command::Symbol("\u{2264}", AtomStyle::Operator),
        "geq" | "ge" => Command::Symbol("\u{2265}", AtomStyle::Operator),
        "leqslant" => Command::Symbol("\u{2a7d}", AtomStyle::Operator),
        "geqslant" => Command::Symbol("\u{2a7e}", AtomStyle::Operator),
        "ll" => Command::Symbol("\u{226a}", AtomStyle::Operator),
        "gg" => Command::Symbol("\u{226b}", AtomStyle::Operator),
        "prec" => Command::Symbol("\u{227a}", AtomStyle::Operator),
        "succ" => Command::Symbol("\u{227b}", AtomStyle::Operator),
        "preceq" => Command::Symbol("\u{2aaf}", AtomStyle::Operator),
        "succeq" => Command::Symbol("\u{2ab0}", AtomStyle::Operator),
        "equiv" => Command::Symbol("\u{2261}", AtomStyle::Operator),
        "approx" => Command::Symbol("\u{2248}", AtomStyle::Operator),
        "simeq" => Command::Symbol("\u{2243}", AtomStyle::Operator),
        "cong" => Command::Symbol("\u{2245}", AtomStyle::Operator),
        "sim" => Command::Symbol("\u{223c}", AtomStyle::Operator),
        "propto" => Command::Symbol("\u{221d}", AtomStyle::Operator),
        "doteq" => Command::Symbol("\u{2250}", AtomStyle::Operator),
        "coloneqq" => Command::Symbol("\u{2254}", AtomStyle::Operator),
        "triangleq" => Command::Symbol("\u{225c}", AtomStyle::Operator),
        "in" => Command::Symbol("\u{2208}", AtomStyle::Operator),
        "notin" => Command::Symbol("\u{2209}", AtomStyle::Operator),
        "ni" | "owns" => Command::Symbol("\u{220b}", AtomStyle::Operator),
        "subset" => Command::Symbol("\u{2282}", AtomStyle::Operator),
        "supset" => Command::Symbol("\u{2283}", AtomStyle::Operator),
        "subseteq" => Command::Symbol("\u{2286}", AtomStyle::Operator),
        "supseteq" => Command::Symbol("\u{2287}", AtomStyle::Operator),
        "subsetneq" => Command::Symbol("\u{228a}", AtomStyle::Operator),
        "supsetneq" => Command::Symbol("\u{228b}", AtomStyle::Operator),
        "mid" => Command::Symbol("\u{2223}", AtomStyle::Operator),
        "nmid" => Command::Symbol("\u{2224}", AtomStyle::Operator),
        "parallel" => Command::Symbol("\u{2225}", AtomStyle::Operator),
        "nparallel" => Command::Symbol("\u{2226}", AtomStyle::Operator),
        "perp" => Command::Symbol("\u{22a5}", AtomStyle::Operator),
        "vdash" => Command::Symbol("\u{22a2}", AtomStyle::Operator),
        "dashv" => Command::Symbol("\u{22a3}", AtomStyle::Operator),
        "models" | "vDash" => Command::Symbol("\u{22a8}", AtomStyle::Operator),
        "asymp" => Command::Symbol("\u{224d}", AtomStyle::Operator),

        // Arrows
        "to" | "rightarrow" => Command::Symbol("\u{2192}", AtomStyle::Operator),
        "gets" | "leftarrow" => Command::Symbol("\u{2190}", AtomStyle::Operator),
        "leftrightarrow" => Command::Symbol("\u{2194}", AtomStyle::Operator),
        "Rightarrow" => Command::Symbol("\u{21d2}", AtomStyle::Operator),
        "Leftarrow" => Command::Symbol("\u{21d0}", AtomStyle::Operator),
        "Leftrightarrow" => Command::Symbol("\u{21d4}", AtomStyle::Operator),
        "implies" | "Longrightarrow" => Command::Symbol("\u{27f9}", AtomStyle::Operator),
        "impliedby" | "Longleftarrow" => Command::Symbol("\u{27f8}", AtomStyle::Operator),
        "iff" | "Longleftrightarrow" => Command::Symbol("\u{27fa}", AtomStyle::Operator),
        "longrightarrow" => Command::Symbol("\u{27f6}", AtomStyle::Operator),
        "longleftarrow" => Command::Symbol("\u{27f5}", AtomStyle::Operator),
        "longleftrightarrow" => Command::Symbol("\u{27f7}", AtomStyle::Operator),
        "mapsto" => Command::Symbol("\u{21a6}", AtomStyle::Operator),
        "longmapsto" => Command::Symbol("\u{27fc}", AtomStyle::Operator),
        "uparrow" => Command::Symbol("\u{2191}", AtomStyle::Operator),
        "downarrow" => Command::Symbol("\u{2193}", AtomStyle::Operator),
        "updownarrow" => Command::Symbol("\u{2195}", AtomStyle::Operator),
        "Uparrow" => Command::Symbol("\u{21d1}", AtomStyle::Operator),
        "Downarrow" => Command::Symbol("\u{21d3}", AtomStyle::Operator),
        "hookrightarrow" => Command::Symbol("\u{21aa}", AtomStyle::Operator),
        "hookleftarrow" => Command::Symbol("\u{21a9}", AtomStyle::Operator),
        "rightharpoonup" => Command::Symbol("\u{21c0}", AtomStyle::Operator),
        "leftharpoonup" => Command::Symbol("\u{21bc}", AtomStyle::Operator),
        "rightleftharpoons" => Command::Symbol("\u{21cc}", AtomStyle::Operator),
        "nearrow" => Command::Symbol("\u{2197}", AtomStyle::Operator),
        "searrow" => Command::Symbol("\u{2198}", AtomStyle::Operator),
        "nwarrow" => Command::Symbol("\u{2196}", AtomStyle::Operator),
        "swarrow" => Command::Symbol("\u{2199}", AtomStyle::Operator),

        // Logic
        "forall" => Command::Symbol("\u{2200}", AtomStyle::Text),
        "exists" => Command::Symbol("\u{2203}", AtomStyle::Text),
        "nexists" => Command::Symbol("\u{2204}", AtomStyle::Text),
        "neg" | "lnot" => Command::Symbol("\u{00ac}", AtomStyle::Text),
        "top" => Command::Symbol("\u{22a4}", AtomStyle::Text),
        "bot" => Command::Symbol("\u{22a5}", AtomStyle::Text),
        "therefore" => Command::Symbol("\u{2234}", AtomStyle::Text),
        "because" => Command::Symbol("\u{2235}", AtomStyle::Text),

        // Letterlike symbols and constants
        "infty" => Command::Symbol("\u{221e}", AtomStyle::Number),
        "partial" => Command::Symbol("\u{2202}", AtomStyle::Text),
        "nabla" => Command::Symbol("\u{2207}", AtomStyle::Text),
        "hbar" | "hslash" => Command::Symbol("\u{210f}", AtomStyle::Text),
        "ell" => Command::Symbol("\u{2113}", AtomStyle::Text),
        "Re" => Command::Symbol("\u{211c}", AtomStyle::Text),
        "Im" => Command::Symbol("\u{2111}", AtomStyle::Text),
        "aleph" => Command::Symbol("\u{2135}", AtomStyle::Text),
        "beth" => Command::Symbol("\u{2136}", AtomStyle::Text),
        "wp" => Command::Symbol("\u{2118}", AtomStyle::Text),
        "emptyset" | "varnothing" => Command::Symbol("\u{2205}", AtomStyle::Number),
        "imath" => Command::Symbol("\u{1d6a4}", AtomStyle::Text),
        "jmath" => Command::Symbol("\u{1d6a5}", AtomStyle::Text),
        "angle" => Command::Symbol("\u{2220}", AtomStyle::Text),
        "measuredangle" => Command::Symbol("\u{2221}", AtomStyle::Text),
        "triangle" => Command::Symbol("\u{25b3}", AtomStyle::Text),
        "square" | "Box" => Command::Symbol("\u{25a1}", AtomStyle::Text),
        "degree" => Command::Symbol("\u{00b0}", AtomStyle::Text),
        "prime" => Command::Symbol("\u{2032}", AtomStyle::Text),
        "flat" => Command::Symbol("\u{266d}", AtomStyle::Text),
        "sharp" => Command::Symbol("\u{266f}", AtomStyle::Text),
        "natural" => Command::Symbol("\u{266e}", AtomStyle::Text),
        "checkmark" => Command::Symbol("\u{2713}", AtomStyle::Text),
        "S" => Command::Symbol("\u{00a7}", AtomStyle::Text),
        "P" => Command::Symbol("\u{00b6}", AtomStyle::Text),
        "copyright" => Command::Symbol("\u{00a9}", AtomStyle::Text),

        // Dots
        "ldots" | "dots" | "dotsc" | "dotso" => Command::Symbol("\u{2026}", AtomStyle::Punctuation),
        "cdots" | "dotsb" | "dotsm" | "dotsi" => Command::Symbol("\u{22ef}", AtomStyle::Punctuation),
        "vdots" => Command::Symbol("\u{22ee}", AtomStyle::Punctuation),
        "ddots" => Command::Symbol("\u{22f1}", AtomStyle::Punctuation),
        "colon" => Command::Symbol(":", AtomStyle::Punctuation),

        // Delimiters standing alone, and escaped characters
        "langle" => Command::Symbol("\u{27e8}", AtomStyle::Text),
        "rangle" => Command::Symbol("\u{27e9}", AtomStyle::Text),
        "lceil" => Command::Symbol("\u{2308}", AtomStyle::Text),
        "rceil" => Command::Symbol("\u{2309}", AtomStyle::Text),
        "lfloor" => Command::Symbol("\u{230a}", AtomStyle::Text),
        "rfloor" => Command::Symbol("\u{230b}", AtomStyle::Text),
        "lvert" | "rvert" | "vert" => Command::Symbol("|", AtomStyle::Text),
        "Vert" | "lVert" | "rVert" | "|" => Command::Symbol("\u{2016}", AtomStyle::Text),
        "lbrace" | "{" => Command::Symbol("{", AtomStyle::Text),
        "rbrace" | "}" => Command::Symbol("}", AtomStyle::Text),
        "lbrack" => Command::Symbol("[", AtomStyle::Text),
        "rbrack" => Command::Symbol("]", AtomStyle::Text),
        "backslash" => Command::Symbol("\\", AtomStyle::Text),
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

        // Explicit spacing, in TeX's eighteenths of an em; `\\` outside an environment breaks no line here.
        "," | "thinspace" => Command::Space(3.0 / 18.0),
        ":" | ">" | "medspace" => Command::Space(4.0 / 18.0),
        ";" | "thickspace" => Command::Space(5.0 / 18.0),
        " " | "space" => Command::Space(6.0 / 18.0),
        "!" | "negthinspace" => Command::Space(-3.0 / 18.0),
        "enspace" => Command::Space(0.5),
        "quad" => Command::Space(1.0),
        "qquad" => Command::Space(2.0),
        "\\" => Command::Space(0.0),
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
            AtomStyle::Variable | AtomStyle::Number | AtomStyle::Text | AtomStyle::Unrecognised => {
                out.push_str(text.as_str());
            }
        },
        MathNode::Frac { numerator, denominator, ruled, .. } => {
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
        (Delimiter::DoubleBar, _) => "\u{2016}",
        (Delimiter::Angle, true) => "\u{27e8}",
        (Delimiter::Angle, false) => "\u{27e9}",
        (Delimiter::Ceil, true) => "\u{2308}",
        (Delimiter::Ceil, false) => "\u{2309}",
        (Delimiter::Floor, true) => "\u{230a}",
        (Delimiter::Floor, false) => "\u{230b}",
    }
}
