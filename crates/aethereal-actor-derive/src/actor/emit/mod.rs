//! What an actor block writes: `ChildOf` and `Actor`, one impl for each handler, and `impl Name` of the rest
//! (ADR-0059). With `run(with = "…")`, only `ChildOf`, and the `Takes` and `Carries` of each `#[request]` and `#[tell]`,
//! are written in every build: what a sender reaches the actor by. The rest, what runs it, is kept to the builds with
//! the feature.
//!
//! Each method the block holds keeps its body as written, with `Spawn` brought into scope at its top, so a spawn in it,
//! `turn.spawn::<C>(…)`, builds with no import of its own: a spawn is a method of the trait `Spawn<Me, I>`, whose place
//! `I` is inferred at the call, which no inherent method could take while `C` is named (ADR-0059).

mod actor;
mod handles;
mod receives;

use super::block::Block;
use super::options::Options;
use super::role::Role;
use proc_macro2::TokenStream;
use quote::quote;
use syn::{ImplItem, ImplItemFn, Type, Visibility, parse_quote};

/// Everything `block` writes, with `options`.
pub fn emit(block: &Block, options: &Options) -> TokenStream {
    let gate = options.run.gate();
    let actor = actor::emit(block, options);
    let handlers = block.handlers.iter().map(|handler| match handler.role {
        Role::Request | Role::Tell => handles::emit(block, handler, &gate),
        Role::Answer | Role::On | Role::Ended | Role::Others => receives::emit(block, handler, &gate),
        // A refusal is kept apart, and written into its pair's `Handles`.
        Role::Refused => TokenStream::new(),
    });
    let ordinary = ordinary(block, &gate);

    quote! {
        #actor
        #(#handlers)*
        #ordinary
    }
}

/// `impl Name` of what carries no role word but `begin` and `end`, and of each `#[refused]` method as written, which
/// its kind's `refused` calls, behind `gate`; nothing when there is none.
fn ordinary(block: &Block, gate: &TokenStream) -> TokenStream {
    let refusals = block.refusals.iter().map(|refusal| {
        let mut method = spawning(refusal.method.clone());
        // Its signature is its pair's, so whether it reads `self` or always answers is not its own to choose.
        method.attrs.push(parse_quote!(#[allow(clippy::unnecessary_wraps, clippy::unused_self)]));

        ImplItem::Fn(method)
    });
    let ordinary = block.ordinary.iter().cloned().map(|item| match item {
        ImplItem::Fn(method) => ImplItem::Fn(spawning(method)),
        other => other,
    });
    let items: Vec<ImplItem> = ordinary.chain(refusals).collect();
    if items.is_empty() {
        return TokenStream::new();
    }
    let Block { attrs, generics, self_ty, .. } = block;
    let (impl_generics, _, where_clause) = generics.split_for_impl();

    quote! {
        #(#attrs)*
        #gate
        impl #impl_generics #self_ty #where_clause {
            #(#items)*
        }
    }
}

/// Whether a trait method returns `Result<_, Fault>` directly or is wrapped from an infallible body.
#[derive(Clone, Copy)]
pub enum ReturnForm<'a> {
    /// Written returning `Result<_, Fault>`.
    Fallible,
    /// Written returning `()` (or no return type), wrapped into `Result<(), Fault>`.
    InfallibleUnit,
    /// Written returning a value of `Type` (such as `Self` in `begin`), wrapped into `Result<Self, Fault>`.
    InfallibleValue(&'a Type),
}

/// `method`, written as a trait's: named `name`, with no visibility of its own, `Spawn` in scope, and wrapped in `Ok`
/// when `form` is infallible.
fn as_trait_method(method: &ImplItemFn, name: &str, form: ReturnForm<'_>) -> ImplItemFn {
    let mut method = method.clone();
    method.vis = Visibility::Inherited;
    method.sig.ident = syn::Ident::new(name, method.sig.ident.span());
    let stmts = method.block.stmts;
    match form {
        ReturnForm::Fallible => {
            method.block.stmts = stmts;
            return spawning(method);
        }
        ReturnForm::InfallibleUnit => {
            method.sig.output = parse_quote!(-> ::core::result::Result<(), ::aethereal_actor::Fault>);
            method.block = parse_quote!({
                #[allow(unused_imports)]
                use ::aethereal_actor::Spawn as _;
                ::aethereal_actor::__derive::infallible(|| {
                    #(#stmts)*
                })
            });
        }
        ReturnForm::InfallibleValue(returned) => {
            method.sig.output = parse_quote!(-> ::core::result::Result<Self, ::aethereal_actor::Fault>);
            method.block = parse_quote!({
                #[allow(unused_imports)]
                use ::aethereal_actor::Spawn as _;
                ::aethereal_actor::__derive::infallible(|| -> #returned {
                    #(#stmts)*
                })
            });
        }
    }

    method
}

/// `method` with `Spawn` brought into scope at the top of its body.
fn spawning(mut method: ImplItemFn) -> ImplItemFn {
    method.block.stmts.insert(
        0,
        parse_quote! {
            #[allow(unused_imports)]
            use ::aethereal_actor::Spawn as _;
        },
    );

    method
}
