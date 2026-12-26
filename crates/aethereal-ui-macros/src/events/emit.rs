//! The impl `#[events]` marks, as it was written but for a lint each method it declares is spared, and the per-method
//! `EventArg` impls that declare its methods' copied argument types across any number of inherent impl blocks.

use super::check::Methods;
use super::method_hash;
use proc_macro2::Literal;
use quote::quote;
use syn::{ImplItem, parse_quote};

/// `methods`' impl, and the `EventArg` impls that declare their argument types on the screen or part.
pub fn events(methods: &Methods) -> proc_macro2::TokenStream {
    let Methods { block, declared, .. } = methods;
    let mut block = block.clone();
    for item in &mut block.items {
        let ImplItem::Fn(function) = item else {
            continue;
        };
        let called = declared.iter().any(|declared| declared.method == function.sig.ident);
        let returns = !matches!(function.sig.output, syn::ReturnType::Default);
        if called && returns {
            function.attrs.push(parse_quote!(
                #[allow(
                    clippy::unnecessary_wraps,
                    reason = "an event's method returns what its call takes, failing or not"
                )]
            ));
        }
    }
    let self_type = &block.self_ty;
    let arg_impls = declared.iter().flat_map(|declared| {
        let hash = Literal::u128_suffixed(method_hash(&declared.method.to_string()));
        declared.types.iter().enumerate().map(move |(at, ty)| {
            let index = Literal::usize_unsuffixed(at);
            quote! {
                impl ::aethereal_ui::__private::EventArg<#hash, #index> for #self_type {
                    type Type = #ty;
                }
            }
        })
    });

    quote! {
        #block

        #(#arg_impls)*
    }
}
