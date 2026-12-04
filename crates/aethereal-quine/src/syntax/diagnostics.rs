//! Source-location mapping and string parsing into [`Diagnostic`]s for Quine's runtime compiler (ADR-0066).

use super::{SyntaxError, validate_file};
use crate::diagnostic::{Diagnostic, Span};
use proc_macro2::Span as TokenSpan;

impl SyntaxError {
    /// Converts this syntax error into a Quine [`Diagnostic`] with 1-based line/column coordinates from `span`.
    #[must_use]
    pub fn into_diagnostic(self, source: &str) -> Diagnostic {
        Diagnostic::error(span_from_token(source, self.span), "Q0001", self.message)
    }
}

/// Computes a Quine [`Span`] from a `proc_macro2::Span` (with `span-locations` enabled) and the original source text.
#[must_use]
pub fn span_from_token(source: &str, token: TokenSpan) -> Span {
    let start_lc = token.start();
    let range = token.byte_range();
    let max_offset = u32::try_from(source.len()).unwrap_or(u32::MAX);
    let start = u32::try_from(range.start).unwrap_or(max_offset).min(max_offset);
    let end = u32::try_from(range.end).unwrap_or(max_offset).min(max_offset);
    Span::new(start, end, u32::try_from(start_lc.line).unwrap_or(1), u32::try_from(start_lc.column + 1).unwrap_or(1))
}

/// Parses `source` as a Rust module and validates that it stays inside the Quine subset.
///
/// # Errors
///
/// Returns one or more [`Diagnostic`]s on parse failure or unsupported Rust constructs.
pub fn parse_and_validate_str(source: &str) -> Result<syn::File, Vec<Diagnostic>> {
    let file = syn::parse_str::<syn::File>(source).map_err(|err| {
        let syntax = SyntaxError { span: err.span(), message: err.to_string() };
        vec![syntax.into_diagnostic(source)]
    })?;
    if let Err(errors) = validate_file(&file) {
        let diagnostics = errors.into_iter().map(|err| err.into_diagnostic(source)).collect();
        return Err(diagnostics);
    }
    Ok(file)
}
