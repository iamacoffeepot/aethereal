//! What a screen's markup may name, and the events it compiles into: one variant of its event enum for each method its
//! events call, holding the arguments each copies; and the names it gives its nodes, each one node's.
//!
//! An inline closure, `|| self.wide = !self.wide` or `|v| self.body = v`, is a variant of its own that holds nothing,
//! `Action0`, `Action1`, … in the order the closures are written.
//!
//! A part the markup places, `self.paint: Paint { … }`, is a variant of its own, named by the fields that hold it,
//! `Paint`, holding the part's event and the arguments its `out`'s method copies; `part!` writes a part's enum the same
//! way.
//!
//! A method called by two events is one variant, so every call of it copies as many arguments, and is a widget's event
//! or a drop alike: a drop's method takes the payload after them, and a widget's event's the value its widget hands.

use crate::markup::{Call, Dropping, Element, Embed, Head, Kind, Mount, Names, Naming, Scope, variant};
use quote::format_ident;
use syn::{ExprClosure, Ident};

/// What a screen's markup names: `self`, its locals, and Rust items, and its events call its methods.
pub struct Screen;

impl Names for Screen {
    fn head(&self, _: &Head, _: &Scope) -> syn::Result<()> {
        Ok(())
    }

    fn event(&self, call: &Call) -> syn::Result<()> {
        match call {
            Call::Method { .. } | Call::Closure(_) => Ok(()),
            Call::Raise { name, .. } => {
                let message = "an event of a screen calls one of its methods: `click => self.select(item.id)`";
                Err(syn::Error::new(name.span(), message))
            }
        }
    }

    fn drop(&self, call: &Call) -> syn::Result<()> {
        match call {
            Call::Closure(_) => {
                let message = "a drop calls a method, which names the payload's kind it takes: a closure takes what a \
                               widget hands";
                Err(syn::Error::new(call.span(), message))
            }
            Call::Method { .. } | Call::Raise { .. } => self.event(call),
        }
    }

    fn memo(&self, _: proc_macro2::Span) -> syn::Result<()> {
        Ok(())
    }

    fn name(&self, _: &Ident) -> syn::Result<()> {
        Ok(())
    }
}

/// One variant of a screen's event enum: its name, and what its arm of `on` does.
pub struct Variant<'markup> {
    pub name: Ident,
    pub handler: Handler<'markup>,
}

/// What a variant's arm of `on` does.
pub enum Handler<'markup> {
    /// Calls `method`, with as many arguments as the view copies for it, and what comes with it.
    Method { method: Ident, arguments: usize, taking: Taking },
    /// Runs an inline closure, with what comes with it when it takes a parameter.
    Closure { closure: &'markup ExprClosure, taking: Taking },
    /// Hands the event of a part `embed` places to the part, then what it hands up to `out`.
    Part { embed: &'markup Embed, out: Out<'markup> },
    /// Hands the event of a mounted subview to the subview directly on the screen.
    Subview { mount: &'markup Mount },
}

/// What takes what a part hands up: its element's `out`.
pub enum Out<'markup> {
    /// Nothing: no `out` is written, and what the part hands up is dropped.
    Dropped,
    /// A method of the holder, with as many arguments as the view copies for it, then what the part hands up.
    Method { method: Ident, arguments: usize },
    /// An inline closure, run in the holder's place, with what the part hands up when it takes a parameter.
    Closure(&'markup ExprClosure),
}

/// What a variant's method takes after the arguments the view copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taking {
    /// What its widget hands with the event, if it hands anything: a text, a flag, a number, or a choice.
    Handed,
    /// The payload of a drag: a drop's, a `drop_accepted`'s, or a `drop_outside`'s.
    Payload,
}

/// The variants of the events in the markup whose root is `root`: one for each method, in the order the methods are
/// first called, and one for each part it places, by the fields that hold it, in markup order; then one for each
/// inline closure, in the order written, `Action0`, `Action1`, …, each numbered past
/// any name a method's variant takes.
///
/// # Errors
///
/// A method called with two counts of arguments, or by a widget's event and a drop; a closure that takes a
/// parameter at a drag's end, which hands a payload rather than a value a closure takes; or a part placed twice, or
/// whose variant is a method's.
pub fn variants(root: &Element) -> syn::Result<Vec<Variant<'_>>> {
    let mut variants: Vec<Variant<'_>> = Vec::new();
    let mut closures: Vec<(&ExprClosure, Taking)> = Vec::new();
    let mut stack = vec![root];
    while let Some(element) = stack.pop() {
        if let Kind::Part(embed) = &element.kind {
            let out = match element.events.first().map(|event| &event.call) {
                Some(Call::Method { method, arguments, .. }) => {
                    Out::Method { method: method.clone(), arguments: arguments.len() }
                }
                Some(Call::Closure(closure)) => Out::Closure(closure),
                Some(Call::Raise { .. }) | None => Out::Dropped,
            };
            let variant = Variant { name: embed.variant(), handler: Handler::Part { embed, out } };
            if let Some(known) = variants.iter().find(|known| known.name == variant.name) {
                known.agrees(&variant)?;
            }
            variants.push(variant);
            continue;
        }
        if let Kind::Subview(mount) = &element.kind {
            let variant = Variant { name: mount.variant(), handler: Handler::Subview { mount } };
            if let Some(known) = variants.iter().find(|known| known.name == variant.name) {
                known.agrees(&variant)?;
            }
            variants.push(variant);
            continue;
        }
        let handed = element.events.iter().map(|event| (&event.call, Taking::Handed));
        let dropped = match &element.drop {
            Dropping::Refuses => None,
            Dropping::Takes(call) => Some((call, Taking::Payload)),
        };
        let ended =
            [element.accepted.call(), element.outside.call()].into_iter().flatten().map(|call| (call, Taking::Payload));
        for (call, taking) in handed.chain(dropped).chain(ended) {
            match call {
                Call::Method { method, arguments, .. } => {
                    let handler = Handler::Method { method: method.clone(), arguments: arguments.len(), taking };
                    let variant = Variant { name: variant(method), handler };
                    match variants.iter().find(|known| known.name == variant.name) {
                        Some(known) => known.agrees(&variant)?,
                        None => variants.push(variant),
                    }
                }
                Call::Closure(closure) => {
                    let payload = taking == Taking::Payload && !closure.inputs.is_empty();
                    if payload {
                        let message = "a drag's end hands its payload, which a method takes: its closure takes no \
                                       parameter, `drop_outside => || self.dragging = false`";
                        return Err(syn::Error::new(call.span(), message));
                    }
                    closures.push((closure, taking));
                }
                Call::Raise { .. } => {}
            }
        }
        stack.extend(element.children.iter().rev());
    }
    let mut count = 0..;
    for (closure, taking) in closures {
        let name = count
            .by_ref()
            .take(variants.len() + 1)
            .map(|at| format_ident!("Action{at}"))
            .find(|candidate| variants.iter().all(|known| known.name != *candidate))
            .unwrap_or_else(|| format_ident!("Action"));
        variants.push(Variant { name, handler: Handler::Closure { closure, taking } });
    }

    Ok(variants)
}

/// The inline closures of a screen's events among `variants`: each closure, and its variant's name.
pub fn closures<'variants, 'markup>(
    variants: &'variants [Variant<'markup>],
) -> Vec<(&'markup ExprClosure, &'variants Ident)> {
    variants
        .iter()
        .filter_map(|variant| match variant.handler {
            Handler::Closure { closure, .. } => Some((closure, &variant.name)),
            Handler::Method { .. } | Handler::Part { .. } | Handler::Subview { .. } => None,
        })
        .collect()
}

/// Refuses a name given to two nodes of the markup whose root is `root`, or to two whose variants of the node enum are
/// one, as `meter_graph` and `meterGraph` are: a name finds one node, never one of two by chance.
///
/// # Errors
///
/// The second node given a name, at its name.
pub fn names(root: &Element) -> syn::Result<()> {
    let mut given: Vec<Ident> = Vec::new();
    let mut stack = vec![root];
    while let Some(element) = stack.pop() {
        if let Naming::Named(name) = &element.naming {
            let named = variant(name);
            if given.contains(&named) {
                let message = format!("`{name}` names a node already: a name finds one node");
                return Err(syn::Error::new(name.span(), message));
            }
            given.push(named);
        }
        if let Kind::Subview(mount) = &element.kind {
            let named = mount.variant();
            if given.contains(&named) {
                let message = format!(
                    "subview `{}` collides with `{named}` in the node enum: each subview and node name is unique",
                    mount.written()
                );
                return Err(syn::Error::new(mount.keyword.span(), message));
            }
            given.push(named);
        }
        stack.extend(element.children.iter().rev());
    }

    Ok(())
}

impl Variant<'_> {
    /// Refuses `other`, a later call of the same method, if it disagrees with this one.
    fn agrees(&self, other: &Self) -> syn::Result<()> {
        if let Handler::Part { embed, .. } = &other.handler {
            let message = format!(
                "`{}` is placed here and its variant, `{}`, stands before: a part is placed once, and its variant is \
                 its own",
                embed.written(),
                other.name
            );
            return Err(syn::Error::new(embed.this.span, message));
        }
        if let Handler::Part { embed, .. } = &self.handler {
            let message = format!(
                "`{}` names the variant of the part `{}` placed: a method's variant is its own",
                other.name,
                embed.written()
            );
            return Err(syn::Error::new(other.name.span(), message));
        }
        if let Handler::Subview { mount } = &other.handler {
            let message = format!(
                "subview `{}` is mounted here and its variant, `{}`, stands before: a subview is mounted once, and its variant is its own",
                mount.written(),
                other.name
            );
            return Err(syn::Error::new(mount.keyword.span(), message));
        }
        if let Handler::Subview { mount } = &self.handler {
            let message = format!(
                "`{}` names the variant of the subview `{}` mounted before: each event variant is its own",
                other.name,
                mount.written()
            );
            return Err(syn::Error::new(other.name.span(), message));
        }
        let (
            Handler::Method { arguments, taking, .. },
            Handler::Method { method, arguments: other_arguments, taking: other_taking },
        ) = (&self.handler, &other.handler)
        else {
            return Ok(());
        };
        let counted = arguments == other_arguments;
        let taken = taking == other_taking;
        if !counted {
            let message = format!(
                "`{method}` is called with {other_arguments} arguments here and {arguments} before: each call of a \
                 method copies as many"
            );
            return Err(syn::Error::new(method.span(), message));
        }
        if !taken {
            let message = format!(
                "`{method}` is called by a widget's event and by a drop: a drop's method takes the payload last"
            );
            return Err(syn::Error::new(method.span(), message));
        }

        Ok(())
    }
}
