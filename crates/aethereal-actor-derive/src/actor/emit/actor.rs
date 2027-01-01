//! `ChildOf` and `Actor`: where the actor stands and its key, then its config, the lists it declares, its `begin`, and
//! its `end`, in the builds that run it (ADR-0022, ADR-0059).

use super::super::block::{Block, End};
use super::super::handler::Handler;
use super::super::lists;
use super::super::options::Options;
use super::super::role::Role;
use super::{ReturnForm, as_trait_method};
use proc_macro2::TokenStream;
use quote::quote;

/// `ChildOf` for `block`, and `Actor` in the builds that run it, with `options`.
pub fn emit(block: &Block, options: &Options) -> TokenStream {
    let Block { attrs, generics, self_ty, begin, end, handlers, .. } = block;
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let Options { key, parent, depends, spawns, libraries, run, color, replaceable } = options;
    let gate = run.gate();

    let listed: Vec<TokenStream> = handlers.iter().map(Handler::listed).collect();
    let (handles, depends) = match libraries.as_slice() {
        [] => (lists::tuple(&listed), lists::depends_types(depends, generics)),
        [library] => {
            let depends = lists::depends_entries(depends, generics);
            (quote!(#library::handles!(#(#listed),*)), quote!(#library::depends!(#(#depends),*)))
        }
        [init @ .., last] => {
            let depends = lists::depends_entries(depends, generics);
            let handles = init.iter().rev().fold(
                quote!(#last::handles!(#(#listed),*)),
                |rest, library| quote!(::aethereal_actor::Both<#library::handles!(), #rest>),
            );
            let depends = quote!((#(#init::depends!(),)* #last::depends!(#(#depends),*),));
            (handles, depends)
        }
    };
    let relying: Vec<TokenStream> = handlers
        .iter()
        .filter(|handler| matches!(handler.role, Role::Request | Role::Tell))
        .map(|handler| {
            let kind = handler.listed();
            let gates: Vec<_> = handler.gates().collect();
            quote! {
                #(#gates)*
                ::aethereal_actor::Relying::answered(
                    ::aethereal_data::KindId::of::<#kind>(),
                    <<Self as ::aethereal_actor::Carries<#kind>>::Answers as ::aethereal_actor::Kinds>::KINDS,
                )
            }
        })
        .collect();
    let spawns = lists::types(spawns, generics);
    let (mode, deadline) = (color.mode(), color.deadline());
    let config = &begin.config;
    let begin_form = begin.infallible.as_ref().map_or(ReturnForm::Fallible, ReturnForm::InfallibleValue);
    let begin = as_trait_method(&begin.method, "begin", begin_form);
    let end = match end {
        End::Written { method, infallible } => {
            let form = if *infallible {
                ReturnForm::InfallibleUnit
            } else {
                ReturnForm::Fallible
            };
            let method = as_trait_method(method, "end", form);
            quote!(#method)
        }
        End::Default => quote! {
            fn end(
                self,
                _: &mut ::aethereal_actor::Ending<'_, Self>,
            ) -> ::core::result::Result<(), ::aethereal_actor::Fault> {
                ::core::result::Result::Ok(())
            }
        },
    };

    let (life, replaceable_const) = if *replaceable {
        (
            quote!(::aethereal_actor::Replaceable),
            quote!(
                const REPLACEABLE: bool = true;
            ),
        )
    } else {
        (quote!(::aethereal_actor::Permanent), TokenStream::new())
    };

    quote! {
        #(#attrs)*
        impl #impl_generics ::aethereal_actor::ChildOf for #self_ty #where_clause {
            type Key = #key;
            type Parent = #parent;
            type Life = #life;

            #replaceable_const
            const RELYING: &'static [::aethereal_actor::Relying] = &[#(#relying),*];
        }

        #(#attrs)*
        #gate
        impl #impl_generics ::aethereal_actor::Actor for #self_ty #where_clause {
            type Config = #config;
            type Handles = #handles;
            type Depends = #depends;
            type Spawns = #spawns;
            type Mode = #mode;

            const DEADLINE_NANOS: ::core::option::Option<u64> = #deadline;


            #begin

            #end
        }
    }
}
