//! A screen's markup written out: its event enum, its `impl View`, and the call of `screen!`. The enum's variants and
//! the arms of `on` are written here for a part's `part!` too, a part's arms taking no turn and answering what the part
//! hands up.
//!
//! ```text
//! pub enum InventoryEvent { Select(<Inventory as EventArg<HASH, 0>>::Type), Place(…), Discard }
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
use super::check::{self, Handler, Out, Taking, Variant};
use crate::events;
use crate::markup::{Embed, Emitter, Mount, Mounted, Named, Owner, variant};
use crate::spans;
use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{ExprClosure, Ident, parse_quote};

/// The expansion of `view`, whose events call `variants`.
pub(super) fn view(view: &View, variants: &[Variant]) -> TokenStream {
    let View { screen, field, root } = view;
    let events = format_ident!("{screen}Event", span = screen.span());
    let definitions = definitions(screen, variants);
    let arms = variants.iter().map(|variant| arm(&events, variant, Taker::Screen));
    let empty = variants.is_empty();
    let quiet = if empty {
        quote!(let _ = turn;)
    } else {
        quote!()
    };
    let closures = check::closures(variants);
    let emitter = Emitter::new(Owner::Screen { events: &events, field, closures: &closures });
    let tree = emitter.root(root);
    let (named, mounted, chunks) = emitter.into_parts();
    let nodes = nodes(screen, &named, &mounted);
    let view_body = if chunks.is_empty() {
        quote!(::aethereal_ui::Tree::new(#tree))
    } else {
        let chunk_sigs = chunks.iter().map(|(name, _)| quote!(fn #name(&self) -> ::aethereal_ui::Node;));
        let chunk_impls = chunks.iter().map(|(name, body)| {
            quote! {
                #[inline(never)]
                #[allow(
                    clippy::clone_on_copy,
                    clippy::redundant_clone,
                    clippy::vec_init_then_push,
                    clippy::too_many_lines
                )]
                fn #name(&self) -> ::aethereal_ui::Node {
                    #body
                }
            }
        });
        quote! {
            trait __AetherealViewChunks {
                #(#chunk_sigs)*
            }
            impl __AetherealViewChunks for #screen {
                #(#chunk_impls)*
            }
            ::aethereal_ui::Tree::new(#tree)
        }
    };
    let documented = format!(
        "The events of `{screen}`'s markup, one for each method they call, each part it places, and each closure they \
         run."
    );

    quote! {
        #[doc = #documented]
        #[derive(Debug, Clone, Copy, PartialEq)]
        #[allow(clippy::derive_partial_eq_without_eq, clippy::enum_variant_names)]
        pub enum #events {
            #(#definitions,)*
        }

        impl ::aethereal_ui::View for #screen {
            type Event = #events;

            #[allow(
                clippy::clone_on_copy,
                clippy::redundant_clone,
                clippy::vec_init_then_push,
                clippy::items_after_statements
            )]
            fn view(&self) -> ::aethereal_ui::Tree {
                #view_body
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

/// The variants of the event enum of `owner`, a screen or a part, whose events call `variants`: a method's holds the
/// arguments its view copies, each typed as `#[events]` declares it on `owner`; a part's holds the part's event, then
/// the arguments its `out`'s method copies; and a closure's holds nothing.
pub fn definitions(owner: &Ident, variants: &[Variant]) -> Vec<TokenStream> {
    let copied = |method: &Ident, count: usize| {
        let hash = proc_macro2::Literal::u128_suffixed(events::method_hash(&method.to_string()));
        (0..count)
            .map(|at| {
                let index = proc_macro2::Literal::usize_unsuffixed(at);
                quote_spanned!(spans::at(method.span())=>
                    <#owner as ::aethereal_ui::__private::EventArg<#hash, #index>>::Type
                )
            })
            .collect::<Vec<_>>()
    };

    variants
        .iter()
        .map(|Variant { name, handler }| match handler {
            Handler::Method { method, arguments: 0, .. } => quote_spanned!(spans::at(method.span())=> #name),
            Handler::Method { method, arguments: count, .. } => {
                let types = copied(method, *count);
                quote!(#name(#(#types),*))
            }
            Handler::Closure { closure, .. } => {
                let documented = format!("`{}`", quote!(#closure));
                quote!(#[doc = #documented] #name)
            }
            Handler::Part { embed, out } => {
                let part = &embed.part;
                let types = match out {
                    Out::Method { method, arguments } => copied(method, *arguments),
                    Out::Dropped | Out::Closure(_) => Vec::new(),
                };
                let documented = format!("An event of the part `{}`.", embed.written());
                quote_spanned!(spans::at(embed.this.span)=>
                    #[doc = #documented]
                    #name(<#part as ::aethereal_ui::Part>::Event, #(#types),*)
                )
            }
            Handler::Subview { mount } => {
                let subview = &mount.subview;
                let documented = format!("An event of the subview `{}`.", mount.written());
                quote_spanned!(spans::at(mount.keyword.span())=>
                    #[doc = #documented]
                    #name(<#subview as ::aethereal_ui::Subview<#owner>>::Event)
                )
            }
        })
        .collect()
}

/// The node enum of `screen`, whose markup names `named` and mounts `mounted`: a variant for each named node and
/// mounted subview, holding the key of each item it stands within, outermost first, and resolving to the exact key
/// path the view builds it at; nothing when the markup names no node and mounts no subview.
fn nodes(screen: &Ident, named: &[Named], mounted: &[Mounted]) -> TokenStream {
    if named.is_empty() && mounted.is_empty() {
        return TokenStream::new();
    }
    let nodes = format_ident!("{screen}Node", span = screen.span());
    let inner = format_ident!("inner", span = spans::hidden());
    let named_defs = named.iter().map(|Named { name, keys, .. }| {
        let variant = variant(name);
        let documented = format!("The node `{screen}`'s markup names `{name}`.");
        let types = keys.iter().map(|_| quote!(::aethereal_ui::ItemKey));
        if keys.is_empty() {
            quote!(#[doc = #documented] #variant)
        } else {
            quote!(#[doc = #documented] #variant(#(#types),*))
        }
    });
    let mounted_defs = mounted.iter().map(|Mounted { variant, subview, keys, .. }| {
        let documented = format!("A node inside the subview `{variant}` mounted by `{screen}`.");
        let types = keys.iter().map(|_| quote!(::aethereal_ui::ItemKey));
        quote!(#[doc = #documented] #variant(#(#types,)* <#subview as ::aethereal_ui::Subview<#screen>>::Node))
    });
    let named_arms = named.iter().map(|Named { name, path, keys }| {
        let variant = variant(name);
        let pattern = if keys.is_empty() {
            quote!(Self::#variant)
        } else {
            quote!(Self::#variant(#(#keys),*))
        };
        quote!(#pattern => ::aethereal_ui::KeyPath::of(&[#(#path),*]),)
    });
    let mounted_arms = mounted.iter().map(|Mounted { variant, path, keys, .. }| {
        let pattern = quote!(Self::#variant(#(#keys,)* #inner));
        quote!(#pattern => ::aethereal_ui::SubviewNode::path_under(#inner, &[#(#path),*]),)
    });
    let documented = format!(
        "The nodes `{screen}`'s markup names and the subviews it mounts, each resolving to the key path its `view!` \
         builds it at."
    );

    quote! {
        #[doc = #documented]
        #[allow(dead_code)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum #nodes {
            #(#named_defs,)*
            #(#mounted_defs,)*
        }

        #[allow(dead_code)]
        impl #nodes {
            /// Its key path in the tree the view builds: where the screen lays it out, keeps its state, and gives it
            /// focus, while it is shown.
            #[must_use]
            pub fn path(self) -> ::aethereal_ui::KeyPath {
                match self {
                    #(#named_arms)*
                    #(#mounted_arms)*
                }
            }
        }
    }
}

/// Whose `on` an arm is written in: a screen's, which takes its turn and answers a `Result`, or a part's, which takes
/// no turn and answers what it hands up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taker {
    Screen,
    Part(Output),
}

/// Whether a part hands anything up to its holder: what its methods return is read as its output, or must be `()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    Nothing,
    Handed,
}

/// The arm of `on`, `taker`'s, that calls `variant`'s method, runs its closure, or hands its part its event.
pub fn arm(events: &Ident, variant: &Variant<'_>, taker: Taker) -> TokenStream {
    let name = &variant.name;
    let (method, arguments, taking) = match &variant.handler {
        Handler::Method { method, arguments, taking } => (method, *arguments, *taking),
        Handler::Closure { closure, taking } => return run(events, name, closure, *taking, taker),
        Handler::Part { embed, out } => return part(events, name, embed, out, taker),
        Handler::Subview { mount } => return subview(events, name, mount, taker),
    };
    let span = spans::at(method.span());
    let copied = copied(arguments);
    let pattern = if copied.is_empty() {
        quote!(#events::#name)
    } else {
        quote!(#events::#name(#(#copied),*))
    };
    match (taker, taking) {
        (Taker::Screen, Taking::Handed) => quote_spanned!(span=>
            #pattern => ::aethereal_ui::Method::call(Self::#method, self, turn, (#(#copied,)*), raised),
        ),
        (Taker::Screen, Taking::Payload) => quote_spanned!(span=>
            #pattern => match raised {
                ::aethereal_ui::Raised::Dropped(_, payload) => {
                    ::aethereal_ui::dropped(turn, &payload, |turn, payload| self.#method(turn, #(#copied,)* payload))
                }
                unmatched => ::aethereal_ui::unmatched(turn, &unmatched),
            },
        ),
        (Taker::Part(output), Taking::Handed) => {
            let ran = quote_spanned!(span=>
                ::aethereal_ui::PartMethod::call(Self::#method, self, (#(#copied,)*), raised)
            );
            let finished = finished(&ran, output);
            quote_spanned!(span=> #pattern => #finished,)
        }
        (Taker::Part(_), Taking::Payload) => quote_spanned!(span=>
            #pattern => ::core::compile_error!("a part takes no drops"),
        ),
    }
}

/// The arm of `on` that forwards an event raised inside a mounted subview directly to `Subview::on`.
fn subview(events: &Ident, name: &Ident, mount: &Mount, taker: Taker) -> TokenStream {
    let span = spans::at(mount.keyword.span());
    let ty = &mount.subview;
    let inner = format_ident!("inner", span = spans::hidden());
    match taker {
        Taker::Screen => quote_spanned!(span=>
            #events::#name(#inner) => <#ty as ::aethereal_ui::Subview<Self>>::on(
                self,
                turn,
                ::aethereal_ui::Raised::with_event(raised, #inner),
            ),
        ),
        Taker::Part(_) => quote_spanned!(span=>
            #events::#name(_) => ::core::compile_error!("a part mounts no screen subview"),
        ),
    }
}

/// The locals of `count` arguments a variant copied.
fn copied(count: usize) -> Vec<Ident> {
    (0..count).map(|at| format_ident!("a{at}", span = spans::hidden())).collect()
}

/// What a part's `on` answers for `ran`, the `Option` of what its method or closure returned when it ran: read as its
/// output by `PartResult`, or, for a part that hands up nothing, nothing, its methods returning `()`.
fn finished(ran: &TokenStream, output: Output) -> TokenStream {
    match output {
        Output::Handed => quote!(::core::option::Option::and_then(#ran, ::aethereal_ui::PartResult::into_output)),
        Output::Nothing => quote!(::core::option::Option::and_then(#ran, |()| ::core::option::Option::None)),
    }
}

/// The arm of `on`, `taker`'s, that hands the event of the part `embed` places, its variant `name`, to the part, then
/// what it hands up to `out`: the holder's method, after the arguments its variant copied, or its closure.
///
/// ```text
/// event @ BarEvent::Paint(inner, a0) => {
///     let out = <Paint as Part>::on(&mut self.paint, raised.with_event(inner));   // or, held in an `Option`, if `Some`
///     match out { Some(out) => Method::call(Self::painted, self, turn, (a0, out), Raised::Event(event)), None => Ok(()) }
/// }
/// ```
fn part(events: &Ident, name: &Ident, embed: &Embed, out: &Out<'_>, taker: Taker) -> TokenStream {
    let span = spans::at(embed.this.span);
    let ty = &embed.part;
    let place = embed.place();
    let [inner, handed, event, held] =
        ["inner", "out", "event", "part"].map(|name| format_ident!("{name}", span = spans::hidden()));
    let given = quote!(::aethereal_ui::Raised::with_event(raised, #inner));
    let on = if embed.optional.is_some() {
        quote_spanned!(span=> match &mut #place {
            ::core::option::Option::Some(#held) => <#ty as ::aethereal_ui::Part>::on(#held, #given),
            ::core::option::Option::None => ::core::option::Option::None,
        })
    } else {
        quote_spanned!(span=> <#ty as ::aethereal_ui::Part>::on(&mut #place, #given))
    };
    let copied = match out {
        Out::Method { arguments, .. } => copied(*arguments),
        Out::Dropped | Out::Closure(_) => Vec::new(),
    };
    let bound = match out {
        Out::Method { .. } => quote!(#event @),
        Out::Dropped | Out::Closure(_) => quote!(),
    };
    let pattern = quote!(#bound #events::#name(#inner, #(#copied),*));
    let none = match taker {
        Taker::Screen => quote!(::core::result::Result::Ok(())),
        Taker::Part(_) => quote!(::core::option::Option::None),
    };
    let answered = match (out, taker) {
        (Out::Dropped, _) => quote!({
            let _ = #handed;
            #none
        }),
        (Out::Method { method, .. }, Taker::Screen) => quote_spanned!(spans::at(method.span())=>
            match #handed {
                ::core::option::Option::Some(#handed) => ::aethereal_ui::Method::call(
                    Self::#method,
                    self,
                    turn,
                    (#(#copied,)* #handed,),
                    ::aethereal_ui::Raised::Event(#event),
                ),
                ::core::option::Option::None => #none,
            }
        ),
        (Out::Method { method, .. }, Taker::Part(output)) => {
            let ran = quote_spanned!(spans::at(method.span())=> ::aethereal_ui::PartMethod::call(
                Self::#method,
                self,
                (#(#copied,)* #handed,),
                ::aethereal_ui::Raised::Event(#event),
            ));
            let finished = finished(&ran, output);
            quote!(match #handed {
                ::core::option::Option::Some(#handed) => #finished,
                ::core::option::Option::None => #none,
            })
        }
        (Out::Closure(closure), Taker::Screen) => {
            let closure = taking_one(closure);
            quote_spanned!(spans::at(closure.span())=> ::aethereal_ui::output(#handed, #closure))
        }
        (Out::Closure(closure), Taker::Part(output)) => {
            let closure = taking_one(closure);
            let ran = quote_spanned!(spans::at(closure.span())=> ::core::option::Option::map(#handed, #closure));
            finished(&ran, output)
        }
    };

    quote_spanned!(span=> #pattern => {
        let #handed = #on;
        #answered
    })
}

/// `closure`, an `out`'s, taking what its part hands up: as written when it takes a parameter, and given one it
/// ignores, `_`, when it takes none.
fn taking_one(closure: &ExprClosure) -> ExprClosure {
    let mut taking = closure.clone();
    if taking.inputs.is_empty() {
        taking.inputs.push(parse_quote!(_));
    }

    taking
}

/// The arm of `on`, `taker`'s, that runs `closure`, its variant `name`: with no parameter whatever its widget handed,
/// or at a drag's end for its payload; with one, what its widget hands, by the parameter's type.
fn run(events: &Ident, name: &Ident, closure: &ExprClosure, taking: Taking, taker: Taker) -> TokenStream {
    let span = spans::at(closure.span());
    let with_hand = !closure.inputs.is_empty();
    // `handed` takes the event to read its hand out of it; the others only look at which event it is.
    match (taker, taking) {
        (Taker::Screen, Taking::Payload) => {
            quote_spanned!(span=> #events::#name => ::aethereal_ui::ended(turn, &raised, #closure),)
        }
        (Taker::Screen, Taking::Handed) if with_hand => {
            quote_spanned!(span=> #events::#name => ::aethereal_ui::handed(turn, raised, #closure),)
        }
        (Taker::Screen, Taking::Handed) => {
            quote_spanned!(span=> #events::#name => ::aethereal_ui::plain(turn, &raised, #closure),)
        }
        (Taker::Part(output), Taking::Handed) => {
            let ran = if with_hand {
                quote_spanned!(span=> ::aethereal_ui::part_handed(raised, #closure))
            } else {
                quote_spanned!(span=> ::aethereal_ui::part_plain(&raised, #closure))
            };
            let finished = finished(&ran, output);
            quote_spanned!(span=> #events::#name => #finished,)
        }
        (Taker::Part(_), Taking::Payload) => {
            quote_spanned!(span=> #events::#name => ::core::compile_error!("a part takes no drops"),)
        }
    }
}
