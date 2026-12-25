//! `style!` (ADR-0056: Styles are Rust items): each style a function, `pub fn name() -> Style`, or one that takes
//! parameters, `pub fn name(p: &Palette) -> Style`, that starts from one other style, called with arguments when it
//! takes them, or from the default, and sets properties over it. An element's own extension of a style,
//! `style: grid { columns: 6 }`, is written with the same properties.
//!
//! ```text
//! pub detail: panel { padding: 16 } ──> pub fn detail() -> Style { Style { padding: Edges::all(Space::Pixels(16.0)), ..panel() } }
//! pub lit(p: &Palette): btn(p) { background: p.accent }
//!     ──> pub fn lit(p: &Palette) -> Style { Style { background: Into::into(p.accent), ..btn(p) } }
//! ```

mod check;
mod emit;
mod parse;

pub use check::properties;
pub use emit::extended;

use proc_macro2::TokenStream;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::{Attribute, Expr, Ident, Local, PatType, Path, Token, Visibility};

/// One style a `style!` defines.
struct Definition {
    attributes: Vec<Attribute>,
    visibility: Visibility,
    name: Ident,
    /// What it takes, none for a style that takes nothing: `(p: &Palette)`.
    parameters: Punctuated<PatType, Token![,]>,
    base: Base,
    lets: Vec<Local>,
    properties: Vec<Property>,
}

/// What a style starts from.
enum Base {
    /// The default style.
    Default,
    /// Another style, by its path, and what it is called with, none for a style that takes nothing: `btn(p)`.
    Style(Path, Punctuated<Expr, Token![,]>),
}

/// One property a style sets: a field of the runtime's `Style`, and its value.
pub struct Property {
    pub name: Ident,
    pub value: Expr,
}

/// Expands `style!`'s input into one function for each style it defines.
pub fn expand(input: TokenStream) -> TokenStream {
    let expanded = parse::definitions.parse2(input).and_then(|definitions| {
        check::definitions(&definitions)?;
        Ok(emit::definitions(&definitions))
    });

    expanded.unwrap_or_else(syn::Error::into_compile_error)
}
