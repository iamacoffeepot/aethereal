//! A composite written out: its type, its `Element` impl, its `Raising` impl when it raises events, and its `Default`
//! or `DefaultWith<E>` impl when any parameter declares a default value.

use super::{Checked, Composite, Param, ParamKind, RaisedDecl};
use crate::markup::{Emitter, Owner, Scope};
use crate::spans;
use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{Attribute, Ident, Type, Visibility};

/// The expansion of `composite`, once checked.
pub fn composite(composite: &Composite, checked: &Checked) -> TokenStream {
    let Composite { attrs, vis, name, params: param_kind, raises, root, .. } = composite;
    let Checked { params, children_slot } = checked;
    let named_params: &[Param] = match param_kind {
        ParamKind::Named(named) => named,
        ParamKind::Unit | ParamKind::Unnamed(_) => &[],
    };
    let fields: Vec<TokenStream> = named_params
        .iter()
        .map(|field| {
            let attributes = &field.attrs;
            let ident = &field.ident;
            let kind = &field.ty;
            let visibility = match &field.vis {
                Visibility::Inherited => quote!(pub),
                written => quote!(#written),
            };
            quote!(#(#attributes)* #visibility #ident: #kind)
        })
        .collect();
    let raise_names: Vec<Ident> = raises.iter().map(|raise| raise.name.clone()).collect();
    let raise_specs: Vec<(Ident, Option<Type>)> =
        raises.iter().map(|raise| (raise.name.clone(), raise.payload.clone())).collect();
    let raised = raise_names.iter().map(|raise| quote!(pub #raise: E));
    let (declared, implemented, applied, raising) = if raises.is_empty() {
        (quote!(), quote!(), quote!(), quote!())
    } else {
        let raising = quote! {
            impl<E: ::aethereal_ui::Event> ::aethereal_ui::Raising for #name<E> {
                type Event = E;
            }
        };
        (quote!(<E>), quote!(<E: ::aethereal_ui::Event>), quote!(<E>), raising)
    };
    let defaults = default_impl(name, attrs, named_params, raises);
    let handed_checks = raises.iter().filter_map(|RaisedDecl { payload, .. }| {
        let ty = payload.as_ref()?;
        Some(quote_spanned!(spans::at(ty.span())=>
            ::aethereal_ui::__private::assert_handed::<#ty>();
        ))
    });
    let [segment, style, appended, children, own_style] =
        ["segment", "style", "appended", "children", "own"].map(|name| format_ident!("{name}", span = spans::hidden()));
    let slot_ident = children_slot.map(|span| Ident::new("children", span));
    let slot_binding = slot_ident.as_ref().map(|slot| quote!(let #slot = #appended;));
    let own = Emitter::look(&root.look);
    let emitter = Emitter::new(Owner::Composite { appended: slot_ident.as_ref(), raises: &raise_specs });
    let tree = emitter.composite(root, &Scope::of(params), &segment, &style, &appended);

    quote! {
        #(#attrs)*
        #vis struct #name #declared {
            #(#fields,)*
            #(#raised,)*
        }

        #raising

        #defaults

        impl #implemented ::aethereal_ui::Composite for #name #applied {}

        impl #implemented ::aethereal_ui::Element for #name #applied {
            fn node(
                self,
                #segment: ::aethereal_ui::Segment,
                #children: ::std::vec::Vec<::aethereal_ui::Node>,
            ) -> ::aethereal_ui::Node {
                let Self { #(#params,)* #(#raise_names,)* } = self;
                let #own_style = #own;
                ::aethereal_ui::Element::styled(Self { #(#params,)* #(#raise_names,)* }, #segment, #own_style, #children)
            }

            #[allow(clippy::clone_on_copy, clippy::redundant_clone, clippy::vec_init_then_push)]
            fn styled(
                self,
                #segment: ::aethereal_ui::Segment,
                #style: ::aethereal_ui::Style,
                #appended: ::std::vec::Vec<::aethereal_ui::Node>,
            ) -> ::aethereal_ui::Node {
                #(#handed_checks)*
                #[allow(unused_variables)]
                let Self { #(#params,)* #(#raise_names,)* } = self;
                #slot_binding
                #tree
            }
        }
    }
}

/// Emits `impl Default` (when `raises` is empty) or `impl<E: Event> DefaultWith<E>` (when `raises` is non-empty)
/// whenever at least one parameter declares a default value (`= expr`) and `#[derive(Default)]` is not already present.
fn default_impl(name: &Ident, attrs: &[Attribute], params: &[Param], raises: &[RaisedDecl]) -> TokenStream {
    let has_default = params.iter().any(|param| param.default.is_some());
    if !has_default {
        return TokenStream::new();
    }
    let bounds: Vec<TokenStream> = params
        .iter()
        .filter(|param| param.default.is_none())
        .map(|param| {
            let ty = &param.ty;
            quote!(#ty: ::core::default::Default)
        })
        .collect();
    let where_clause = if bounds.is_empty() {
        quote!()
    } else {
        quote!(where #(#bounds,)*)
    };
    let inits = params.iter().map(|param| {
        let ident = &param.ident;
        param
            .default
            .as_ref()
            .map_or_else(|| quote!(#ident: ::core::default::Default::default()), |expr| quote!(#ident: #expr))
    });
    if raises.is_empty() {
        if derives_default(attrs) {
            return TokenStream::new();
        }
        return quote! {
            impl ::core::default::Default for #name #where_clause {
                fn default() -> Self {
                    Self { #(#inits,)* }
                }
            }
        };
    }
    let event = format_ident!("event", span = spans::hidden());
    let raise_inits = raises.iter().map(|raise| {
        let ident = &raise.name;
        quote!(#ident: #event)
    });

    quote! {
        impl<E: ::aethereal_ui::Event> ::aethereal_ui::DefaultWith<E> for #name<E> #where_clause {
            fn default_with(#event: E) -> Self {
                Self {
                    #(#inits,)*
                    #(#raise_inits,)*
                }
            }
        }
    }
}

/// Whether `attrs` already contains `#[derive(..., Default, ...)]`.
fn derives_default(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("derive") {
            return false;
        }
        let mut found = false;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("Default") {
                found = true;
            }
            Ok(())
        });
        found
    })
}
