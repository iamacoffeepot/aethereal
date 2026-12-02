//! A screen's markup written out: its event enum, its `impl View`, and the call of `screen!`.
//!
//! ```text
//! pub enum InventoryEvent { Select(<Inventory as __InventoryEventArgs>::select_0), Place(…), Discard }
//!
//! fn on(&mut self, turn, raised) {
//!     match raised.event() {
//!         InventoryEvent::Select(a0) => Method::call(Self::select, self, turn, (a0,), raised),   // + what it hands
//!         InventoryEvent::Place(a0) => match raised {                                          // + the payload
//!             Raised::Dropped(_, payload) => dropped(turn, &payload, |turn, payload| self.place(turn, a0, payload)),
//!             unmatched => unmatched(turn, &unmatched),
//!         },
//!     }
//! }
//! ```
//!
//! A variant's arguments are typed by its method, as `#[events]` declares them, since the macro sees the markup alone.
//! What a widget hands with its event is read by the method's last parameter, through `Method`: rustc picks the call
//! with the parameters the method has, so a method that takes the hand gets it, and an event raised with another hand
//! than the method takes is unmatched; a method that takes no hand is called whatever its widget hands.
//!
//! An inline closure's variant holds nothing, and its arm runs the closure where `self` is the screen, with what the
//! widget hands when it takes a parameter, whose type rustc infers from the closure's body:
//!
//! ```text
//!         InventoryEvent::Action0 => ::aethereal_ui::plain(turn, &raised, || self.wide = !self.wide),
//!         InventoryEvent::Action1 => ::aethereal_ui::handed(turn, raised, |v| self.query = v),
//!         InventoryEvent::Action2 => ::aethereal_ui::ended(turn, &raised, || self.dragging = false),   // a drag's end
//! ```

use super::View;
use super::check::{self, Handler, Taking, Variant};
use crate::events;
use crate::markup::{Emitter, Named, Owner, variant};
use crate::spans;
use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::ExprClosure;
use syn::spanned::Spanned;

/// The expansion of `view`, whose events call `variants`.
pub fn view(view: &View, variants: &[Variant]) -> TokenStream {
    let View { screen, field, root } = view;
    let events = format_ident!("{screen}Event", span = screen.span());
    let arguments = events::arguments(screen);
    let definitions = variants.iter().map(|Variant { name, handler }| match handler {
        Handler::Method { method, arguments: 0, .. } => quote_spanned!(spans::at(method.span())=> #name),
        Handler::Method { method, arguments: count, .. } => {
            let types = (0..*count).map(|at| {
                let alias = events::alias(method, at);
                quote_spanned!(spans::at(method.span())=> <#screen as #arguments>::#alias)
            });
            quote!(#name(#(#types),*))
        }
        Handler::Closure { closure, .. } => {
            let documented = format!("`{}`", quote!(#closure));
            quote!(#[doc = #documented] #name)
        }
    });
    let arms = variants.iter().map(|variant| arm(&events, variant));
    let empty = variants.is_empty();
    let quiet = if empty {
        quote!(let _ = turn;)
    } else {
        quote!()
    };
    let closures = check::closures(variants);
    let emitter = Emitter::new(Owner::Screen { events: &events, field, closures: &closures });
    let tree = emitter.root(root);
    let nodes = nodes(screen, &emitter.into_named());
    let documented =
        format!("The events of `{screen}`'s markup, one for each method they call and each closure they run.");

    quote! {
        #[doc = #documented]
        #[derive(Debug, Clone, Copy, PartialEq)]
        #[allow(clippy::derive_partial_eq_without_eq)]
        pub enum #events {
            #(#definitions,)*
        }

        impl ::aethereal_ui::View for #screen {
            type Event = #events;

            #[allow(clippy::clone_on_copy, clippy::redundant_clone, clippy::vec_init_then_push)]
            fn view(&self) -> ::aethereal_ui::Tree {
                ::aethereal_ui::Tree::new(#tree)
            }

            fn on(
                &mut self,
                turn: &mut ::aethereal_ui::__private::Turn<'_, Self>,
                raised: ::aethereal_ui::Raised<#events>,
            ) -> ::core::result::Result<(), ::aethereal_ui::__private::Fault> {
                #quiet
                match ::aethereal_ui::Raised::event(&raised) {
                    #(#arms)*
                }
            }
        }

        #nodes

        ::aethereal_ui::screen!(#screen, #field);
    }
}

/// The node enum of `screen`, whose markup names `named`: a variant for each, holding the key of each item it stands
/// within, outermost first, and the key path the view builds it at; nothing when the markup names no node.
fn nodes(screen: &syn::Ident, named: &[Named]) -> TokenStream {
    if named.is_empty() {
        return TokenStream::new();
    }
    let nodes = format_ident!("{screen}Node", span = screen.span());
    let definitions = named.iter().map(|Named { name, keys, .. }| {
        let variant = variant(name);
        let documented = format!("The node `{screen}`'s markup names `{name}`.");
        let types = keys.iter().map(|_| quote!(::aethereal_ui::ItemKey));
        if keys.is_empty() {
            quote!(#[doc = #documented] #variant)
        } else {
            quote!(#[doc = #documented] #variant(#(#types),*))
        }
    });
    let arms = named.iter().map(|Named { name, path, keys }| {
        let variant = variant(name);
        let pattern = if keys.is_empty() {
            quote!(Self::#variant)
        } else {
            quote!(Self::#variant(#(#keys),*))
        };
        quote!(#pattern => ::aethereal_ui::KeyPath::of(&[#(#path),*]),)
    });
    let documented = format!(
        "The nodes `{screen}`'s markup names, each the variant of its name, holding the key of each item it stands \
         within, outermost first, as its `view!` wrote it."
    );

    quote! {
        #[doc = #documented]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #nodes {
            #(#definitions,)*
        }

        impl #nodes {
            /// Its key path in the tree the view builds: where the screen lays it out, keeps its state, and gives it
            /// focus, while it is shown.
            #[must_use]
            pub fn path(self) -> ::aethereal_ui::KeyPath {
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

/// The arm of `on` that calls `variant`'s method, or runs its closure.
fn arm(events: &syn::Ident, variant: &Variant<'_>) -> TokenStream {
    let name = &variant.name;
    let (method, arguments, taking) = match &variant.handler {
        Handler::Method { method, arguments, taking } => (method, *arguments, *taking),
        Handler::Closure { closure, taking } => return run(events, name, closure, *taking),
    };
    let span = spans::at(method.span());
    let copied: Vec<_> = (0..arguments).map(|at| format_ident!("a{at}", span = spans::hidden())).collect();
    let pattern = if copied.is_empty() {
        quote!(#events::#name)
    } else {
        quote!(#events::#name(#(#copied),*))
    };
    match taking {
        Taking::Handed => quote_spanned!(span=>
            #pattern => ::aethereal_ui::Method::call(Self::#method, self, turn, (#(#copied,)*), raised),
        ),
        Taking::Payload => quote_spanned!(span=>
            #pattern => match raised {
                ::aethereal_ui::Raised::Dropped(_, payload) => {
                    ::aethereal_ui::dropped(turn, &payload, |turn, payload| self.#method(turn, #(#copied,)* payload))
                }
                unmatched => ::aethereal_ui::unmatched(turn, &unmatched),
            },
        ),
    }
}

/// The arm of `on` that runs `closure`, its variant `name`: with no parameter whatever its widget hands, or at a drag's
/// end for its payload; with one, what its widget hands, by the parameter's type.
fn run(events: &syn::Ident, name: &syn::Ident, closure: &ExprClosure, taking: Taking) -> TokenStream {
    let span = spans::at(closure.span());
    // `handed` takes the event to read its hand out of it; the others only look at which event it is.
    let (runner, raised) = match (taking, closure.inputs.is_empty()) {
        (Taking::Payload, _) => (quote_spanned!(span=> ended), quote!(&raised)),
        (Taking::Handed, true) => (quote_spanned!(span=> plain), quote!(&raised)),
        (Taking::Handed, false) => (quote_spanned!(span=> handed), quote!(raised)),
    };

    quote_spanned!(span=> #events::#name => ::aethereal_ui::#runner(turn, #raised, #closure),)
}
