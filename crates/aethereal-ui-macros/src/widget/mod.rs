//! `widget!` (ADR-0056: Your own widgets): a composite, a function of its params written in markup. It expands to its
//! type, its params (optionally with `= default` values) and its events (`raises name;` or typed `raises name(Type);`)
//! as fields, and to its `Element` impl, which builds its tree from them where a screen's view places it.
//!
//! A composite's markup may place caller-supplied children at a designated point via the bare `children` slot
//! (at most once per `widget!`, outside `items:` loops); when no `children` slot is written, caller children are
//! appended after the root's own children.
//!
//! ```text
//! widget! {
//!     pub struct Dropdown { palette: Palette, options: Options, chosen: u32 = 0 }
//!     raises choose(u32);
//!     Popup { … Button { click => choose(choice.index), … } }
//! }
//! ```

mod check;
mod emit;
mod parse;

use crate::markup::Element;
use proc_macro2::{Span, TokenStream};
use syn::{Attribute, Expr, FieldsUnnamed, Generics, Ident, Type, Visibility};

/// A `widget!`'s input: the composite's type, optional default prop values, the events it raises (unit or typed), and
/// the root of its markup.
struct Composite {
    attrs: Vec<Attribute>,
    vis: Visibility,
    name: Ident,
    generics: Generics,
    params: ParamKind,
    raises: Vec<RaisedDecl>,
    root: Element,
}

/// Struct field shape declared in `widget!`.
enum ParamKind {
    Named(Vec<Param>),
    Unit,
    Unnamed(FieldsUnnamed),
}

/// One named parameter of a `widget!` composite, with an optional default expression (`= expr`).
struct Param {
    attrs: Vec<Attribute>,
    vis: Visibility,
    ident: Ident,
    ty: Type,
    default: Option<Expr>,
}

/// One event declared in a `widget!`'s `raises` clause: unit (`raises toggle;`) or typed (`raises choose(u32);`).
struct RaisedDecl {
    name: Ident,
    payload: Option<Type>,
}

/// Checked metadata passed from `widget::check` to `widget::emit`.
struct Checked {
    params: Vec<Ident>,
    children_slot: Option<Span>,
}

/// Expands `widget!`'s input.
pub fn expand(input: TokenStream) -> TokenStream {
    let expanded = syn::parse2::<Composite>(input).and_then(|composite| {
        let checked = check::composite(&composite)?;
        Ok(emit::composite(&composite, &checked))
    });

    expanded.unwrap_or_else(syn::Error::into_compile_error)
}
