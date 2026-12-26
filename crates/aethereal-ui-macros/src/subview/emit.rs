//! A subview written out: its zero-sized marker struct, its event enum, its node enum, and its `impl Subview<Screen>`.

use super::Declared;
use crate::markup::{Emitter, Mounted, Named, Owner, variant};
use crate::spans;
use crate::view::check::{Variant, closures};
use crate::view::emit::{Taker, arm, definitions};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::{Ident, Visibility};

/// The expansion of `declared`, whose events call `variants`.
pub fn subview(declared: &Declared, variants: &[Variant<'_>]) -> TokenStream {
    let Declared { visibility, name, screen, field, root } = declared;
    let visibility = match visibility {
        Visibility::Inherited => quote!(pub),
        written => quote!(#written),
    };
    let events = format_ident!("{name}Event", span = name.span());
    let nodes_ident = format_ident!("{name}Node", span = name.span());
    let definitions = definitions(screen, variants);
    let closures = closures(variants);
    let [segment, prefix, wrap] =
        ["segment", "prefix", "wrap"].map(|ident| format_ident!("{ident}", span = spans::hidden()));
    let emitter =
        Emitter::new(Owner::Subview { events: &events, field, closures: &closures, wrap: &wrap, prefix: &prefix });
    let tree = emitter.subview(root, &segment);
    let (named, mounted, _) = emitter.into_parts();
    let nodes = nodes(&visibility, name, screen, &nodes_ident, &named, &mounted);
    let on_body = dispatch_body(screen, &events, variants);

    let documented_marker = format!("Stateless subview `{name}` of `{screen}`.");
    let documented_events = format!(
        "The events of `{name}`'s markup on `{screen}`, one for each method they call, each part or subview they place, and each closure they run."
    );

    quote! {
        #[doc = #documented_marker]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #visibility struct #name;

        #[doc = #documented_events]
        #[derive(Debug, Clone, Copy, PartialEq)]
        #[allow(clippy::derive_partial_eq_without_eq, clippy::enum_variant_names)]
        #visibility enum #events {
            #(#definitions,)*
        }

        #nodes

        impl ::aethereal_ui::Subview<#screen> for #name {
            type Event = #events;
            type Node = #nodes_ident;

            #[allow(
                unused_variables,
                clippy::clone_on_copy,
                clippy::redundant_clone,
                clippy::vec_init_then_push,
                clippy::items_after_statements,
                clippy::too_many_lines
            )]
            fn build<E: ::aethereal_ui::Event>(
                screen: &#screen,
                #segment: ::aethereal_ui::Segment,
                #prefix: &[::aethereal_ui::Segment],
                #wrap: impl Fn(#events) -> E + Copy,
            ) -> ::aethereal_ui::Node {
                trait __AetherealSubviewBuild {
                    fn build<E: ::aethereal_ui::Event>(
                        &self,
                        #segment: ::aethereal_ui::Segment,
                        #prefix: &[::aethereal_ui::Segment],
                        #wrap: impl Fn(#events) -> E + Copy,
                    ) -> ::aethereal_ui::Node;
                }
                impl __AetherealSubviewBuild for #screen {
                    #[allow(
                        unused_variables,
                        clippy::clone_on_copy,
                        clippy::redundant_clone,
                        clippy::vec_init_then_push,
                        clippy::items_after_statements,
                        clippy::too_many_lines
                    )]
                    fn build<E: ::aethereal_ui::Event>(
                        &self,
                        #segment: ::aethereal_ui::Segment,
                        #prefix: &[::aethereal_ui::Segment],
                        #wrap: impl Fn(#events) -> E + Copy,
                    ) -> ::aethereal_ui::Node {
                        #tree
                    }
                }
                <#screen as __AetherealSubviewBuild>::build(screen, #segment, #prefix, #wrap)
            }

            #[allow(clippy::items_after_statements)]
            fn on(
                screen: &mut #screen,
                turn: &mut ::aethereal_ui::__private::Turn<'_, #screen>,
                raised: ::aethereal_ui::Raised<#events>,
            ) -> ::core::result::Result<(), ::aethereal_ui::__private::Fault> {
                #on_body
            }
        }
    }
}

/// Body of `Subview::on`: dispatches raised subview events on `screen` via a local helper trait so `self` is
/// `&mut Screen` and `Self` is `Screen`.
fn dispatch_body(screen: &Ident, events: &Ident, variants: &[Variant<'_>]) -> TokenStream {
    if variants.is_empty() {
        return quote! {
            let _ = (screen, turn);
            match ::aethereal_ui::Raised::event(&raised) {}
        };
    }
    let arms = variants.iter().map(|variant| arm(events, variant, Taker::Screen));

    quote! {
        trait __AetherealSubviewOn: ::aethereal_ui::Controls + ::core::marker::Sized {
            fn on(
                &mut self,
                turn: &mut ::aethereal_ui::__private::Turn<'_, Self>,
                raised: ::aethereal_ui::Raised<#events>,
            ) -> ::core::result::Result<(), ::aethereal_ui::__private::Fault>;
        }
        impl __AetherealSubviewOn for #screen {
            fn on(
                &mut self,
                turn: &mut ::aethereal_ui::__private::Turn<'_, Self>,
                raised: ::aethereal_ui::Raised<#events>,
            ) -> ::core::result::Result<(), ::aethereal_ui::__private::Fault> {
                match ::aethereal_ui::Raised::event(&raised) {
                    #(#arms)*
                }
            }
        }
        <#screen as __AetherealSubviewOn>::on(screen, turn, raised)
    }
}

/// The node enum of `name`, implementing `SubviewNode` so every named node and nested subview resolves relative to the
/// mount prefix supplied by its enclosing view or parent subview.
fn nodes(
    visibility: &TokenStream,
    name: &Ident,
    screen: &Ident,
    nodes: &Ident,
    named: &[Named],
    mounted: &[Mounted],
) -> TokenStream {
    let inner = format_ident!("inner", span = spans::hidden());
    let named_defs = named.iter().map(|Named { name: node_name, keys, .. }| {
        let variant = variant(node_name);
        let documented = format!("The node `{name}`'s markup names `{node_name}`.");
        let types = keys.iter().map(|_| quote!(::aethereal_ui::ItemKey));
        if keys.is_empty() {
            quote!(#[doc = #documented] #variant)
        } else {
            quote!(#[doc = #documented] #variant(#(#types),*))
        }
    });
    let mounted_defs = mounted.iter().map(|Mounted { variant, subview, keys, .. }| {
        let documented = format!("A node inside the subview `{variant}` mounted by `{name}`.");
        let types = keys.iter().map(|_| quote!(::aethereal_ui::ItemKey));
        quote!(#[doc = #documented] #variant(#(#types,)* <#subview as ::aethereal_ui::Subview<#screen>>::Node))
    });
    let path_body = if named.is_empty() && mounted.is_empty() {
        quote! {
            let _ = prefix;
            match self {}
        }
    } else {
        let named_arms = named.iter().map(|Named { name: node_name, path, keys }| {
            let variant = variant(node_name);
            let pattern = if keys.is_empty() {
                quote!(Self::#variant)
            } else {
                quote!(Self::#variant(#(#keys),*))
            };
            let tail = &path[1..];
            if tail.is_empty() {
                quote!(#pattern => ::aethereal_ui::KeyPath::of(prefix),)
            } else {
                quote!(#pattern => {
                    let mut segments = prefix.to_vec();
                    segments.extend_from_slice(&[#(#tail),*]);
                    ::aethereal_ui::KeyPath::of(&segments)
                })
            }
        });
        let mounted_arms = mounted.iter().map(|Mounted { variant, path, keys, .. }| {
            let pattern = quote!(Self::#variant(#(#keys,)* #inner));
            let tail = &path[1..];
            if tail.is_empty() {
                quote!(#pattern => ::aethereal_ui::SubviewNode::path_under(#inner, prefix),)
            } else {
                quote!(#pattern => {
                    let mut segments = prefix.to_vec();
                    segments.extend_from_slice(&[#(#tail),*]);
                    ::aethereal_ui::SubviewNode::path_under(#inner, &segments)
                })
            }
        });
        quote! {
            match self {
                #(#named_arms)*
                #(#mounted_arms)*
            }
        }
    };
    let documented = format!(
        "The nodes `{name}`'s markup names and the subviews it mounts on `{screen}`, resolved relative to its mount prefix."
    );

    quote! {
        #[doc = #documented]
        #[allow(dead_code)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #visibility enum #nodes {
            #(#named_defs,)*
            #(#mounted_defs,)*
        }

        #[allow(dead_code)]
        impl #nodes {
            /// Its key path beneath `prefix`, the full segment path of `{name}`'s mounted root node.
            #[must_use]
            pub fn path_under(self, prefix: &[::aethereal_ui::Segment]) -> ::aethereal_ui::KeyPath {
                #path_body
            }
        }

        impl ::aethereal_ui::SubviewNode for #nodes {
            fn path_under(self, prefix: &[::aethereal_ui::Segment]) -> ::aethereal_ui::KeyPath {
                Self::path_under(self, prefix)
            }
        }
    }
}
