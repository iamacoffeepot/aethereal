//! What a part's markup may name (ADR-0056: Parts): what a screen's may, `self` the part, and its props as locals;
//! but no child actor, drag, drop, or node name, which belong to a screen actor.

use super::Declared;
use crate::markup::{Call, Embed, Head, Mount, Names, Reference, Scope};
use proc_macro2::Span;
use syn::Ident;

/// What a part's markup names: `self`, its props, its locals, and Rust items, and its events call its methods.
pub struct Part;

/// The scope of `declared`'s markup, its props.
///
/// # Errors
///
/// A prop declared twice.
pub fn props(declared: &Declared) -> syn::Result<Scope> {
    let names: Vec<Ident> = declared.props.iter().map(|prop| prop.name.clone()).collect();
    for (at, name) in names.iter().enumerate() {
        let twice = names[..at].contains(name);
        if twice {
            return Err(syn::Error::new(name.span(), format!("`{name}` is declared twice")));
        }
    }

    Ok(Scope::of(&names))
}

impl Names for Part {
    fn head(&self, _: &Head, _: &Scope) -> syn::Result<()> {
        Ok(())
    }

    fn event(&self, call: &Call) -> syn::Result<()> {
        match call {
            Call::Method { .. } | Call::Closure(_) => Ok(()),
            Call::Raise { name, .. } => {
                let message = "an event of a part calls one of its methods: `click => self.add()`";
                Err(syn::Error::new(name.span(), message))
            }
        }
    }

    fn drop(&self, call: &Call) -> syn::Result<()> {
        let message = "a part takes no drops: a drop is a screen actor's, which other actors mail; give `drop` to an \
                       element of the screen around the part";
        Err(syn::Error::new(call.span(), message))
    }

    fn memo(&self, _: Span) -> syn::Result<()> {
        Ok(())
    }

    fn name(&self, name: &Ident) -> syn::Result<()> {
        let message = "a node is named in a screen's view: a part is placed wherever its holder places it, so one of \
                       its own nodes has no one path; name an element of the screen";
        Err(syn::Error::new(name.span(), message))
    }

    fn child(&self, keyword: &Ident) -> syn::Result<()> {
        let message = "a part places no child actor: a screen actor holds its children; place the `child` in the \
                       screen's view";
        Err(syn::Error::new(keyword.span(), message))
    }

    fn drag(&self, payload: &Reference) -> syn::Result<()> {
        let message = "a part drags nothing: a drag ends in a drop, which is a screen actor's; give `drag` to an \
                       element of the screen around the part";
        Err(syn::Error::new(payload.span(), message))
    }

    fn part(&self, _: &Embed) -> syn::Result<()> {
        Ok(())
    }

    fn subview(&self, mount: &Mount) -> syn::Result<()> {
        let message = "a part mounts no screen subview: a subview reads its screen directly; mount it in the screen's view or another subview";
        Err(syn::Error::new(mount.keyword.span(), message))
    }
}
