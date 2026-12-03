//! `text!` and `fixed!` (ADR-0062): a `Str` or a `FixedStr` written from a string literal, and only from one. A
//! runtime `&str` or `String` is refused as the macro reads its input, so text made at runtime still reaches a `Str`
//! only through a constructor that names how it is made.
//!
//! ```text
//! text!("Equip")           ──> Str::from_static("Equip")
//! text!("Gold: {gold}")    ──> Str::from_args(format_args!("Gold: {gold}"))
//! text!("{}ms", n)         ──> Str::from_args(format_args!("{}ms", n))
//! fixed!("content-type")   ──> const { FixedStr::from_static("content-type") }
//! ```
//!
//! Each is called through a `macro_rules!` of `aethereal-data` that hands it `$crate` first, so the code it writes
//! names `aethereal-data` however the caller reaches it, through `aethereal-ui` or not at all by name.

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::quote;
use syn::parse::{End, ParseStream, Parser};
use syn::{LitStr, Token};

/// What `text!` writes: the borrowed literal when it formats nothing, else its format.
pub fn text(input: TokenStream) -> syn::Result<TokenStream> {
    (|input: ParseStream<'_>| {
        let krate: TokenTree = input.parse()?;
        input.parse::<Token![;]>()?;
        let literal =
            literal(input, "text", "a `Str` by a constructor that names how, `Str::copy_str` or `Str::from_owned`")?;
        let bare = input.is_empty() || (input.peek(Token![,]) && input.peek2(End));
        let arguments: TokenStream = input.parse()?;
        let value = literal.value();

        // A brace opens a hole or escapes one, so only a literal with none and no arguments is the text it reads.
        let formats = value.contains(['{', '}']);
        if bare && !formats {
            return Ok(quote!(#krate::Str::from_static(#literal)));
        }

        Ok(quote!(#krate::Str::from_args(::core::format_args!(#literal #arguments))))
    })
    .parse2(input)
}

/// What `fixed!` writes: the literal as a `FixedStr` built as a constant, its capacity the one its place asks for.
pub fn fixed(input: TokenStream) -> syn::Result<TokenStream> {
    (|input: ParseStream<'_>| {
        let krate: TokenTree = input.parse()?;
        input.parse::<Token![;]>()?;
        let literal = literal(input, "fixed", "a `FixedStr` by `FixedStr::try_from_str`, which refuses text too long")?;
        input.parse::<Option<Token![,]>>()?;
        if !input.is_empty() {
            return Err(input.error("`fixed!` takes one string literal and nothing to format: `fixed!(\"localhost\")`"));
        }

        Ok(quote!(const { #krate::FixedStr::from_static(#literal) }))
    })
    .parse2(input)
}

/// The string literal `name!` opens with, or the error naming it, and `instead`, what makes text made at runtime.
fn literal(input: ParseStream<'_>, name: &str, instead: &str) -> syn::Result<LitStr> {
    if input.peek(LitStr) {
        return input.parse();
    }
    let message = format!("`{name}!` takes a string literal, `{name}!(\"…\")`: text made at runtime is made {instead}");
    let span = input.parse::<TokenTree>().map_or_else(|_| Span::call_site(), |found| found.span());

    Err(syn::Error::new(span, message))
}
