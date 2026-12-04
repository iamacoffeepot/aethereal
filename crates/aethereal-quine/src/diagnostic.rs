//! Structured source spans and compiler diagnostics (ADR-0066).

use aethereal_data::{Plain, Str};

/// Byte offset and 1-based line/column span inside a Quine source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.quine.span")]
pub struct Span {
    /// Start byte offset (inclusive).
    pub start: u32,
    /// End byte offset (exclusive).
    pub end: u32,
    /// 1-based starting line number (`0` when synthetic/unavailable).
    pub line: u32,
    /// 1-based starting column number (`0` when synthetic/unavailable).
    pub column: u32,
}

impl Span {
    /// Synthetic zero span when no source location is available.
    pub const ZERO: Self = Self { start: 0, end: 0, line: 0, column: 0 };

    /// Constructs a span with explicit byte offsets and 1-based line/column coordinates.
    #[must_use]
    pub const fn new(start: u32, end: u32, line: u32, column: u32) -> Self {
        Self { start, end, line, column }
    }
}

/// Structured compiler error or warning returned by Quine for UI editors and automated repair loops.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.quine.diagnostic")]
pub struct Diagnostic {
    /// Source location of the error.
    pub span: Span,
    /// Stable diagnostic code (e.g. `"Q0001"`).
    pub code: Str,
    /// Human-readable error explanation.
    pub message: Str,
    /// Optional suggested fix or hint.
    pub hint: Option<Str>,
}

impl Diagnostic {
    /// Constructs a diagnostic without a hint.
    #[must_use]
    pub fn error(span: Span, code: &str, message: impl AsRef<str>) -> Self {
        Self { span, code: Str::copy_str(code), message: Str::copy_str(message.as_ref()), hint: None }
    }

    /// Attaches a hint to this diagnostic.
    #[must_use]
    pub fn with_hint(mut self, hint: impl AsRef<str>) -> Self {
        self.hint = Some(Str::copy_str(hint.as_ref()));
        self
    }
}
