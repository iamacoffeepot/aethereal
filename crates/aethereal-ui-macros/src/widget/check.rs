//! What a composite may name (ADR-0056: Expanded by a macro): it sees its own declarations, so it refuses a name it
//! does not declare. Its references read its params, its locals, `children` (when it declares a `children` slot), and
//! Rust items; its events pass on or parameterize its `raises`; and it has no `self` and no methods.

use super::{Checked, Composite, ParamKind, RaisedDecl};
use crate::markup::{self, Call, Element, Embed, Head, Kind, Mount, Names, Repeat, Scope};
use proc_macro2::Span;
use syn::Ident;

/// What a composite's markup names: its params, its locals, `children` (when slotted), and its `raises`.
struct Declared<'composite> {
    raises: &'composite [RaisedDecl],
    has_children_slot: bool,
}

/// Checks `composite`'s declarations, `children` slot placement, and markup.
///
/// # Errors
///
/// Generics, unnamed fields, duplicate raises or params, repeated or looped `children` slots, and markup refusals.
pub fn composite(composite: &Composite) -> syn::Result<Checked> {
    let generic = !composite.generics.params.is_empty();
    if generic {
        let message = "a composite takes no generics: the screen's event type is added by the macro";
        return Err(syn::Error::new_spanned(&composite.generics, message));
    }
    let params: Vec<Ident> = match &composite.params {
        ParamKind::Named(named) => named.iter().map(|field| field.ident.clone()).collect(),
        ParamKind::Unit => Vec::new(),
        ParamKind::Unnamed(unnamed) => {
            return Err(syn::Error::new_spanned(
                unnamed,
                "a composite's params are named: `struct Slot { item: Item }`",
            ));
        }
    };
    let children_slot = find_children_slot(&composite.root)?;
    if let (true, Some(param)) = (children_slot.is_some(), params.iter().find(|param| *param == "children")) {
        let message = "a composite with a `children` slot cannot also declare a param named `children`";
        return Err(syn::Error::new(param.span(), message));
    }
    for (at, raise) in composite.raises.iter().enumerate() {
        let twice = composite.raises[..at].iter().any(|prior| prior.name == raise.name);
        let param = params.contains(&raise.name);
        if twice || param {
            return Err(syn::Error::new(raise.name.span(), format!("`{}` is declared twice", raise.name)));
        }
    }
    let declared = Declared { raises: &composite.raises, has_children_slot: children_slot.is_some() };
    markup::check(&composite.root, &declared, &Scope::of(&params))?;

    Ok(Checked { params, children_slot })
}

/// Finds the single `children` placement slot inside `root`, refusing duplicate slots or slots inside `items:` loops.
fn find_children_slot(root: &Element) -> syn::Result<Option<Span>> {
    let mut found: Option<Span> = None;
    let mut stack = vec![(root, false)];
    while let Some((element, in_items)) = stack.pop() {
        if let Kind::Children(keyword) = &element.kind {
            if in_items {
                let message = "`children` cannot stand inside an `items` loop: a composite's children can only be \
                               placed once";
                return Err(syn::Error::new(keyword.span(), message));
            }
            if found.is_some() {
                let message = "`children` can appear at most once in a `widget!`";
                return Err(syn::Error::new(keyword.span(), message));
            }
            found = Some(keyword.span());
            continue;
        }
        let next_items = in_items || matches!(element.repeat, Repeat::Items { .. });
        for child in element.children.iter().rev() {
            stack.push((child, next_items));
        }
    }

    Ok(found)
}

impl Names for Declared<'_> {
    fn head(&self, head: &Head, scope: &Scope) -> syn::Result<()> {
        match head {
            Head::This(this) => {
                let message = "a composite has no `self`: its references are its params and the locals its `as` makes";
                Err(syn::Error::new(this.span, message))
            }
            Head::Name(name) => {
                let declared = scope.holds(name);
                let item = name.to_string().starts_with(char::is_uppercase);
                let slotted = self.has_children_slot && name == "children";
                if declared || item || slotted {
                    return Ok(());
                }
                let message =
                    format!("the composite has no param `{name}`: its references are its params and its locals");
                Err(syn::Error::new(name.span(), message))
            }
            Head::Path(_) => Ok(()),
        }
    }

    fn children_slot(&self, _keyword: &Ident) -> syn::Result<()> {
        Ok(())
    }

    fn event(&self, call: &Call) -> syn::Result<()> {
        match call {
            Call::Raise { name, argument } => {
                let Some(declared) = self.raises.iter().find(|raise| raise.name == *name) else {
                    let message = format!("the composite raises no `{name}`: declare it, `raises {name};`");
                    return Err(syn::Error::new(name.span(), message));
                };
                if argument.is_some() && declared.payload.is_none() {
                    let message =
                        format!("`{name}` takes no payload: write `{name}` or declare `raises {name}(Type);`");
                    return Err(syn::Error::new(name.span(), message));
                }
                Ok(())
            }
            Call::Method { this, .. } => {
                let message =
                    "a composite has no methods: it passes an event on as one of its `raises`, `click => click`";
                Err(syn::Error::new(this.span, message))
            }
            Call::Closure(_) => {
                let message = "a composite has no `self` a closure runs in: it passes an event on as one of its \
                               `raises`, `click => click`, and the screen that places it runs its own closures";
                Err(syn::Error::new(call.span(), message))
            }
        }
    }

    fn drop(&self, call: &Call) -> syn::Result<()> {
        let message = "a composite takes no drops: a drop calls a screen's method, which names the payload's kind; give \
                       `drop` where the composite is placed";
        Err(syn::Error::new(call.span(), message))
    }

    fn memo(&self, span: Span) -> syn::Result<()> {
        let message = "`memo` keeps a composite placed in a screen's view: a composite builds its own tree whole each \
                       time it is built";
        Err(syn::Error::new(span, message))
    }

    fn name(&self, name: &Ident) -> syn::Result<()> {
        let message = "a node is named in a screen's view: a composite is placed at many paths, so one of its own nodes \
                       has none; name the composite where the view places it";
        Err(syn::Error::new(name.span(), message))
    }

    fn part(&self, embed: &Embed) -> syn::Result<()> {
        let message = "a composite holds no part: it has no `self` to keep one in; place the part in the screen's view";
        Err(syn::Error::new(embed.this.span, message))
    }

    fn subview(&self, mount: &Mount) -> syn::Result<()> {
        let message = "a composite mounts no screen subview: it has no screen to pass to one; mount the subview in the screen's view";
        Err(syn::Error::new(mount.keyword.span(), message))
    }
}
