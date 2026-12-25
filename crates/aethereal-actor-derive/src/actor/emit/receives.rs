//! `Receives<H>`: an `#[answer]`, an `#[on]`, an `#[ended]`, or an `#[others]`, each what the engine brings, which no
//! guard checks (ADR-0058, ADR-0059).

use super::super::block::Block;
use super::super::handler::{Handed, Handler};
use super::{ReturnForm, as_trait_method};
use proc_macro2::TokenStream;
use quote::quote;
use syn::{FnArg, Pat, parse_quote};

/// `Receives<H>` for `handler`, of `block`, behind `gate`: what only a running actor is brought.
pub fn emit(block: &Block, handler: &Handler, gate: &TokenStream) -> TokenStream {
    let Block { attrs, generics, self_ty, .. } = block;
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let received = handler.listed();
    let form = if handler.infallible {
        ReturnForm::InfallibleUnit
    } else {
        ReturnForm::Fallible
    };
    let mut method = as_trait_method(&handler.method, "handle", form);
    if matches!(handler.handed, Handed::Answer { bare: true, .. }) {
        if let Some(FnArg::Typed(handed)) = method.sig.inputs.iter_mut().nth(1) {
            if !matches!(handed.pat.as_ref(), Pat::Wild(_)) {
                let pat = handed.pat.as_ref();
                *handed.pat = parse_quote!((#pat, _));
            }
            let ty = handed.ty.as_ref();
            *handed.ty = parse_quote!((#ty, ::aethereal_actor::NoContext));
        }
    }
    if !handler.takes_turn() {
        method.sig.inputs.push(parse_quote!(_: &mut ::aethereal_actor::Turn<'_, Self, ::aethereal_actor::Anyone, <Self as ::aethereal_actor::Actor>::Mode>));
    }

    quote! {
        #(#attrs)*
        #gate
        impl #impl_generics ::aethereal_actor::Receives<#received> for #self_ty #where_clause {
            #method
        }
    }
}
