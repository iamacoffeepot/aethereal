//! Structured AST for LaTeX math expressions parsed by [`super::parse()`].

use aethereal_data::Str;

/// Typographic role of a leaf math atom, controlling its spacing. Its letters' style, italic, bold, script, or any
/// other, is in its characters (see [`super::Alphabet`]), as `Font::Math` is one face.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomStyle {
    /// Mathematical variable (e.g. `𝑥`, `𝑦`, `𝑓`), with a little room after its slanted letter.
    Variable,
    /// Numeric literal (set upright, e.g. `42`, `3.14`).
    Number,
    /// Binary or relational operator with symmetric breathing space (e.g. `+`, `=`, `≤`).
    Operator,
    /// Named operator or upright roman text (e.g. `sin`, `cos`, `lim`, `\text{...}`).
    Text,
    /// Punctuation with trailing space (e.g. `,`, `;`).
    Punctuation,
    /// A command the parser does not know, shown as written, its backslash too, so the reader sees the source.
    Unrecognised,
}

/// How a fraction's terms are sized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FracStyle {
    /// `\frac`: display-sized in a display equation, script-sized inline.
    Auto,
    /// `\dfrac`: display-sized wherever it stands.
    Display,
    /// `\tfrac`: script-sized wherever it stands.
    Text,
    /// `\cfrac`: a continued fraction, its terms at full size, so each level nested in its denominator stays as large
    /// as the one above it.
    Continued,
}

/// Enclosing delimiter pair for `\left...\right` groups and matrices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    None,
    Paren,
    Bracket,
    Brace,
    Bar,
    DoubleBar,
    Angle,
    Ceil,
    Floor,
}

/// Diacritic or bar accent positioned over or under a math expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccentKind {
    Bar,
    Overline,
    Underline,
    Hat,
    Tilde,
    Vec,
    Dot,
    Ddot,
}

/// Environment kind for multi-row math grids (`pmatrix`, `bmatrix`, `cases`, `aligned`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixKind {
    Plain,
    Paren,
    Bracket,
    Brace,
    Bar,
    DoubleBar,
    Cases,
    Aligned,
}

/// One node in a parsed LaTeX math expression tree.
#[derive(Debug, Clone, PartialEq)]
pub enum MathNode {
    /// Horizontal sequence of math nodes sharing a common baseline.
    Row(Vec<Self>),
    /// Leaf run of glyphs in a single typographic role.
    Atom { text: Str, style: AtomStyle },
    /// Stacked numerator over denominator, optionally separated by a horizontal fraction bar.
    Frac { numerator: Box<Self>, denominator: Box<Self>, ruled: bool, style: FracStyle },
    /// Square or nth root with optional root index and horizontal overbar.
    Sqrt { index: Option<Box<Self>>, radicand: Box<Self> },
    /// Base expression with optional subscript and/or superscript.
    Script { base: Box<Self>, sub: Option<Box<Self>>, sup: Option<Box<Self>> },
    /// Large operator (`∑`, `∏`, `∫`, `lim`) whose limits stack above/below in display mode.
    BigOp { symbol: Str, sub: Option<Box<Self>>, sup: Option<Box<Self>> },
    /// Stretched delimiter pair surrounding an inner expression.
    Delimited { left: Delimiter, right: Delimiter, inner: Box<Self> },
    /// Accent or bar drawn above or below a base expression.
    Accent { kind: AccentKind, base: Box<Self> },
    /// Multi-row aligned grid or matrix with optional enclosing delimiters.
    Matrix { kind: MatrixKind, rows: Vec<Vec<Self>> },
    /// Explicit horizontal spacing in units of the current em size: negative for `\!`, which pulls its neighbours
    /// together.
    Space(f32),
}

impl MathNode {
    /// Simplifies a list of nodes into an empty row, a single node, or a `Row`.
    #[must_use]
    pub fn row(mut items: Vec<Self>) -> Self {
        match items.len() {
            1 => items.pop().unwrap_or_else(|| Self::Row(Vec::new())),
            _ => Self::Row(items),
        }
    }

    /// It with `next` after it, in one row: a row takes `next` in, so a run added to one at a time stays one row deep.
    #[must_use]
    pub fn followed_by(self, next: Self) -> Self {
        match self {
            Self::Row(mut items) => {
                items.push(next);
                Self::Row(items)
            }
            first => Self::Row(vec![first, next]),
        }
    }
}
