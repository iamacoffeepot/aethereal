//! `part!` (ADR-0056: Parts): a part of a screen, a plain struct with state of its own, its markup written beside it.
//! It expands to the part's event enum, `{Part}Event`, its props, `{Part}Props`, and one `impl Part`, whose `build`
//! builds its tree from the part and its props, each event wrapped into its holder's, and whose `on` calls the method
//! each event names, with no turn, reading what it returns as what the part hands up.
//!
//! ```text
//! part! { TagEditor, (palette: Palette) -> TagOut, Column { … Button { click => self.add(), … } … } }
//!     ──> pub enum TagEditorEvent { Add }
//!     ──> pub struct TagEditorProps { pub palette: Palette }
//!     ──> impl Part for TagEditor { type Props; type Event; type Output = TagOut; fn build(…) -> Node; fn on(…) }
//! ```
//!
//! Its markup is a screen's, `self` the part and its props names in scope, but for what a part cannot hold: a child
//! actor, a drag and a drop, which are a screen actor's, and a name, which a screen's code finds its nodes by.

mod check;
mod emit;
mod parse;

use crate::markup::{self, Element};
use crate::view::check::variants;
use proc_macro2::TokenStream;
use syn::{Ident, Type, Visibility};

/// A `part!`'s input: the visibility of what it declares, the part's type, its props, what it hands up, and the root
/// of its markup.
struct Declared {
    visibility: Visibility,
    part: Ident,
    props: Vec<Prop>,
    output: Option<Type>,
    root: Element,
}

/// One of a part's props: its name, a local of its markup, and its type, a field of its props.
struct Prop {
    name: Ident,
    kind: Type,
}

/// Expands `part!`'s input.
pub fn expand(input: TokenStream) -> TokenStream {
    let expanded = syn::parse2::<Declared>(input).and_then(|declared| {
        let scope = check::props(&declared)?;
        markup::check(&declared.root, &check::Part, &scope)?;
        let variants = variants(&declared.root)?;
        Ok(emit::part(&declared, &scope, &variants))
    });

    expanded.unwrap_or_else(syn::Error::into_compile_error)
}
