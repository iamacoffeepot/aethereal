//! Shared doc-comment normalization, identifier casing, and tuple normalization helpers for
//! `aethereal-bloomery-derive`.

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Attribute, Expr, ExprLit, Lit, Meta, Type};

/// Documentation argument on a Bloomery attribute macro (`doc = ...` or inherited from `///` comments).
pub enum DocArg {
    Inherited,
    Explicit(Box<Expr>),
}

impl DocArg {
    /// Emits `const DOC: &'static str = ...;` when either an explicit `doc = ...` expression or non-empty `///`
    /// comments on `attrs` are present.
    pub fn resolve_const(&self, attrs: &[Attribute]) -> TokenStream2 {
        match self {
            Self::Explicit(expr) => quote!(const DOC: &'static str = #expr;),
            Self::Inherited => {
                extract_doc(attrs).map_or_else(|| quote!(), |doc| quote!(const DOC: &'static str = #doc;))
            }
        }
    }

    /// Emits a `#[doc = ...]` (or `#[allow(missing_docs)]` for non-literal const expressions) attribute for a
    /// macro-generated item when `///` doc comments were omitted on the source item.
    pub fn fallback_item_doc_attr(&self) -> TokenStream2 {
        let Self::Explicit(expr) = self else {
            return quote!();
        };
        match &**expr {
            Expr::Lit(ExprLit { lit: Lit::Str(_), .. }) | Expr::Macro(_) => quote!(#[doc = #expr]),
            _ => quote!(#[allow(missing_docs)]),
        }
    }
}

/// Extracts and normalizes `///` doc comments from `attrs`.
///
/// Single-line continuations within a paragraph are joined with a single space, while blank doc lines preserve
/// paragraph breaks (`\n\n`). Returns `None` when no non-empty doc comments are present.
pub fn extract_doc(attrs: &[Attribute]) -> Option<String> {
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

    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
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

/// Converts a `snake_case` (or mixed) identifier into `PascalCase`.
///
/// Strips any leading `r#` raw-identifier prefix so raw keyword names such as `r#match` become `Match`.
pub fn to_pascal_case(ident: &str) -> String {
    let ident = ident.strip_prefix("r#").unwrap_or(ident);
    let mut out = String::with_capacity(ident.len());
    for segment in ident.split('_') {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            continue;
        };
        for upper in first.to_uppercase() {
            out.push(upper);
        }
        out.push_str(chars.as_str());
    }

    out
}

/// Normalizes a single type, parenthesized type, or tuple type into a Rust tuple type token stream.
///
/// - `()` -> `()`
/// - `T` or `(T)` or `(T,)` -> `(T,)`
/// - `(A, B)` -> `(A, B,)`
pub fn normalize_tuple_type(mut ty: Type) -> TokenStream2 {
    while let Type::Paren(paren) = ty {
        ty = *paren.elem;
    }

    match ty {
        Type::Tuple(tuple) if tuple.elems.is_empty() => quote!(()),
        Type::Tuple(tuple) => {
            let elems = tuple.elems.iter();
            quote!(( #( #elems, )* ))
        }
        other => quote!((#other,)),
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_doc, to_pascal_case};
    use syn::ItemFn;

    #[test]
    fn converts_snake_case_and_raw_idents_to_pascal_case() {
        assert_eq!(to_pascal_case("double"), "Double");
        assert_eq!(to_pascal_case("sum_all"), "SumAll");
        assert_eq!(to_pascal_case("count_v2_lines"), "CountV2Lines");
        assert_eq!(to_pascal_case("_leading__double_"), "LeadingDouble");
        assert_eq!(to_pascal_case("r#type"), "Type");
        assert_eq!(to_pascal_case("AlreadyPascal"), "AlreadyPascal");
    }

    #[test]
    fn extracts_and_normalizes_doc_paragraphs() {
        let func: ItemFn = syn::parse_quote! {
            /// First sentence
            /// continues here.
            ///
            /// Second paragraph.
            #[allow(dead_code)]
            fn sample() {}
        };
        assert_eq!(extract_doc(&func.attrs).as_deref(), Some("First sentence continues here.\n\nSecond paragraph."));
    }

    #[test]
    fn ignores_empty_and_missing_doc_comments() {
        let empty: ItemFn = syn::parse_quote! {
            ///
            ///
            fn empty() {}
        };
        let none: ItemFn = syn::parse_quote! {
            #[allow(dead_code)]
            fn none() {}
        };
        assert_eq!(extract_doc(&empty.attrs), None);
        assert_eq!(extract_doc(&none.attrs), None);
    }
}
