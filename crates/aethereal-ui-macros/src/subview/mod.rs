//! `subview!` (ADR-0056: Subviews): a stateless slice of one screen's markup written in its own module.
//!
//! ```text
//! subview! { Titlebar for Desk, ui, Row { name: studio_titlebar, Button { click => self.toggle() } } }
//!     ──> pub struct Titlebar;
//!     ──> pub enum TitlebarEvent { Toggle }
//!     ──> pub enum TitlebarNode { StudioTitlebar }   (implements `SubviewNode::path_under`)
//!     ──> impl Subview<Desk> for Titlebar { type Event; type Node; fn build(…); fn on(…) }
//! ```

mod emit;
mod parse;

use crate::markup::{self, Element, Scope};
use crate::view::check;
use proc_macro2::TokenStream;
use syn::{Ident, Visibility};

/// A `subview!`'s input: its visibility, its marker type name, the screen type and `Screen` field it belongs to, and
/// the root of its markup.
struct Declared {
    visibility: Visibility,
    name: Ident,
    screen: Ident,
    field: Ident,
    root: Element,
}

/// Expands `subview!`'s input.
pub fn expand(input: TokenStream) -> TokenStream {
    let expanded = syn::parse2::<Declared>(input).and_then(|declared| {
        markup::check(&declared.root, &check::Screen, &Scope::default())?;
        let variants = check::variants(&declared.root)?;
        check::names(&declared.root)?;
        Ok(emit::subview(&declared, &variants))
    });

    expanded.unwrap_or_else(syn::Error::into_compile_error)
}
