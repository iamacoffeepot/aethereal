//! Structured AST for LaTeX math expressions parsed by [`super::parse()`].

use aethereal_data::Str;

/// Typographic role of a leaf math atom, controlling upright vs. italic slant and spacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomStyle {
    /// Mathematical variable (set italic, e.g. `x`, `y`, `f`).
    Variable,
    /// Numeric literal (set upright, e.g. `42`, `3.14`).
    Number,
    /// Binary or relational operator with symmetric breathing space (e.g. `+`, `=`, `≤`).
    Operator,
    /// Named operator or upright roman text (e.g. `sin`, `cos`, `lim`, `\text{...}`).
    Text,
    /// Bold upright math text (`\mathbf{...}`, `\mathbb{...}`).
    Bold,
    /// Punctuation with trailing space (e.g. `,`, `;`).
    Punctuation,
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
    Frac { numerator: Box<Self>, denominator: Box<Self>, ruled: bool },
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
    /// Explicit horizontal spacing in units of the current em size.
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
}
