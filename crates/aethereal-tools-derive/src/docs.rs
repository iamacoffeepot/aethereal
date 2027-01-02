//! Shared doc-comment normalization and identifier casing helpers for `aethereal-tools-derive`.

use syn::{Attribute, Expr, ExprLit, Lit, Meta};

/// Extracts and normalizes `///` doc comments from `attrs`.
///
/// Single-line continuations within a paragraph are joined with a single space, while blank doc lines preserve
/// paragraph breaks (`\n\n`). Returns `None` when no non-empty doc comments are present.
pub fn extract_doc(attrs: &[Attribute]) -> Option<String> {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut raw_lines: Vec<String> = Vec::new();

    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        let Meta::NameValue(name_value) = &attr.meta else {
            continue;
        };
        let Expr::Lit(ExprLit { lit: Lit::Str(lit), .. }) = &name_value.value else {
            continue;
        };
        raw_lines.push(lit.value());
    }

    for line in &raw_lines {
        let stripped = line.strip_prefix(' ').unwrap_or(line.as_str()).trim_end();
        if stripped.is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join(" "));
                current.clear();
            }
        } else {
            current.push(stripped);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join(" "));
    }

    if paragraphs.is_empty() {
        None
    } else {
        Some(paragraphs.join("\n\n"))
    }
}

/// Converts an ASCII `PascalCase` or `camelCase` identifier into `snake_case`.
pub fn to_snake_case(ident: &str) -> String {
    let chars: Vec<char> = ident.chars().collect();
    let mut out = String::with_capacity(ident.len() + 4);

    for (index, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                let prev = chars[index - 1];
                let next_is_lower = chars.get(index + 1).is_some_and(char::is_ascii_lowercase);
                if prev.is_ascii_lowercase() || prev.is_ascii_digit() || (prev.is_ascii_uppercase() && next_is_lower) {
                    out.push('_');
                }
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::to_snake_case;

    #[test]
    fn converts_pascal_and_acronyms_to_snake_case() {
        assert_eq!(to_snake_case("ReadLog"), "read_log");
        assert_eq!(to_snake_case("ListTuning"), "list_tuning");
        assert_eq!(to_snake_case("HTTPServer"), "http_server");
        assert_eq!(to_snake_case("OpenScreenEnvironment"), "open_screen_environment");
    }
}
